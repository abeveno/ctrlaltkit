//! Mở Telegram trên Linux. Google Drive và các ứng dụng chat khác không có bản Linux.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use fc_capture::tr;
use fc_engine::platform;
use fc_model::programs;

use super::Chat;
use crate::Report;

pub fn drive_roots() -> Vec<PathBuf> {
    Vec::new()
}

pub fn drive_id(_: &Path) -> Option<String> {
    None
}

pub fn send_chat(chat: &Chat, _: &[PathBuf]) -> Result<Report> {
    bail!(chat.missing());
}

pub fn send_telegram(files: &[PathBuf]) -> Result<Report> {
    let missing = || tr("Telegram could not be opened.", "Không mở được Telegram.");
    let program = programs::find(&["telegram-desktop", "Telegram"]).map(Command::new);
    let mut command = program.or_else(|| programs::flatpak("org.telegram.desktop", &std::env::temp_dir())).context(missing())?;
    platform::copy_files_to_clipboard(files)?;
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().context(missing())?;
    std::thread::spawn(move || child.wait());
    let note = tr("The files were copied. In Telegram, open the chat, press Ctrl+V, then send.", "Đã chép các file. Trong Telegram, mở cuộc trò chuyện, bấm Ctrl+V rồi gửi.");
    Ok(Report { notes: vec![note.to_owned()], ..Report::default() })
}
