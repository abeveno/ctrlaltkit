//! Mở thêm một cửa sổ của ứng dụng.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use anyhow::{Context, Result};

/// File để mở lại ứng dụng này. AppImage chạy từ một ổ tạm, biến mất khi cửa sổ đầu tiên đóng, nên phải gọi chính file AppImage.
pub fn program() -> std::io::Result<PathBuf> {
    let image = if cfg!(any(windows, target_os = "macos")) { None } else { std::env::var_os("APPIMAGE").map(PathBuf::from) };
    match image.filter(|p| p.is_absolute() && p.is_file()) {
        Some(image) => Ok(image),
        None => std::env::current_exe(),
    }
}

/// Mở lại chính ứng dụng này với tham số khác.
pub fn launch<S: AsRef<std::ffi::OsStr>>(arguments: impl IntoIterator<Item = S>) -> Result<()> {
    start(arguments).map(drop)
}

pub fn start<S: AsRef<std::ffi::OsStr>>(arguments: impl IntoIterator<Item = S>) -> Result<Child> {
    Command::new(program()?).args(arguments).spawn().context("cannot start Ctrl-Alt-Kit")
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
