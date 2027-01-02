//! Nối tới máy chủ ở xa: tài khoản được mã hoá, file qua FTP/FTPS/SFTP, cửa sổ dòng lệnh qua SSH, Telnet và cổng COM.

pub mod disk;
pub mod files;
mod ftp;
pub mod guard;
pub mod putty;
mod sftp;
pub mod shell;
pub mod ssh;
pub mod transfer;
mod trust;
pub mod vault;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

pub use files::{Files, Lease, connect, forget};
pub use vault::Vault;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Protocol {
    /// Vừa xem file (SFTP) vừa gõ lệnh được.
    #[default]
    Ssh,
    Ftp,
    /// FTP, chuyển sang mã hoá ngay sau khi nối.
    Ftps,
    /// FTP mã hoá từ đầu, kiểu cũ.
    FtpsImplicit,
    Telnet,
    Raw,
    Serial,
}

impl Protocol {
    pub const ALL: [Protocol; 7] = [Protocol::Ssh, Protocol::Ftp, Protocol::Ftps, Protocol::FtpsImplicit, Protocol::Telnet, Protocol::Raw, Protocol::Serial];

    pub fn port(self) -> u16 {
        match self {
            Protocol::Ssh => 22,
            Protocol::Ftp | Protocol::Ftps => 21,
            Protocol::FtpsImplicit => 990,
            Protocol::Telnet => 23,
            Protocol::Raw | Protocol::Serial => 0,
        }
    }

    pub fn has_files(self) -> bool {
        matches!(self, Protocol::Ssh | Protocol::Ftp | Protocol::Ftps | Protocol::FtpsImplicit)
    }

    pub fn has_shell(self) -> bool {
        matches!(self, Protocol::Ssh | Protocol::Telnet | Protocol::Raw | Protocol::Serial)
    }

    /// Mật khẩu và nội dung đi qua mạng mà không được mã hoá.
    pub fn is_open(self) -> bool {
        matches!(self, Protocol::Ftp | Protocol::Telnet | Protocol::Raw)
    }
}

/// Chuyển một cổng trên máy này qua máy chủ SSH.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forward {
    pub port: u16,
    /// Trống: cổng này là proxy SOCKS5, đi tới đâu do chương trình dùng nó quyết định.
    pub host: String,
    pub to: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Serial {
    pub speed: u32,
    pub bits: u8,
    pub stops: u8,
    /// 'N', 'E' hoặc 'O'.
    pub parity: char,
    /// 'N': không, 'X': XON/XOFF, 'R': RTS/CTS.
    pub flow: char,
}

impl Default for Serial {
    fn default() -> Serial {
        Serial { speed: 115_200, bits: 8, stops: 1, parity: 'N', flow: 'N' }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub group: String,
    pub protocol: Protocol,
    /// Với cổng COM đây là tên cổng.
    pub host: String,
    /// 0: cổng mặc định của giao thức.
    pub port: u16,
    pub user: String,
    pub password: String,
    pub key: Option<PathBuf>,
    pub passphrase: String,
    /// Dùng khoá đang nằm trong Pageant hay ssh-agent.
    pub agent: bool,
    /// Thư mục mở đầu tiên trên máy chủ.
    pub folder: String,
    /// Cho phép thuật toán cũ, chỉ dành cho thiết bị đời cũ.
    pub old: bool,
    pub compress: bool,
    /// Bao nhiêu giây thì hỏi thăm máy chủ một lần để không bị ngắt; 0 là không.
    pub keep_alive: u32,
    /// Chạy lệnh này thay vì mở shell.
    pub command: String,
    /// Đi qua một máy chủ SSH khác đã lưu.
    pub through: Option<String>,
    pub forwards: Vec<Forward>,
    pub serial: Serial,
    pub note: String,
}

impl Default for Server {
    fn default() -> Server {
        Server {
            id: String::new(),
            name: String::new(),
            group: String::new(),
            protocol: Protocol::default(),
            host: String::new(),
            port: 0,
            user: String::new(),
            password: String::new(),
            key: None,
            passphrase: String::new(),
            agent: true,
            folder: String::new(),
            old: false,
            compress: false,
            keep_alive: 30,
            command: String::new(),
            through: None,
            forwards: Vec::new(),
            serial: Serial::default(),
            note: String::new(),
        }
    }
}

impl Server {
    pub fn port(&self) -> u16 {
        if self.port == 0 { self.protocol.port() } else { self.port }
    }

    pub fn title(&self) -> String {
        if self.name.trim().is_empty() { self.address() } else { self.name.trim().to_owned() }
    }

    /// "ai@đâu:cổng", không bao giờ có mật khẩu.
    pub fn address(&self) -> String {
        let user = if self.user.is_empty() { String::new() } else { format!("{}@", self.user) };
        let port = if self.port() == self.protocol.port() { String::new() } else { format!(":{}", self.port()) };
        format!("{user}{}{port}", self.host)
    }

    /// Nơi nhận mật khẩu của `user`, viết sao cho hai dịch vụ khác nhau không bao giờ trùng.
    pub(crate) fn place(&self, user: &str) -> String {
        format!("{:?} {user}@{} {}", self.protocol, self.host.trim().to_lowercase(), self.port())
    }

    /// Hiểu địa chỉ gõ tay: "ssh://ai@đâu:22/thư mục", "ftp://…", "ai@đâu", "đâu:2222".
    pub fn parse(text: &str) -> Option<Server> {
        let text = text.trim();
        let (protocol, rest) = match text.split_once("://") {
            Some((scheme, rest)) => {
                let protocol = match scheme.to_ascii_lowercase().as_str() {
                    "ssh" | "sftp" | "scp" => Protocol::Ssh,
                    "ftp" => Protocol::Ftp,
                    "ftpes" => Protocol::Ftps,
                    "ftps" => Protocol::FtpsImplicit,
                    "telnet" => Protocol::Telnet,
                    "raw" => Protocol::Raw,
                    _ => return None,
                };
                (protocol, rest)
            }
            None => (Protocol::Ssh, text),
        };
        let (place, folder) = rest.find('/').map_or((rest, ""), |at| rest.split_at(at));
        let (login, place) = place.rsplit_once('@').unwrap_or(("", place));
        let (user, password) = login.split_once(':').unwrap_or((login, ""));
        let (host, port) = match place.strip_prefix('[') {
            // Địa chỉ IPv6 nằm trong ngoặc vuông.
            Some(rest) => {
                let (host, after) = rest.split_once(']')?;
                (host, after.strip_prefix(':').unwrap_or(""))
            }
            None if place.matches(':').count() > 1 => (place, ""),
            None => place.split_once(':').unwrap_or((place, "")),
        };
        let port = if port.is_empty() { 0 } else { port.parse().ok()? };
        if host.is_empty() || host.contains(char::is_whitespace) {
            return None;
        }
        let folder = if folder == "/" { "" } else { folder };
        let port = if port == protocol.port() { 0 } else { port };
        Some(Server { protocol, host: host.into(), port, user: user.into(), password: password.into(), folder: folder.into(), ..Server::default() })
    }
}

/// Điều cần người dùng quyết định trong lúc nối.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Chưa từng gặp máy chủ này.
    NewHost { host: String, kind: String, fingerprint: String },
    /// Khoá của máy chủ khác với lần trước: có thể có người đứng giữa.
    ChangedHost { host: String, kind: String, fingerprint: String },
    /// Chứng chỉ không được hệ thống tin cậy.
    /// `changed`: trước đây đã tin một chứng chỉ khác của nơi này, nên có thể có người đứng giữa.
    Certificate { host: String, fingerprint: String, reason: String, changed: bool },
    /// `place`: nơi nhận mật khẩu, kể cả giao thức và cổng, để lời đáp không bị đem dùng cho nơi khác.
    Password { who: String, place: String, again: bool },
    Passphrase { file: PathBuf, again: bool },
    /// Máy chủ tự đặt câu hỏi; `true` là được hiện chữ đang gõ.
    Prompts { title: String, text: String, prompts: Vec<(String, bool)> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    No,
    Once,
    /// Tin từ nay về sau.
    Always,
    /// Lời đáp cho từng câu, và có nhớ lại không.
    Text(Vec<String>, bool),
}

/// Được gọi từ luồng nền và chờ tới khi có lời đáp.
pub trait Asker: Send + Sync {
    fn ask(&self, question: Question) -> Answer;

    /// Mật khẩu hay cụm mật khẩu vừa dùng được và người dùng muốn nhớ.
    fn learned(&self, _server: &str, _secret: Secret) {}
}

#[derive(Clone, PartialEq, Eq)]
pub enum Secret {
    Password(String),
    Passphrase(String),
}

/// Những gì một lần nối cần biết ngoài chính máy chủ đó.
#[derive(Clone)]
pub struct Around {
    /// Nơi để danh sách máy chủ đã tin.
    pub folder: PathBuf,
    pub asker: Arc<dyn Asker>,
    /// Mọi máy chủ đã lưu, để đi qua máy chủ trung gian.
    pub servers: Vec<Server>,
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio"))
}

#[cfg(test)]
mod tests;
