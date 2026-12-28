//! Sách Kindle: MOBI/PRC/AZW đời cũ (KF7) và AZW3 (KF8). Cả hai nằm trong cùng một loại hộp chứa, PalmDB.

mod index;
mod palm;
mod read;
mod write;

pub use read::read;
pub use write::{write_new, write_old};

pub fn is_mobi(data: &[u8]) -> bool {
    matches!(data.get(60..68), Some(b"BOOKMOBI" | b"TEXtREAd"))
}

fn u16_at(data: &[u8], position: usize) -> usize {
    data.get(position..position + 2).map_or(0, |b| usize::from(b[0]) << 8 | usize::from(b[1]))
}

fn u32_at(data: &[u8], position: usize) -> u32 {
    data.get(position..position + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// "Không có" trong các ô ghi số của bản ghi.
const NONE: u32 = u32::MAX;

const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHIJKLMNOPQRSTUV";

/// Số cơ số 32 dùng trong địa chỉ `kindle:`.
fn base32(mut number: usize, width: usize) -> String {
    let mut digits = Vec::new();
    while number > 0 {
        digits.push(DIGITS[number % 32]);
        number /= 32;
    }
    digits.resize(digits.len().max(width), b'0');
    digits.reverse();
    String::from_utf8(digits).unwrap_or_default()
}

fn from_base32(text: &str) -> Option<usize> {
    text.bytes().try_fold(0usize, |total, b| total.checked_mul(32)?.checked_add(DIGITS.iter().position(|d| *d == b.to_ascii_uppercase())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!((base32(0, 4), base32(33, 4), base32(1_048_576, 4)), ("0000".into(), "0011".into(), "10000".into()));
        assert_eq!((from_base32("001v"), from_base32("0w")), (Some(63), None));
    }
}
