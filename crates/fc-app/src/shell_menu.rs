//! Đăng ký menu chuột phải cho người dùng hiện tại (HKCU nên không cần quyền quản trị).

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use fc_model::shell::{CLSID_TEXT, DLL_NAME};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::{HSTRING, PCWSTR};

use crate::top_menu;

const FILE_VERB: &str = r"Software\Classes\*\shell\FileConverterRust";
const FOLDER_VERB: &str = r"Software\Classes\Directory\shell\FileConverterRust";

fn class_key() -> String {
    format!(r"Software\Classes\CLSID\{CLSID_TEXT}")
}

fn dll_path() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name(DLL_NAME))
}

fn set(key: &str, name: Option<&str>, value: &str) -> Result<()> {
    let name = name.map(HSTRING::from);
    let value: Vec<u16> = value.encode_utf16().chain([0]).collect();
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() * 2) as u32,
        )
        .ok()
        .with_context(|| format!("HKCU\\{key}"))
    }
}

fn read_default(key: &str) -> Option<String> {
    let mut buffer = vec![0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS)
        .then(|| String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1)]))
}

pub fn is_registered() -> bool {
    let registered = read_default(&format!(r"{}\InprocServer32", class_key()));
    let (Some(registered), Ok(expected)) = (registered, dll_path()) else { return false };
    registered.eq_ignore_ascii_case(&expected.to_string_lossy())
}

pub fn register() -> Result<()> {
    let dll = dll_path()?;
    if !dll.is_file() {
        bail!("{} not found", dll.display());
    }
    let class = class_key();
    let server = format!(r"{class}\InprocServer32");
    set(&class, None, "Ctrl-Alt-Kit")?;
    set(&server, None, &dll.to_string_lossy())?;
    set(&server, Some("ThreadingModel"), "Apartment")?;
    // Đã có mục ở menu cấp đầu thì mục cổ điển sẽ thành mục trùng. Gói cũ chưa có mục cho thư mục.
    for (verb, on_top) in [(FILE_VERB, top_menu::is_registered()), (FOLDER_VERB, top_menu::has_folders())] {
        if on_top {
            delete(verb)?;
        } else {
            set(verb, None, "Ctrl-Alt-Kit")?;
            set(verb, Some("ExplorerCommandHandler"), CLSID_TEXT)?;
        }
    }
    notify_explorer();
    Ok(())
}

/// Đưa mục từ "Show more options" lên menu cấp đầu của Windows 11. Có thể hiện hộp thoại UAC.
pub fn move_to_top_level() -> Result<()> {
    if !top_menu::is_supported() {
        return Ok(());
    }
    top_menu::register()?;
    delete(FILE_VERB)?;
    delete(FOLDER_VERB)?;
    notify_explorer();
    Ok(())
}

/// Gỡ những gì thuộc về bản này; menu của một bản khác còn chạy được thì giữ nguyên.
pub fn unregister() -> Result<()> {
    // Gói trỏ về thư mục khác là của bản khác đang dùng, không được gỡ thay.
    // Gỡ gói lỗi thì vẫn phải xoá các khoá Registry.
    let package = if top_menu::is_registered() { top_menu::unregister() } else { Ok(()) };
    let server = read_default(&format!(r"{}\InprocServer32", class_key()));
    if is_registered() || !server.is_some_and(|dll| std::path::Path::new(&dll).is_file()) {
        delete(FILE_VERB)?;
        delete(FOLDER_VERB)?;
        delete(&class_key())?;
    }
    notify_explorer();
    package
}

fn delete(key: &str) -> Result<()> {
    let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
    if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
        status.ok().with_context(|| format!("HKCU\\{key}"))?;
    }
    Ok(())
}

fn notify_explorer() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}
