//! Đăng ký menu chuột phải cho người dùng hiện tại (HKCU nên không cần quyền quản trị).

use std::path::PathBuf;

use anyhow::{Result, bail};
use fc_model::shell::{CLSID_TEXT, DLL_NAME};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, PROCESSENTRY32W, Process32FirstW, Process32NextW,
    TH32CS_SNAPMODULE, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

use crate::registry::{delete, read, set};
use crate::top_menu;

const FILE_VERB: &str = r"Software\Classes\*\shell\FileConverterRust";
const FOLDER_VERB: &str = r"Software\Classes\Directory\shell\FileConverterRust";

/// Để ứng dụng có mặt trong "Mở bằng" của Windows, với trình xem.
const OPEN_WITH: &str = r"Software\Classes\Applications\CtrlAltKit.exe";

fn class_key() -> String {
    format!(r"Software\Classes\CLSID\{CLSID_TEXT}")
}

fn dll_path() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name(DLL_NAME))
}

pub fn is_registered() -> bool {
    let registered = read(&format!(r"{}\InprocServer32", class_key()), None);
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
    register_open_with()?;
    notify_explorer();
    Ok(())
}

/// Không đổi chương trình mặc định của loại file nào; việc đó ở `default_apps`, khi người dùng chọn.
fn register_open_with() -> Result<()> {
    let program = std::env::current_exe()?;
    set(OPEN_WITH, Some("FriendlyAppName"), "Ctrl-Alt-Kit")?;
    set(&format!(r"{OPEN_WITH}\shell\open\command"), None, &format!("\"{}\" --view \"%1\"", program.display()))?;
    // Có file .exe và .dll trong danh sách vì trình xem lấy được biểu tượng của chúng, nhưng không ai muốn mở chúng bằng trình xem.
    for extension in fc_view::kind::PICTURES.iter().filter(|e| !["exe", "dll", "ocx", "scr"].contains(e)).chain(fc_view::kind::MEDIA).chain(&["pdf", "epub", "md", "cbz", "cbr"]) {
        set(&format!(r"{OPEN_WITH}\SupportedTypes"), Some(&format!(".{extension}")), "")?;
    }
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
    let server = read(&format!(r"{}\InprocServer32", class_key()), None);
    if is_registered() || !server.is_some_and(|dll| std::path::Path::new(&dll).is_file()) {
        delete(FILE_VERB)?;
        delete(FOLDER_VERB)?;
        delete(&class_key())?;
        delete(OPEN_WITH)?;
    }
    notify_explorer();
    package
}

/// Menu cấp đầu của Windows 11 chạy trong một `dllhost.exe` riêng và sống rất lâu, nên sau khi cài đè nó vẫn hiện menu
/// của bản cũ. Tắt nó đi: Windows mở lại với DLL mới ở lần bấm chuột phải sau. Tiến trình đó chỉ chứa menu này.
pub fn close_menu_host() {
    menu_hosts().into_iter().for_each(stop);
}

fn menu_hosts() -> Vec<u32> {
    processes_named("dllhost.exe").into_iter().filter(|&id| has_module(id, DLL_NAME) || is_packaged(id)).collect()
}

fn is_packaged(process: u32) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else { return false };
        let ours = top_menu::owns(process);
        let _ = CloseHandle(process);
        ours
    }
}

fn stop(process: u32) {
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, process) {
            // Chờ nó nhả DLL để bộ gỡ cài xoá được file.
            if TerminateProcess(process, 0).is_ok() {
                WaitForSingleObject(process, 2000);
            }
            let _ = CloseHandle(process);
        }
    }
}

fn text(buffer: &[u16]) -> String {
    String::from_utf16_lossy(&buffer[..buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len())])
}

fn processes_named(name: &str) -> Vec<u32> {
    let mut found = Vec::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more {
            if text(&entry.szExeFile).eq_ignore_ascii_case(name) {
                found.push(entry.th32ProcessID);
            }
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
    }
    found
}

/// Tiến trình của người dùng khác không xem được thì coi như không có.
fn has_module(process: u32, name: &str) -> bool {
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, process) else { return false };
        let mut entry = MODULEENTRY32W { dwSize: size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
        let mut more = Module32FirstW(list, &mut entry).is_ok();
        let mut found = false;
        while more && !found {
            found = text(&entry.szModule).eq_ignore_ascii_case(name);
            more = Module32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
        found
    }
}

fn notify_explorer() {
    close_menu_host();
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_are_found_by_name_and_module() {
        let name = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        assert!(processes_named(&name.to_uppercase()).contains(&std::process::id()));
        assert!(has_module(std::process::id(), "KERNEL32.dll"));
        assert!(!has_module(std::process::id(), DLL_NAME));
        assert!(!is_packaged(std::process::id()));
    }
}
