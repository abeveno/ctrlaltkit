//! Bảng tra INDX của Kindle: danh sách mục có tên, mỗi mục mang vài thẻ, mỗi thẻ vài con số.

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;

use super::palm::Database;
use super::{NONE, u16_at, u32_at};
use crate::damaged;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub name: String,
    pub tags: BTreeMap<u8, Vec<u32>>,
}

impl Entry {
    pub fn get(&self, tag: u8, index: usize) -> Option<u32> {
        self.tags.get(&tag)?.get(index).copied()
    }
}

#[derive(Debug, Default)]
pub struct Index {
    pub entries: Vec<Entry>,
    texts: HashMap<u32, Vec<u8>>,
}

impl Index {
    pub fn text(&self, offset: u32) -> &[u8] {
        self.texts.get(&offset).map_or(&[], Vec::as_slice)
    }

    /// `record` là số thứ tự bản ghi đầu tiên của bảng, `NONE` nếu sách không có bảng này.
    pub fn read(database: &Database, base: usize, record: u32) -> Result<Index> {
        if record == NONE {
            return Ok(Index::default());
        }
        let first = base + record as usize;
        let head = database.get(first);
        if !head.starts_with(b"INDX") {
            return Err(damaged("INDX"));
        }
        let (count, texts) = (u32_at(head, 24) as usize, u32_at(head, 52) as usize);
        let tagx = head.get(u32_at(head, 4) as usize..).filter(|t| t.starts_with(b"TAGX")).ok_or_else(|| damaged("TAGX"))?;
        let (length, controls) = ((u32_at(tagx, 4) as usize).min(tagx.len()), u32_at(tagx, 8) as usize);
        let rules: Vec<[u8; 4]> = tagx[12.min(length)..length].chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
        let mut index = Index::default();
        for number in 1..=count.min(10_000) {
            let data = database.get(first + number);
            let (table, entries) = (u32_at(data, 20) as usize, u32_at(data, 24) as usize);
            let mut starts: Vec<usize> = (0..entries.min(data.len() / 2)).map(|i| u16_at(data, table + 4 + 2 * i)).collect();
            starts.push(table);
            for pair in starts.windows(2) {
                let Some(entry) = data.get(pair[0]..pair[1]).filter(|e| !e.is_empty()) else { continue };
                let size = usize::from(entry[0]).min(entry.len() - 1);
                let name = String::from_utf8_lossy(&entry[1..1 + size]).into_owned();
                // Các mục có thể chồng lên nhau; sách dày nhất cũng chỉ có vài chục nghìn.
                if index.entries.len() >= 1_000_000 {
                    return Err(damaged("INDX"));
                }
                index.entries.push(Entry { name, tags: read_tags(&entry[1 + size..], &rules, controls) });
            }
        }
        for number in 0..texts.min(1000) {
            let data = database.get(first + 1 + count + number);
            let mut position = 0;
            while position < data.len() {
                let start = position;
                let length = read_number(data, &mut position) as usize;
                if length > 0 {
                    index.texts.insert((number * 0x10000 + start) as u32, data[position.min(data.len())..(position + length).min(data.len())].to_vec());
                }
                position += length;
            }
        }
        Ok(index)
    }
}

/// Số có độ dài thay đổi: mỗi byte 7 bit, byte cuối bật bit cao.
fn read_number(data: &[u8], position: &mut usize) -> u32 {
    let mut value = 0u32;
    while let Some(byte) = data.get(*position).copied() {
        *position += 1;
        value = value << 7 | u32::from(byte & 0x7f);
        if byte & 0x80 != 0 {
            break;
        }
    }
    value
}

fn push_number(target: &mut Vec<u8>, value: u32) {
    let mut bytes = vec![(value & 0x7f) as u8 | 0x80];
    let mut rest = value >> 7;
    while rest > 0 {
        bytes.push((rest & 0x7f) as u8);
        rest >>= 7;
    }
    target.extend(bytes.iter().rev());
}

fn read_tags(data: &[u8], rules: &[[u8; 4]], controls: usize) -> BTreeMap<u8, Vec<u32>> {
    let mut position = controls;
    let mut control = 0;
    /// Thẻ, số nhóm (hoặc số byte), số giá trị mỗi nhóm.
    enum Amount {
        Groups(usize),
        Bytes(usize),
    }
    let mut wanted = Vec::new();
    for [tag, values, mask, end] in rules.iter().copied() {
        if end == 1 {
            control += 1;
            continue;
        }
        let bits = data.get(control).copied().unwrap_or(0) & mask;
        if bits == 0 || mask == 0 {
            continue;
        }
        let amount = if bits == mask && mask.count_ones() > 1 { Amount::Bytes(read_number(data, &mut position) as usize) } else { Amount::Groups(usize::from(bits >> mask.trailing_zeros())) };
        wanted.push((tag, amount, usize::from(values)));
    }
    let mut tags = BTreeMap::new();
    for (tag, amount, values) in wanted {
        let mut numbers = Vec::new();
        match amount {
            Amount::Groups(groups) => (0..groups * values).for_each(|_| numbers.push(read_number(data, &mut position))),
            Amount::Bytes(bytes) => {
                let end = (position + bytes).min(data.len());
                while position < end {
                    numbers.push(read_number(data, &mut position));
                }
            }
        }
        tags.insert(tag, numbers);
    }
    tags
}

// ---------------------------------------------------------------- Ghi

/// Kho chữ đi kèm bảng: mỗi chuỗi được gọi bằng vị trí của nó.
#[derive(Default)]
pub struct Texts {
    records: Vec<Vec<u8>>,
    known: HashMap<String, u32>,
}

impl Texts {
    pub fn add(&mut self, text: &str) -> u32 {
        if let Some(offset) = self.known.get(text) {
            return *offset;
        }
        let end = text.char_indices().map(|(p, c)| p + c.len_utf8()).take_while(|p| *p <= 500).last().unwrap_or(0);
        let mut encoded = Vec::new();
        push_number(&mut encoded, end as u32);
        encoded.extend_from_slice(&text.as_bytes()[..end]);
        if self.records.last().is_none_or(|r| r.len() + encoded.len() > 0xf000) {
            self.records.push(Vec::new());
        }
        let number = self.records.len() - 1;
        let offset = (number * 0x10000 + self.records[number].len()) as u32;
        self.records[number].extend(encoded);
        self.known.insert(text.to_owned(), offset);
        offset
    }
}

/// Một loại thẻ của bảng: mã, số giá trị mỗi nhóm, mặt nạ bit.
pub type Rule = (u8, u8, u8);

/// Các bản ghi của bảng: đầu bảng, dữ liệu, rồi kho chữ. Mọi mục phải đứng đúng thứ tự tên.
pub fn write(entries: &[Entry], rules: &[Rule], texts: Texts) -> Vec<Vec<u8>> {
    let mut blocks: Vec<(Vec<u8>, Vec<u16>, String)> = vec![(Vec::new(), Vec::new(), String::new())];
    for entry in entries {
        let mut encoded = vec![entry.name.len() as u8];
        encoded.extend_from_slice(entry.name.as_bytes());
        let mut control = 0;
        let mut values = Vec::new();
        for (tag, size, mask) in rules {
            let Some(numbers) = entry.tags.get(tag).filter(|n| !n.is_empty()) else { continue };
            let groups = numbers.len() / usize::from(*size);
            control |= (groups as u8) << mask.trailing_zeros();
            numbers.iter().for_each(|n| push_number(&mut values, *n));
        }
        encoded.push(control);
        encoded.extend(values);
        // Vị trí trong bản ghi chỉ có 16 bit.
        if blocks.last().is_some_and(|b| b.0.len() + encoded.len() > 0xe000) {
            blocks.push((Vec::new(), Vec::new(), String::new()));
        }
        let block = blocks.last_mut().expect("luôn có khối");
        block.1.push((HEADER + block.0.len()) as u16);
        block.0.extend(encoded);
        block.2 = entry.name.clone();
    }

    let mut head = header(2, blocks.len() as u32);
    put(&mut head, 28, 65001);
    put(&mut head, 32, NONE);
    put(&mut head, 36, entries.len() as u32);
    put(&mut head, 52, texts.records.len() as u32);
    put(&mut head, 180, HEADER as u32);
    head.extend(b"TAGX");
    head.extend((12 + 4 * (rules.len() as u32 + 1)).to_be_bytes());
    head.extend(1u32.to_be_bytes());
    rules.iter().for_each(|(tag, size, mask)| head.extend([*tag, *size, *mask, 0]));
    head.extend([0, 0, 0, 1]);
    let mut table = b"IDXT".to_vec();
    for (_, starts, last) in &blocks {
        table.extend((head.len() as u16).to_be_bytes());
        head.push(last.len() as u8);
        head.extend_from_slice(last.as_bytes());
        head.extend((starts.len() as u16).to_be_bytes());
    }
    finish(&mut head, table);

    let mut records = vec![head];
    for (body, starts, _) in blocks {
        let mut data = header(0, starts.len() as u32);
        put(&mut data, 12, 1);
        put(&mut data, 28, NONE);
        put(&mut data, 32, NONE);
        data.extend(body);
        let mut table = b"IDXT".to_vec();
        starts.iter().for_each(|s| table.extend(s.to_be_bytes()));
        finish(&mut data, table);
        records.push(data);
    }
    records.extend(texts.records.into_iter().map(|mut r| {
        pad(&mut r);
        r
    }));
    records
}

const HEADER: usize = 192;

fn header(kind: u32, count: u32) -> Vec<u8> {
    let mut data = vec![0; HEADER];
    data[..4].copy_from_slice(b"INDX");
    put(&mut data, 4, HEADER as u32);
    put(&mut data, 16, kind);
    put(&mut data, 24, count);
    data
}

fn finish(data: &mut Vec<u8>, table: Vec<u8>) {
    pad(data);
    let position = data.len() as u32;
    put(data, 20, position);
    data.extend(table);
    pad(data);
}

pub fn put(data: &mut [u8], position: usize, value: u32) {
    data[position..position + 4].copy_from_slice(&value.to_be_bytes());
}

fn pad(data: &mut Vec<u8>) {
    data.resize(data.len().next_multiple_of(4), 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_round_trip() {
        let mut texts = Texts::default();
        let entries: Vec<Entry> = (0..6000u32)
            .map(|i| Entry { name: format!("{i:010}"), tags: [(1, vec![i, i]), (6, vec![i * 1000, 7, i * 1000, 7]), (3, vec![texts.add(&format!("mục {}", i % 5000))])].into() })
            .collect();
        let records = write(&entries, &[(1, 1, 3), (6, 2, 12), (3, 1, 16)], texts);
        assert!(records.len() > 4 && records.iter().all(|r| r.len() < 0x10000));
        let database = Database { records: records.iter().map(Vec::as_slice).collect() };
        let index = Index::read(&database, 0, 0).unwrap();
        assert_eq!(index.entries, entries);
        assert_eq!(index.text(index.entries[4321].get(3, 0).unwrap()), "mục 4321".as_bytes());
        assert_eq!(index.text(index.entries[5001].get(3, 0).unwrap()), "mục 1".as_bytes());
    }
}
