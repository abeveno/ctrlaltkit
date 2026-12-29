//! Tìm Google Drive, Zalo và Telegram trên macOS.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};
use fc_capture::tr;
use fc_engine::platform;

use crate::Report;

/// Mỗi tài khoản Drive là một thư mục "GoogleDrive-<email>".
pub fn drive_roots() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME") else { return Vec::new() };
    let entries = std::fs::read_dir(Path::new(&home).join("Library/CloudStorage")).into_iter().flatten().flatten();
    entries.filter(|e| e.file_name().to_string_lossy().starts_with("GoogleDrive")).map(|e| e.path()).collect()
}

/// Mã của file trên Drive; ứng dụng Drive ghi nó vào thuộc tính mở rộng của file.
pub fn drive_id(path: &Path) -> Option<String> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut buffer = [0u8; 256];
    let length = unsafe { libc::getxattr(path.as_ptr(), c"com.google.drivefs.item-id#S".as_ptr(), buffer.as_mut_ptr().cast(), buffer.len(), 0, 0) };
    let id = String::from_utf8_lossy(buffer.get(..usize::try_from(length).ok()?)?).trim_matches(['\0', ' ', '\n']).to_owned();
    (!id.is_empty()).then_some(id)
}

fn open(programs: &[&str]) -> bool {
    programs.iter().any(|name| Command::new("/usr/bin/open").args(["-a", name]).output().is_ok_and(|r| r.status.success()))
}

pub fn send_zalo(files: &[PathBuf]) -> Result<Report> {
    platform::copy_files_to_clipboard(files)?;
    if !open(&["Zalo"]) {
        bail!(tr("Zalo could not be opened.", "Không mở được Zalo."));
    }
    let note = tr("files copied. In Zalo, open the conversation, press Ctrl+V, then send.", "file đã được chép. Trong Zalo, mở cuộc trò chuyện, bấm Ctrl+V rồi gửi.");
    Ok(Report { notes: vec![format!("{} {}", files.len(), note.replace("Ctrl+V", "⌘V"))], ..Report::default() })
}

pub fn send_telegram(files: &[PathBuf]) -> Result<Report> {
    platform::copy_files_to_clipboard(files)?;
    if !open(&["Telegram", "Telegram Desktop"]) {
        bail!(tr("Telegram could not be opened.", "Không mở được Telegram."));
    }
    let note = tr("The files were copied. In Telegram, open the chat, press Ctrl+V, then send.", "Đã chép các file. Trong Telegram, mở cuộc trò chuyện, bấm Ctrl+V rồi gửi.");
    Ok(Report { notes: vec![note.replace("Ctrl+V", "⌘V")], ..Report::default() })
}
