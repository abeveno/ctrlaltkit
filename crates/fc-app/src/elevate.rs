//! Chạy lại chính ứng dụng này với quyền quản trị. Windows tự hỏi người dùng.

use std::os::windows::io::FromRawHandle;

use anyhow::Result;
use fc_model::lang::tr;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let _token = std::os::windows::io::OwnedHandle::from_raw_handle(token.0);
        let (mut elevation, mut size) = (TOKEN_ELEVATION::default(), 0);
        GetTokenInformation(token, TokenElevation, Some((&raw mut elevation).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut size).is_ok() && elevation.TokenIsElevated != 0
    }
}

/// Bọc một tham số theo luật của Windows: dấu gạch chéo đứng ngay trước dấu nháy phải viết đôi.
fn quoted(argument: &str) -> String {
    let mut text = String::from("\"");
    let mut slashes = 0;
    for c in argument.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                text.push_str(&"\\".repeat(slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        text.push(c);
    }
    text + &"\\".repeat(slashes) + "\""
}

fn start(arguments: &[&str], keep: bool) -> Result<HANDLE> {
    let exe = HSTRING::from(std::env::current_exe()?.as_path());
    let arguments = HSTRING::from(arguments.iter().map(|a| quoted(a)).collect::<Vec<_>>().join(" "));
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: if keep { SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS } else { SEE_MASK_NOASYNC },
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut request) }.map_err(|error| {
        if error.code() == ERROR_CANCELLED.to_hresult() {
            anyhow::anyhow!(tr("Administrator permission was not given.", "Bạn chưa cho phép quyền quản trị."))
        } else {
            error.into()
        }
    })?;
    Ok(request.hProcess)
}

/// Mở rồi để nó chạy riêng.
pub fn open(arguments: &[&str]) -> Result<()> {
    start(arguments, false).map(drop)
}

/// Mở và chờ xong; `true` khi nó báo thành công.
pub fn run(arguments: &[&str]) -> Result<bool> {
    let process = start(arguments, true)?;
    let mut code = 1;
    unsafe {
        WaitForSingleObject(process, INFINITE);
        GetExitCodeProcess(process, &mut code)?;
        CloseHandle(process)?;
    }
    Ok(code == 0)
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn arguments_survive_windows_rules() {
        for (given, wanted) in [("a b", r#""a b""#), (r"E:\", r#""E:\\""#), (r#"a"b"#, r#""a\"b""#), (r#"a\"b"#, r#""a\\\"b""#), (r"C:\a b\c", r#""C:\a b\c""#)] {
            assert_eq!(quoted(given), wanted);
        }
    }
}
