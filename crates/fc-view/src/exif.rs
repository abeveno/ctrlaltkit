//! Thông tin chụp ảnh trong EXIF, viết ra cho người đọc.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use fc_model::lang::tr;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub lines: Vec<(&'static str, String)>,
    /// Vĩ độ, kinh độ.
    pub place: Option<(f64, f64)>,
}

/// EXIF của file ảnh, đọc thẳng từ file; RAW cũng là TIFF nên đọc được luôn.
pub fn in_file(path: &Path) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path).ok()?.take(4 << 20).read_to_end(&mut data).ok()?;
    if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") || data.starts_with(b"IIU\0") || data.starts_with(b"IIRO") {
        // Máy Panasonic, Olympus đổi chữ ký TIFF.
        if data[0] == b'I' {
            data[2..4].copy_from_slice(&[42, 0]);
        }
        return Some(data);
    }
    let start = data.windows(6).position(|w| w == b"Exif\0\0")? + 6;
    data.get(start..start + 4).filter(|h| *h == b"II*\0" || *h == b"MM\0*")?;
    Some(data.split_off(start))
}

struct Tiff<'a> {
    data: &'a [u8],
    little: bool,
}

struct Field<'a> {
    tag: u16,
    kind: u16,
    bytes: &'a [u8],
}

impl<'a> Tiff<'a> {
    fn short(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.data.get(at..at + 2)?.try_into().ok()?;
        Some(if self.little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }

    fn long(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.data.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }

    fn directory(&self, at: usize) -> Vec<Field<'a>> {
        let count = self.short(at).unwrap_or(0) as usize;
        let field = |index: usize| -> Option<Field<'a>> {
            let entry = at + 2 + index * 12;
            let (tag, kind, length) = (self.short(entry)?, self.short(entry + 2)?, self.long(entry + 4)? as usize);
            let size = match kind {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => return None,
            };
            let total = length.checked_mul(size)?;
            let start = if total <= 4 { entry + 8 } else { self.long(entry + 8)? as usize };
            Some(Field { tag, kind, bytes: self.data.get(start..start.checked_add(total)?)? })
        };
        (0..count).filter_map(field).collect()
    }

    fn numbers(&self, field: &Field) -> Vec<f64> {
        let inner = Tiff { data: field.bytes, little: self.little };
        let long = |at: usize| inner.long(at).unwrap_or(0);
        match field.kind {
            3 => (0..field.bytes.len() / 2).filter_map(|i| inner.short(i * 2)).map(f64::from).collect(),
            4 => (0..field.bytes.len() / 4).map(|i| long(i * 4) as f64).collect(),
            9 => (0..field.bytes.len() / 4).map(|i| long(i * 4) as i32 as f64).collect(),
            5 => (0..field.bytes.len() / 8).map(|i| long(i * 8) as f64 / long(i * 8 + 4).max(1) as f64).collect(),
            10 => (0..field.bytes.len() / 8).map(|i| long(i * 8) as i32 as f64 / (long(i * 8 + 4) as i32 as f64)).filter(|n| n.is_finite()).collect(),
            _ => field.bytes.iter().map(|b| *b as f64).collect(),
        }
    }
}

fn text(field: &Field) -> String {
    String::from_utf8_lossy(field.bytes).trim_matches(['\0', ' ']).trim().to_owned()
}

/// Bỏ số 0 thừa: 2.80 thành 2.8.
fn short(number: f64) -> String {
    let text = format!("{number:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub fn read(exif: &[u8]) -> Info {
    let mut info = Info::default();
    let tiff = Tiff { data: exif, little: exif.starts_with(b"II") };
    let Some(first) = tiff.long(4) else { return info };
    let main = tiff.directory(first as usize);
    let inner = |tag: u16| main.iter().find(|f| f.tag == tag).and_then(|f| tiff.numbers(f).first().copied()).map(|at| tiff.directory(at as usize)).unwrap_or_default();
    let (photo, gps) = (inner(0x8769), inner(0x8825));
    let find = |tag: u16| main.iter().chain(&photo).find(|f| f.tag == tag);
    let number = |tag: u16| find(tag).and_then(|f| tiff.numbers(f).first().copied());
    let words = |tag: u16| find(tag).map(text).filter(|t| !t.is_empty());

    let mut add = |label: &'static str, value: Option<String>| info.lines.extend(value.map(|v| (label, v)));
    let (maker, model) = (words(0x010f).unwrap_or_default(), words(0x0110).unwrap_or_default());
    // Nhiều hãng ghi luôn tên hãng trong tên máy.
    let brand = maker.split_whitespace().next().unwrap_or_default().to_lowercase();
    let camera = if brand.is_empty() || model.to_lowercase().starts_with(&brand) { model } else { format!("{maker} {model}").trim().to_owned() };
    add(tr("Camera", "Máy ảnh"), Some(camera).filter(|c| !c.is_empty()));
    add(tr("Lens", "Ống kính"), words(0xa434));
    add(tr("Taken", "Chụp lúc"), words(0x9003).or_else(|| words(0x0132)).filter(|t| !t.starts_with("0000")).map(|t| t.replacen(':', "-", 2)));
    add(tr("Exposure", "Tốc độ chụp"), number(0x829a).filter(|t| *t > 0.0).map(|t| if t < 0.4 { format!("1/{} s", (1.0 / t).round()) } else { format!("{} s", short(t)) }));
    add(tr("Aperture", "Khẩu độ"), number(0x829d).filter(|n| *n > 0.0).map(|n| format!("f/{}", short(n))));
    add("ISO", number(0x8827).map(short));
    add(tr("Focal length", "Tiêu cự"), number(0x920a).filter(|n| *n > 0.0).map(|n| {
        let full = number(0xa405).filter(|f| *f > 0.0 && (f - n).abs() >= 1.0);
        format!("{} mm{}", short(n), full.map_or(String::new(), |f| format!(" ({} mm · 35 mm)", short(f))))
    }));
    add(tr("Exposure bias", "Bù sáng"), number(0x9204).filter(|n| *n != 0.0).map(|n| format!("{}{} EV", if n > 0.0 { "+" } else { "" }, short(n))));
    add("Flash", number(0x9209).map(|n| if n as u32 & 1 == 1 { tr("fired", "có bật") } else { tr("off", "không bật") }.to_owned()));
    add(tr("Artist", "Tác giả"), words(0x013b));
    add(tr("Copyright", "Bản quyền"), words(0x8298));
    add(tr("Description", "Mô tả"), words(0x010e));
    add(tr("Software", "Phần mềm"), words(0x0131));

    let angle = |tag: u16, side: u16, negative: &str| -> Option<f64> {
        let parts = tiff.numbers(gps.iter().find(|f| f.tag == tag)?);
        let value = parts.first()? + parts.get(1).unwrap_or(&0.0) / 60.0 + parts.get(2).unwrap_or(&0.0) / 3600.0;
        Some(if gps.iter().find(|f| f.tag == side).map(text).as_deref() == Some(negative) { -value } else { value })
    };
    info.place = angle(2, 1, "S").zip(angle(4, 3, "W")).filter(|(a, b)| (*a != 0.0 || *b != 0.0) && a.abs() <= 90.0 && b.abs() <= 180.0);
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_settings_are_readable() {
        // Thư mục chính ở 8: máy, EXIF, GPS. Dữ liệu dài đặt sau 200.
        let mut data = vec![0u8; 400];
        data[..8].copy_from_slice(&[b'M', b'M', 0, 42, 0, 0, 0, 8]);
        let entry = |data: &mut Vec<u8>, at: usize, tag: u16, kind: u16, count: u32, value: u32| {
            data[at..at + 2].copy_from_slice(&tag.to_be_bytes());
            data[at + 2..at + 4].copy_from_slice(&kind.to_be_bytes());
            data[at + 4..at + 8].copy_from_slice(&count.to_be_bytes());
            data[at + 8..at + 12].copy_from_slice(&value.to_be_bytes());
        };
        data[9] = 3;
        entry(&mut data, 10, 0x0110, 2, 9, 200);
        entry(&mut data, 22, 0x8769, 4, 1, 60);
        entry(&mut data, 34, 0x8825, 4, 1, 120);
        data[200..209].copy_from_slice(b"Canon R5\0");
        data[61] = 3;
        entry(&mut data, 62, 0x829a, 5, 1, 220);
        entry(&mut data, 74, 0x829d, 5, 1, 228);
        entry(&mut data, 86, 0x8827, 3, 1, 400 << 16);
        data[121] = 4;
        entry(&mut data, 122, 1, 2, 2, u32::from_be_bytes(*b"S\0\0\0"));
        entry(&mut data, 134, 2, 5, 3, 240);
        entry(&mut data, 146, 3, 2, 2, u32::from_be_bytes(*b"E\0\0\0"));
        entry(&mut data, 158, 4, 5, 3, 264);
        for (at, above, below) in [(220, 1u32, 250u32), (228, 28, 10), (240, 10, 1), (248, 30, 1), (256, 0, 1), (264, 106, 1), (272, 0, 1), (280, 36, 1)] {
            data[at..at + 4].copy_from_slice(&above.to_be_bytes());
            data[at + 4..at + 8].copy_from_slice(&below.to_be_bytes());
        }
        let info = read(&data);
        let values: Vec<&str> = info.lines.iter().map(|l| l.1.as_str()).collect();
        assert_eq!(values, ["Canon R5", "1/250 s", "f/2.8", "400"]);
        assert_eq!(info.place, Some((-10.5, 106.01)));
        // Cắt ngang ở đâu cũng không được sập.
        (0..data.len()).for_each(|end| drop(read(&data[..end])));
    }
}
