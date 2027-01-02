//! Bảng mã của văn bản, Base64, và vài phép đổi nhỏ dùng chung.

use unicode_normalization::UnicodeNormalization;

/// UTF-8, UTF-16 có dấu đầu file, còn lại theo bảng mã cũ của ngôn ngữ giao diện, rồi tới của máy.
pub fn decode(bytes: &[u8]) -> String {
    composed(decode_with(bytes, code_page()))
}

/// Bảng mã mà các file cũ của nước này hay dùng. Nhiều người dùng Windows tiếng Anh với giao diện tiếng mình,
/// nên ngôn ngữ đã chọn đáng tin hơn bảng mã của máy.
pub fn own_code_page() -> Option<u32> {
    use fc_model::lang::{Language, current};
    Some(match current() {
        Language::Japanese => 932,
        Language::SimplifiedChinese => 936,
        Language::Korean => 949,
        Language::TraditionalChinese => 950,
        Language::Vietnamese => 1258,
        Language::Portuguese | Language::Indonesian => 1252,
        Language::English => return None,
    })
}

fn code_page() -> u32 {
    #[cfg(windows)]
    // SAFETY: chỉ đọc một con số.
    let system = unsafe { windows::Win32::Globalization::GetACP() };
    #[cfg(not(windows))]
    let system = 1252;
    own_code_page().unwrap_or(system)
}

fn of_code_page(code_page: u32) -> &'static encoding_rs::Encoding {
    match code_page {
        932 => encoding_rs::SHIFT_JIS,
        936 => encoding_rs::GBK,
        949 => encoding_rs::EUC_KR,
        950 => encoding_rs::BIG5,
        1250 => encoding_rs::WINDOWS_1250,
        1251 => encoding_rs::WINDOWS_1251,
        1253 => encoding_rs::WINDOWS_1253,
        1254 => encoding_rs::WINDOWS_1254,
        1255 => encoding_rs::WINDOWS_1255,
        1256 => encoding_rs::WINDOWS_1256,
        1257 => encoding_rs::WINDOWS_1257,
        1258 => encoding_rs::WINDOWS_1258,
        874 => encoding_rs::WINDOWS_874,
        _ => encoding_rs::WINDOWS_1252,
    }
}

/// Bảng mã của các file cũ ở nước này.
pub fn local_encoding() -> &'static encoding_rs::Encoding {
    of_code_page(code_page())
}

/// Tên trong ZIP cũ của Nhật, Trung, Hàn. `None` khi giao diện không phải các tiếng đó hoặc chữ không hợp bảng mã.
pub fn east_asian_name(raw: &[u8]) -> Option<String> {
    let page = own_code_page().filter(|p| matches!(p, 932 | 936 | 949 | 950))?;
    of_code_page(page).decode_without_bom_handling_and_without_replacement(raw).map(|name| name.into_owned())
}

/// "e" và dấu đứng rời thành một chữ "é". Bảng mã Windows tiếng Việt, macOS và nhiều PDF ghi rời.
pub fn composed(text: String) -> String {
    if !text.contains(|c| matches!(c, '\u{300}'..='\u{36f}')) {
        return text;
    }
    text.nfc().collect()
}

fn decode_with(bytes: &[u8], code_page: u32) -> String {
    if let Some((encoding, length)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding.decode_without_bom_handling(&bytes[length..]).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => of_code_page(code_page).decode_without_bom_handling(bytes).0.into_owned(),
    }
}

/// HTML và XML: theo bảng mã ghi ở đầu file, trừ khi rõ ràng là UTF-8.
pub fn decode_markup(bytes: &[u8]) -> String {
    if encoding_rs::Encoding::for_bom(bytes).is_none() {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
        let label = ["encoding=", "charset="].iter().find_map(|mark| {
            let rest = head[head.find(mark)? + mark.len()..].trim_start().trim_start_matches(['"', '\'']);
            Some(rest[..rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))).unwrap_or(rest.len())].to_owned())
        });
        if let Some(encoding) = label.and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes())) {
            // Nhiều file ghi "windows-1252" mà nội dung là UTF-8, và ngược lại.
            let multibyte = bytes.iter().any(|b| *b >= 0x80);
            if !(multibyte && std::str::from_utf8(bytes).is_ok()) && (encoding != encoding_rs::UTF_8) && encoding.is_ascii_compatible() {
                return composed(encoding.decode_without_bom_handling(bytes).0.into_owned());
            }
        }
    }
    decode(bytes)
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn to_base64(data: &[u8]) -> String {
    let mut text = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let value = u32::from_be_bytes([0, chunk[0], chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)]);
        for index in 0..4 {
            text.push(if index <= chunk.len() { ALPHABET[(value >> (18 - 6 * index) & 63) as usize] as char } else { '=' });
        }
    }
    text
}

/// Bỏ qua khoảng trắng và ký tự lạ.
pub fn from_base64(text: &str) -> Vec<u8> {
    let mut data = Vec::with_capacity(text.len() / 4 * 3);
    let (mut value, mut bits) = (0u32, 0);
    for byte in text.bytes() {
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        value = value << 6 | u32::from(digit);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            data.push((value >> bits) as u8);
        }
    }
    data
}

/// `%20` thành dấu cách. Dãy sai thì để nguyên.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut position = 0;
    while position < bytes.len() {
        let code = (bytes[position] == b'%').then(|| text.get(position + 1..position + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        decoded.push(code.unwrap_or(bytes[position]));
        position += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8(decoded).unwrap_or_else(|_| text.to_owned())
}

/// Ngày giờ UTC hiện tại dạng `2026-12-28T09:30:00Z`.
pub fn now() -> String {
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, time) = ((seconds / 86400) as i64, seconds % 86400);
    // Đổi số ngày thành ngày tháng (thuật toán của Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", time / 3600, time / 60 % 60, time % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text() {
        assert_eq!(decode("\u{feff}Chào".as_bytes()), "Chào");
        assert_eq!(decode(&[0xff, 0xfe, 0x43, 0, 0xa1, 0x1e]), "Cạ");
        assert_eq!(decode_with(b"\xf0\xe0", 1258), "đà");
        assert_eq!(decode_with(b"a\xe7\xe3o", 1252), "ação");
        assert_eq!(composed(decode_with(b"N\xf4\xf2i", 1258)), "Nội");
        assert_eq!(decode_with(b"\x93\xfa\x96\x7b", 932), "日本");
        assert_eq!(decode_with(b"\xc7\xd1\xb1\xdb", 949), "한글");
        assert_eq!(decode_with("Việt 日本".as_bytes(), 932), "Việt 日本");
    }

    #[test]
    fn declared_encoding() {
        assert_eq!(decode_markup(b"<?xml version=\"1.0\" encoding=\"windows-1251\"?>\xcf\xf0"), "<?xml version=\"1.0\" encoding=\"windows-1251\"?>Пр");
        assert_eq!(decode_markup("<meta charset=windows-1252>Việt".as_bytes()), "<meta charset=windows-1252>Việt");
    }

    #[test]
    fn small_codecs() {
        for data in [&b""[..], b"a", b"ab", b"abc", b"abcd\xff\x00"] {
            assert_eq!(from_base64(&to_base64(data)), data);
        }
        assert_eq!(to_base64(b"ab"), "YWI=");
        assert_eq!(percent_decode("a%20b%zz%C3%A9%"), "a b%zzé%");
        assert_eq!(now().len(), 20);
    }
}
