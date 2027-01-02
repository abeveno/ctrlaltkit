//! Nhớ các tab đang mở, kể cả chữ chưa lưu, để lần sau mở lại thấy như cũ.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
}

fn folder() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Notepad"))
}

fn file() -> Option<PathBuf> {
    Some(folder()?.join("Session.json"))
}

pub fn load() -> Session {
    file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Ghi danh sách rồi bỏ các bản giữ không còn tab nào dùng.
pub fn save(session: &Session) -> std::io::Result<()> {
    crate::ui::viewer::save_json(file(), session)?;
    let used: HashSet<&str> = session.tabs.iter().filter_map(|t| t.backup.as_deref()).collect();
    for entry in folder().and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("Unsaved-") && !used.contains(name.as_str()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

pub fn keep(name: &str, text: &str) -> std::io::Result<()> {
    let Some(folder) = folder() else { return Err(std::io::ErrorKind::NotFound.into()) };
    std::fs::create_dir_all(&folder)?;
    // Ghi sang tên khác rồi đổi, để mất điện giữa chừng vẫn còn bản trước.
    let temporary = folder.join(format!("{name}.tmp"));
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, folder.join(name))
}

pub fn kept(name: &str) -> Option<String> {
    // Tên lấy từ một file JSON: không cho nó trỏ ra ngoài thư mục.
    let plain = name.starts_with("Unsaved-") && !name.contains(['/', '\\', ':']);
    plain.then(|| std::fs::read_to_string(folder()?.join(name)).ok()).flatten()
}

pub fn to_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

pub fn from_millis(time: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(time)
}
