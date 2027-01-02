//! Bảng mã, dấu ngăn, kiểu xuống dòng của file, để lưu lại đúng như cũ.

use encoding_rs::Encoding;
use unicode_normalization::UnicodeNormalization;

pub const SEPARATORS: [u8; 4] = [b',', b';', b'\t', b'|'];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coding {
    Utf8,
    /// Có dấu đầu file, để Excel mở đúng tiếng Việt.
    Utf8Mark,
    Utf16Little,
    Utf16Big,
    Other(&'static Encoding),
}

impl Coding {
    pub fn name(self) -> &'static str {
        match self {
            Coding::Utf8 => "UTF-8",
            Coding::Utf8Mark => "UTF-8 BOM",
            Coding::Utf16Little => "UTF-16 LE",
            Coding::Utf16Big => "UTF-16 BE",
            Coding::Other(encoding) => encoding.name(),
        }
    }

    /// Các bảng mã để chọn khi chương trình đoán sai.
    pub fn all() -> Vec<Coding> {
        use encoding_rs::*;
        let others = [WINDOWS_1258, WINDOWS_1252, WINDOWS_1250, WINDOWS_1251, SHIFT_JIS, EUC_JP, GB18030, BIG5, EUC_KR, WINDOWS_874, WINDOWS_1254];
        [Coding::Utf8, Coding::Utf8Mark, Coding::Utf16Little, Coding::Utf16Big].into_iter().chain(others.into_iter().map(Coding::Other)).collect()
    }

    /// Các byte đầu file.
    pub fn mark(self) -> &'static [u8] {
        match self {
            Coding::Utf8Mark => b"\xef\xbb\xbf",
            Coding::Utf16Little => b"\xff\xfe",
            Coding::Utf16Big => b"\xfe\xff",
            _ => b"",
        }
    }

    /// Thêm chữ này vào `out`; trả về chữ đầu tiên mà bảng mã không có.
    pub fn encode(self, text: &str, out: &mut Vec<u8>) -> Option<char> {
        match self {
            Coding::Utf8 | Coding::Utf8Mark => out.extend_from_slice(text.as_bytes()),
            Coding::Utf16Little => text.encode_utf16().for_each(|u| out.extend(u.to_le_bytes())),
            Coding::Utf16Big => text.encode_utf16().for_each(|u| out.extend(u.to_be_bytes())),
            Coding::Other(encoding) => {
                let (bytes, _, failed) = encoding.encode(text);
                if !failed {
                    out.extend_from_slice(&bytes);
                    return None;
                }
                // Bảng mã Windows tiếng Việt ghi dấu thanh tách rời: "ế" là "ê" rồi dấu sắc.
                let apart: String = text.chars().flat_map(tone_apart).collect();
                for letter in apart.chars() {
                    let mut buffer = [0; 4];
                    let (bytes, _, failed) = encoding.encode(letter.encode_utf8(&mut buffer));
                    if failed {
                        return Some(letter);
                    }
                    out.extend_from_slice(&bytes);
                }
            }
        }
        None
    }
}

fn tone_apart(letter: char) -> Vec<char> {
    let (tones, rest): (Vec<char>, Vec<char>) = std::iter::once(letter).nfd().partition(|c| matches!(c, '\u{300}' | '\u{301}' | '\u{303}' | '\u{309}' | '\u{323}'));
    if tones.is_empty() { vec![letter] } else { rest.into_iter().nfc().chain(tones).collect() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Newline {
    Windows,
    Unix,
    Mac,
}

impl Newline {
    pub fn text(self) -> &'static str {
        match self {
            Newline::Windows => "\r\n",
            Newline::Unix => "\n",
            Newline::Mac => "\r",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    pub coding: Coding,
    pub separator: u8,
    pub newline: Newline,
    /// Ô nào cũng nằm trong ngoặc kép.
    pub quote_all: bool,
    /// Có dòng "sep=;" ở đầu.
    pub sep_line: bool,
    pub final_newline: bool,
    /// Lúc mở có byte không đọc được theo bảng mã này (thành "\u{fffd}"): lưu đè lên file là mất hẳn những byte ấy.
    pub lossy: bool,
}

impl Default for Format {
    fn default() -> Format {
        Format { coding: Coding::Utf8Mark, separator: b',', newline: Newline::Windows, quote_all: false, sep_line: false, final_newline: true, lossy: false }
    }
}

/// Đọc theo bảng mã này, hoặc đoán. Trả về cả bảng mã đã dùng.
pub fn decode(bytes: Vec<u8>, coding: Option<Coding>) -> (String, Coding) {
    let (text, coding, _) = decode_checked(bytes, coding);
    (text, coding)
}

/// Như `decode`, và cho biết có byte nào không đọc được không: những chỗ đó thành
/// "\u{fffd}", nên lưu lại là mất hẳn dữ liệu cũ.
pub fn decode_checked(bytes: Vec<u8>, coding: Option<Coding>) -> (String, Coding, bool) {
    let coding = coding.unwrap_or_else(|| guess(&bytes));
    let body = |bytes: &[u8]| bytes.strip_prefix(coding.mark()).unwrap_or(bytes).to_vec();
    let owned = |(text, lossy): (std::borrow::Cow<str>, bool)| (text.into_owned(), lossy);
    let (text, lossy) = match coding {
        Coding::Utf8 | Coding::Utf8Mark => {
            let bytes = if coding == Coding::Utf8 { bytes } else { body(&bytes) };
            String::from_utf8(bytes).map_or_else(|e| (String::from_utf8_lossy(e.as_bytes()).into_owned(), true), |text| (text, false))
        }
        Coding::Utf16Little => owned(encoding_rs::UTF_16LE.decode_without_bom_handling(&body(&bytes))),
        Coding::Utf16Big => owned(encoding_rs::UTF_16BE.decode_without_bom_handling(&body(&bytes))),
        Coding::Other(encoding) => {
            let (text, lossy) = owned(encoding.decode_without_bom_handling(&bytes));
            (fc_book::composed(text), lossy)
        }
    };
    (text, coding, lossy)
}

fn guess(bytes: &[u8]) -> Coding {
    match bytes {
        [0xef, 0xbb, 0xbf, ..] => return Coding::Utf8Mark,
        [0xff, 0xfe, ..] => return Coding::Utf16Little,
        [0xfe, 0xff, ..] => return Coding::Utf16Big,
        _ => {}
    }
    // UTF-16 không có dấu đầu file: cứ hai byte lại có một byte 0.
    let head = &bytes[..bytes.len().min(4000) / 2 * 2];
    let zeros = |odd: usize| head.iter().skip(odd).step_by(2).filter(|b| **b == 0).count() * 5 > head.len();
    if !head.is_empty() && zeros(1) {
        Coding::Utf16Little
    } else if !head.is_empty() && zeros(0) {
        Coding::Utf16Big
    } else if std::str::from_utf8(bytes).is_ok() {
        Coding::Utf8
    } else {
        Coding::Other(fc_book::local_encoding())
    }
}

/// Ký tự có mặt đều nhất ở các dòng đầu, không tính trong ngoặc kép.
pub(crate) fn guess_separator(text: &str) -> u8 {
    let mut best = (0, b',');
    for candidate in SEPARATORS {
        let mut quoted = false;
        let mut counts = vec![0usize];
        for byte in text.bytes().take(64 * 1024) {
            match byte {
                b'"' => quoted = !quoted,
                b'\n' | b'\r' if !quoted => counts.push(0),
                _ if byte == candidate && !quoted => *counts.last_mut().expect("có dòng đầu") += 1,
                _ => {}
            }
        }
        if text.len() > 64 * 1024 {
            counts.pop();
        }
        counts.retain(|c| *c > 0);
        let lines = text.bytes().take(64 * 1024).filter(|b| *b == b'\n').count().max(1);
        let Some(usual) = counts.iter().copied().max_by_key(|c| counts.iter().filter(|o| *o == c).count()) else { continue };
        let same = counts.iter().filter(|c| **c == usual).count();
        let score = same * 1000 / lines.max(counts.len()) * 100 + usual.min(99);
        if score > best.0 {
            best = (score, candidate);
        }
    }
    best.1
}

/// Kiểu xuống dòng được dùng nhiều nhất.
pub fn newline_of(text: &str) -> Newline {
    let head = &text.as_bytes()[..text.len().min(1 << 20)];
    let lines = head.iter().filter(|b| **b == b'\n').count();
    let windows = head.windows(2).filter(|w| w == b"\r\n").count();
    if lines == 0 && head.contains(&b'\r') {
        Newline::Mac
    } else if windows * 2 > lines || lines == 0 {
        Newline::Windows
    } else {
        Newline::Unix
    }
}

/// Các dòng đầu đều để mọi ô trong ngoặc kép.
pub(crate) fn quotes_everything(text: &str, separator: u8) -> bool {
    let mut lines = text.lines().take(20).filter(|l| !l.is_empty()).peekable();
    let gap = ['"', separator as char, '"'].iter().collect::<String>();
    lines.peek().is_some() && lines.all(|line| line.len() > 1 && line.starts_with('"') && line.ends_with('"') && line.matches(separator as char).count() == line.matches(&gap).count())
}
