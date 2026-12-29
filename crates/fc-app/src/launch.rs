//! Mở thêm một cửa sổ của ứng dụng.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};

/// Mở lại chính ứng dụng này với tham số khác.
pub fn launch<S: AsRef<std::ffi::OsStr>>(arguments: impl IntoIterator<Item = S>) -> Result<()> {
    Command::new(std::env::current_exe()?).args(arguments).spawn().context("cannot start Ctrl-Alt-Kit")?;
    Ok(())
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_video(path: &Path) -> bool {
    let extension = fc_model::paths::extension_of(path);
    ["mp4", "mkv", "webm", "mov", "avi", "wmv", "m4v", "flv", "ts", "mpg", "mpeg"].contains(&extension.as_str())
}
