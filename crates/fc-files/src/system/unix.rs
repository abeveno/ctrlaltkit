//! Phần phải hỏi macOS hoặc Linux.

use std::cell::Cell;
use std::fs::{File, FileTimes, Metadata};
use std::io::Result;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::Progress;

/// Nhân bản khối đĩa khi ổ cho phép (Btrfs của Fedora, XFS) thì gần như tức thì; không thì chép từng đoạn để báo tiến độ.
#[cfg(not(target_os = "macos"))]
pub fn copy_file(source: &Path, target: &Path, progress: &Progress) -> Result<()> {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    let mut from = File::open(source)?;
    let metadata = from.metadata()?;
    let mut to = File::create(target)?;
    // SAFETY: cả hai file đang mở trong suốt lời gọi.
    let cloned = unsafe { libc::ioctl(to.as_raw_fd(), libc::FICLONE, from.as_raw_fd()) } == 0;
    if cloned {
        progress.add(metadata.len());
    } else {
        let mut buffer = vec![0; 1 << 20];
        loop {
            if progress.is_canceled() {
                return Err(std::io::Error::other("canceled"));
            }
            let count = from.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            to.write_all(&buffer[..count])?;
            progress.add(count as u64);
        }
    }
    let _ = to.set_times(FileTimes::new().set_modified(metadata.modified()?).set_accessed(metadata.accessed()?));
    // Ổ FAT hay ổ mạng không nhận quyền của Linux.
    let _ = to.set_permissions(metadata.permissions());
    Ok(())
}

/// `std::fs::copy` của macOS nhân bản khối đĩa nên gần như tức thì trong cùng một ổ, và giữ cả thuộc tính mở rộng.
#[cfg(target_os = "macos")]
pub fn copy_file(source: &Path, target: &Path, progress: &Progress) -> Result<()> {
    if progress.is_canceled() {
        return Err(std::io::Error::other("canceled"));
    }
    let metadata = source.metadata()?;
    std::fs::copy(source, target)?;
    let times = FileTimes::new().set_modified(metadata.modified()?).set_accessed(metadata.accessed()?);
    let _ = File::options().write(true).open(target).and_then(|f| f.set_times(times));
    progress.add(metadata.len());
    Ok(())
}

/// Tên tháng hay tên thứ; `format` là "MMMM", "MMM", "dddd" hoặc "ddd".
pub fn date_name([year, month, day]: [u16; 3], format: &str) -> String {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let name = if format.starts_with('M') {
        MONTHS[(month.clamp(1, 12) - 1) as usize]
    } else {
        // Cách của Sakamoto.
        let year = year as usize - (month < 3) as usize;
        let shift = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][(month.clamp(1, 12) - 1) as usize];
        DAYS[(year + year / 4 - year / 100 + year / 400 + shift + day as usize) % 7]
    };
    if format.len() == 3 { name[..3].to_owned() } else { name.to_owned() }
}

pub fn copy_folder_times(from: &Metadata, to: &Path) -> Result<()> {
    File::open(to)?.set_times(FileTimes::new().set_modified(from.modified()?))
}

pub fn same_drive(a: &Path, b: &Path) -> bool {
    let device = |p: &Path| p.symlink_metadata().map(|m| m.dev()).ok();
    device(a).is_some() && device(a) == device(b)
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
    pub name: String,
    pub label: String,
    pub kind: DriveKind,
}

/// Các ổ người dùng quan tâm trong bảng gắn ổ của Linux: ổ gốc, ổ cắm ngoài và ổ mạng.
#[cfg(not(target_os = "macos"))]
pub fn drives() -> Vec<Drive> {
    let mut drives = drives_in(&std::fs::read_to_string("/proc/self/mounts").unwrap_or_default());
    // Máy chủ mở trong trình quản lý file của GNOME.
    if let Some(folder) = std::env::var_os("XDG_RUNTIME_DIR").map(|f| PathBuf::from(f).join("gvfs")) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            drives.push(Drive { path: entry.path(), name: entry.file_name().to_string_lossy().into_owned(), label: String::new(), kind: DriveKind::Network });
        }
    }
    drives
}

#[cfg(not(target_os = "macos"))]
fn drives_in(mounts: &str) -> Vec<Drive> {
    let mut drives = vec![Drive { path: "/".into(), name: "/".into(), label: String::new(), kind: DriveKind::Fixed }];
    for line in mounts.lines() {
        let mut cells = line.split(' ');
        let (Some(device), Some(place), Some(system)) = (cells.next(), cells.next(), cells.next()) else { continue };
        // Dấu cách trong tên được ghi là "\040".
        let place = place.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
        let network = ["nfs", "nfs4", "cifs", "smb3", "fuse.sshfs", "fuse.rclone", "davfs"].contains(&system);
        // Fedora chỉ đọc đặt /mnt trong /var.
        let outside = ["/run/media/", "/media/", "/mnt/", "/var/mnt/"].iter().any(|f| place.starts_with(f));
        if !(network || outside && device.starts_with("/dev/")) || drives.iter().any(|d| d.path == Path::new(&place)) {
            continue;
        }
        let kind = match system {
            _ if network => DriveKind::Network,
            "iso9660" | "udf" => DriveKind::Disc,
            _ => DriveKind::Removable,
        };
        let name = place.rsplit('/').next().unwrap_or_default().to_owned();
        drives.push(Drive { path: place.into(), name, label: String::new(), kind });
    }
    drives
}

#[cfg(target_os = "macos")]
pub fn drives() -> Vec<Drive> {
    let mut drives = vec![Drive { path: "/".into(), name: "/".into(), label: String::new(), kind: DriveKind::Fixed }];
    for entry in std::fs::read_dir("/Volumes").into_iter().flatten().flatten() {
        // Ổ khởi động có mặt ở đây dưới dạng liên kết tới "/".
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            drives.push(Drive { path: entry.path(), name: entry.file_name().to_string_lossy().into_owned(), label: String::new(), kind: DriveKind::Removable });
        }
    }
    drives
}

/// Báo khi có gì đó đổi trong một thư mục, dựa vào giờ sửa của chính thư mục.
pub struct Watch {
    folder: PathBuf,
    seen: Cell<Option<SystemTime>>,
}

impl Watch {
    pub fn new(folder: &Path) -> Option<Watch> {
        let seen = folder.metadata().ok()?.modified().ok();
        Some(Watch { folder: folder.to_owned(), seen: Cell::new(seen) })
    }

    pub fn changed(&self) -> bool {
        let now = self.folder.metadata().ok().and_then(|m| m.modified().ok());
        self.seen.replace(now) != now
    }
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn only_useful_drives_are_listed() {
        let mounts = "composefs / overlay ro 0 0\n/dev/sda3 /var/home btrfs rw 0 0\nproc /proc proc rw 0 0\n/dev/sdb1 /run/media/a/\u{1ed4}\\040cứng exfat rw 0 0\n/dev/loop1 /run/media/a/GAME iso9660 ro 0 0\nnas:/a /var/mnt/nas nfs4 rw 0 0\n/dev/sdb1 /run/media/a/\u{1ed4}\\040cứng exfat rw 0 0\n";
        let found: Vec<_> = drives_in(mounts).into_iter().map(|d| (d.name, d.kind)).collect();
        assert_eq!(found, [("/".to_owned(), DriveKind::Fixed), ("Ổ cứng".to_owned(), DriveKind::Removable), ("GAME".to_owned(), DriveKind::Disc), ("nas".to_owned(), DriveKind::Network)]);
    }
}
