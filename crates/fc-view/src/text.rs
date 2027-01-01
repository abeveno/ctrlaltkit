//! Chữ thường, với bảng mã đoán từ nội dung.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::Result;

/// File chữ dài hơn mức này chỉ hiện phần đầu; xem từng byte thì vẫn đủ.
const LIMIT: u64 = 64 << 20;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub text: String,
    pub encoding: &'static str,
    pub truncated: bool,
}

impl Text {
    pub fn read(path: &Path) -> Result<Text> {
        let file = File::open(path)?;
        let truncated = file.metadata()?.len() > LIMIT;
        let mut data = Vec::new();
        file.take(LIMIT).read_to_end(&mut data)?;
        if truncated {
            // Đừng cắt giữa một chữ UTF-8.
            let end = data.iter().rposition(|b| *b == b'\n').map_or(data.len(), |p| p + 1);
            data.truncate(end);
        }
        let text = fc_book::decode(&data).replace("\r\n", "\n").replace('\r', "\n");
        Ok(Text { text, encoding: encoding_of(&data), truncated })
    }
}

fn encoding_of(data: &[u8]) -> &'static str {
    match data {
        [0xef, 0xbb, 0xbf, ..] => "UTF-8 BOM",
        [0xff, 0xfe, ..] => "UTF-16 LE",
        [0xfe, 0xff, ..] => "UTF-16 BE",
        _ if data.is_ascii() => "ASCII",
        _ if std::str::from_utf8(data).is_ok() => "UTF-8",
        _ => "ANSI",
    }
}

pub fn looks_like_text(head: &[u8]) -> bool {
    if head.starts_with(&[0xff, 0xfe]) || head.starts_with(&[0xfe, 0xff]) || head.starts_with(&[0xef, 0xbb, 0xbf]) {
        return true;
    }
    let odd = head.iter().filter(|b| **b < 32 && !matches!(**b, b'\t' | b'\n' | b'\r' | 0x0c | 0x1b)).count();
    if head.contains(&0) || odd * 100 > head.len() {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        // Cắt ngang một chữ ở cuối phần đã đọc.
        Err(error) if error.valid_up_to() + 4 > head.len() => true,
        // Bảng mã cũ: phần lớn vẫn là chữ cái và dấu cách.
        Err(_) => head.iter().filter(|b| b.is_ascii_alphanumeric() || b.is_ascii_whitespace()).count() * 2 > head.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_told_from_bytes() {
        assert!(looks_like_text("Chào bạn".as_bytes()));
        assert!(looks_like_text(&"Chào".as_bytes()[..4]));
        assert!(!looks_like_text(&[1, 2, 3, 4, 200]));
        assert!(!looks_like_text(b"ab\0cd"));
        assert!(looks_like_text(b"caf\xe9 au lait, s'il vous pla\xeet"));
    }

    #[test]
    fn line_ends_and_encodings() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        std::fs::write(&path, [&[0xff, 0xfe][..], &"một\r\nhai".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()].concat()).unwrap();
        let text = Text::read(&path).unwrap();
        assert_eq!((text.text.as_str(), text.encoding, text.truncated), ("một\nhai", "UTF-16 LE", false));
    }
}
