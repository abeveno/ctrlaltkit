//! Phần phải hỏi macOS.

use std::cell::Cell;
use std::fs::{File, FileTimes, Metadata};
use std::io::Result;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::Progress;

/// `std::fs::copy` của macOS nhân bản khối đĩa nên gần như tức thì trong cùng một ổ, và giữ cả thuộc tính mở rộng.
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
