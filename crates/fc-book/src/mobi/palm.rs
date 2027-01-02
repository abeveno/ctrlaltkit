//! Hộp chứa PalmDB và hai cách nén chữ của MOBI.

use std::rc::Rc;

use anyhow::{Result, bail};

use super::{u16_at, u32_at};
use crate::damaged;

pub struct Database<'a> {
    pub records: Vec<&'a [u8]>,
}

impl<'a> Database<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Database<'a>> {
        let count = u16_at(data, 76);
        let mut starts: Vec<usize> = (0..count).map(|i| u32_at(data, 78 + 8 * i) as usize).collect();
        starts.push(data.len());
        if count == 0 || starts.windows(2).any(|w| w[0] > w[1]) {
            return Err(damaged("record table"));
        }
        Ok(Database { records: starts.windows(2).map(|w| &data[w[0]..w[1]]).collect() })
    }

    pub fn get(&self, index: usize) -> &'a [u8] {
        self.records.get(index).copied().unwrap_or_default()
    }
}

pub fn write(name: &str, records: &[Vec<u8>]) -> Result<Vec<u8>> {
    if records.len() > 0xffff {
        bail!("too many records");
    }
    let mut data = Vec::new();
    // Tên trong hộp chứa chỉ gồm chữ không dấu.
    let mut plain: Vec<u8> = name.chars().map(|c| if c.is_ascii_alphanumeric() { c as u8 } else { b'_' }).take(31).collect();
    plain.resize(32, 0);
    data.extend(plain);
    // Giờ tính từ 1904 (Mac), trong khi `SystemTime` tính từ 1970.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) + 2_082_844_800;
    let now = (now as u32).to_be_bytes();
    data.extend([0, 0, 0, 0]);
    data.extend(now);
    data.extend(now);
    data.extend([0; 16]);
    data.extend(b"BOOKMOBI");
    data.extend((2 * records.len() as u32).wrapping_sub(1).to_be_bytes());
    data.extend([0; 4]);
    data.extend((records.len() as u16).to_be_bytes());
    let mut offset = data.len() + 8 * records.len() + 2;
    for (index, record) in records.iter().enumerate() {
        data.extend((offset as u32).to_be_bytes());
        data.extend((2 * index as u32).to_be_bytes());
        offset += record.len();
    }
    data.extend([0, 0]);
    records.iter().for_each(|r| data.extend_from_slice(r));
    Ok(data)
}

// ---------------------------------------------------------------- PalmDOC

pub fn unpack(data: &[u8]) -> Vec<u8> {
    let mut text = Vec::with_capacity(4096);
    let mut position = 0;
    while let Some(byte) = data.get(position).copied() {
        position += 1;
        match byte {
            1..=8 => {
                let end = (position + usize::from(byte)).min(data.len());
                text.extend_from_slice(&data[position..end]);
                position = end;
            }
            0 | 9..=0x7f => text.push(byte),
            0xc0.. => text.extend([b' ', byte ^ 0x80]),
            _ => {
                let Some(next) = data.get(position).copied() else { break };
                position += 1;
                let pair = usize::from(byte) << 8 | usize::from(next);
                let (distance, length) = (pair >> 3 & 0x7ff, (pair & 7) + 3);
                if distance == 0 || distance > text.len() {
                    continue;
                }
                for _ in 0..length {
                    text.push(text[text.len() - distance]);
                }
            }
        }
    }
    text
}

pub fn pack(data: &[u8]) -> Vec<u8> {
    let mut packed = Vec::with_capacity(data.len());
    // Vị trí gần nhất của từng bộ ba byte, và vị trí trước đó nữa.
    let mut heads = vec![usize::MAX; 4096];
    let mut previous = vec![usize::MAX; data.len()];
    let hash = |p: usize| (usize::from(data[p]) << 7 ^ usize::from(data[p + 1]) << 4 ^ usize::from(data[p + 2])) & 0xfff;
    let mut position = 0;
    let mut raw: Vec<u8> = Vec::new();
    while position < data.len() {
        let mut best = (0, 0);
        if position + 3 <= data.len() {
            let mut candidate = heads[hash(position)];
            for _ in 0..48 {
                if candidate == usize::MAX || position - candidate > 2047 {
                    break;
                }
                let length = (0..10.min(data.len() - position)).take_while(|i| data[candidate + i] == data[position + i]).count();
                if length > best.0 {
                    best = (length, position - candidate);
                }
                candidate = previous[candidate];
            }
        }
        let byte = data[position];
        let taken = if best.0 >= 3 {
            flush(&mut raw, &mut packed);
            let pair = 0x8000 | best.1 << 3 | (best.0 - 3);
            packed.extend([(pair >> 8) as u8, pair as u8]);
            best.0
        } else if byte == b' ' && data.get(position + 1).is_some_and(|n| (0x40..0x80).contains(n)) {
            flush(&mut raw, &mut packed);
            packed.push(data[position + 1] ^ 0x80);
            2
        } else {
            if byte == 0 || (9..0x80).contains(&byte) {
                flush(&mut raw, &mut packed);
                packed.push(byte);
            } else {
                raw.push(byte);
                if raw.len() == 8 {
                    flush(&mut raw, &mut packed);
                }
            }
            1
        };
        for p in position..position + taken {
            if p + 3 <= data.len() {
                previous[p] = heads[hash(p)];
                heads[hash(p)] = p;
            }
        }
        position += taken;
    }
    flush(&mut raw, &mut packed);
    packed
}

fn flush(raw: &mut Vec<u8>, packed: &mut Vec<u8>) {
    if !raw.is_empty() {
        packed.push(raw.len() as u8);
        packed.append(raw);
    }
}

// ---------------------------------------------------------------- HUFF/CDIC

/// Bộ nén mạnh của `kindlegen -c2`: mã Huffman trỏ vào một từ điển cụm từ, và bản thân cụm từ cũng có thể đang nén.
pub struct Huffman {
    /// Theo 8 bit đầu: độ dài mã, mã đã kết thúc chưa, mã lớn nhất.
    short: Vec<(u32, bool, u64)>,
    smallest: [u64; 33],
    largest: [u64; 33],
    phrases: Vec<Phrase>,
    /// Số byte cụm từ còn được bung: các cụm trỏ vào nhau có thể nở theo cấp số nhân.
    room: usize,
}

/// Từ điển của sách thật chỉ vài MB.
const LARGEST: usize = 64 << 20;

#[derive(Clone)]
enum Phrase {
    Packed(Rc<[u8]>),
    Plain(Rc<[u8]>),
    /// Đang được bung: gặp lại nghĩa là từ điển trỏ vòng.
    Busy,
}

impl Huffman {
    pub fn new(records: &[&[u8]]) -> Result<Huffman> {
        let (first, rest) = records.split_first().ok_or_else(|| damaged("HUFF"))?;
        if !first.starts_with(b"HUFF") {
            return Err(damaged("HUFF"));
        }
        let (one, two) = (u32_at(first, 8) as usize, u32_at(first, 12) as usize);
        let short = (0..256)
            .map(|i| {
                let value = u32_at(first, one + 4 * i);
                let length = value & 31;
                (length, value & 0x80 != 0, ((u64::from(value >> 8) + 1) << (32 - length.min(32))).wrapping_sub(1))
            })
            .collect();
        let (mut smallest, mut largest) = ([0; 33], [0; 33]);
        for length in 1..=32usize {
            smallest[length] = u64::from(u32_at(first, two + 8 * (length - 1))) << (32 - length);
            largest[length] = ((u64::from(u32_at(first, two + 8 * (length - 1) + 4)) + 1) << (32 - length)).wrapping_sub(1);
        }
        let (mut phrases, mut room) = (Vec::new(), LARGEST);
        for record in rest {
            if !record.starts_with(b"CDIC") {
                return Err(damaged("CDIC"));
            }
            let (total, bits) = (u32_at(record, 8) as usize, u32_at(record, 12));
            let count = (1usize << bits.min(20)).min(total.saturating_sub(phrases.len()));
            for index in 0..count {
                let start = 16 + u16_at(record, 16 + 2 * index);
                let length = u16_at(record, start);
                // Nhiều cụm có thể cùng trỏ vào một chỗ.
                room = room.checked_sub(length & 0x7fff).ok_or_else(|| damaged("CDIC"))?;
                let body: Rc<[u8]> = record.get(start + 2..start + 2 + (length & 0x7fff)).unwrap_or_default().into();
                phrases.push(if length & 0x8000 != 0 { Phrase::Plain(body) } else { Phrase::Packed(body) });
            }
        }
        Ok(Huffman { short, smallest, largest, phrases, room: LARGEST })
    }

    pub fn unpack(&mut self, data: &[u8], depth: usize) -> Result<Vec<u8>> {
        if depth > 32 {
            return Err(damaged("CDIC"));
        }
        let mut text = Vec::new();
        let mut left = data.len() * 8;
        let mut bit = 0;
        loop {
            // 32 bit kế tiếp, hết dữ liệu thì coi như số 0.
            let byte = bit / 8;
            let window = (0..5).fold(0u64, |w, i| w << 8 | u64::from(data.get(byte + i).copied().unwrap_or(0)));
            let code = window >> (8 - bit % 8) & 0xffff_ffff;
            let (mut length, ended, mut largest) = self.short[(code >> 24) as usize];
            if !ended {
                while length < 32 && code < self.smallest[length as usize] {
                    length += 1;
                }
                largest = self.largest[length as usize];
            }
            if length == 0 || left < length as usize {
                return Ok(text);
            }
            left -= length as usize;
            bit += length as usize;
            let index = (largest.wrapping_sub(code) >> (32 - length)) as usize;
            let phrase = match self.phrases.get(index).cloned() {
                Some(Phrase::Plain(plain)) => plain,
                Some(Phrase::Packed(packed)) => {
                    self.phrases[index] = Phrase::Busy;
                    let plain: Rc<[u8]> = self.unpack(&packed, depth + 1)?.into();
                    self.room = self.room.checked_sub(plain.len()).ok_or_else(|| damaged("CDIC"))?;
                    self.phrases[index] = Phrase::Plain(plain.clone());
                    plain
                }
                Some(Phrase::Busy) | None => return Err(damaged("CDIC")),
            };
            text.extend_from_slice(&phrase);
            // Một bản ghi chữ chỉ dài vài nghìn byte.
            if text.len() > 1 << 24 {
                return Err(damaged("CDIC"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palmdoc_round_trip() {
        let text = "Trời xanh xanh, trời xanh xanh. A cat and a cat and a cat; \u{1}\u{2} the the the".repeat(40);
        for data in [text.as_bytes(), b"", b" ", b"  a", b"aaaaaaaaaaaaaaaaaaaaaaa", &[0, 1, 8, 9, 255, 0x80, 0xc0, b' ', b' ', b'@']] {
            assert_eq!(unpack(&pack(data)), data);
        }
        assert!(pack(text.as_bytes()).len() * 4 < text.len());
        // Dữ liệu hỏng không được làm sập.
        for byte in 0..=255 {
            unpack(&[byte]);
            unpack(&[b'a', byte, 0xff]);
        }
    }

    #[test]
    fn phrases_sharing_one_place_are_refused() {
        let mut huff = b"HUFF\0\0\0\x18".to_vec();
        huff.extend([0; 2000]);
        let mut cdic = b"CDIC\0\0\0\x10".to_vec();
        cdic.extend(0xffff_ffffu32.to_be_bytes());
        cdic.extend(20u32.to_be_bytes());
        // Ô nào cũng trỏ tới cùng một cụm dài 32767 byte.
        cdic.resize(16 + (2 << 20), 0);
        cdic.extend([0xff; 64]);
        for at in (16..16 + 65000).step_by(2) {
            cdic[at..at + 2].copy_from_slice(&65500u16.to_be_bytes());
        }
        cdic[16 + 65500..16 + 65502].copy_from_slice(&0xffffu16.to_be_bytes());
        assert!(Huffman::new(&[&huff, &cdic]).is_err());
    }

    #[test]
    fn huffman_dictionary() {
        // Mã dài 8 bit cho 256 cụm; mã lớn nhất ứng với cụm 0.
        let mut huff = b"HUFF\0\0\0\x18".to_vec();
        huff.extend(24u32.to_be_bytes());
        huff.extend((24 + 1024u32).to_be_bytes());
        huff.extend([0; 8]);
        for _ in 0..256 {
            huff.extend((255u32 << 8 | 0x80 | 8).to_be_bytes());
        }
        huff.extend([0; 256]);
        let mut cdic = b"CDIC\0\0\0\x10".to_vec();
        cdic.extend(4u32.to_be_bytes());
        cdic.extend(2u32.to_be_bytes());
        // Cụm 3 đang nén, gồm cụm 0 rồi cụm 1.
        let phrases: [(&[u8], bool); 4] = [(b"xin ", true), ("chào".as_bytes(), true), (b"!", true), (&[255, 254], false)];
        let mut offset = 8;
        let mut body = Vec::new();
        for (phrase, plain) in phrases {
            cdic.extend((offset as u16).to_be_bytes());
            body.extend((phrase.len() as u16 | if plain { 0x8000 } else { 0 }).to_be_bytes());
            body.extend_from_slice(phrase);
            offset += 2 + phrase.len();
        }
        cdic.extend(body);
        let mut huffman = Huffman::new(&[&huff, &cdic]).unwrap();
        assert_eq!(huffman.unpack(&[252, 253, 252], 0).unwrap(), "xin chào!xin chào".as_bytes());
        assert!(huffman.unpack(&[0], 0).is_err());
    }
}
