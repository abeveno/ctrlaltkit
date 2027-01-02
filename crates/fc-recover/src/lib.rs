//! Tìm lại file đã xoá. Mọi việc ở đây chỉ đọc ổ đĩa nguồn, không ghi gì lên nó.
//!
//! Quét nhanh đọc danh mục của NTFS, FAT và exFAT nên giữ được tên và thư mục. Quét sâu nhờ PhotoRec nhận ra file
//! theo nội dung, dùng khi danh mục đã mất.

mod content;
pub mod deep;
mod disk;
mod exfat;
mod fat;
mod lznt1;
mod ntfs;
#[cfg(test)]
mod tests;

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;

pub use content::fits;
pub use disk::{Denied, Disk};
#[cfg(windows)]
pub use disk::{Drive, drives, same_volume};

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// Số file đã thấy hoặc đã lưu.
    pub count: AtomicU64,
    pub canceled: AtomicBool,
}

impl Progress {
    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Relaxed);
    }

    fn go_on(&self) -> Result<()> {
        if self.canceled.load(Ordering::Relaxed) {
            bail!(tr("Canceled.", "Đã huỷ."));
        }
        Ok(())
    }

    fn step(&self, done: u64, total: u64) -> Result<()> {
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.go_on()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// Chưa có gì ghi đè lên.
    Good,
    /// Phần trăm đã bị file khác ghi đè.
    Partly(u8),
    Overwritten,
    /// File mã hoá bằng EFS: nội dung đọc thẳng từ đĩa không mở được.
    Encrypted,
}

/// Một đoạn cụm liền nhau; không có chỗ bắt đầu là đoạn toàn số 0.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    start: Option<u64>,
    count: u64,
}

#[derive(Clone, Debug)]
enum Data {
    /// File nhỏ nằm ngay trong danh mục của NTFS.
    Inline(Vec<u8>),
    Runs {
        runs: Vec<Run>,
        /// Quá chỗ này thì toàn số 0.
        valid: u64,
        /// File nén của NTFS: số cụm của một khối.
        unit: Option<u64>,
    },
}

#[derive(Clone, Debug)]
pub struct Found {
    pub name: String,
    /// Thư mục cũ, ngăn bằng "/"; rỗng là thư mục gốc.
    pub folder: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub state: State,
    /// Chỗ nằm của dữ liệu là suy đoán vì danh mục không còn ghi.
    pub guess: bool,
    data: Data,
}

impl Found {
    pub fn extension(&self) -> String {
        Path::new(&self.name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
    }

    /// Còn đáng để lưu.
    pub fn is_usable(&self) -> bool {
        matches!(self.state, State::Good | State::Partly(_))
    }
}

/// Kết quả quét nhanh một ổ đĩa.
pub struct Scan {
    /// "NTFS", "FAT32"…
    pub system: &'static str,
    pub found: Vec<Found>,
    /// Số byte một cụm, và chỗ của cụm số 0; ở FAT chỗ đó có thể nằm trước đầu đĩa.
    cluster: u64,
    base: i64,
}

const CHUNK: u64 = 1 << 20;

/// Tổng số mảnh giữ trong bộ nhớ cho mọi file của một lần quét FAT hay exFAT.
const MOST_RUNS: usize = 1 << 24;

/// Đọc danh mục của ổ đĩa để tìm file đã xoá.
pub fn scan(disk: &Disk, progress: &Progress) -> Result<Scan> {
    let boot = disk.read(0, 512)?;
    let mut scan = if &boot[3..11] == b"NTFS    " {
        ntfs::scan(disk, &boot, progress)?
    } else if &boot[3..11] == b"EXFAT   " {
        exfat::scan(disk, &boot, progress)?
    } else if fat::is_fat(&boot) {
        fat::scan(disk, &boot, progress)?
    } else {
        bail!(tr(
            "The quick scan understands NTFS, FAT and exFAT. Use the deep scan for this drive.",
            "Quét nhanh chỉ đọc được NTFS, FAT và exFAT. Hãy dùng quét sâu cho ổ này.",
        ));
    };
    scan.found.sort_by(|a, b| a.folder.cmp(&b.folder).then_with(|| a.name.cmp(&b.name)));
    Ok(scan)
}

/// Bao nhiêu phần của các đoạn này đã bị file khác dùng. `known`: bảng cụm đang dùng chỉ biết tới cụm này, nên đoạn
/// dài vô lý của đĩa hỏng không phải đếm tới hết.
fn state(runs: &[Run], known: u64, taken: impl Fn(u64) -> bool) -> State {
    let (mut total, mut lost, mut looked) = (0u64, 0u64, 0u64);
    for run in runs {
        let Some(start) = run.start else { continue };
        total = total.saturating_add(run.count);
        let end = start.saturating_add(run.count).min(known);
        looked += end.saturating_sub(start);
        // Các đoạn của một file không đè lên nhau, nên nhìn quá cả đĩa là danh mục hỏng.
        if looked > known {
            break;
        }
        lost += (start..end).filter(|c| taken(*c)).count() as u64;
    }
    match lost {
        0 => State::Good,
        _ if lost >= total => State::Overwritten,
        _ => State::Partly((lost * 100 / total).clamp(1, 99) as u8),
    }
}

impl Scan {
    fn place(&self, cluster: u64) -> u64 {
        (self.base + (cluster * self.cluster) as i64).max(0) as u64
    }

    /// Đưa từng mảnh nội dung cho `sink`, tới hết file hoặc `limit` byte.
    fn stream(&self, disk: &Disk, found: &Found, limit: u64, progress: &Progress, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let size = found.size.min(limit);
        let (runs, valid, unit) = match &found.data {
            Data::Inline(data) => return sink(&data[..data.len().min(size as usize)]),
            Data::Runs { runs, valid, unit } => (runs, (*valid).min(size), *unit),
        };
        let mut sent = 0;
        let mut send = |data: &[u8], sent: &mut u64| -> Result<()> {
            progress.go_on()?;
            let part = &data[..(data.len() as u64).min(valid - *sent) as usize];
            *sent += part.len() as u64;
            progress.done.fetch_add(part.len() as u64, Ordering::Relaxed);
            sink(part)
        };
        if let Some(unit) = unit {
            self.unpack(disk, runs, unit, valid, &mut sent, &mut send)?;
        } else {
            for run in runs {
                let length = run.count * self.cluster;
                let mut at = 0;
                while at < length && sent < valid {
                    let size = (length - at).min(CHUNK);
                    match run.start {
                        Some(start) => send(&disk.read(self.place(start) + at, size as usize)?, &mut sent)?,
                        None => send(&vec![0; size as usize], &mut sent)?,
                    }
                    at += size;
                }
            }
        }
        let zeros = vec![0; CHUNK as usize];
        while sent < size {
            progress.go_on()?;
            let part = (size - sent).min(CHUNK);
            sink(&zeros[..part as usize])?;
            sent += part;
        }
        Ok(())
    }

    /// File nén của NTFS: mỗi khối hoặc để nguyên, hoặc toàn số 0, hoặc nén và có cụm trống ở đuôi.
    fn unpack(&self, disk: &Disk, runs: &[Run], unit: u64, valid: u64, sent: &mut u64, send: &mut dyn FnMut(&[u8], &mut u64) -> Result<()>) -> Result<()> {
        let mut clusters = runs.iter().flat_map(|r| (0..r.count).map(move |i| r.start.map(|s| s + i)));
        while *sent < valid {
            let block: Vec<Option<u64>> = clusters.by_ref().take(unit as usize).collect();
            if block.is_empty() {
                break;
            }
            let mut data = Vec::new();
            for cluster in block.iter().flatten() {
                data.extend(disk.read(self.place(*cluster), self.cluster as usize)?);
            }
            let whole = (unit * self.cluster) as usize;
            let packed = block.len() as u64 == unit && !data.is_empty() && data.len() < whole;
            if packed {
                data = lznt1::unpack(&data, whole);
            }
            data.resize(whole, 0);
            send(&data, sent)?;
        }
        Ok(())
    }

    /// Đọc phần đầu để xem trước.
    pub fn read(&self, disk: &Disk, found: &Found, limit: u64) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        self.stream(disk, found, limit, &Progress::default(), &mut |part| {
            data.extend_from_slice(part);
            Ok(())
        })?;
        Ok(data)
    }

    /// Ghi một file ra `folder`; trả về chỗ đã ghi.
    pub fn save(&self, disk: &Disk, found: &Found, folder: &Path, keep_folders: bool, progress: &Progress) -> Result<PathBuf> {
        let mut target = folder.to_owned();
        if keep_folders {
            target.extend(found.folder.split('/').filter(|p| !p.is_empty()).map(clean));
        }
        fs::create_dir_all(&target).with_context(|| target.display().to_string())?;
        let path = free_name(&target.join(clean(&found.name)));
        let result = (|| {
            let file = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
            let mut writer = BufWriter::new(file);
            self.stream(disk, found, u64::MAX, progress, &mut |part| Ok(writer.write_all(part)?))?;
            let file = writer.into_inner().map_err(|e| e.into_error())?;
            if let Some(time) = found.modified {
                let _ = file.set_modified(time);
            }
            Ok(())
        })();
        if let Err(error) = result {
            // File này do chính lần ghi dở này tạo ra.
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        Ok(path)
    }
}

/// Tên đọc từ đĩa hỏng có thể chứa bất cứ gì, nên không được dẫn ra ngoài thư mục đích.
fn clean(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).take(200).collect();
    let name = name.trim_end_matches(['.', ' ']);
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit();
    let plain = matches!(Path::new(name).components().next(), Some(Component::Normal(_)));
    if name.is_empty() || device || !plain { format!("_{name}") } else { name.to_owned() }
}

fn free_name(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let extension = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (1..).map(|n| if n == 1 { path.to_owned() } else { path.with_file_name(format!("{stem} ({n}){extension}")) }).find(|p| p.symlink_metadata().is_err()).unwrap_or_default()
}

fn u16_at(data: &[u8], at: usize) -> u16 {
    data.get(at..at + 2).map_or(0, |b| u16::from_le_bytes(b.try_into().unwrap()))
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()))
}

fn u64_at(data: &[u8], at: usize) -> u64 {
    data.get(at..at + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()))
}

fn utf16(data: &[u8]) -> String {
    let units: Vec<u16> = data.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    String::from_utf16_lossy(&units)
}

/// Ngày giờ kiểu DOS, theo giờ máy.
fn dos_time(date: u16, time: u16) -> Option<SystemTime> {
    if date == 0 {
        return None;
    }
    fc_tools::system::from_local_time([1980 + (date >> 9), date >> 5 & 15, date & 31, time >> 11, time >> 5 & 63, (time & 31) * 2])
}
