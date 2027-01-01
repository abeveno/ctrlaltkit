//! Tìm Google Drive và các ứng dụng chat trên Windows.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_capture::tr;
use fc_engine::platform;
use windows::System::Launcher;
use windows::Win32::Storage::FileSystem::{GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use super::Chat;
use crate::Report;

/// Ổ đĩa do ứng dụng Drive tạo ra.
pub fn drive_roots() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    let roots = (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| format!("{}:\\", (b'A' + i) as char));
    let is_drive = |root: &String| {
        let mut label = [0u16; 64];
        let read = unsafe { GetVolumeInformationW(&HSTRING::from(root), Some(&mut label), None, None, None, None) };
        let label = String::from_utf16_lossy(&label[..label.iter().position(|c| *c == 0).unwrap_or(0)]);
        read.is_ok() && label.contains("Google Drive")
    };
    roots.filter(is_drive).map(PathBuf::from).collect()
}

/// Mã của file trên Drive; ứng dụng Drive ghi nó vào luồng phụ của file.
pub fn drive_id(path: &Path) -> Option<String> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":user.drive.id");
    let id = std::fs::read_to_string(stream).ok()?.trim_matches(['\0', ' ', '\n']).to_owned();
    (!id.is_empty()).then_some(id)
}

fn open(target: &str, arguments: &str) -> bool {
    let result = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), &HSTRING::from(arguments), PCWSTR::null(), SW_SHOWNORMAL) };
    // Theo tài liệu Windows, giá trị trên 32 là mở được.
    result.0 as usize > 32
}

/// Chương trình đăng ký với một giao thức như `zalo:` hay `tg:`.
fn protocol_program(protocol: &str) -> Option<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    let key = HSTRING::from(format!("{protocol}\\shell\\open\\command"));
    unsafe { RegGetValueW(HKEY_CLASSES_ROOT, &key, None, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size)).ok().ok()? };
    let command = String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1)]);
    let program = if let Some(rest) = command.strip_prefix('"') { rest.split('"').next()? } else { command.split(" -").next()?.trim() };
    Some(PathBuf::from(program)).filter(|p| p.is_file())
}

fn local_program(variable: &str, path: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os(variable)?).join(path)).filter(|p| p.is_file())
}

/// Có ứng dụng nào nhận giao thức này không, kể cả ứng dụng từ Microsoft Store vốn không ghi lệnh mở trong Registry.
fn has_handler(protocol: &str) -> bool {
    let find = || Launcher::FindUriSchemeHandlersAsync(&HSTRING::from(protocol))?.get()?.Size();
    find().is_ok_and(|count| count > 0)
}

pub fn send_chat(chat: &Chat, files: &[PathBuf]) -> Result<Report> {
    let program = protocol_program(chat.protocol).or_else(|| chat.places.iter().find_map(|(variable, path)| local_program(variable, path)));
    let target = match program {
        Some(program) => program.to_string_lossy().into_owned(),
        None if has_handler(chat.protocol) => format!("{}:", chat.protocol),
        None => bail!(chat.missing()),
    };
    platform::copy_files_to_clipboard(files)?;
    if !open(&target, "") {
        bail!(tr("{app} could not be opened.", "Không mở được {app}.").replace("{app}", chat.name));
    }
    Ok(Report { notes: vec![chat.note(files.len())], ..Report::default() })
}

pub fn send_telegram(files: &[PathBuf]) -> Result<Report> {
    let program = protocol_program("tg")
        .or_else(|| local_program("APPDATA", "Telegram Desktop\\Telegram.exe"))
        .context(tr("Telegram Desktop is not installed.", "Máy chưa cài Telegram Desktop."))?;
    platform::copy_files_to_clipboard(files)?;
    let (arguments, note) = if let [file] = files {
        (format!("-sendpath \"{}\"", file.display()), tr("Choose who to send it to in Telegram.", "Hãy chọn người nhận trong Telegram."))
    } else {
        (String::new(), tr("The files were copied. In Telegram, open the chat, press Ctrl+V, then send.", "Đã chép các file. Trong Telegram, mở cuộc trò chuyện, bấm Ctrl+V rồi gửi."))
    };
    if !open(&program.to_string_lossy(), &arguments) {
        bail!(tr("Telegram could not be opened.", "Không mở được Telegram."));
    }
    Ok(Report { notes: vec![note.into()], ..Report::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_apps_are_found_by_their_protocol() {
        assert!(!has_handler("giao-thuc-khong-co"));
        // Máy chủ chạy test trên mạng không có ứng dụng Store nào.
        if std::env::var_os("CI").is_none() {
            assert!(["ms-windows-store", "calculator", "ms-photos"].iter().any(|p| has_handler(p)));
        }
    }
}
