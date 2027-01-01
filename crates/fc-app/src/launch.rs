//! Mở thêm một cửa sổ của ứng dụng.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use anyhow::{Context, Result};

/// Mở lại chính ứng dụng này với tham số khác.
pub fn launch<S: AsRef<std::ffi::OsStr>>(arguments: impl IntoIterator<Item = S>) -> Result<()> {
    start(arguments).map(drop)
}

pub fn start<S: AsRef<std::ffi::OsStr>>(arguments: impl IntoIterator<Item = S>) -> Result<Child> {
    Command::new(std::env::current_exe()?).args(arguments).spawn().context("cannot start Ctrl-Alt-Kit")
}

/// macOS hay đưa tên file với dấu tách rời khỏi chữ ("đo" + dấu nặng + "c"), khi vẽ ra bị lệch. Ghép lại; hệ file coi hai cách viết là một.
pub fn composed(path: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(text) = path.to_str() {
        use unicode_normalization::UnicodeNormalization;
        let joined = PathBuf::from(text.nfc().collect::<String>());
        if joined.exists() {
            return joined;
        }
    }
    path.to_owned()
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_video(path: &Path) -> bool {
    let extension = fc_model::paths::extension_of(path);
    ["mp4", "mkv", "webm", "mov", "avi", "wmv", "m4v", "flv", "ts", "mpg", "mpeg"].contains(&extension.as_str())
}
