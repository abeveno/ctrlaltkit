//! Từ điển "cách đọc → chữ" cho tiếng Nhật, tiếng Trung, gộp từ file tải về thành một file mở là dùng ngay, không phải nạp vào bộ nhớ.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use memmap2::Mmap;

const MAGIC: &[u8; 8] = b"CAKDIC01";
/// Dấu hiệu, rồi bốn số: số cách đọc, số mục, số byte của chữ, số loại từ.
const HEADER: usize = 24;
const ENTRY: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry<'a> {
    pub text: &'a str,
    /// Loại từ nhìn từ bên trái và từ bên phải, để tính điểm khi hai từ đứng cạnh nhau.
    pub left: u16,
    pub right: u16,
    /// Càng nhỏ càng hay gặp: 500 × -ln(xác suất).
    pub cost: i32,
}

pub struct Dictionary {
    data: Mmap,
    readings: usize,
    kinds: usize,
    /// Vị trí bắt đầu của từng phần.
    reading_bytes: usize,
    entry_starts: usize,
    entries: usize,
    texts: usize,
    functional: usize,
    connections: usize,
}

fn padded(length: usize) -> usize {
    length.next_multiple_of(4)
}

impl Dictionary {
    pub fn open(path: &Path) -> Result<Dictionary> {
        let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        // File này do chính ứng dụng tạo và chỉ được thay bằng cách đổi tên.
        let data = unsafe { Mmap::map(&file) }?;
        ensure!(data.len() > HEADER && data[..8] == *MAGIC, "{} is not a typing dictionary", path.display());
        let number = |index: usize| u32::from_le_bytes(data[8 + index * 4..12 + index * 4].try_into().unwrap()) as usize;
        let [readings, entry_count, text_size, kinds] = [0, 1, 2, 3].map(number);
        let reading_bytes = HEADER + (readings + 1) * 4;
        ensure!(data.len() > reading_bytes, "the typing dictionary is cut short");
        let reading_size = u32::from_le_bytes(data[reading_bytes - 4..reading_bytes].try_into().unwrap()) as usize;
        let entry_starts = reading_bytes + padded(reading_size);
        let entries = entry_starts + (readings + 1) * 4;
        let texts = entries + entry_count * ENTRY;
        let functional = texts + padded(text_size);
        let connections = functional + padded(kinds);
        ensure!(data.len() == connections + kinds * kinds * 2, "the typing dictionary is cut short");
        Ok(Dictionary { data, readings, kinds, reading_bytes, entry_starts, entries, texts, functional, connections })
    }

    fn number(&self, at: usize) -> usize {
        u32::from_le_bytes(self.data[at..at + 4].try_into().unwrap()) as usize
    }

    fn short(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.data[at], self.data[at + 1]])
    }

    fn reading(&self, index: usize) -> &[u8] {
        let at = |i: usize| self.reading_bytes + self.number(HEADER + i * 4);
        &self.data[at(index)..at(index + 1)]
    }

    /// Cách đọc đầu tiên không nhỏ hơn `reading`.
    fn lower_bound(&self, reading: &[u8]) -> usize {
        let (mut low, mut high) = (0, self.readings);
        while low < high {
            let middle = (low + high) / 2;
            if self.reading(middle) < reading { low = middle + 1 } else { high = middle }
        }
        low
    }

    /// Các từ có đúng cách đọc này, hay gặp đứng trước.
    pub fn find(&self, reading: &str) -> impl Iterator<Item = Entry<'_>> {
        let index = self.lower_bound(reading.as_bytes());
        let range = if index < self.readings && self.reading(index) == reading.as_bytes() {
            self.number(self.entry_starts + index * 4)..self.number(self.entry_starts + index * 4 + 4)
        } else {
            0..0
        };
        range.map(|entry| {
            let at = self.entries + entry * ENTRY;
            let text = self.texts + self.number(at + 8);
            Entry {
                text: std::str::from_utf8(&self.data[text..text + self.short(at + 6) as usize]).unwrap_or_default(),
                left: self.short(at),
                right: self.short(at + 2),
                cost: self.short(at + 4) as i16 as i32,
            }
        })
    }

    /// Có cách đọc nào bắt đầu như vậy không.
    pub fn starts(&self, reading: &str) -> bool {
        let index = self.lower_bound(reading.as_bytes());
        index < self.readings && self.reading(index).starts_with(reading.as_bytes())
    }

    /// Hai từ đứng cạnh nhau tự nhiên tới đâu; càng nhỏ càng tự nhiên.
    pub fn connection(&self, right: u16, left: u16) -> i32 {
        let (right, left) = (right as usize, left as usize);
        if right >= self.kinds || left >= self.kinds { 0 } else { self.short(self.connections + (right * self.kinds + left) * 2) as i16 as i32 }
    }

    /// Trợ từ, đuôi từ: luôn đi liền với từ đứng trước.
    pub fn is_functional(&self, kind: u16) -> bool {
        (kind as usize) < self.kinds && self.data[self.functional + kind as usize] != 0
    }
}

struct Word {
    text: u32,
    length: u16,
    left: u16,
    right: u16,
    cost: i16,
}

/// Gom từ rồi ghi thành file cho [`Dictionary::open`].
#[derive(Default)]
pub struct Builder {
    texts: Vec<u8>,
    places: HashMap<Box<str>, u32>,
    words: Vec<(Box<str>, Word)>,
    functional: Vec<u8>,
    connections: Vec<i16>,
}

impl Builder {
    pub fn add(&mut self, reading: &str, text: &str, left: u16, right: u16, cost: i32) {
        if reading.is_empty() || text.is_empty() || text.len() > u16::MAX as usize {
            return;
        }
        let place = *self.places.entry(text.into()).or_insert_with(|| {
            self.texts.extend(text.as_bytes());
            (self.texts.len() - text.len()) as u32
        });
        let cost = cost.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        self.words.push((reading.into(), Word { text: place, length: text.len() as u16, left, right, cost }));
    }

    /// `connections[right * n + left]`, với `functional` có n phần tử.
    pub fn connect(&mut self, functional: Vec<u8>, connections: Vec<i16>) {
        self.functional = functional;
        self.connections = connections;
    }

    /// `most`: số từ nhiều nhất giữ lại cho một cách đọc.
    pub fn write(mut self, path: &Path, most: usize) -> Result<()> {
        ensure!(self.connections.len() == self.functional.len().pow(2), "the connection table does not match its list");
        self.words.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cost.cmp(&b.1.cost)));
        let (mut offsets, mut readings, mut starts, mut entries) = (vec![0u32], Vec::new(), vec![0u32], Vec::new());
        let mut count = 0u32;
        for group in self.words.chunk_by(|a, b| a.0 == b.0) {
            readings.extend(group[0].0.as_bytes());
            offsets.push(readings.len() as u32);
            for (_, word) in group.iter().take(most) {
                for short in [word.left, word.right, word.cost as u16, word.length] {
                    entries.extend(short.to_le_bytes());
                }
                entries.extend(word.text.to_le_bytes());
                count += 1;
            }
            starts.push(count);
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = BufWriter::new(File::create(&temporary)?);
        file.write_all(MAGIC)?;
        for number in [offsets.len() as u32 - 1, count, self.texts.len() as u32, self.functional.len() as u32] {
            file.write_all(&number.to_le_bytes())?;
        }
        let mut section = |bytes: &[u8]| -> std::io::Result<()> {
            file.write_all(bytes)?;
            file.write_all(&[0; 3][..padded(bytes.len()) - bytes.len()])
        };
        let numbers = |list: &[u32]| list.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>();
        section(&numbers(&offsets))?;
        section(&readings)?;
        section(&numbers(&starts))?;
        section(&entries)?;
        section(&self.texts)?;
        section(&self.functional)?;
        file.write_all(&self.connections.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>())?;
        file.into_inner().context("cannot write the typing dictionary")?.sync_all()?;
        std::fs::rename(&temporary, path).with_context(|| format!("cannot write {}", path.display()))
    }
}

#[cfg(test)]
pub(crate) fn built(words: &[(&str, &str, i32)]) -> Dictionary {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("words.bin");
    let mut builder = Builder::default();
    words.iter().for_each(|(reading, text, cost)| builder.add(reading, text, 0, 0, *cost));
    builder.write(&path, 100).unwrap();
    let dictionary = Dictionary::open(&path).unwrap();
    // Windows không cho xoá file đang mở; để thư mục tạm lại cho hệ điều hành dọn.
    let _ = folder.keep();
    dictionary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_was_written() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.bin");
        let mut builder = Builder::default();
        builder.add("はし", "箸", 1, 1, 300);
        builder.add("はし", "橋", 1, 0, 200);
        builder.add("はしる", "走る", 0, 1, -5);
        builder.connect(vec![0, 1], vec![1, 2, 3, -4]);
        builder.write(&path, 10).unwrap();
        let dictionary = Dictionary::open(&path).unwrap();
        assert_eq!(dictionary.find("はし").map(|e| e.text).collect::<Vec<_>>(), ["橋", "箸"]);
        assert_eq!(dictionary.find("はしる").next(), Some(Entry { text: "走る", left: 0, right: 1, cost: -5 }));
        assert_eq!(dictionary.find("は").count(), 0);
        assert!(dictionary.starts("は") && !dictionary.starts("ひ"));
        assert_eq!((dictionary.connection(0, 1), dictionary.connection(1, 1), dictionary.connection(9, 1)), (2, -4, 0));
        assert!(dictionary.is_functional(1) && !dictionary.is_functional(0));
        drop(dictionary);
        let whole = std::fs::read(&path).unwrap();
        std::fs::write(&path, &whole[..whole.len() - 3]).unwrap();
        assert!(Dictionary::open(&path).is_err());
    }
}
