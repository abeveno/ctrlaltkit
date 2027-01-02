//! exFAT, hệ thống file của thẻ nhớ và USB từ 64 GB. Xoá file chỉ tắt một bit ở mỗi mục, tên và chỗ nằm còn nguyên.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Result, bail};
use fc_model::lang::tr;

use crate::{CHUNK, Data, Disk, Found, MOST_RUNS, Progress, Run, Scan, dos_time, state, u16_at, u32_at, u64_at, utf16};

struct Layout<'a> {
    disk: &'a Disk,
    progress: &'a Progress,
    /// Còn được giữ chừng này mảnh.
    spare: Cell<usize>,
    table: u64,
    heap: u64,
    clusters: u64,
    cluster: u64,
}

impl Layout<'_> {
    fn place(&self, at: u64) -> u64 {
        self.heap + (at - 2) * self.cluster
    }

    fn inside(&self, at: u64) -> bool {
        at >= 2 && at < self.clusters + 2
    }

    /// Các cụm của file: liền nhau nếu có cờ, không thì theo bảng. Xoá file không xoá bảng này.
    fn runs(&self, start: u64, count: u64, solid: bool) -> Result<(Vec<Run>, bool)> {
        if solid || count <= 1 {
            return Ok((vec![Run { start: Some(start), count }], true));
        }
        let mut runs: Vec<Run> = Vec::new();
        let (mut at, mut have) = (start, 0);
        // Đĩa hỏng có thể nối chuỗi thành vòng: thỉnh thoảng nhớ một cụm, gặp lại nó là đang đi vòng.
        let (mut mark, mut turn) = (0, 1);
        let (mut block, mut from) = (Vec::new(), u64::MAX);
        while self.inside(at) && have < count && at != mark && runs.len() < self.spare.get() {
            have += 1;
            if have == turn {
                (mark, turn) = (at, turn * 2);
            }
            match runs.last_mut() {
                Some(run) if run.start.is_some_and(|s| s + run.count == at) => run.count += 1,
                _ => runs.push(Run { start: Some(at), count: 1 }),
            }
            if at / 16384 != from {
                self.progress.go_on()?;
                from = at / 16384;
                block = self.disk.read(self.table + from * 65536, 65536)?;
            }
            at = u32_at(&block, (at % 16384) as usize * 4) as u64;
        }
        if have == count {
            self.spare.set(self.spare.get().saturating_sub(runs.len()));
            return Ok((runs, true));
        }
        // Bảng đã bị dùng lại: đoán là liền nhau.
        Ok((vec![Run { start: Some(start), count }], false))
    }

    fn read(&self, runs: &[Run], most: u64) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        for run in runs {
            let length = (run.count * self.cluster).min(most - data.len() as u64);
            let mut at = 0;
            while at < length {
                self.progress.go_on()?;
                let size = (length - at).min(CHUNK);
                data.extend(self.disk.read(self.place(run.start.unwrap_or(2)) + at, size as usize)?);
                at += size;
            }
        }
        Ok(data)
    }
}

/// Danh mục thư mục của exFAT không quá 256 MB.
const LARGEST_FOLDER: u64 = 256 << 20;

pub fn scan(disk: &Disk, boot: &[u8], progress: &Progress) -> Result<Scan> {
    let damaged = || tr("The boot sector of this drive is damaged. Use the deep scan.", "Phần đầu của ổ này bị hỏng. Hãy dùng quét sâu.");
    let (sector, per) = (boot[108] as u32, boot[109] as u32);
    if !(9..=12).contains(&sector) || sector + per > 25 {
        bail!(damaged());
    }
    let mut layout = Layout { disk, progress, spare: Cell::new(MOST_RUNS), table: (u32_at(boot, 80) as u64) << sector, heap: (u32_at(boot, 88) as u64) << sector, clusters: u32_at(boot, 92) as u64, cluster: 1 << (sector + per) };
    // Số cụm khai nhiều hơn đĩa thật thì chỉ tính phần có thật.
    layout.clusters = layout.clusters.min(disk.size.saturating_sub(layout.heap) / layout.cluster);
    let root = u32_at(boot, 96) as u64;
    if !layout.inside(root) || layout.heap == 0 {
        bail!(damaged());
    }
    // Thư mục gốc không ghi cỡ, chỉ có chuỗi trong bảng.
    let mut first = Vec::new();
    let mut at = root;
    let mut passed = HashSet::new();
    while layout.inside(at) && (first.len() as u64) < LARGEST_FOLDER && passed.insert(at) {
        progress.go_on()?;
        first.extend(disk.read(layout.place(at), layout.cluster as usize)?);
        at = u32_at(&disk.read(layout.table + at * 4, 4)?, 0) as u64;
    }
    let bitmap = match first.chunks_exact(32).find(|e| e[0] == 0x81) {
        Some(entry) => {
            let size = u64_at(entry, 24).min(layout.clusters.div_ceil(8));
            let start = u32_at(entry, 20) as u64;
            if layout.inside(start) { layout.read(&[Run { start: Some(start), count: size.div_ceil(layout.cluster) }], size)? } else { Vec::new() }
        }
        None => Vec::new(),
    };
    let taken = |at: u64| at >= 2 && bitmap.get(((at - 2) / 8) as usize).is_some_and(|b| b >> ((at - 2) % 8) & 1 == 1);
    let used = bitmap.iter().map(|b| b.count_ones() as u64).sum::<u64>().max(1);

    let mut found = Vec::new();
    let mut seen = HashSet::from([root]);
    // Nội dung thư mục chỉ đọc khi tới lượt, để không giữ hết trong bộ nhớ.
    let mut waiting: Vec<(Vec<Run>, u64, String, bool)> = Vec::new();
    let mut next = Some((first, String::new(), false));
    let mut read = 0;
    while let Some((content, path, gone)) = next.take() {
        read += content.len() as u64 / layout.cluster;
        progress.step(read.min(used), used)?;
        let entries: Vec<&[u8]> = content.chunks_exact(32).collect();
        let mut n = 0;
        while n < entries.len() {
            let entry = entries[n];
            n += 1;
            progress.go_on()?;
            if entry[0] == 0 {
                break;
            }
            // 0x85 là file, 0x05 là file đã xoá; các mục phụ theo sau cũng bỏ bit 7.
            if entry[0] & 0x7f != 0x05 {
                continue;
            }
            let live = entry[0] & 0x80;
            let Some(stream) = entries.get(n).filter(|e| e[0] == live | 0x40) else { continue };
            let mut name = String::new();
            for part in entries[n + 1..].iter().take((entry[1] as usize).saturating_sub(1).min(17)).take_while(|e| e[0] == live | 0x41) {
                name += &utf16(&part[2..32]);
            }
            let name: String = name.chars().take(stream[3] as usize).collect();
            let (start, size) = (u32_at(stream, 20) as u64, u64_at(stream, 24));
            if name.is_empty() || !layout.inside(start) || size == 0 || size > disk.size.max(layout.clusters * layout.cluster) {
                continue;
            }
            let lost = gone || live == 0;
            let (runs, sure) = layout.runs(start, size.div_ceil(layout.cluster), stream[1] & 2 != 0)?;
            if entry[4] & 0x10 != 0 {
                if (!lost || !taken(start)) && size <= LARGEST_FOLDER && seen.insert(start) {
                    let folder = if path.is_empty() { name } else { format!("{path}/{name}") };
                    waiting.push((runs, size, folder, lost));
                }
                continue;
            }
            if !lost {
                continue;
            }
            let mut modified = dos_time(u16_at(entry, 14), u16_at(entry, 12));
            if entry[23] & 0x80 != 0 {
                // Giờ trên đĩa là giờ máy lúc ghi, kèm độ lệch với UTC theo từng 15 phút.
                let offset = ((entry[23] << 1) as i8 >> 1) as i64 * 900;
                modified = universal(u16_at(entry, 14), u16_at(entry, 12)).and_then(|s| u64::try_from(s - offset).ok()).map(|s| std::time::UNIX_EPOCH + Duration::from_secs(s));
            }
            found.push(Found { name, folder: path.clone(), size, modified, state: state(&runs, bitmap.len() as u64 * 8 + 2, taken), guess: !sure, data: Data::Runs { runs, valid: u64_at(stream, 8).min(size), unit: None } });
            progress.count.store(found.len() as u64, Ordering::Relaxed);
        }
        next = match waiting.pop() {
            Some((runs, size, path, gone)) => Some((layout.read(&runs, size)?, path, gone)),
            None => None,
        };
    }
    progress.step(used, used)?;
    Ok(Scan { system: "exFAT", found, cluster: layout.cluster, base: layout.heap as i64 - 2 * layout.cluster as i64 })
}

/// Số giây từ 1970, coi ngày giờ DOS là giờ UTC.
fn universal(date: u16, time: u16) -> Option<i64> {
    let (year, month, day) = (1980 + (date >> 9) as i64, (date >> 5 & 15) as i64, (date & 31) as i64);
    if !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    Some(days * 86400 + (time >> 11) as i64 * 3600 + (time >> 5 & 63) as i64 * 60 + (time & 31) as i64 * 2)
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_count_from_1970() {
        // 29 tháng 2 năm 2024, 12:30:10.
        assert_eq!(super::universal(44 << 9 | 2 << 5 | 29, 12 << 11 | 30 << 5 | 5), Some(1_709_209_810));
    }
}
