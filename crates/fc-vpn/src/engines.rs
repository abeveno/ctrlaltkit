//! OpenVPN và WireGuard chạy bằng quyền quản trị nên phải nằm ở nơi chương trình thường không sửa được.
//!
//! Bản tải về nằm trong thư mục của người dùng; ở đây chép vào Program Files, so mã SHA-256 trên bản đã chép, rồi mới
//! lấy file ra.

use std::ffi::OsString;
use std::io::Read;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use fc_model::lang::tr;
use sha2::Digest;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

use crate::adapter;

const NO_WINDOW: u32 = 0x0800_0000;
pub const OPENVPN: &str = "openvpn";
pub const WIREGUARD: &str = "wireguard";

pub struct Engines {
    pub openvpn: PathBuf,
    pub tapctl: PathBuf,
    pub dco: PathBuf,
    pub tap: PathBuf,
}

pub struct WireGuardEngine {
    pub program: PathBuf,
    /// Công cụ `wg`, để hỏi số liệu.
    pub tool: PathBuf,
}

/// Chương trình của chính Windows, theo đường dẫn đầy đủ. Hỏi Windows chứ không đọc biến môi trường: người dùng
/// thường sửa được biến của mình, và tiến trình quản trị cũng nhận những biến đó.
pub fn system_program(name: &str) -> Result<PathBuf> {
    let mut buffer = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    ensure!(length > 0 && length < buffer.len(), "GetSystemDirectoryW");
    Ok(PathBuf::from(OsString::from_wide(&buffer[..length])).join(name))
}

/// Program Files, cũng hỏi thẳng Windows.
pub fn program_files() -> Result<PathBuf> {
    unsafe {
        let text = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)?;
        let path = PathBuf::from(OsString::from_wide(text.as_wide()));
        CoTaskMemFree(Some(text.0.cast()));
        Ok(path)
    }
}

/// Chạy một lệnh không có cửa sổ; lỗi thì kèm chữ nó in ra.
pub fn run(command: &mut Command) -> Result<String> {
    let name = Path::new(command.get_program()).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let output = command.creation_flags(NO_WINDOW).output().with_context(|| name.clone())?;
    let text = [&output.stdout[..], &output.stderr[..]].concat();
    let text = String::from_utf8_lossy(&text).trim().to_owned();
    ensure!(output.status.success(), "{name}: {} {text}", output.status.code().unwrap_or(-1));
    Ok(text)
}

pub fn home() -> Result<PathBuf> {
    Ok(program_files()?.join("Ctrl-Alt-Kit VPN"))
}

fn find(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                folders.push(entry.path());
            } else if entry.file_name().eq_ignore_ascii_case(name) {
                return Some(entry.path());
            }
        }
    }
    None
}

fn digest(data: &[u8]) -> String {
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Gói lớn nhất chừng 6 MB.
const LARGEST: u64 = 64 << 20;

/// Đọc từng gói của `component` ở thư mục tải về, kiểm mã, ghi vào `home`, rồi lấy file ra. Kiểm trước khi ghi: file
/// lạ không bao giờ được chép sang nơi mọi người đọc được.
fn unpack(component: &str, downloads: &Path, home: &Path) -> Result<PathBuf> {
    let known = fc_tools::components::find(component).context("unknown component")?;
    let packages: Vec<(&str, &str)> = known.checksums().collect();
    let version = packages.iter().map(|(_, sum)| &sum[..16]).collect::<Vec<_>>().join("-");
    let target = home.join(component);
    let mark = target.join("version.txt");
    if std::fs::read_to_string(&mark).is_ok_and(|v| v == version) {
        return Ok(target);
    }
    if target.exists() {
        std::fs::remove_dir_all(&target)?;
    }
    std::fs::create_dir_all(&target)?;
    for (name, sum) in packages {
        let copy = target.join(name);
        let mut data = Vec::new();
        std::fs::File::open(downloads.join(component).join(name)).with_context(|| tr("The VPN parts are not downloaded yet.", "Chưa tải phần VPN."))?.take(LARGEST).read_to_end(&mut data)?;
        ensure!(digest(&data) == sum, "{}: {name}", tr("This file was changed after the download", "File này đã bị đổi sau khi tải"));
        std::fs::write(&copy, data)?;
        let inside = target.join(name.rsplit_once('.').map_or(name, |(stem, _)| stem));
        std::fs::create_dir_all(&inside)?;
        if name.ends_with(".msi") {
            // "/a" chỉ bung file ra, không cài gì vào máy. TARGETDIR phải viết nguyên dạng có ngoặc kép.
            run(Command::new(system_program("msiexec.exe")?).arg("/a").arg(&copy).arg("/qn").raw_arg(format!("TARGETDIR=\"{}\"", inside.display())))?;
        } else {
            zip::ZipArchive::new(std::fs::File::open(&copy)?)?.extract(&inside)?;
        }
        std::fs::remove_file(&copy)?;
    }
    std::fs::write(&mark, version)?;
    Ok(target)
}

/// Trình điều khiển hợp với Windows và bộ xử lý của máy này; gói để mỗi loại trong một thư mục có tên.
fn driver(folder: &Path, name: &str, home: &str) -> Result<PathBuf> {
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        if folder.file_name().is_some_and(|f| f.eq_ignore_ascii_case(home)) && folder.join(name).is_file() {
            return Ok(folder.join(name));
        }
        folders.extend(std::fs::read_dir(&folder)?.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    }
    bail!("{name}")
}

pub fn openvpn(downloads: &Path) -> Result<Engines> {
    let folder = unpack(OPENVPN, downloads, &home()?)?;
    let program = |name: &str| find(&folder, name).with_context(|| name.to_owned());
    Ok(Engines { openvpn: program("openvpn.exe")?, tapctl: program("tapctl.exe")?, dco: driver(&folder, "ovpn-dco.inf", if windows_version::OsVersion::current().build >= 22000 { "win11" } else { "win10" })?, tap: driver(&folder, "OemVista.inf", "amd64")? })
}

pub fn wireguard(downloads: &Path) -> Result<WireGuardEngine> {
    let folder = unpack(WIREGUARD, downloads, &home()?)?;
    let program = |name: &str| find(&folder, name).with_context(|| name.to_owned());
    Ok(WireGuardEngine { program: program("wireguard.exe")?, tool: program("wg.exe")? })
}

/// Chỗ để file có khoá trong lúc nối: chỉ quản trị viên và hệ thống mở được.
pub fn private_folder() -> Result<PathBuf> {
    let folder = home()?.join("Run");
    std::fs::create_dir_all(&folder)?;
    run(Command::new(system_program("icacls.exe")?).arg(&folder).args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"]))?;
    Ok(folder)
}

/// Dọn thứ còn lại khi lần trước bị tắt ngang: dịch vụ WireGuard vẫn chạy một mình, và file có khoá. Người dùng khác
/// trên máy đang có phần VPN của họ thì không đụng tới.
pub fn tidy(own: &str) {
    let busy = std::fs::read_dir(r"\\.\pipe\").into_iter().flatten().flatten().any(|p| {
        let name = p.file_name().to_string_lossy().into_owned();
        name.starts_with(crate::pipe::NAME) && name != own
    });
    let Ok(home) = home() else { return };
    if busy || !home.exists() {
        return;
    }
    if crate::tunnel::is_left_on() {
        if let Some(program) = find(&home, "wireguard.exe") {
            crate::tunnel::remove_service(&program);
        }
    }
    drop_keys(&home.join("Run"));
}

fn drop_keys(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.path().extension().is_some_and(|e| e == "conf" || e == "ovpn") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Bỏ hết phần đã đặt vào máy: thiết bị mạng và thư mục trong Program Files.
pub fn remove() -> Result<()> {
    let home = home()?;
    if !home.exists() {
        return Ok(());
    }
    if let Some(program) = find(&home, "wireguard.exe") {
        crate::tunnel::remove_service(&program);
    }
    if let Some(tapctl) = find(&home, "tapctl.exe") {
        adapter::remove(&tapctl);
    }
    for _ in 0..20 {
        if std::fs::remove_dir_all(&home).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    bail!("{} {}", tr("Some files are still in use:", "Còn file đang được dùng:"), home.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_come_from_windows() {
        assert!(system_program("icacls.exe").unwrap().is_file() && program_files().unwrap().is_dir());
    }

    #[test]
    fn a_wrong_package_is_never_copied() {
        let (downloads, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir(downloads.path().join(WIREGUARD)).unwrap();
        std::fs::write(downloads.path().join(WIREGUARD).join("wireguard.msi"), "secret of another person").unwrap();
        assert!(unpack(WIREGUARD, downloads.path(), home.path()).is_err());
        assert!(find(home.path(), "wireguard.msi").is_none());
    }

    #[test]
    fn keys_left_behind_are_dropped() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["CtrlAltKit.conf", "a1.ovpn", "other.txt"] {
            std::fs::write(folder.path().join(name), "x").unwrap();
        }
        drop_keys(folder.path());
        let left: Vec<_> = std::fs::read_dir(folder.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["other.txt"]);
    }

    /// Cần các gói đã tải: `FC_VPN_PACKAGES` là thư mục có `openvpn` và `wireguard`, như trong Thành phần.
    #[test]
    fn packages_are_checked_and_unpacked() {
        let Some(downloads) = std::env::var_os("FC_VPN_PACKAGES").map(PathBuf::from) else { return };
        let home = tempfile::tempdir().unwrap();
        let folder = unpack(OPENVPN, &downloads, home.path()).unwrap();
        for name in ["openvpn.exe", "tapctl.exe", "libssl-3-x64.dll"] {
            assert!(find(&folder, name).is_some(), "{name}");
        }
        assert!(driver(&folder, "ovpn-dco.inf", "win10").unwrap() != driver(&folder, "ovpn-dco.inf", "win11").unwrap());
        assert!(driver(&folder, "OemVista.inf", "amd64").unwrap().with_file_name("tap0901.sys").is_file());
        assert!(run(Command::new(find(&folder, "openvpn.exe").unwrap()).arg("--version")).unwrap_or_else(|e| format!("{e:#}")).contains("OpenVPN 2.7"));
        let folder = unpack(WIREGUARD, &downloads, home.path()).unwrap();
        assert!(find(&folder, "wireguard.exe").is_some() && find(&folder, "wg.exe").is_some());
        // File bị đổi sau khi tải thì không được dùng.
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(other.path().join(WIREGUARD)).unwrap();
        std::fs::write(other.path().join(WIREGUARD).join("wireguard.msi"), "x").unwrap();
        assert!(unpack(WIREGUARD, other.path(), &home.path().join("2")).is_err());
    }
}
