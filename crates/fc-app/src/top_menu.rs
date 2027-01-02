//! Menu chuột phải cấp đầu của Windows 11.
//!
//! Windows 11 chỉ cho chương trình có định danh gói vào menu này, nên ứng dụng đăng ký một gói MSIX nhỏ
//! chỉ chứa định danh và trỏ về thư mục đang chạy. Gói không ký, vì thế lần đăng ký đầu cần quyền quản trị.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::ApplicationModel::Package;
use windows::Foundation::Uri;
use windows::Management::Deployment::{AddPackageOptions, PackageManager};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::Packaging::Appx::GetPackageFullName;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

const NAME: &str = "FileConverterRust";
const PUBLISHER: &str = "CN=FileConverterRust, OID.2.25.311729368913984317654407730594956997722=1";
const PACKAGE: &str = "FileConverterMenu.msix";
/// Tăng mỗi khi gói đổi: 1.1 thêm mục cho thư mục, 1.2 đổi tên thành Ctrl-Alt-Kit.
const VERSION: (u16, u16) = (1, 2);
const FOLDERS: (u16, u16) = (1, 1);
/// Chờ Windows gỡ gói lâu nhất chừng này.
const PATIENCE: Duration = Duration::from_secs(20);

fn folder() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.parent().context("no program folder")?.to_owned())
}

/// Máy là Windows 11 và bản phát hành có kèm gói.
pub fn is_supported() -> bool {
    let windows_11 = windows_version::OsVersion::current().build >= 22000;
    windows_11 && folder().is_ok_and(|f| f.join(PACKAGE).is_file())
}

fn installed() -> Result<Vec<Package>> {
    let manager = PackageManager::new()?;
    let list = manager.FindPackagesByUserSecurityIdNamePublisher(&HSTRING::new(), &NAME.into(), &PUBLISHER.into())?;
    Ok(list.into_iter().collect())
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let clean = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").trim_end_matches('\\').to_lowercase();
    clean(a) == clean(b)
}

/// Phiên bản của gói đang trỏ về đúng thư mục này.
fn registered_version() -> Option<(u16, u16)> {
    let _com = fc_engine::platform::ComGuard::multithreaded();
    let folder = folder().ok()?;
    let ours = |p: &Package| p.EffectiveExternalPath().is_ok_and(|path| same_folder(Path::new(&path.to_string_lossy()), &folder));
    let version = installed().ok()?.iter().find(|p| ours(p))?.Id().ok()?.Version().ok()?;
    Some((version.Major, version.Minor))
}

/// Menu cấp đầu đang trỏ về đúng bản này.
pub fn is_registered() -> bool {
    registered_version().is_some()
}

/// Như trên, và gói đã có mục cho thư mục. Gói cũ hơn vẫn chạy nhưng chỉ hiện với file.
pub fn has_folders() -> bool {
    registered_version().is_some_and(|v| v >= FOLDERS)
}

/// Gói đã là bản mới nhất.
pub fn is_current() -> bool {
    registered_version().is_some_and(|v| v >= VERSION)
}

/// Đăng ký gói, hỏi quyền quản trị qua hộp thoại UAC. Không làm gì nếu đã đăng ký.
pub fn register() -> Result<()> {
    if is_current() {
        return Ok(());
    }
    // Gói của một bản nằm ở thư mục khác phải gỡ trước, vì cùng tên và phiên bản.
    unregister()?;
    let exe = HSTRING::from(std::env::current_exe()?.as_path());
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: w!("--install-menu-package"),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(error) = ShellExecuteExW(&mut request) {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                bail!(fc_capture::tr("Administrator permission was not given.", "Bạn chưa cho phép quyền quản trị."));
            }
            return Err(error.into());
        }
        let mut code = 1;
        let finished = WaitForSingleObject(request.hProcess, 120_000) == WAIT_OBJECT_0;
        let _ = GetExitCodeProcess(request.hProcess, &mut code);
        let _ = CloseHandle(request.hProcess);
        if !finished || code != 0 {
            bail!("{} (0x{code:08X})", fc_capture::tr("Windows did not accept the menu package.", "Windows không nhận gói menu."));
        }
    }
    if !is_registered() {
        // Thường gặp khi UAC dùng tài khoản quản trị khác: gói được đăng ký cho tài khoản đó.
        bail!(fc_capture::tr("The menu package was installed for another account.", "Gói menu đã được cài cho tài khoản khác."));
    }
    Ok(())
}

/// Phần chạy với quyền quản trị. Trả về mã lỗi của Windows để tiến trình gọi hiện ra.
pub fn install_package() -> std::result::Result<(), i32> {
    let _com = fc_engine::platform::ComGuard::multithreaded();
    let folder = folder().map_err(|_| 1)?;
    let install = || -> windows::core::Result<windows::core::HRESULT> {
        let options = AddPackageOptions::new()?;
        options.SetExternalLocationUri(&Uri::CreateUri(&HSTRING::from(folder.as_path()))?)?;
        options.SetAllowUnsigned(true)?;
        let package = Uri::CreateUri(&HSTRING::from(folder.join(PACKAGE).as_path()))?;
        let result = PackageManager::new()?.AddPackageByUriAsync(&package, &options)?.get()?;
        result.ExtendedErrorCode()
    };
    match install() {
        Ok(code) if code.is_ok() => Ok(()),
        Ok(code) => Err(code.0),
        Err(error) => Err(error.code().0),
    }
}

fn remove(package: &HSTRING) -> Result<()> {
    let result = PackageManager::new()?.RemovePackageAsync(package)?.get()?;
    result.ExtendedErrorCode()?.ok().with_context(|| result.ErrorText().unwrap_or_default().to_string())
}

/// Tiến trình chạy dưới tên gói này, kể cả khi Explorer chưa nạp hoặc đã nhả DLL của menu.
pub fn owns(process: HANDLE) -> bool {
    let mut name = [0; 128];
    let mut length = name.len() as u32;
    let found = unsafe { GetPackageFullName(process, &mut length, Some(PWSTR(name.as_mut_ptr()))) };
    found == ERROR_SUCCESS && String::from_utf16_lossy(&name[..length as usize]).strip_prefix(NAME).is_some_and(|rest| rest.starts_with('_'))
}

/// Gỡ gói của người dùng hiện tại; không cần quyền quản trị.
pub fn unregister() -> Result<()> {
    let _com = fc_engine::platform::ComGuard::multithreaded();
    for package in installed()? {
        let name = package.Id()?.FullName()?;
        // Windows chờ tiến trình đang chứa menu tự đóng, mà nó không đóng: việc gỡ từng treo một phút rưỡi.
        // Nên phải tắt nó trước, và tắt tiếp nếu Explorer mở lại trong lúc đang gỡ.
        crate::shell_menu::close_menu_host();
        let (sender, removed) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _com = fc_engine::platform::ComGuard::multithreaded();
            let _ = sender.send(remove(&name));
        });
        let start = Instant::now();
        loop {
            match removed.recv_timeout(Duration::from_millis(200)) {
                Ok(result) => break result?,
                Err(_) if start.elapsed() < PATIENCE => crate::shell_menu::close_menu_host(),
                // Windows vẫn gỡ nốt ở dịch vụ của nó.
                Err(_) => bail!("{}", fc_capture::tr("Windows is taking too long to remove the menu.", "Windows gỡ menu quá lâu.")),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_compared_like_windows_does() {
        assert!(same_folder(Path::new(r"C:\App\"), Path::new(r"c:\app")));
        assert!(same_folder(Path::new(r"\\?\C:\App"), Path::new(r"C:\App")));
        assert!(!same_folder(Path::new(r"C:\App2"), Path::new(r"C:\App")));
    }

    #[test]
    fn identity_matches_the_manifest() {
        let manifest = include_str!("../../../installer/msix/AppxManifest.xml");
        assert!(manifest.contains(&format!("Name=\"{NAME}\"")) && manifest.contains(&format!("Publisher=\"{PUBLISHER}\"")));
        let class = fc_model::shell::CLSID_TEXT.trim_matches(['{', '}']);
        assert_eq!(manifest.matches(class).count(), 3);
        assert!(manifest.contains(&format!("Version=\"{}.{}.0.0\"", VERSION.0, VERSION.1)));
    }
}
