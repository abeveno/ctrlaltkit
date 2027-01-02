//! FAT12, FAT16 và FAT32. Xoá file làm mất chữ đầu của tên ngắn và chuỗi cụm, nên dữ liệu được đoán là nằm liền
//! nhau trên các cụm còn trống.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use anyhow::{Result, bail};
use fc_model::lang::tr;

use crate::{Data, Disk, Found, MOST_RUNS, Progress, Run, Scan, State, content, dos_time, u16_at, u32_at, utf16};

pub fn is_fat(boot: &[u8]) -> bool {
    let (sector, per) = (u16_at(boot, 11), boot[13]);
    boot[510..512] == [0x55, 0xaa] && matches!(sector, 512 | 1024 | 2048 | 4096) && per.is_power_of_two() && matches!(boot[16], 1 | 2) && u16_at(boot, 14) > 0
}

/// Mỗi mục thư mục: tên dài, rồi tên ngắn, ngày giờ, cụm đầu, cỡ.
struct Entry {
    name: String,
    deleted: bool,
    folder: bool,
    start: u64,
    /// Windows xoá nửa trên của số cụm khi xoá file trên FAT32.
    start_lost: bool,
    size: u64,
    date: u16,
    time: u16,
}

struct Table {
    next: Vec<u32>,
    end: u32,
}

impl Table {
    fn taken(&self, cluster: u64) -> bool {
        self.next.get(cluster as usize).is_none_or(|n| *n != 0)
    }

    fn chain(&self, start: u64, cluster: u64) -> Vec<u64> {
        let (mut list, mut at, mut seen) = (Vec::new(), start, HashSet::new());
        // Danh mục của một thư mục không bao giờ quá 65536 mục 32 byte, nên chuỗi dài hơn hay đi vòng là hỏng.
        while at >= 2 && at < self.next.len() as u64 && (list.len() as u64) * cluster < 65536 * 32 && seen.insert(at) {
            list.push(at);
            at = self.next[at as usize] as u64;
            if at >= self.end as u64 {
                break;
            }
        }
        list
    }
}

fn entries(data: &[u8], wide: bool) -> Vec<Entry> {
    let mut list = Vec::new();
    let mut long: Vec<(u8, String)> = Vec::new();
    for entry in data.chunks_exact(32) {
        if entry[0] == 0 {
            break;
        }
        let attributes = entry[11];
        if attributes & 0x3f == 0x0f {
            let text: Vec<u8> = [&entry[1..11], &entry[14..26], &entry[28..32]].concat();
            let text = utf16(&text);
            // Đổi mã kiểm tra là sang file khác.
            if long.last().is_some_and(|l| l.0 != entry[13]) {
                long.clear();
            }
            long.push((entry[13], text.split(['\0', '\u{ffff}']).next().unwrap_or_default().to_owned()));
            continue;
        }
        let pieces = std::mem::take(&mut long);
        let deleted = entry[0] == 0xe5;
        if attributes & 8 != 0 || entry[0] == b'.' {
            continue;
        }
        let name: String = if pieces.is_empty() {
            let part = |bytes: &[u8]| bytes.iter().map(|b| if b.is_ascii_graphic() { *b as char } else if *b == b' ' { ' ' } else { '_' }).collect::<String>().trim_end().to_owned();
            let (mut stem, mut extension) = (part(&entry[..8]), part(&entry[8..11]));
            if deleted {
                stem.replace_range(..stem.chars().next().map_or(0, char::len_utf8), "_");
            }
            // Cờ của Windows NT: tên hay đuôi viết thường.
            if entry[12] & 8 != 0 {
                stem = stem.to_ascii_lowercase();
            }
            if entry[12] & 16 != 0 {
                extension = extension.to_ascii_lowercase();
            }
            if extension.is_empty() { stem } else { format!("{stem}.{extension}") }
        } else {
            pieces.into_iter().rev().map(|p| p.1).collect()
        };
        let high = if wide { u16_at(entry, 20) as u64 } else { 0 };
        list.push(Entry {
            name,
            deleted,
            folder: attributes & 0x10 != 0,
            start: high << 16 | u16_at(entry, 26) as u64,
            start_lost: wide && deleted && high == 0,
            size: u32_at(entry, 28) as u64,
            date: u16_at(entry, 24),
            time: u16_at(entry, 22),
        });
    }
    list
}

pub fn scan(disk: &Disk, boot: &[u8], progress: &Progress) -> Result<Scan> {
    let sector = u16_at(boot, 11) as u64;
    let cluster = sector * boot[13] as u64;
    let (reserved, tables, root_entries) = (u16_at(boot, 14) as u64, boot[16] as u64, u16_at(boot, 17) as u64);
    let size = match u16_at(boot, 22) {
        0 => u32_at(boot, 36) as u64,
        size => size as u64,
    };
    let sectors = match u16_at(boot, 19) {
        0 => u32_at(boot, 32) as u64,
        sectors => sectors as u64,
    };
    let root = reserved + tables * size;
    let data = root + (root_entries * 32).div_ceil(sector);
    if size == 0 || sectors <= data {
        bail!(tr("The boot sector of this drive is damaged. Use the deep scan.", "Phần đầu của ổ này bị hỏng. Hãy dùng quét sâu."));
    }
    let clusters = (sectors - data) / boot[13] as u64;
    let (system, bits) = match clusters {
        0..4085 => ("FAT12", 12),
        4085..65525 => ("FAT16", 16),
        _ => ("FAT32", 32),
    };
    // Cụm đầu tiên mang số 2.
    let base = (data * sector) as i64 - 2 * cluster as i64;
    // Số cụm khai nhiều hơn đĩa thật thì chỉ lấy phần có thật, kẻo hết bộ nhớ.
    let clusters = clusters.min((disk.size / sector).saturating_sub(data) / boot[13] as u64);
    let count = (clusters + 2) as usize;
    let raw = disk.read(reserved * sector, (size * sector).min((clusters + 2) * bits / 8 + 8) as usize)?;
    let next = match bits {
        12 => (0..count).map(|n| (u16_at(&raw, n * 3 / 2) >> (n % 2 * 4) & 0xfff) as u32).collect(),
        16 => (0..count).map(|n| u16_at(&raw, n * 2) as u32).collect(),
        _ => (0..count).map(|n| u32_at(&raw, n * 4) & 0x0fff_ffff).collect(),
    };
    drop(raw);
    let table = Table { next, end: match bits { 12 => 0xff7, 16 => 0xfff7, _ => 0x0fff_fff7 } };
    let place = |at: u64| data * sector + (at - 2) * cluster;
    let wide = bits == 32;

    let mut found = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let first = if wide {
        let start = u32_at(boot, 44) as u64;
        seen.insert(start);
        read_all(disk, &table.chain(start, cluster), &place, cluster)?
    } else {
        disk.read(root * sector, (root_entries * 32) as usize)?
    };
    // Thư mục chờ đọc: cụm đầu, đường dẫn, đã bị xoá. Nội dung chỉ đọc khi tới lượt, để không giữ hết trong bộ nhớ.
    let mut waiting: Vec<(u64, String, bool)> = Vec::new();
    let mut next = Some((first, String::new(), false, 0u64));
    let mut spare = MOST_RUNS;
    let used = table.next.iter().filter(|n| **n != 0).count() as u64;
    let mut read = 0;
    while let Some((content, path, gone, near)) = next.take() {
        read += content.len() as u64 / cluster;
        progress.step(read.min(used), used.max(1))?;
        for mut entry in entries(&content, wide) {
            progress.go_on()?;
            let lost = gone || entry.deleted;
            let inside = |at: u64| at >= 2 && at < table.next.len() as u64;
            let folder = if path.is_empty() { entry.name.clone() } else { format!("{path}/{}", entry.name) };
            if entry.folder {
                if !lost {
                    if inside(entry.start) && seen.insert(entry.start) {
                        waiting.push((entry.start, folder, false));
                    }
                    continue;
                }
                // Mục "." của thư mục ghi lại số cụm của chính nó, nên tìm lại được nửa trên và biết chắc là đúng.
                let highs = if entry.start_lost { 0..=(table.next.len() as u64 >> 16) } else { 0..=0 };
                let start = highs.map(|high| entry.start | high << 16).find(|at| inside(*at) && !table.taken(*at) && disk.read(place(*at), 32).is_ok_and(|d| is_folder(&d, *at)));
                if let Some(start) = start.filter(|s| seen.insert(*s)) {
                    waiting.push((start, folder, true));
                }
                continue;
            }
            if !lost || entry.size == 0 || !inside(entry.start) {
                continue;
            }
            if entry.start_lost && table.next.len() > 65536 {
                entry.start = guess(disk, &table, &entry, near, &place);
            }
            let (runs, state) = spread(&table, entry.start, entry.size.div_ceil(cluster), spare);
            spare = spare.saturating_sub(runs.len());
            found.push(Found {
                name: entry.name,
                folder: path.clone(),
                size: entry.size,
                modified: dos_time(entry.date, entry.time),
                state,
                guess: true,
                data: Data::Runs { runs, valid: entry.size, unit: None },
            });
            progress.count.store(found.len() as u64, Ordering::Relaxed);
        }
        next = match waiting.pop() {
            Some((start, path, true)) => Some((read_gone(disk, &table, start, &place, cluster)?, path, true, start >> 16)),
            Some((start, path, false)) => Some((read_all(disk, &table.chain(start, cluster), &place, cluster)?, path, false, start >> 16)),
            None => None,
        };
    }
    progress.step(used.max(1), used.max(1))?;
    Ok(Scan { system, found, cluster, base })
}

fn is_folder(data: &[u8], at: u64) -> bool {
    data.starts_with(b".          ") && data[11] & 0x10 != 0 && (u16_at(data, 20) as u64) << 16 | u16_at(data, 26) as u64 == at
}

fn read_all(disk: &Disk, chain: &[u64], place: &impl Fn(u64) -> u64, cluster: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    for at in chain {
        data.extend(disk.read(place(*at), cluster as usize)?);
    }
    Ok(data)
}

/// Thư mục đã xoá: đọc tiếp các cụm trống liền sau cho tới khi hết danh mục.
fn read_gone(disk: &Disk, table: &Table, start: u64, place: &impl Fn(u64) -> u64, cluster: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    for at in (start..table.next.len() as u64).filter(|at| !table.taken(*at)).take(1024.min(65536 * 32 / cluster as usize + 1)) {
        let part = disk.read(place(at), cluster as usize)?;
        // Cụm sau phải vẫn là danh mục: thuộc tính hợp lệ và không mở đầu một thư mục khác.
        let listing = part.chunks_exact(32).take_while(|e| e[0] != 0).all(|e| e[11] & 0xc0 == 0 && (e[11] & 0x3f == 0x0f || e[12] & 0xe7 == 0));
        if at != start && (!listing || part[0] == 0 || part[0] == b'.') {
            break;
        }
        let over = part.chunks_exact(32).any(|e| e[0] == 0);
        data.extend(part);
        if over {
            break;
        }
    }
    Ok(data)
}

/// Thử các nửa trên có thể có: ưu tiên chỗ có nội dung hợp với đuôi file, rồi chỗ gần thư mục.
fn guess(disk: &Disk, table: &Table, entry: &Entry, near: u64, place: &impl Fn(u64) -> u64) -> u64 {
    let most = table.next.len() as u64 >> 16;
    let extension = entry.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let mut highs: Vec<u64> = (0..=most).collect();
    highs.sort_by_key(|h| h.abs_diff(near));
    let free: Vec<u64> = highs.into_iter().map(|h| entry.start | h << 16).filter(|at| *at < table.next.len() as u64 && !table.taken(*at)).collect();
    let fits = free.iter().copied().take(4096).find(|at| disk.read(place(*at), 512).is_ok_and(|d| content::fits(&extension, &d) == Some(true)));
    fits.or_else(|| free.first().copied()).unwrap_or(entry.start)
}

/// Các cụm còn trống từ chỗ bắt đầu. Cụm đang dùng ở giữa là của file khác nên được nhảy qua.
/// `most`: nhiều mảnh hơn nữa thì thôi, kẻo đĩa hỏng làm đầy bộ nhớ.
fn spread(table: &Table, start: u64, count: u64, most: usize) -> (Vec<Run>, State) {
    if table.taken(start) || most == 0 {
        return (vec![Run { start: Some(start), count }], State::Overwritten);
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut have = 0;
    for at in (start..table.next.len() as u64).filter(|at| !table.taken(*at)) {
        if have == count {
            break;
        }
        have += 1;
        let full = runs.len() >= most;
        match runs.last_mut() {
            Some(run) if run.start.is_some_and(|s| s + run.count == at) => run.count += 1,
            _ if full => {
                have -= 1;
                break;
            }
            _ => runs.push(Run { start: Some(at), count: 1 }),
        }
    }
    let state = if have == count { State::Good } else { State::Partly(((count - have) * 100 / count).clamp(1, 99) as u8) };
    (runs, state)
}
