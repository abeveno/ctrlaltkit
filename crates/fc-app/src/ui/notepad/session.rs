//! Nhớ các tab đang mở, kể cả chữ chưa lưu, để lần sau mở lại thấy như cũ.

use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fc_capture::tr;
use serde::{Deserialize, Serialize};

use super::Step;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub path: Option<PathBuf>,
    pub name: String,
    /// File giữ nội dung chưa lưu, luôn là UTF-8 và LF.
    pub backup: Option<String>,
    pub coding: String,
    pub newline: String,
    pub caret: usize,
    pub top: usize,
    pub marks: Vec<usize>,
    /// Ngôn ngữ người dùng tự chọn.
    pub language: Option<String>,
    /// Lúc file trên đĩa được sửa lần cuối mà chương trình biết, tính bằng mili giây.
    pub stamp: Option<u64>,
    /// Bảng mã người dùng đã chọn để đọc file; không có thì lần sau đoán lại.
    pub coded: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Macro {
    pub name: String,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<Kept>,
    pub shown: usize,
    pub recent: Vec<PathBuf>,
    pub folder: Option<PathBuf>,
    pub macros: Vec<Macro>,
    /// Chữ chưa lưu mà lần này không đọc được: giữ nguyên bản, lần sau thử lại.
    pub left: Vec<Kept>,
}

fn folder() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Notepad"))
}

/// Giữ quyền ghi phiên làm việc cho tới khi chương trình thoát.
pub struct Hold(#[allow(dead_code)] Option<File>);

/// `None`: một cửa sổ khác đang giữ. Hai bên cùng ghi thì bên này xoá mất chữ chưa lưu của bên kia.
pub fn own() -> Option<Hold> {
    folder().map_or(Some(Hold(None)), |f| own_in(&f))
}

fn own_in(folder: &Path) -> Option<Hold> {
    let _ = std::fs::create_dir_all(folder);
    let Ok(file) = File::options().create(true).truncate(false).write(true).open(folder.join("Session.lock")) else { return Some(Hold(None)) };
    match file.try_lock() {
        Ok(()) => Some(Hold(Some(file))),
        Err(std::fs::TryLockError::WouldBlock) => None,
        // Ổ không có khoá (một số ổ mạng) thì đành coi như chỉ có một mình.
        Err(std::fs::TryLockError::Error(_)) => Some(Hold(None)),
    }
}

pub fn load() -> Session {
    folder().map(|f| load_from(&f)).unwrap_or_default()
}

/// Danh sách hỏng hay mất thì vẫn còn các bản giữ: mở lại từng bản thành một tab.
fn load_from(folder: &Path) -> Session {
    let path = folder.join("Session.json");
    let mut session = match std::fs::read(&path) {
        Ok(data) => serde_json::from_slice(&data).unwrap_or_else(|_| {
            let _ = std::fs::rename(&path, folder.join("Session.json.bad"));
            Session::default()
        }),
        Err(_) => Session::default(),
    };
    let used: HashSet<String> = backups(&session).map(str::to_owned).collect();
    let mut lost: Vec<String> = names(folder).filter(|n| n.ends_with(".txt") && !used.contains(n)).collect();
    lost.sort();
    for (index, name) in lost.into_iter().enumerate() {
        let newline = if cfg!(windows) { "CRLF" } else { "LF" };
        session.tabs.push(Kept { name: format!("{} {}", tr("Recovered text", "Chữ khôi phục"), index + 1), backup: Some(name), newline: newline.to_owned(), ..Kept::default() });
    }
    session
}

fn backups(session: &Session) -> impl Iterator<Item = &str> {
    session.tabs.iter().chain(&session.left).filter_map(|t| t.backup.as_deref())
}

fn names(folder: &Path) -> impl Iterator<Item = String> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("Unsaved-"))
}

/// Ghi danh sách rồi bỏ các bản giữ không còn tab nào dùng.
pub fn save(session: &Session) -> std::io::Result<()> {
    folder().map_or(Ok(()), |f| save_to(&f, session))
}

fn save_to(folder: &Path, session: &Session) -> std::io::Result<()> {
    crate::ui::viewer::save_json(Some(folder.join("Session.json")), session)?;
    let used: HashSet<&str> = backups(session).collect();
    for name in names(folder).filter(|n| !used.contains(n.as_str())) {
        let _ = std::fs::remove_file(folder.join(name));
    }
    Ok(())
}

/// Tên cho một bản giữ mới: không bao giờ trùng với bản của lần chạy khác.
pub fn new_name(id: u64) -> String {
    static START: OnceLock<u64> = OnceLock::new();
    format!("Unsaved-{}-{id}.txt", START.get_or_init(|| to_millis(SystemTime::now())))
}

pub fn keep(name: &str, text: &str) -> std::io::Result<()> {
    let Some(folder) = folder() else { return Err(std::io::ErrorKind::NotFound.into()) };
    std::fs::create_dir_all(&folder)?;
    // Ghi sang tên khác rồi đổi, để mất điện giữa chừng vẫn còn bản trước.
    let temporary = folder.join(format!("{name}.tmp"));
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, folder.join(name))
}

/// `Ok(None)`: không còn bản giữ. Lỗi: bản giữ còn đó mà chưa đọc được.
pub fn kept(name: &str) -> std::io::Result<Option<String>> {
    // Tên lấy từ một file JSON: không cho nó trỏ ra ngoài thư mục.
    let plain = name.starts_with("Unsaved-") && !name.contains(['/', '\\', ':']);
    let Some(path) = folder().filter(|_| plain).map(|f| f.join(name)) else { return Ok(None) };
    match std::fs::read(path) {
        Ok(data) => Ok(Some(String::from_utf8_lossy(&data).into_owned())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn to_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

pub fn from_millis(time: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_window_owns_the_session() {
        let folder = tempfile::tempdir().unwrap();
        let first = own_in(folder.path()).unwrap();
        assert!(own_in(folder.path()).is_none());
        drop(first);
        assert!(own_in(folder.path()).is_some());
    }

    #[test]
    fn unsaved_text_outlives_a_broken_list() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        for name in ["Unsaved-1.txt", "Unsaved-2.txt", "Unsaved-3.txt", "Unsaved-4.txt.tmp"] {
            std::fs::write(path(name), name).unwrap();
        }
        std::fs::write(path("Session.json"), "{\"tabs\": [").unwrap();
        let session = load_from(folder.path());
        assert_eq!(backups(&session).collect::<Vec<_>>(), ["Unsaved-1.txt", "Unsaved-2.txt", "Unsaved-3.txt"]);
        assert!(path("Session.json.bad").exists());
        // Bản chưa đọc được thì không bị dọn.
        let (tabs, left) = (session.tabs[..1].to_vec(), session.tabs[1..2].to_vec());
        save_to(folder.path(), &Session { tabs, left, ..session.clone() }).unwrap();
        assert!(path("Unsaved-1.txt").exists() && path("Unsaved-2.txt").exists() && !path("Unsaved-3.txt").exists() && !path("Unsaved-4.txt.tmp").exists());
        assert_eq!(load_from(folder.path()).left, session.tabs[1..2]);
    }
}
