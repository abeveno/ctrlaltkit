//! Đọc file ISO bằng cách gắn nó thành đĩa chỉ đọc, không có ký tự ổ đĩa. Cách này đọc được cả UDF, thứ mà `tar.exe` không đọc.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE};
use windows::Win32::Storage::Vhd::{
    ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER, ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY, AttachVirtualDisk, GetVirtualDiskPhysicalPath, OPEN_VIRTUAL_DISK_FLAG_NONE,
    OpenVirtualDisk, VIRTUAL_DISK_ACCESS_ATTACH_RO, VIRTUAL_DISK_ACCESS_GET_INFO, VIRTUAL_STORAGE_TYPE, VIRTUAL_STORAGE_TYPE_DEVICE_ISO,
    VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
};
use windows::core::{HSTRING, PWSTR};

/// Đĩa được tháo ra khi biến này mất, kể cả khi chương trình bị tắt ngang.
pub struct Disc {
    handle: HANDLE,
    root: PathBuf,
}

impl Disc {
    pub fn mount(path: &Path) -> Result<Disc> {
        let storage = VIRTUAL_STORAGE_TYPE { DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_ISO, VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT };
        let mut handle = HANDLE::default();
        let access = VIRTUAL_DISK_ACCESS_ATTACH_RO | VIRTUAL_DISK_ACCESS_GET_INFO;
        unsafe { OpenVirtualDisk(&storage, &HSTRING::from(path), access, OPEN_VIRTUAL_DISK_FLAG_NONE, None, &mut handle) }.ok()?;
        let mut disc = Disc { handle, root: PathBuf::new() };
        unsafe { AttachVirtualDisk(handle, None, ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY | ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER, 0, None, None) }.ok()?;
        let mut buffer = [0u16; 260];
        let mut size = size_of_val(&buffer) as u32;
        let result = unsafe { GetVirtualDiskPhysicalPath(handle, &mut size, PWSTR(buffer.as_mut_ptr())) };
        if result != ERROR_SUCCESS {
            result.ok()?;
        }
        let device = String::from_utf16_lossy(&buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(0)]);
        // "\\.\CDROM1" là tên thiết bị; "\\?\CDROM1\" mới là thư mục gốc của đĩa.
        let name = device.strip_prefix(r"\\.\").context("no device")?;
        disc.root = PathBuf::from(format!(r"\\?\{name}\"));
        let started = Instant::now();
        while std::fs::read_dir(&disc.root).is_err() {
            if started.elapsed() > Duration::from_secs(10) {
                bail!("the disc did not become ready");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(disc)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Drop for Disc {
    fn drop(&mut self) {
        unsafe { _ = CloseHandle(self.handle) };
    }
}
