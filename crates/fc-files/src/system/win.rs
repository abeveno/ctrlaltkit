//! Phần phải hỏi thẳng Windows: chép file, danh sách ổ đĩa, theo dõi thư mục.

use std::ffi::c_void;
use std::fs::{FileTimes, Metadata, OpenOptions};
use std::io::{Error, Result};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    COPY_FILE_FAIL_IF_EXISTS, COPYPROGRESSROUTINE_PROGRESS, CopyFileExW, FILE_FLAG_BACKUP_SEMANTICS, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CANCEL, PROGRESS_CONTINUE,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::{HSTRING, PCWSTR};

use crate::Progress;

/// Đường dẫn dài quá 260 chữ phải viết kiểu `\\?\` thì Windows mới nhận.
fn long(path: &Path) -> HSTRING {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    if path.as_os_str().encode_wide().count() < 240 {
        return HSTRING::from(path.as_path());
    }
    let text = path.as_os_str().to_string_lossy();
    match path.components().next() {
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)) => HSTRING::from(format!(r"\\?\{text}")),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..)) => HSTRING::from(format!(r"\\?\UNC\{}", &text[2..])),
        _ => HSTRING::from(path.as_path()),
    }
}

struct Seen<'a> {
    progress: &'a Progress,
    bytes: u64,
}

unsafe extern "system" fn report(
    _: i64, moved: i64, _: i64, _: i64, _: u32, _: LPPROGRESS_ROUTINE_CALLBACK_REASON, _: HANDLE, _: HANDLE, data: *const c_void,
) -> COPYPROGRESSROUTINE_PROGRESS {
    let seen = unsafe { &mut *data.cast_mut().cast::<Seen>() };
    let moved = moved as u64;
    seen.progress.add(moved.saturating_sub(seen.bytes));
    seen.bytes = moved;
    // Khi huỷ, Windows tự xoá phần đã chép.
    if seen.progress.is_canceled() { PROGRESS_CANCEL } else { PROGRESS_CONTINUE }
}

/// Tên tháng hay tên thứ theo ngôn ngữ của Windows; `format` là "MMMM", "MMM", "dddd" hoặc "ddd".
pub fn date_name([year, month, day]: [u16; 3], format: &str) -> String {
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::Globalization::{ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx};
    let date = SYSTEMTIME { wYear: year, wMonth: month, wDay: day, ..Default::default() };
    let mut buffer = [0u16; 80];
    let length = unsafe { GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), Some(&date), &HSTRING::from(format), Some(&mut buffer), PCWSTR::null()) };
    String::from_utf16_lossy(&buffer[..(length as usize).saturating_sub(1)])
}

/// Để Windows chép thì giữ được cả thuộc tính và các luồng phụ của file.
pub fn copy_file(source: &Path, target: &Path, progress: &Progress) -> Result<()> {
    let size = source.metadata()?.len();
    let mut seen = Seen { progress, bytes: 0 };
    if progress.is_canceled() {
        return Err(Error::other("canceled"));
    }
    unsafe { CopyFileExW(&long(source), &long(target), Some(report), Some((&raw mut seen).cast()), None, COPY_FILE_FAIL_IF_EXISTS) }.map_err(|e| Error::from_raw_os_error(e.code().0 & 0xffff))?;
    // File rỗng có thể không được báo lần nào.
    progress.add(size.saturating_sub(seen.bytes));
    Ok(())
}

pub fn copy_folder_times(from: &Metadata, to: &Path) -> Result<()> {
    let times = FileTimes::new().set_created(from.created()?).set_modified(from.modified()?);
    OpenOptions::new().write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(to)?.set_times(times)
}

/// Hai đường dẫn nằm trên cùng một ổ đĩa hay thư mục mạng.
pub fn same_drive(a: &Path, b: &Path) -> bool {
    let drive = |p: &Path| std::path::absolute(p).ok().and_then(|p| p.components().next().map(|c| c.as_os_str().to_ascii_uppercase()));
    drive(a).is_some() && drive(a) == drive(b)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Disc,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub path: PathBuf,
    /// "C:"
    pub name: String,
    pub label: String,
    pub kind: DriveKind,
}

/// Các ổ đĩa đang có. Ổ mạng đang mất kết nối có thể làm hàm này chờ lâu, nên gọi ở luồng riêng.
pub fn drives() -> Vec<Drive> {
    let bits = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| bits & (1 << i) != 0)
        .filter_map(|i| {
            let name = format!("{}:", (b'A' + i) as char);
            let root = HSTRING::from(format!("{name}\\"));
            let kind = match unsafe { GetDriveTypeW(&root) } {
                2 => DriveKind::Removable,
                3 | 6 => DriveKind::Fixed,
                4 => DriveKind::Network,
                5 => DriveKind::Disc,
                _ => return None,
            };
            let mut label = [0u16; 64];
            if kind != DriveKind::Network {
                let _ = unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), Some(&mut label), None, None, None, None) };
            }
            let length = label.iter().position(|c| *c == 0).unwrap_or(0);
            Some(Drive { path: PathBuf::from(format!("{name}\\")), name, label: String::from_utf16_lossy(&label[..length]), kind })
        })
        .collect()
}

/// Báo khi có gì đó đổi trong một thư mục.
pub struct Watch(HANDLE);

// Handle của Windows dùng được từ mọi luồng.
unsafe impl Send for Watch {}

impl Watch {
    pub fn new(folder: &Path) -> Option<Watch> {
        let kinds = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
        unsafe { FindFirstChangeNotificationW(&HSTRING::from(folder), false, kinds) }.ok().map(Watch)
    }

    /// Có gì đổi kể từ lần hỏi trước không.
    pub fn changed(&self) -> bool {
        let changed = unsafe { WaitForSingleObject(self.0, 0) } == WAIT_OBJECT_0;
        if changed {
            let _ = unsafe { FindNextChangeNotification(self.0) };
        }
        changed
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = unsafe { FindCloseChangeNotification(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_drive_is_listed() {
        let drives = drives();
        assert!(drives.iter().any(|d| d.kind == DriveKind::Fixed && d.path.exists()), "{drives:?}");
        assert!(same_drive(Path::new(r"c:\a"), Path::new(r"C:\b")) && !same_drive(Path::new(r"C:\a"), Path::new(r"D:\a")));
    }

    #[test]
    fn changes_are_noticed() {
        let folder = tempfile::tempdir().unwrap();
        let watch = Watch::new(folder.path()).unwrap();
        assert!(!watch.changed());
        std::fs::write(folder.path().join("a"), "x").unwrap();
        assert!((0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            watch.changed()
        }));
    }

    #[test]
    fn very_long_paths_are_copied() {
        let folder = tempfile::tempdir().unwrap();
        let deep = (0..6).fold(folder.path().to_owned(), |p, _| p.join("x".repeat(60)));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("a.txt"), "a").unwrap();
        copy_file(&deep.join("a.txt"), &deep.join("b.txt"), &Progress::default()).unwrap();
        assert_eq!(std::fs::read(deep.join("b.txt")).unwrap(), b"a");
    }
}
