//! Đọc ổ đĩa hoặc file ảnh đĩa. Chỉ mở để đọc.

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result};

/// Ổ đĩa chỉ đọc thẳng được khi có quyền quản trị.
#[derive(Debug)]
pub struct Denied;

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(fc_model::lang::tr("Reading this drive directly needs administrator permission.", "Cần quyền quản trị để đọc thẳng ổ đĩa này."))
    }
}

impl std::error::Error for Denied {}

pub struct Disk {
    file: File,
    pub size: u64,
}

/// Ổ đĩa chỉ cho đọc từng khối cỡ này; 4096 hợp cả với ổ khai là 512.
const SECTOR: u64 = 4096;

impl Disk {
    /// `path`: file ảnh đĩa, hoặc `\\.\E:`.
    pub fn open(path: &Path) -> Result<Disk> {
        let file = match File::open(path) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return Err(Denied.into()),
            other => other.with_context(|| path.display().to_string())?,
        };
        #[cfg(windows)]
        let size = if path.to_string_lossy().starts_with(r"\\.\") { win::length(&file)? } else { file.metadata()?.len() };
        #[cfg(not(windows))]
        let size = file.metadata()?.len();
        Ok(Disk { file, size })
    }

    fn read_some(&self, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
        #[cfg(windows)]
        return std::os::windows::fs::FileExt::seek_read(&self.file, buffer, offset);
        #[cfg(unix)]
        return std::os::unix::fs::FileExt::read_at(&self.file, buffer, offset);
    }

    /// Chỗ không đọc được và chỗ quá cuối đĩa là số 0, để ổ hỏng vài chỗ vẫn cứu được phần còn lại.
    pub fn read(&self, offset: u64, length: usize) -> Result<Vec<u8>> {
        let start = offset / SECTOR * SECTOR;
        let end = offset.checked_add(length as u64).context("offset")?.div_ceil(SECTOR) * SECTOR;
        let mut data = vec![0; (end - start) as usize];
        let (mut at, mut step) = (0, data.len());
        while at < data.len() && start + (at as u64) < self.size {
            let most = (at + step).min(data.len());
            match self.read_some(&mut data[at..most], start + at as u64) {
                Ok(0) => break,
                Ok(read) => at += read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) if step > SECTOR as usize => step = SECTOR as usize,
                Err(_) => {
                    data[at..most].fill(0);
                    at = most;
                }
            }
        }
        let skip = (offset - start) as usize;
        data.drain(..skip);
        data.truncate(length);
        Ok(data)
    }
}

#[cfg(windows)]
pub use win::{Drive, drives, same_volume};

#[cfg(windows)]
mod win {
    use std::fs::File;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};

    use anyhow::Result;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::*;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::*;
    use windows::core::{HSTRING, PCWSTR};

    fn ask<I, O: Default>(file: &File, code: u32, input: Option<&I>) -> windows::core::Result<O> {
        let mut output = O::default();
        let mut returned = 0;
        unsafe {
            DeviceIoControl(
                HANDLE(file.as_raw_handle()),
                code,
                input.map(|i| (i as *const I).cast()),
                input.map_or(0, |_| size_of::<I>() as u32),
                Some((&raw mut output).cast()),
                size_of::<O>() as u32,
                Some(&mut returned),
                None,
            )?;
        }
        Ok(output)
    }

    pub fn length(file: &File) -> Result<u64> {
        // Cho đọc cả phần cuối mà hệ thống file không dùng tới; lỗi cũng không sao.
        let _ = ask::<(), ()>(file, FSCTL_ALLOW_EXTENDED_DASD_IO, None);
        Ok(ask::<(), GET_LENGTH_INFORMATION>(file, IOCTL_DISK_GET_LENGTH_INFO, None)?.Length as u64)
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Drive {
        /// "E:"
        pub letter: String,
        pub label: String,
        /// Rỗng khi Windows không nhận ra hệ thống file.
        pub system: String,
        pub size: u64,
        pub removable: bool,
        /// Ổ SSD có lệnh TRIM xoá hẳn nội dung sau khi xoá file.
        pub trims: bool,
    }

    impl Drive {
        pub fn device(&self) -> PathBuf {
            format!(r"\\.\{}", self.letter).into()
        }
    }

    /// Các ổ đọc thẳng được; ổ mạng và ổ đĩa quang thì không.
    pub fn drives() -> Vec<Drive> {
        let mask = unsafe { GetLogicalDrives() };
        (0..26u8).filter(|n| mask >> n & 1 == 1).filter_map(|n| {
            let letter = format!("{}:", (b'A' + n) as char);
            let root = HSTRING::from(format!("{letter}\\"));
            let kind = unsafe { GetDriveTypeW(&root) };
            // 2: tháo được, 3: cố định.
            if kind != 2 && kind != 3 || is_virtual(&letter) {
                return None;
            }
            let (mut label, mut system) = ([0u16; 64], [0u16; 32]);
            let text = |units: &[u16]| String::from_utf16_lossy(units.split(|u| *u == 0).next().unwrap_or_default());
            let known = unsafe { GetVolumeInformationW(&root, Some(&mut label), None, None, None, Some(&mut system)) }.is_ok();
            let mut size = 0;
            let _ = unsafe { GetDiskFreeSpaceExW(&root, None, Some(&mut size), None) };
            // Khe thẻ nhớ trống cũng có chữ cái ổ đĩa.
            if !known && size == 0 && kind == 2 && File::options().access_mode(0).share_mode(7).open(format!(r"\\.\{letter}")).map_or(true, |f| ask::<(), ()>(&f, IOCTL_STORAGE_CHECK_VERIFY2, None).is_err()) {
                return None;
            }
            let trims = trims(&letter).unwrap_or(false);
            Some(Drive { letter, label: text(&label), system: text(&system), size, removable: kind == 2, trims })
        }).collect()
    }

    /// Ổ do phần mềm dựng lên như Google Drive: không có đĩa nào phía sau để đọc.
    fn is_virtual(letter: &str) -> bool {
        let mut target = [0u16; 512];
        let length = unsafe { QueryDosDeviceW(&HSTRING::from(letter), Some(&mut target)) } as usize;
        let target = String::from_utf16_lossy(&target[..length]);
        target.starts_with(r"\Device\Volume{") || target.starts_with(r"\??\")
    }

    fn trims(letter: &str) -> Option<bool> {
        // Hỏi tính chất thì không cần quyền đọc.
        let file = File::options().access_mode(0).share_mode(7).open(format!(r"\\.\{letter}")).ok()?;
        let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceTrimProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
        ask::<_, DEVICE_TRIM_DESCRIPTOR>(&file, IOCTL_STORAGE_QUERY_PROPERTY, Some(&query)).ok().map(|d| d.TrimEnabled)
    }

    fn volume(path: &Path) -> Option<String> {
        let (mut root, mut name) = ([0u16; 512], [0u16; 64]);
        unsafe {
            GetVolumePathNameW(&HSTRING::from(path), &mut root).ok()?;
            GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut name).ok()?;
        }
        Some(String::from_utf16_lossy(name.split(|u| *u == 0).next()?))
    }

    /// Lưu vào chính ổ đang cứu sẽ ghi đè lên những file chưa cứu. Không biết chắc thì coi là cùng ổ.
    pub fn same_volume(letter: &str, folder: &Path) -> bool {
        let source = volume(Path::new(&format!("{letter}\\")));
        // Ổ mạng không có tên ổ nhưng chắc chắn là chỗ khác.
        if folder.to_string_lossy().starts_with(r"\\") && !folder.to_string_lossy().starts_with(r"\\?\") {
            return false;
        }
        let existing = folder.ancestors().find(|f| f.exists()).unwrap_or(folder);
        let existing = std::fs::canonicalize(existing).unwrap_or_else(|_| existing.to_owned());
        if existing.to_string_lossy().starts_with(r"\\?\UNC\") {
            return false;
        }
        match (source, volume(&existing)) {
            (Some(source), Some(target)) => source == target,
            (None, Some(_)) => existing.to_string_lossy().trim_start_matches(r"\\?\").to_uppercase().starts_with(letter),
            _ => true,
        }
    }
}
