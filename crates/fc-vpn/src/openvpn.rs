//! Chạy openvpn.exe và điều khiển nó qua cổng quản lý.

use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL};
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject};
use windows::core::PCWSTR;

use crate::manage::{self, Event, Wanted};
use crate::plan::{Answer, Phase, Question};

pub struct Job<'a> {
    pub program: &'a Path,
    /// Nơi để file cấu hình trong lúc OpenVPN đọc; chỉ quản trị viên đọc được.
    pub folder: &'a Path,
    pub text: &'a str,
    pub arguments: &'a [&'a str],
    pub user: &'a str,
    pub password: &'a str,
    pub key_password: &'a str,
}

/// Điều cần báo ra ngoài.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    Phase(Phase),
    /// Đã nối: địa chỉ của máy trong VPN, địa chỉ máy chủ.
    Connected { local: String, server: String },
    Pushed(Vec<String>),
    Bytes(u64, u64),
    Log(String),
}

/// Tắt chương trình này thì Windows tắt luôn tiến trình con.
struct Leash(HANDLE);

impl Leash {
    fn on(child: &Child) -> Result<Leash> {
        unsafe {
            let leash = Leash(CreateJobObjectW(None, PCWSTR::null())?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(leash.0, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32)?;
            AssignProcessToJobObject(leash.0, HANDLE(child.as_raw_handle()))?;
            Ok(leash)
        }
    }
}

impl Drop for Leash {
    fn drop(&mut self) {
        unsafe { _ = CloseHandle(self.0) };
    }
}

/// Tiến trình đang giữ đầu kia của đường nối này.
fn owner(stream: &TcpStream) -> Option<u32> {
    let (peer, local) = (stream.peer_addr().ok()?.port(), stream.local_addr().ok()?.port());
    let mut size = 0;
    unsafe {
        GetExtendedTcpTable(None, &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0);
        let mut data = vec![0u32; size as usize / 4 + 1024];
        size = data.len() as u32 * 4;
        if GetExtendedTcpTable(Some(data.as_mut_ptr().cast()), &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0) != 0 {
            return None;
        }
        let rows = std::slice::from_raw_parts(data.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>(), data[0] as usize);
        let port = |value: u32| u16::from_be(value as u16);
        rows.iter().find(|r| port(r.dwLocalPort) == peer && port(r.dwRemotePort) == local).map(|r| r.dwOwningPid)
    }
}

fn state_name(name: &str) -> &'static str {
    match name {
        "RESOLVE" => tr("Looking up the server...", "Đang tìm máy chủ..."),
        "WAIT" | "TCP_CONNECT" | "UDP_CONNECT" | "CONNECTING" => tr("Waiting for the server...", "Đang chờ máy chủ..."),
        "AUTH" | "AUTH_PENDING" => tr("Signing in...", "Đang đăng nhập..."),
        "GET_CONFIG" | "ASSIGN_IP" | "ADD_ROUTES" => tr("Setting up the network...", "Đang đặt đường mạng..."),
        "RECONNECTING" => tr("The connection dropped. Connecting again...", "Bị rớt. Đang nối lại..."),
        _ => tr("Connecting...", "Đang nối..."),
    }
}

/// Chạy tới khi bị bảo dừng (`Ok`) hoặc hỏng.
pub fn run(job: &Job, stop: &AtomicBool, answers: &Receiver<Answer>, mut tell: impl FnMut(News) -> Result<()>) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port().to_string();
    let mut code = [0; 12];
    getrandom::fill(&mut code).map_err(|e| anyhow::anyhow!("{e}"))?;
    let profile = job.folder.join(format!("{}.ovpn", code.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    std::fs::write(&profile, job.text)?;
    let _clean = Clean(&profile);
    let mut command = Command::new(job.program);
    command.arg("--config").arg(&profile).args(["--management", "127.0.0.1", &port, "--management-client", "--management-hold", "--management-query-passwords"]);
    command.args(["--auth-retry", "interact", "--script-security", "0", "--verb", "3"]).args(job.arguments);
    command.current_dir(job.folder).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x0800_0000);
    let mut child = command.spawn().with_context(|| job.program.display().to_string())?;
    let _leash = Leash::on(&child);

    // Lỗi trong cấu hình chỉ được in ra màn hình, trước khi cổng quản lý mở.
    let (said, screen) = channel();
    if let Some(output) = child.stdout.take() {
        std::thread::spawn(move || BufReader::new(output).lines().map_while(Result::ok).for_each(|l| _ = said.send(l)));
    }
    let started = Instant::now();
    let stream = loop {
        match listener.accept() {
            // Chỉ nói chuyện với đúng tiến trình vừa mở, vì sắp gửi mật khẩu qua đây.
            Ok((stream, _)) if owner(&stream) == Some(child.id()) => break stream,
            Ok(_) => continue,
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
        if child.try_wait()?.is_some() {
            std::thread::sleep(Duration::from_millis(50));
            let last = screen.try_iter().filter(|l| !l.trim().is_empty()).map(|l| without_time(&l).to_owned()).filter(|l| !l.starts_with("Use --help")).last();
            bail!("OpenVPN: {}", last.unwrap_or_default());
        }
        if stop.load(Ordering::Relaxed) || started.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            return if stop.load(Ordering::Relaxed) { Ok(()) } else { bail!("OpenVPN did not answer") };
        }
    };
    stream.set_nonblocking(false)?;
    let mut writer = stream.try_clone()?;
    let (heard, lines) = channel();
    std::thread::spawn(move || BufReader::new(stream).lines().map_while(Result::ok).for_each(|l| _ = heard.send(l)));

    let mut pending: Option<Wanted> = None;
    let (mut failed, mut last, mut leaving) = (None::<String>, String::new(), None::<Instant>);
    let (mut login_refused, mut key_refused) = (false, false);
    writer.write_all(b"state on\nlog on\nbytecount 1\nhold release\n")?;
    loop {
        if stop.load(Ordering::Relaxed) && leaving.is_none() {
            let _ = writer.write_all(b"signal SIGTERM\n");
            leaving = Some(Instant::now());
        }
        if leaving.is_some_and(|l| l.elapsed() > Duration::from_secs(8)) {
            let _ = child.kill();
        }
        if let (Some(wanted), Ok(answer)) = (&pending, answers.try_recv()) {
            let lines = manage::reply(wanted, job.user, job.password, &answer);
            if !lines.is_empty() {
                writer.write_all((lines.join("\n") + "\n").as_bytes())?;
                pending = None;
                tell(News::Phase(Phase::Connecting(state_name("AUTH").into())))?;
            }
        }
        let line = match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match manage::parse(&line) {
            Event::Hold => writer.write_all(b"hold release\n")?,
            Event::State { name, local, remote, .. } => match name.as_str() {
                "CONNECTED" => tell(News::Connected { local, server: remote })?,
                "EXITING" => {}
                _ => tell(News::Phase(Phase::Connecting(state_name(&name).into())))?,
            },
            Event::Bytes { received, sent } => tell(News::Bytes(received, sent))?,
            Event::Pushed(options) => tell(News::Pushed(options))?,
            Event::Fatal(text) => failed = Some(text),
            Event::Refused { key } => {
                if key { key_refused = true } else { login_refused = true }
            }
            Event::Log(text) => {
                if text.contains("AUTH_FAILED") {
                    login_refused = true;
                }
                if text.contains("rror") || text.contains("ailed") || text.contains("annot") {
                    last = text.clone();
                }
                tell(News::Log(text))?;
            }
            Event::Ask(wanted) => {
                // Có sẵn thì trả lời luôn; chỉ hỏi người dùng khi thiếu hoặc vừa bị từ chối.
                let known = match &wanted {
                    Wanted::Login { code: None } if !job.user.is_empty() && !login_refused => Some(Answer::Login { user: job.user.into(), password: job.password.into() }),
                    Wanted::KeyPassword if !job.key_password.is_empty() && !key_refused => Some(Answer::KeyPassword(job.key_password.into())),
                    _ => None,
                };
                match known {
                    Some(answer) => writer.write_all((manage::reply(&wanted, job.user, job.password, &answer).join("\n") + "\n").as_bytes())?,
                    None => {
                        let question = match &wanted {
                            Wanted::Login { code: Some(question) } | Wanted::Challenge { question, .. } => question.clone(),
                            Wanted::Login { code: None } => Question::Login { again: login_refused },
                            Wanted::KeyPassword => Question::KeyPassword { again: key_refused },
                        };
                        // Câu trả lời cũ không dành cho câu hỏi này.
                        while answers.try_recv().is_ok() {}
                        tell(News::Phase(Phase::Asking(question)))?;
                        pending = Some(wanted);
                    }
                }
            }
            Event::Other => {}
        }
    }
    let _ = child.wait();
    if leaving.is_some() {
        return Ok(());
    }
    bail!("OpenVPN: {}", failed.unwrap_or(if last.is_empty() { tr("it stopped unexpectedly", "nó dừng đột ngột").to_owned() } else { last }))
}

/// Bỏ ngày giờ ở đầu dòng.
fn without_time(line: &str) -> &str {
    let mut parts = line.splitn(3, ' ');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(date), Some(time), Some(rest)) if date.len() == 10 && time.len() == 8 => rest,
        _ => line,
    }
}

struct Clean<'a>(&'a Path);

impl Drop for Clean<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

pub fn address(text: &str) -> Option<IpAddr> {
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_other_end_is_known() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        assert_eq!(owner(&stream), Some(std::process::id()));
    }

    #[test]
    fn times_are_cut_from_messages() {
        assert_eq!(without_time("2026-12-01 10:11:12 Options error: x"), "Options error: x");
        assert_eq!(without_time("Options error: x y"), "Options error: x y");
    }

    /// Nối thật với một máy chủ ngay trong máy, không có thiết bị mạng nên không cần quyền quản trị.
    /// `FC_OPENVPN` là thư mục có openvpn.exe; `FC_OPENVPN_KEYS` có ca.crt, server.crt, server.key.
    #[test]
    fn signs_in_to_a_real_server() {
        let (Some(program), Some(keys)) = (std::env::var_os("FC_OPENVPN"), std::env::var_os("FC_OPENVPN_KEYS")) else { return };
        let (program, keys) = (std::path::PathBuf::from(program).join("openvpn.exe"), std::path::PathBuf::from(keys));
        let folder = tempfile::tempdir().unwrap();
        let port = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let script = folder.path().join("check.bat");
        std::fs::write(&script, "@findstr /b /c:\"secret 1\" %1 >nul\r\n@exit /b %errorlevel%\r\n").unwrap();
        let check = script.display().to_string().replace('\\', r"\\");
        let server = Command::new(&program)
            .args(["--dev", "null", "--mode", "server", "--tls-server", "--local", "127.0.0.1", "--proto", "udp", "--dh", "none", "--verb", "3", "--script-security", "2", "--verify-client-cert", "none", "--username-as-common-name", "--topology", "subnet", "--ifconfig", "10.9.0.1", "255.255.255.0", "--ifconfig-pool", "10.9.0.2", "10.9.0.20", "--tmp-dir"])
            .arg(folder.path())
            .args(["--port", &port.to_string(), "--push", "dhcp-option DNS 10.9.0.1", "--push", "topology subnet", "--auth-user-pass-verify", &check, "via-file", "--ca"])
            .arg(keys.join("ca.crt"))
            .arg("--cert")
            .arg(keys.join("server.crt"))
            .arg("--key")
            .arg(keys.join("server.key"))
            .creation_flags(0x0800_0000)
            .stdout(std::fs::File::create(folder.path().join("server.log")).unwrap())
            .spawn()
            .unwrap();
        struct Stop(Child);
        impl Drop for Stop {
            fn drop(&mut self) {
                let _ = self.0.kill();
            }
        }
        let _server = Stop(server);
        let text = format!("client\ndev tun\nproto udp\nremote 127.0.0.1 {port}\nnobind\nauth-user-pass\n<ca>\n{}\n</ca>\n", std::fs::read_to_string(keys.join("ca.crt")).unwrap().trim());
        let text = crate::ovpn::strict(&text).unwrap().text();
        let job = Job { program: &program, folder: folder.path(), text: &text, arguments: &["--dev", "null", "--route-noexec"], user: "ann", password: "sai", key_password: "" };
        let (answer, answers) = channel();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let limit = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            limit.store(true, Ordering::Relaxed);
        });
        let (mut asked, mut connected, mut pushed, mut log) = (0, false, Vec::new(), Vec::new());
        let result = run(&job, &stop, &answers, |news| {
            match news {
                News::Phase(Phase::Asking(Question::Login { again })) => {
                    assert!(again);
                    asked += 1;
                    answer.send(Answer::Login { user: "ann".into(), password: "secret 1".into() })?;
                    anyhow::ensure!(asked < 3, "hỏi mãi");
                }
                News::Pushed(options) => pushed = options,
                News::Connected { server, .. } => {
                    assert_eq!(server.split(':').next(), Some("127.0.0.1"));
                    connected = true;
                    stop.store(true, Ordering::Relaxed);
                }
                News::Log(line) => log.push(line),
                _ => {}
            }
            Ok(())
        });
        let seen = format!("{result:?}\n{}\n---\n{}", log.join("\n"), std::fs::read_to_string(folder.path().join("server.log")).unwrap_or_default());
        assert!(result.is_ok() && connected && asked == 1, "{asked} {connected} {seen}");
        assert_eq!(crate::manage::name_servers(&pushed), vec![address("10.9.0.1").unwrap()], "{pushed:?}");
        assert!(!seen.contains("secret 1"), "mật khẩu lọt ra nhật ký");
        assert!(!std::fs::read_dir(folder.path()).unwrap().flatten().any(|e| e.path().extension().is_some_and(|x| x == "ovpn")));
    }
}
