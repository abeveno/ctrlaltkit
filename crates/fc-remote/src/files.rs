//! Xem và sửa file ở xa, không cần biết bên dưới là giao thức nào. Các đường nối được giữ lại để dùng tiếp.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, bail};
use fc_files::Item;
use fc_model::lang::tr;

use crate::{Around, Protocol, Server, ftp, sftp};

/// Được gọi sau mỗi khúc đã chuyển; trả lỗi để dừng giữa chừng.
pub type Tick<'a> = &'a dyn Fn(u64) -> Result<()>;

pub trait Files: Send {
    fn home(&mut self) -> Result<String>;
    fn list(&mut self, folder: &str) -> Result<Vec<Item>>;
    /// `None`: không có mục nào như vậy.
    fn stat(&mut self, path: &str) -> Result<Option<Item>>;
    /// Một file hay thư mục có tên này không, hỏi thẳng chứ không dò trong danh sách.
    fn look(&mut self, path: &str) -> Option<Item> {
        self.stat(path).ok().flatten()
    }
    /// Danh sách vừa lấy có thể thiếu: máy chủ trả về dòng không hiểu được.
    fn misses_some(&self) -> bool {
        false
    }
    /// Giờ sửa theo giờ quốc tế; `None` khi máy chủ không cho biết chắc chắn.
    fn exact_time(&mut self, item: &Item) -> Option<SystemTime> {
        item.modified
    }
    fn read(&mut self, path: &str, out: &mut dyn Write, tick: Tick) -> Result<()>;
    fn write(&mut self, path: &str, from: &mut dyn Read, tick: Tick) -> Result<()>;
    fn create_folder(&mut self, path: &str) -> Result<()>;
    fn remove(&mut self, path: &str, folder: bool) -> Result<()>;
    fn rename(&mut self, from: &str, to: &str) -> Result<()>;
    fn set_time(&mut self, path: &str, time: SystemTime) -> Result<()>;
    fn free_space(&mut self, _folder: &str) -> Option<u64> {
        None
    }
    fn mode(&mut self, _path: &str) -> Option<u32> {
        None
    }
    fn set_mode(&mut self, _path: &str, _mode: u32) -> Result<()> {
        bail!("{}", tr("This server cannot change permissions.", "Máy chủ này không đổi quyền được."))
    }
    /// Đường nối còn sống không.
    fn check(&mut self) -> Result<()>;
}

/// "/a" + "b" → "/a/b".
pub fn join(folder: &str, name: &str) -> String {
    format!("{}/{name}", folder.trim_end_matches('/'))
}

/// "/a/b" → ("/a", "b").
pub fn split(path: &str) -> (&str, &str) {
    match path.trim_end_matches('/').rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some(parts) => parts,
        None => ("/", path),
    }
}

/// Đường dẫn ở xa được giữ nguyên chữ trong `Item::path`, không đổi sang dấu gạch của Windows.
pub fn remote(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Tên do máy chủ gửi về: bỏ những tên có thể dẫn ra ngoài thư mục đang xem hay chèn thêm lệnh.
pub(crate) fn item(folder: &str, name: &str, is_folder: bool, link: bool, size: Option<u64>, modified: Option<SystemTime>) -> Option<Item> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0', '\r', '\n']) {
        return None;
    }
    Some(Item { path: PathBuf::from(join(folder, name)), name: name.to_owned(), folder: is_folder, link, hidden: name.starts_with('.'), size: size.filter(|_| !is_folder), modified })
}

/// Tên dùng được trên máy này.
pub fn local_name(name: &str) -> String {
    if !cfg!(windows) {
        return name.replace(['/', '\0'], "_");
    }
    let mut name: String = name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let kept = name.trim_end_matches([' ', '.']).len();
    if kept < name.len() {
        name.truncate(kept);
        name.push('_');
    }
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c)));
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        name.insert(0, '_');
    }
    name
}

struct Idle {
    files: Box<dyn Files>,
    since: Instant,
    /// Lần dùng trước có lỗi: phải hỏi thử trước khi dùng tiếp.
    doubt: bool,
}

/// Đường nối đang rảnh của từng máy chủ.
static IDLE: LazyLock<Mutex<HashMap<String, Vec<Idle>>>> = LazyLock::new(Default::default);

fn idle() -> MutexGuard<'static, HashMap<String, Vec<Idle>>> {
    IDLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Hai tài khoản khác nhau về bất cứ điều gì liên quan tới việc nối thì không dùng chung đường nối.
fn key(server: &Server) -> String {
    use sha2::Digest;
    let text = serde_json::to_vec(&(&server.protocol, &server.host, server.port(), &server.user, &server.password, &server.key, &server.through, server.old)).unwrap_or_default();
    format!("{}:{:x}", server.id, sha2::Sha256::digest(text))
}

/// Một đường nối đang dùng; bỏ ra thì trả lại để dùng tiếp.
pub struct Lease {
    key: String,
    files: Option<Box<dyn Files>>,
    /// Đặt khi có lỗi.
    pub doubt: bool,
}

impl Deref for Lease {
    type Target = dyn Files;

    fn deref(&self) -> &Self::Target {
        &**self.files.as_ref().expect("đang mượn")
    }
}

impl DerefMut for Lease {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut **self.files.as_mut().expect("đang mượn")
    }
}

impl Lease {
    /// Bỏ hẳn đường nối này, ví dụ khi dừng giữa một lần chép.
    pub fn close(mut self) {
        self.files = None;
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(files) = self.files.take() {
            let mut idle = idle();
            let list = idle.entry(std::mem::take(&mut self.key)).or_default();
            if list.len() < 3 {
                list.push(Idle { files, since: Instant::now(), doubt: self.doubt });
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn lease_of(files: Box<dyn Files>) -> Lease {
    Lease { key: "thử".into(), files: Some(files), doubt: false }
}

/// Lấy một đường nối còn sống, hoặc nối mới. Gọi từ luồng nền.
pub fn connect(server: &Server, around: &Around) -> Result<Lease> {
    let key = key(server);
    loop {
        let Some(mut found) = idle().get_mut(&key).and_then(Vec::pop) else { break };
        let fresh = !found.doubt && found.since.elapsed() < Duration::from_secs(15);
        if fresh || found.files.check().is_ok() {
            return Ok(Lease { key, files: Some(found.files), doubt: false });
        }
    }
    let files: Box<dyn Files> = match server.protocol {
        Protocol::Ssh => Box::new(sftp::Sftp::connect(server, around)?),
        p if p.has_files() => Box::new(ftp::Ftp::connect(server, around)?),
        _ => bail!("{}", tr("This kind of connection has no files to show.", "Kiểu kết nối này không có file để xem.")),
    };
    Ok(Lease { key, files: Some(files), doubt: false })
}

/// Ngắt mọi đường nối đang rảnh của một máy chủ.
pub fn forget(id: &str) {
    let prefix = format!("{id}:");
    let dropped: Vec<Vec<Idle>> = {
        let mut idle = idle();
        let keys: Vec<String> = idle.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
        keys.iter().filter_map(|k| idle.remove(k)).collect()
    };
    drop(dropped);
}
