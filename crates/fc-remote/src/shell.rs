//! Đường nối gõ lệnh: SSH, Telnet, nối thô và cổng COM. Chữ nhận về được đưa thẳng cho nơi vẽ màn hình.

use std::io::{Read, Write};
use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use russh::{ChannelMsg, Disconnect, Pty};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::{Around, Protocol, Server, runtime, ssh};

const WAIT: Duration = Duration::from_secs(20);

pub enum Event {
    /// Đã nối xong, bắt đầu gõ được.
    Open,
    Data(Vec<u8>),
    /// Lời nhắn của chính chương trình, không phải của máy chủ.
    Note(String),
    /// Đã ngắt; kèm mã kết thúc của shell hoặc lỗi.
    Closed(Result<Option<u32>, String>),
}

enum Order {
    Data(Vec<u8>),
    Size(u32, u32),
    Break,
}

/// Tay cầm một đường nối; bỏ ra là ngắt.
pub struct Shell {
    orders: UnboundedSender<Order>,
}

impl Shell {
    pub fn send(&self, data: impl Into<Vec<u8>>) {
        let _ = self.orders.send(Order::Data(data.into()));
    }

    pub fn resize(&self, columns: usize, rows: usize) {
        let _ = self.orders.send(Order::Size(columns as u32, rows as u32));
    }

    /// Tín hiệu ngắt, dùng để vào bộ nạp của thiết bị qua cổng COM hay Telnet.
    pub fn send_break(&self) {
        let _ = self.orders.send(Order::Break);
    }
}

type Tell = Arc<dyn Fn(Event) + Send + Sync>;

pub fn open(server: Server, around: Around, size: (usize, usize), tell: impl Fn(Event) + Send + Sync + 'static) -> Shell {
    let (orders, inbox) = unbounded_channel();
    let tell: Tell = Arc::new(tell);
    let size = (size.0 as u32, size.1 as u32);
    if server.protocol == Protocol::Serial {
        std::thread::spawn(move || {
            let result = serial(&server, inbox, &tell);
            tell(Event::Closed(result.map(|()| None).map_err(|e| format!("{e:#}"))));
        });
    } else {
        runtime().spawn(async move {
            // Nơi vẽ nhận không kịp thì `tell` chờ, và máy chủ phải chờ theo; không được để nó giữ luôn luồng mạng của các đường nối khác.
            let tell: Tell = Arc::new(move |event| tokio::task::block_in_place(|| tell(event)));
            let result = match server.protocol {
                Protocol::Ssh => over_ssh(&server, &around, size, inbox, &tell).await,
                Protocol::Telnet | Protocol::Raw => over_tcp(&server, size, inbox, &tell).await,
                _ => Err(anyhow::anyhow!("{}", tr("This kind of connection has no command line.", "Kiểu kết nối này không có dòng lệnh."))),
            };
            tell(Event::Closed(result.map_err(|e| format!("{e:#}"))));
        });
    }
    Shell { orders }
}

async fn over_ssh(server: &Server, around: &Around, size: (u32, u32), mut inbox: UnboundedReceiver<Order>, tell: &Tell) -> Result<Option<u32>> {
    let linked = tokio::select! {
        linked = ssh::connect(server, around) => Arc::new(linked?),
        // Đóng cửa sổ khi chưa nối xong.
        () = closed(&mut inbox) => return Ok(None),
    };
    if !linked.greeting.is_empty() {
        tell(Event::Data(linked.greeting.replace('\n', "\r\n").into_bytes()));
    }
    let (tunnels, errors) = ssh::open_tunnels(&linked, &server.forwards).await;
    errors.into_iter().for_each(|e| tell(Event::Note(e)));
    let mut channel = linked.handle.channel_open_session().await?;
    let modes = [(Pty::ECHO, 1), (Pty::TTY_OP_ISPEED, 38400), (Pty::TTY_OP_OSPEED, 38400)];
    channel.request_pty(false, "xterm-256color", size.0, size.1, 0, 0, &modes).await?;
    if server.command.trim().is_empty() {
        channel.request_shell(true).await?;
    } else {
        channel.exec(true, server.command.as_str()).await?;
    }
    tell(Event::Open);
    let mut code = None;
    loop {
        tokio::select! {
            order = inbox.recv() => match order {
                Some(Order::Data(data)) => channel.data_bytes(data).await?,
                Some(Order::Size(columns, rows)) => channel.window_change(columns, rows, 0, 0).await?,
                Some(Order::Break) => {}
                None => break,
            },
            message = channel.wait() => match message {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => tell(Event::Data(data.to_vec())),
                Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                Some(ChannelMsg::Failure) => bail!("{}", tr("The server does not allow a command line.", "Máy chủ không cho mở dòng lệnh.")),
                Some(ChannelMsg::Close) => break,
                Some(_) => {}
                None if code.is_none() && linked.handle.is_closed() => bail!("{}", tr("The connection was lost.", "Mất kết nối.")),
                None => break,
            },
        }
    }
    drop(tunnels);
    let _ = linked.handle.disconnect(Disconnect::ByApplication, "", "").await;
    Ok(code)
}

/// Chờ tới khi cửa sổ bỏ tay cầm; những gì gõ trước khi nối xong thì bỏ.
async fn closed(inbox: &mut UnboundedReceiver<Order>) {
    while inbox.recv().await.is_some() {}
}

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const BRK: u8 = 243;
const SE: u8 = 240;
const ECHO: u8 = 1;
const SUPPRESS: u8 = 3;
const KIND: u8 = 24;
const WINDOW: u8 = 31;

/// Phần thương lượng của Telnet, tách khỏi chữ hiện ra màn hình.
#[derive(Default)]
struct Telnet {
    state: State,
    /// Dữ liệu của một thương lượng con đang nhận.
    inner: Vec<u8>,
    size: (u32, u32),
    sends_size: bool,
    /// Những điều đã đồng ý, để không đáp qua đáp lại mãi.
    agreed: Vec<(u8, u8)>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    Text,
    Command,
    Option(u8),
    Inner,
    InnerCommand,
}

impl Telnet {
    fn window(&self) -> Vec<u8> {
        let mut out = vec![IAC, SB, WINDOW];
        for value in [self.size.0, self.size.1] {
            for byte in (value as u16).to_be_bytes() {
                out.push(byte);
                if byte == IAC {
                    out.push(IAC);
                }
            }
        }
        out.extend([IAC, SE]);
        out
    }

    /// Trả về (chữ để hiện, lời đáp cho máy chủ).
    fn take(&mut self, data: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut text, mut reply) = (Vec::with_capacity(data.len()), Vec::new());
        for &byte in data {
            self.state = match (self.state, byte) {
                (State::Text, IAC) => State::Command,
                (State::Text, _) => {
                    text.push(byte);
                    State::Text
                }
                (State::Command, IAC) => {
                    text.push(IAC);
                    State::Text
                }
                (State::Command, WILL | WONT | DO | DONT) => State::Option(byte),
                (State::Command, SB) => {
                    self.inner.clear();
                    State::Inner
                }
                (State::Command, _) => State::Text,
                (State::Option(verb), option) => {
                    let yes = match verb {
                        WILL => matches!(option, ECHO | SUPPRESS),
                        DO => matches!(option, SUPPRESS | KIND | WINDOW),
                        _ => false,
                    };
                    let answer = match verb {
                        WILL if yes => DO,
                        WILL | WONT => DONT,
                        DO if yes => WILL,
                        _ => WONT,
                    };
                    if !self.agreed.contains(&(answer, option)) {
                        // Đổi ý thì bỏ lời đáp cũ cho cùng một phía.
                        let side = |a: u8| a == DO || a == DONT;
                        self.agreed.retain(|(a, o)| *o != option || side(*a) != side(answer));
                        self.agreed.push((answer, option));
                        reply.extend([IAC, answer, option]);
                        if (verb, option) == (DO, WINDOW) {
                            self.sends_size = true;
                            reply.extend(self.window());
                        }
                    }
                    State::Text
                }
                (State::Inner, IAC) => State::InnerCommand,
                (State::Inner, _) => {
                    // Máy chủ hỏng hay cố ý gửi mãi không dứt thì không giữ hết.
                    if self.inner.len() < 4096 {
                        self.inner.push(byte);
                    }
                    State::Inner
                }
                (State::InnerCommand, SE) => {
                    if self.inner == [KIND, 1] {
                        reply.extend([IAC, SB, KIND, 0]);
                        reply.extend(b"XTERM-256COLOR");
                        reply.extend([IAC, SE]);
                    }
                    State::Text
                }
                (State::InnerCommand, _) => State::Inner,
            };
        }
        (text, reply)
    }
}

async fn over_tcp(server: &Server, size: (u32, u32), mut inbox: UnboundedReceiver<Order>, tell: &Tell) -> Result<Option<u32>> {
    let (host, port) = (server.host.trim().to_owned(), server.port());
    let refused = || format!("{} {host}:{port}", tr("Could not connect to", "Không nối được tới"));
    let address = (host.clone(), port);
    let addresses: Vec<_> = tokio::task::spawn_blocking(move || address.to_socket_addrs()).await?.with_context(refused)?.collect();
    let stream = tokio::select! {
        stream = tokio::time::timeout(WAIT, tokio::net::TcpStream::connect(&addresses[..])) => stream,
        () = closed(&mut inbox) => return Ok(None),
    };
    let mut stream = stream.map_err(|_| anyhow::anyhow!("{}", tr("the server did not answer in time", "máy chủ không trả lời kịp"))).and_then(|s| Ok(s?)).with_context(refused)?;
    let _ = stream.set_nodelay(true);
    tell(Event::Open);
    let is_telnet = server.protocol == Protocol::Telnet;
    let mut telnet = Telnet { size, ..Telnet::default() };
    let mut buffer = vec![0; 32 * 1024];
    loop {
        tokio::select! {
            order = inbox.recv() => match order {
                Some(Order::Data(data)) if is_telnet => {
                    let doubled: Vec<u8> = data.iter().flat_map(|b| std::iter::repeat_n(*b, 1 + usize::from(*b == IAC))).collect();
                    stream.write_all(&doubled).await?;
                }
                Some(Order::Data(data)) => stream.write_all(&data).await?,
                Some(Order::Size(columns, rows)) => {
                    telnet.size = (columns, rows);
                    if telnet.sends_size {
                        stream.write_all(&telnet.window()).await?;
                    }
                }
                Some(Order::Break) if is_telnet => stream.write_all(&[IAC, BRK]).await?,
                Some(Order::Break) => {}
                None => return Ok(None),
            },
            read = stream.read(&mut buffer) => match read? {
                0 => return Ok(None),
                read if is_telnet => {
                    let (text, reply) = telnet.take(&buffer[..read]);
                    if !reply.is_empty() {
                        stream.write_all(&reply).await?;
                    }
                    if !text.is_empty() {
                        tell(Event::Data(text));
                    }
                }
                read => tell(Event::Data(buffer[..read].to_vec())),
            },
        }
    }
}

/// Các cổng COM đang có, kèm tên thiết bị.
pub fn serial_ports() -> Vec<(String, String)> {
    let ports = serialport::available_ports().unwrap_or_default();
    ports.into_iter().map(|p| {
        let about = match p.port_type {
            serialport::SerialPortType::UsbPort(usb) => usb.product.or(usb.manufacturer).unwrap_or_default(),
            _ => String::new(),
        };
        (p.port_name, about)
    }).collect()
}

fn serial(server: &Server, mut inbox: UnboundedReceiver<Order>, tell: &Tell) -> Result<()> {
    use serialport::{DataBits, FlowControl, Parity, StopBits};
    let set = &server.serial;
    let port = serialport::new(server.host.trim(), set.speed)
        .data_bits(match set.bits {
            5 => DataBits::Five,
            6 => DataBits::Six,
            7 => DataBits::Seven,
            _ => DataBits::Eight,
        })
        .stop_bits(if set.stops == 2 { StopBits::Two } else { StopBits::One })
        .parity(match set.parity {
            'E' => Parity::Even,
            'O' => Parity::Odd,
            _ => Parity::None,
        })
        .flow_control(match set.flow {
            'X' => FlowControl::Software,
            'R' => FlowControl::Hardware,
            _ => FlowControl::None,
        })
        .timeout(Duration::from_millis(20));
    let mut port = port.open().with_context(|| format!("{} {}", tr("Could not open port", "Không mở được cổng"), server.host))?;
    tell(Event::Open);
    let mut buffer = vec![0; 4096];
    loop {
        loop {
            match inbox.try_recv() {
                Ok(Order::Data(data)) => port.write_all(&data)?,
                Ok(Order::Size(..)) => {}
                Ok(Order::Break) => {
                    port.set_break()?;
                    std::thread::sleep(Duration::from_millis(300));
                    port.clear_break()?;
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Err(_) => return Ok(()),
            }
        }
        match port.read(&mut buffer) {
            Ok(0) => std::thread::sleep(Duration::from_millis(5)),
            Ok(read) => tell(Event::Data(buffer[..read].to_vec())),
            Err(error) if matches!(error.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telnet_talk_is_kept_off_the_screen() {
        let mut telnet = Telnet { size: (80, 255), ..Telnet::default() };
        // Chia nhỏ giữa chừng một lệnh vẫn phải hiểu.
        let (a, first) = telnet.take(&[b'a', IAC, WILL]);
        let (b, second) = telnet.take(&[ECHO, b'b', IAC, IAC, IAC, DO, WINDOW, IAC, DO, 39]);
        assert_eq!((a, first), (b"a".to_vec(), vec![]));
        assert_eq!(b, [b'b', 255]);
        assert_eq!(second, [IAC, DO, ECHO, IAC, WILL, WINDOW, IAC, SB, WINDOW, 0, 80, 0, 255, 255, IAC, SE, IAC, WONT, 39]);
        // Nói lại điều đã thoả thuận thì không đáp nữa.
        assert!(telnet.take(&[IAC, WILL, ECHO]).1.is_empty());
        assert_eq!(telnet.take(&[IAC, WONT, ECHO]).1, [IAC, DONT, ECHO]);
        let (text, reply) = telnet.take(&[IAC, SB, KIND, 1, IAC, SE, b'c']);
        assert_eq!(text, b"c");
        assert!(reply.starts_with(&[IAC, SB, KIND, 0]) && reply.ends_with(&[IAC, SE]));
    }
}
