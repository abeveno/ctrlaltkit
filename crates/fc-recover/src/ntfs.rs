//! Danh mục của NTFS (MFT). Xoá file chỉ bỏ dấu "đang dùng", nên tên, thư mục và chỗ nằm của dữ liệu còn nguyên
//! tới khi mục đó được dùng lại.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;

use crate::{Data, Disk, Found, Progress, Run, Scan, State, state, u16_at, u32_at, u64_at, utf16};

/// Chỉ số trong MFT là 48 bit thấp, số lần dùng lại là 16 bit cao.
const INDEX: u64 = (1 << 48) - 1;
const ROOT: u64 = 5;
const BITMAP: u64 = 6;

struct Name {
    parent: u64,
    text: String,
}

struct Stream {
    name: String,
    /// Cụm đầu tiên của phần này trong file.
    first: u64,
    size: u64,
    valid: u64,
    unit: Option<u64>,
    encrypted: bool,
    data: Content,
}

enum Content {
    Inline(Vec<u8>),
    Runs(Vec<Run>),
}

#[derive(Default)]
struct Record {
    index: u64,
    sequence: u16,
    used: bool,
    folder: bool,
    /// Mục phụ của một file có quá nhiều mảnh: trỏ về mục chính.
    base: u64,
    modified: Option<SystemTime>,
    name: Option<Name>,
    streams: Vec<Stream>,
    /// Danh sách các mục phụ, chỉ cần cho chính MFT.
    parts: Vec<(u64, u64)>,
}

struct Folder {
    parent: u64,
    sequence: u16,
    used: bool,
    name: String,
}

fn file_time(ticks: u64) -> Option<SystemTime> {
    // Từ năm 1601 tới 1970, đơn vị 100 nano giây.
    let ticks = ticks.checked_sub(116_444_736_000_000_000)?;
    UNIX_EPOCH.checked_add(Duration::new(ticks / 10_000_000, (ticks % 10_000_000) as u32 * 100))
}

fn runs(mut data: &[u8]) -> Vec<Run> {
    let mut list = Vec::new();
    let mut place = 0i64;
    while let Some((&head, rest)) = data.split_first() {
        let (lengths, offsets) = ((head & 15) as usize, (head >> 4) as usize);
        if head == 0 || lengths == 0 || lengths > 8 || offsets > 8 || rest.len() < lengths + offsets {
            break;
        }
        let number = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |n, b| n << 8 | *b as u64);
        let count = number(&rest[..lengths]);
        let start = (offsets > 0).then(|| {
            let shift = 64 - 8 * offsets as u32;
            place = place.wrapping_add(((number(&rest[lengths..lengths + offsets]) << shift) as i64) >> shift);
            place as u64
        });
        // Đĩa 2^40 cụm là quá đủ; số lớn hơn là dữ liệu hỏng.
        if count == 0 || count > 1 << 40 || start.is_some_and(|s| s > 1 << 40) {
            break;
        }
        list.push(Run { start, count });
        data = &rest[lengths + offsets..];
    }
    list
}

/// Hai byte cuối mỗi 512 byte được thay bằng dấu kiểm tra; trả lại chỗ cũ.
fn repair(record: &mut [u8]) -> bool {
    let (at, count) = (u16_at(record, 4) as usize, u16_at(record, 6) as usize);
    if count == 0 || at + count * 2 > record.len() || (count - 1) * 512 > record.len() {
        return false;
    }
    let mark = [record[at], record[at + 1]];
    for sector in 1..count {
        let end = sector * 512;
        if record[end - 2..end] != mark {
            return false;
        }
        let original = [record[at + sector * 2], record[at + sector * 2 + 1]];
        record[end - 2..end].copy_from_slice(&original);
    }
    true
}

fn parse(mut data: Vec<u8>, index: u64, cluster: u64) -> Option<Record> {
    if !data.starts_with(b"FILE") || !repair(&mut data) {
        return None;
    }
    let flags = u16_at(&data, 0x16);
    let mut record = Record { index, sequence: u16_at(&data, 0x10), used: flags & 1 != 0, folder: flags & 2 != 0, base: u64_at(&data, 0x20), ..Record::default() };
    let mut at = u16_at(&data, 0x14) as usize;
    let mut best = 9;
    while at + 16 <= data.len() {
        let (kind, length) = (u32_at(&data, at), u32_at(&data, at + 4) as usize);
        if kind == u32::MAX || length < 16 || at + length > data.len() {
            break;
        }
        let attribute = &data[at..at + length];
        at += length;
        let inline = attribute[8] == 0;
        let value = if inline {
            let (size, place) = (u32_at(attribute, 0x10) as usize, u16_at(attribute, 0x14) as usize);
            match attribute.get(place..place + size) {
                Some(value) => value,
                None => continue,
            }
        } else {
            &[]
        };
        match kind {
            0x10 => record.modified = file_time(u64_at(value, 8)),
            0x20 if inline => record.parts = parts(value),
            0x30 if value.len() >= 0x42 => {
                // Tên kiểu DOS 8.3 chỉ dùng khi không có tên nào khác.
                let (space, length) = (value[0x41], value[0x40] as usize * 2);
                let rank = if space == 2 { 1 } else { 0 };
                if let Some(text) = value.get(0x42..0x42 + length).filter(|_| rank < best) {
                    best = rank;
                    record.name = Some(Name { parent: u64_at(value, 0), text: utf16(text) });
                }
            }
            0x80 => {
                let name = attribute.get(u16_at(attribute, 0xa) as usize..).and_then(|n| n.get(..attribute[9] as usize * 2)).map(utf16).unwrap_or_default();
                let flags = u16_at(attribute, 0xc);
                let encrypted = flags & 0x4000 != 0;
                if inline {
                    record.streams.push(Stream { name, first: 0, size: value.len() as u64, valid: value.len() as u64, unit: None, encrypted, data: Content::Inline(value.to_vec()) });
                } else {
                    let list = attribute.get(u16_at(attribute, 0x20) as usize..).unwrap_or_default();
                    let power = u16_at(attribute, 0x22);
                    let unit = (flags & 0xff != 0 && (1..=8).contains(&power) && cluster <= 4096).then(|| 1 << power);
                    record.streams.push(Stream { name, first: u64_at(attribute, 0x10), size: u64_at(attribute, 0x30), valid: u64_at(attribute, 0x38), unit, encrypted, data: Content::Runs(runs(list)) });
                }
            }
            _ => {}
        }
    }
    Some(record)
}

/// Các mục phụ giữ phần dữ liệu của file: (cụm đầu tiên, chỉ số trong MFT).
fn parts(mut list: &[u8]) -> Vec<(u64, u64)> {
    let mut parts = Vec::new();
    while list.len() >= 26 {
        let length = u16_at(list, 4) as usize;
        if u32_at(list, 0) == 0x80 && list[6] == 0 {
            parts.push((u64_at(list, 8), u64_at(list, 0x10) & INDEX));
        }
        if length < 26 || length > list.len() {
            break;
        }
        list = &list[length..];
    }
    parts
}

/// Đọc dữ liệu nằm theo các đoạn cụm.
fn read_runs(disk: &Disk, runs: &[Run], cluster: u64, offset: u64, length: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(length);
    let mut before = 0;
    for run in runs {
        let size = run.count * cluster;
        let at = offset + out.len() as u64;
        if out.len() >= length {
            break;
        }
        if at >= before && at - before < size {
            let inside = at - before;
            let take = ((size - inside) as usize).min(length - out.len());
            match run.start {
                Some(start) => out.extend(disk.read(start * cluster + inside, take)?),
                None => out.resize(out.len() + take, 0),
            }
        }
        before = before.saturating_add(size);
    }
    out.resize(length, 0);
    Ok(out)
}

pub fn scan(disk: &Disk, boot: &[u8], progress: &Progress) -> Result<Scan> {
    let damaged = || tr("The boot sector of this drive is damaged. Use the deep scan.", "Phần đầu của ổ này bị hỏng. Hãy dùng quét sâu.");
    let sector = u16_at(boot, 11) as u64;
    // Số lớn hơn 128 là số mũ âm.
    let per = if boot[13] > 128 { 1u64.checked_shl(256 - boot[13] as u32).unwrap_or(0) } else { boot[13] as u64 };
    let cluster = sector * per;
    let size = boot[0x40] as i8;
    let record = if size < 0 { 1u64.checked_shl(-(size as i32) as u32).unwrap_or(0) } else { size as u64 * cluster };
    if !(256..=4096).contains(&sector) || cluster == 0 || !cluster.is_power_of_two() || cluster > 2 << 20 || !(512..=65536).contains(&record) {
        bail!(damaged());
    }
    let start = u64_at(boot, 0x30).checked_mul(cluster).filter(|s| *s < disk.size).context(damaged())?;
    let first = parse(disk.read(start, record as usize)?, 0, cluster).context(damaged())?;
    let stream = |record: &Record| record.streams.iter().find(|s| s.name.is_empty()).map(|s| (s.size, match &s.data {
        Content::Runs(runs) => runs.clone(),
        Content::Inline(_) => Vec::new(),
    }));
    let (length, mut table) = stream(&first).context(damaged())?;
    // MFT bị phân mảnh nhiều: phần sau của danh sách nằm trong các mục phụ, đọc được nhờ phần trước.
    for (_, index) in first.parts.iter().filter(|(vcn, index)| *vcn > 0 && *index != 0) {
        progress.go_on()?;
        // MFT thật không bao giờ vỡ thành nhiều mảnh như vậy.
        if table.len() > 1 << 20 {
            break;
        }
        let data = read_runs(disk, &table, cluster, index.saturating_mul(record), record as usize)?;
        if let Some((_, more)) = parse(data, *index, cluster).as_ref().and_then(stream) {
            table.extend(more);
        }
    }
    let total = length.min(disk.size) / record;
    let bitmap = parse(read_runs(disk, &table, cluster, BITMAP * record, record as usize)?, BITMAP, cluster);
    let bitmap = match bitmap.as_ref().and_then(stream) {
        // Mỗi cụm một bit; con số lớn hơn là danh mục hỏng.
        Some((size, runs)) => read_runs(disk, &runs, cluster, 0, size.min(disk.size / cluster / 8 + 8) as usize)?,
        _ => Vec::new(),
    };
    let taken = |at: u64| bitmap.get((at / 8) as usize).is_some_and(|b| b >> (at % 8) & 1 == 1);

    let mut folders: HashMap<u64, Folder> = HashMap::new();
    let mut deleted: Vec<Record> = Vec::new();
    let mut extra: HashMap<u64, Vec<Record>> = HashMap::new();
    let step = (1 << 20) / record;
    let mut at = 0;
    while at < total {
        progress.step(at, total)?;
        let count = step.min(total - at);
        let block = read_runs(disk, &table, cluster, at * record, (count * record) as usize)?;
        for (n, data) in block.chunks_exact(record as usize).enumerate() {
            let index = at + n as u64;
            let Some(mut found) = parse(data.to_vec(), index, cluster) else { continue };
            if found.base != 0 {
                if !found.used {
                    extra.entry(found.base & INDEX).or_default().push(found);
                }
                continue;
            }
            if found.folder {
                if let Some(name) = found.name.take() {
                    folders.insert(index, Folder { parent: name.parent, sequence: found.sequence, used: found.used, name: name.text });
                }
            } else if !found.used && found.name.is_some() {
                deleted.push(found);
                progress.count.store(deleted.len() as u64, std::sync::atomic::Ordering::Relaxed);
            }
        }
        at += count;
    }
    progress.step(total, total)?;

    // File trong thùng rác mang tên $R…; tên thật nằm trong file $I… cùng đuôi.
    let mut originals: HashMap<(u64, String), String> = HashMap::new();
    for record in &deleted {
        let (Some(name), Some(Content::Inline(data))) = (&record.name, record.streams.first().map(|s| &s.data)) else { continue };
        if let (Some(key), Some(path)) = (name.text.strip_prefix("$I"), original(data)) {
            originals.insert((name.parent & INDEX, key.to_owned()), path);
        }
    }
    let original = |parent: u64, name: &str| originals.get(&(parent & INDEX, name.strip_prefix("$R")?.to_owned())).cloned();
    // Đường dẫn của thư mục, hoặc "?" ở chỗ thư mục cha đã bị thay bằng thứ khác.
    let path = |mut reference: u64| -> String {
        let mut parts: Vec<String> = Vec::new();
        for _ in 0..128 {
            let index = reference & INDEX;
            if index == ROOT {
                break;
            }
            let wanted = (reference >> 48) as u16;
            let same = |f: &&Folder| f.sequence == wanted || !f.used && f.sequence == wanted.wrapping_add(1);
            let Some(folder) = folders.get(&index).filter(same) else {
                parts.push("?".into());
                break;
            };
            if let Some(whole) = original(folder.parent, &folder.name) {
                parts.push(whole);
                break;
            }
            parts.push(folder.name.clone());
            reference = folder.parent;
        }
        parts.reverse();
        parts.join("/")
    };

    let mut found = Vec::new();
    for mut record in deleted {
        progress.go_on()?;
        let Some(name) = record.name.take() else { continue };
        if let Some(more) = extra.remove(&record.index) {
            for part in more {
                let sequence = (part.base >> 48) as u16;
                if record.sequence == sequence || record.sequence == sequence.wrapping_add(1) {
                    record.streams.extend(part.streams);
                }
            }
        }
        record.streams.sort_by(|a, b| a.name.cmp(&b.name).then(a.first.cmp(&b.first)));
        let (mut folder, mut title) = (path(name.parent), name.text.clone());
        if let Some(whole) = original(name.parent, &name.text) {
            let (before, last) = whole.rsplit_once('/').unwrap_or(("", &whole));
            (folder, title) = (before.to_owned(), last.to_owned());
        } else if name.text.starts_with("$I") && folder.to_ascii_lowercase().starts_with("$recycle.bin") {
            continue;
        }
        let mut streams = record.streams.into_iter().peekable();
        while let Some(stream) = streams.next() {
            let mut size = stream.size;
            let mut missing = stream.first > 0;
            let (data, mut state) = match stream.data {
                Content::Inline(data) => (Data::Inline(data), State::Good),
                Content::Runs(mut list) => {
                    while let Some(next) = streams.next_if(|n| n.name == stream.name) {
                        let have: u64 = list.iter().map(|r| r.count).sum();
                        match next.data {
                            Content::Runs(more) if next.first == have => list.extend(more),
                            _ => missing = true,
                        }
                    }
                    let state = state(&list, bitmap.len() as u64 * 8, taken);
                    missing |= list.iter().map(|r| r.count).sum::<u64>().saturating_mul(cluster) < size;
                    (Data::Runs { runs: list, valid: stream.valid.min(size), unit: stream.unit }, state)
                }
            };
            if missing && matches!(state, State::Good) {
                state = State::Partly(50);
            }
            if stream.encrypted {
                state = State::Encrypted;
            }
            // Dấu "tải từ Internet" của Windows không phải thứ cần cứu.
            if size == 0 || size > disk.size.saturating_mul(64) || stream.name == "Zone.Identifier" {
                continue;
            }
            if let Data::Inline(data) = &data {
                size = data.len() as u64;
            }
            let name = if stream.name.is_empty() { title.clone() } else { format!("{title}_{}", stream.name) };
            found.push(Found { name, folder: folder.clone(), size, modified: record.modified, state, guess: false, data });
        }
    }
    Ok(Scan { system: "NTFS", found, cluster, base: 0 })
}

/// Đường dẫn gốc trong file $I của thùng rác, bỏ chữ cái ổ đĩa.
fn original(data: &[u8]) -> Option<String> {
    let path = match u64_at(data, 0) {
        1 => utf16(data.get(24..)?),
        2 => utf16(data.get(28..28 + u32_at(data, 24) as usize * 2)?),
        _ => return None,
    };
    let path = path.split('\0').next()?.replace('\\', "/");
    let path = path.split_once(":/").map_or(path.as_str(), |(_, p)| p).trim_matches('/');
    (!path.is_empty()).then(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_go_back_and_skip_holes() {
        let list = runs(&[0x21, 0x18, 0x34, 0x56, 0x11, 0x05, 0xf0, 0x01, 0x03, 0x00, 0xff]);
        assert_eq!(list, [Run { start: Some(0x5634), count: 0x18 }, Run { start: Some(0x5624), count: 5 }, Run { start: None, count: 3 }]);
        assert!(runs(&[0x88, 1, 2]).is_empty() && runs(&[0x0f]).is_empty());
    }

    #[test]
    fn the_recycle_bin_tells_the_old_name() {
        let mut data = 2u64.to_le_bytes().to_vec();
        data.extend([0; 16]);
        let path = "D:\\Ảnh\\hè.jpg\0";
        data.extend((path.encode_utf16().count() as u32).to_le_bytes());
        data.extend(path.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(original(&data).unwrap(), "Ảnh/hè.jpg");
        assert_eq!(original(&[9; 40]), None);
    }
}
