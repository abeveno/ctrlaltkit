//! Gỡ EXIF, GPS, XMP, IPTC và ghi chú khỏi JPEG, PNG, WebP mà không nén lại ảnh.

use anyhow::{Context, Result, bail};
use fc_capture::tr;

#[derive(Debug, Default, PartialEq)]
pub struct Cleaned {
    pub bytes: Vec<u8>,
    /// Tên các phần đã gỡ, không trùng nhau.
    pub removed: Vec<&'static str>,
}

impl Cleaned {
    fn removed(&mut self, name: &'static str) {
        if !self.removed.contains(&name) {
            self.removed.push(name);
        }
    }
}

/// Hướng xoay và việc có toạ độ GPS hay không, đọc từ khối TIFF của EXIF.
fn inspect_exif(tiff: &[u8]) -> (u16, bool) {
    let read = || -> Option<(u16, bool)> {
        let little = match tiff.get(..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let u16_at = |at: usize| tiff.get(at..at + 2).map(|b| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
        let u32_at = |at: usize| {
            let b: [u8; 4] = tiff.get(at..at + 4)?.try_into().ok()?;
            Some(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) } as usize)
        };
        let directory = u32_at(4)?;
        let (mut orientation, mut gps) = (1, false);
        for index in 0..u16_at(directory)? as usize {
            let entry = directory + 2 + index * 12;
            match u16_at(entry)? {
                0x0112 => orientation = u16_at(entry + 8)?,
                0x8825 => gps = u16_at(u32_at(entry + 8)?).is_some_and(|count| count > 0),
                _ => {}
            }
        }
        Some((orientation, gps))
    };
    read().unwrap_or((1, false))
}

/// Ngày chụp ghi trong ảnh JPEG: năm, tháng, ngày.
pub fn date_taken(path: &std::path::Path) -> Option<[u16; 3]> {
    time_taken(path).map(|[year, month, day, ..]| [year, month, day])
}

/// Lúc chụp ghi trong ảnh JPEG: năm, tháng, ngày, giờ, phút, giây.
pub fn time_taken(path: &std::path::Path) -> Option<[u16; 6]> {
    use std::io::Read;
    if !matches!(fc_model::paths::extension_of(path).as_str(), "jpg" | "jpeg") {
        return None;
    }
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(128 * 1024).read_to_end(&mut head).ok()?;
    let start = head.windows(6).position(|w| w == b"Exif\0\0")? + 6;
    // Thời gian trong EXIF luôn viết "2026:03:07 15:04:09"; dấu đầu tiên là DateTime, sau đó mới tới ngày chụp.
    let is_time = |w: &[u8]| w.iter().enumerate().all(|(i, b)| match i { 4 | 7 | 13 | 16 => *b == b':', 10 => *b == b' ', _ => b.is_ascii_digit() });
    let found: Vec<&[u8]> = head[start..].windows(19).filter(|w| is_time(w)).collect();
    let text = std::str::from_utf8(found.get(1).or(found.first())?).ok()?;
    let part = |range: std::ops::Range<usize>| text[range].parse::<u16>().ok();
    let date = [part(0..4)?, part(5..7)?, part(8..10)?, part(11..13)?, part(14..16)?, part(17..19)?];
    ((1980..2200).contains(&date[0]) && (1..=12).contains(&date[1]) && (1..=31).contains(&date[2])).then_some(date)
}

/// EXIF chỉ còn hướng xoay; thiếu nó thì ảnh chụp dọc sẽ nằm ngang.
fn orientation_only(orientation: u16) -> Vec<u8> {
    let mut tiff = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
    tiff.extend(orientation.to_le_bytes());
    tiff.extend([0; 6]);
    tiff
}

fn note_exif(cleaned: &mut Cleaned, tiff: &[u8]) -> Option<Vec<u8>> {
    let (orientation, gps) = inspect_exif(tiff);
    cleaned.removed("EXIF");
    if gps {
        cleaned.removed("GPS");
    }
    (2..=8).contains(&orientation).then(|| orientation_only(orientation))
}

pub fn strip(bytes: &[u8]) -> Result<Cleaned> {
    if bytes.starts_with(&[0xff, 0xd8]) {
        strip_jpeg(bytes)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        strip_png(bytes)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        strip_webp(bytes)
    } else {
        bail!(tr("Only JPEG, PNG and WebP pictures are supported.", "Chỉ hỗ trợ ảnh JPEG, PNG và WebP."))
    }
}

fn strip_jpeg(bytes: &[u8]) -> Result<Cleaned> {
    let damaged = || tr("The JPEG file is damaged.", "File JPEG bị hỏng.");
    let mut cleaned = Cleaned { bytes: bytes[..2].to_vec(), removed: Vec::new() };
    let mut at = 2;
    loop {
        // Trước mỗi dấu có thể có nhiều byte 0xFF đệm.
        if bytes.get(at) != Some(&0xff) {
            bail!(damaged());
        }
        while bytes.get(at + 1) == Some(&0xff) {
            at += 1;
        }
        let marker = *bytes.get(at + 1).context(damaged())?;
        if marker == 0xd9 {
            cleaned.bytes.extend([0xff, 0xd9]);
            // Ảnh phụ và video của "ảnh động" được nối vào sau ảnh chính.
            if bytes.len() > at + 2 && bytes[at + 2..].iter().any(|b| *b != 0) {
                cleaned.removed(tr("data after the picture", "dữ liệu nối sau ảnh"));
            }
            return Ok(cleaned);
        }
        let length = u16::from_be_bytes(bytes.get(at + 2..at + 4).context(damaged())?.try_into()?) as usize;
        let segment = bytes.get(at..at + 2 + length).context(damaged())?;
        let data = segment.get(4..).unwrap_or_default();
        let mut keep = true;
        match marker {
            0xe1 => {
                keep = false;
                if let Some(tiff) = data.strip_prefix(b"Exif\0\0") {
                    if let Some(small) = note_exif(&mut cleaned, tiff) {
                        cleaned.bytes.extend([0xff, 0xe1]);
                        cleaned.bytes.extend((small.len() as u16 + 8).to_be_bytes());
                        cleaned.bytes.extend(b"Exif\0\0");
                        cleaned.bytes.extend(small);
                    }
                } else {
                    cleaned.removed("XMP");
                }
            }
            // Hồ sơ màu cũng nằm ở APP2, phải giữ để màu không đổi.
            0xe2 if !data.starts_with(b"ICC_PROFILE\0") => {
                keep = false;
                cleaned.removed(tr("camera data", "dữ liệu máy ảnh"));
            }
            0xed => {
                keep = false;
                cleaned.removed("IPTC");
            }
            0xfe => {
                keep = false;
                cleaned.removed(tr("comments", "ghi chú"));
            }
            0xe3..=0xec | 0xef => {
                keep = false;
                cleaned.removed(tr("camera data", "dữ liệu máy ảnh"));
            }
            _ => {}
        }
        if keep {
            cleaned.bytes.extend(segment);
        }
        at += 2 + length;
        if marker == 0xda {
            // Dữ liệu ảnh kéo dài tới dấu kế tiếp; 0xFF00 và RST vẫn thuộc về nó.
            let start = at;
            while at + 1 < bytes.len() && (bytes[at] != 0xff || matches!(bytes[at + 1], 0 | 0xd0..=0xd7)) {
                at += 1;
            }
            if at + 1 >= bytes.len() {
                // Thiếu dấu kết thúc: giữ nguyên phần còn lại.
                cleaned.bytes.extend(&bytes[start..]);
                return Ok(cleaned);
            }
            cleaned.bytes.extend(&bytes[start..at]);
        }
    }
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |mut crc, byte| {
        crc ^= *byte as u32;
        (0..8).for_each(|_| crc = if crc & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 });
        crc
    })
}

fn strip_png(bytes: &[u8]) -> Result<Cleaned> {
    let damaged = || tr("The PNG file is damaged.", "File PNG bị hỏng.");
    let mut cleaned = Cleaned { bytes: bytes[..8].to_vec(), removed: Vec::new() };
    let mut at = 8;
    loop {
        let length = u32::from_be_bytes(bytes.get(at..at + 4).context(damaged())?.try_into()?) as usize;
        let chunk = bytes.get(at..at + 12 + length).context(damaged())?;
        let (kind, data) = (&chunk[4..8], &chunk[8..8 + length]);
        match kind {
            b"eXIf" => {
                if let Some(small) = note_exif(&mut cleaned, data) {
                    let mut body = b"eXIf".to_vec();
                    body.extend(small);
                    cleaned.bytes.extend((body.len() as u32 - 4).to_be_bytes());
                    cleaned.bytes.extend(&body);
                    cleaned.bytes.extend(crc(&body).to_be_bytes());
                }
            }
            b"tEXt" | b"zTXt" | b"iTXt" => {
                cleaned.removed(if data.starts_with(b"XML:com.adobe.xmp") { "XMP" } else { tr("comments", "ghi chú") });
            }
            b"tIME" => cleaned.removed(tr("time", "thời gian")),
            _ => cleaned.bytes.extend(chunk),
        }
        at += 12 + length;
        if kind == b"IEND" {
            if bytes.len() > at {
                cleaned.removed(tr("data after the picture", "dữ liệu nối sau ảnh"));
            }
            return Ok(cleaned);
        }
    }
}

fn strip_webp(bytes: &[u8]) -> Result<Cleaned> {
    let damaged = || tr("The WebP file is damaged.", "File WebP bị hỏng.");
    let mut cleaned = Cleaned { bytes: bytes[..12].to_vec(), removed: Vec::new() };
    let (mut at, mut flags) = (12, None);
    let mut keep_exif = false;
    while at + 8 <= bytes.len() {
        let length = u32::from_le_bytes(bytes[at + 4..at + 8].try_into()?) as usize;
        let padded = 8 + length + length % 2;
        let chunk = bytes.get(at..at + 8 + length).context(damaged())?;
        match &chunk[..4] {
            b"EXIF" => {
                let data = &chunk[8..];
                if let Some(small) = note_exif(&mut cleaned, data.strip_prefix(b"Exif\0\0").unwrap_or(data)) {
                    keep_exif = true;
                    cleaned.bytes.extend(b"EXIF");
                    cleaned.bytes.extend((small.len() as u32).to_le_bytes());
                    cleaned.bytes.extend(small);
                }
            }
            b"XMP " => cleaned.removed("XMP"),
            kind => {
                if kind == b"VP8X" && length > 0 {
                    flags = Some(cleaned.bytes.len() + 8);
                }
                cleaned.bytes.extend(chunk);
                if length % 2 == 1 {
                    cleaned.bytes.push(0);
                }
            }
        }
        at += padded;
    }
    if let Some(flags) = flags {
        // Bit 3 là EXIF, bit 2 là XMP.
        cleaned.bytes[flags] &= if keep_exif { !0x04 } else { !0x0c };
    }
    let size = cleaned.bytes.len() as u32 - 8;
    cleaned.bytes[4..8].copy_from_slice(&size.to_le_bytes());
    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgb, RgbImage};
    use std::io::Cursor;

    fn exif(orientation: u16) -> Vec<u8> {
        // Hai thẻ: hướng xoay và GPS trỏ tới thư mục có một thẻ.
        let mut tiff = b"II*\0\x08\0\0\0\x02\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        tiff.extend(orientation.to_le_bytes());
        tiff.extend([0, 0]);
        tiff.extend(b"\x25\x88\x04\0\x01\0\0\0\x26\0\0\0\0\0\0\0");
        tiff.extend([1, 0]);
        tiff.extend([0; 16]);
        tiff
    }

    fn encoded(format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        RgbImage::from_fn(40, 30, |x, y| Rgb([x as u8 * 6, y as u8 * 8, 90])).write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn jpeg_keeps_pixels_and_orientation() {
        let original = encoded(ImageFormat::Jpeg);
        let mut tagged = original[..2].to_vec();
        for (marker, body) in [(0xe1, [b"Exif\0\0".to_vec(), exif(6)].concat()), (0xe1, b"http://ns.adobe.com/xap/1.0/\0<x/>".to_vec()), (0xfe, b"hi".to_vec())] {
            tagged.extend([0xff, marker]);
            tagged.extend((body.len() as u16 + 2).to_be_bytes());
            tagged.extend(body);
        }
        tagged.extend(&original[2..]);
        tagged.extend(b"trailing video");
        let cleaned = strip(&tagged).unwrap();
        assert!(["EXIF", "GPS", "XMP"].iter().all(|n| cleaned.removed.contains(n)), "{:?}", cleaned.removed);
        assert_eq!(cleaned.removed.len(), 5);
        assert!(cleaned.bytes.ends_with(&original[2..]));
        let start = cleaned.bytes.windows(4).position(|w| w == b"Exif").unwrap() + 6;
        assert_eq!(inspect_exif(&cleaned.bytes[start..]), (6, false));
        // Không có gì để gỡ thì file giữ nguyên từng byte.
        assert_eq!(strip(&original).unwrap(), Cleaned { bytes: original, removed: Vec::new() });
        assert!(strip(&tagged[..200]).is_err());
    }

    #[test]
    fn png_and_webp() {
        let original = encoded(ImageFormat::Png);
        let mut tagged = original[..33].to_vec();
        for (kind, body) in [(b"eXIf", exif(1)), (b"tEXt", b"Comment\0abc".to_vec())] {
            tagged.extend((body.len() as u32).to_be_bytes());
            let all = [kind.to_vec(), body].concat();
            tagged.extend(&all);
            tagged.extend(crc(&all).to_be_bytes());
        }
        tagged.extend(&original[33..]);
        let cleaned = strip(&tagged).unwrap();
        assert_eq!(cleaned.bytes, original);
        assert_eq!(cleaned.removed.len(), 3);

        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x0c\0\0\0\x01\0\0\x01\0\0VP8 \x03\0\0\0abc\0XMP \x02\0\0\0hi".to_vec();
        let exif = exif(8);
        webp.extend(b"EXIF");
        webp.extend((exif.len() as u32).to_le_bytes());
        webp.extend(&exif);
        let cleaned = strip(&webp).unwrap();
        assert_eq!(cleaned.bytes[20], 0x08);
        assert_eq!(u32::from_le_bytes(cleaned.bytes[4..8].try_into().unwrap()) as usize, cleaned.bytes.len() - 8);
        assert!(!cleaned.bytes.windows(4).any(|w| w == b"XMP "));
        // Khối VP8X rỗng nằm cuối file: không có byte cờ nào để sửa.
        assert!(strip(b"RIFF\x0c\0\0\0WEBPVP8X\0\0\0\0").is_ok());
        assert_eq!(inspect_exif(&cleaned.bytes[cleaned.bytes.len() - 26..]), (8, false));
    }
}
