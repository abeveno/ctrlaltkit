//! Ảnh y tế DICOM (và ACR-NEMA đời trước): một hay nhiều lát cắt.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use image::{DynamicImage, RgbaImage};

use super::{Bytes, canvas, parts, with_ffmpeg};
use crate::Opened;

#[derive(Default)]
struct Scan {
    syntax: String,
    rows: u32,
    columns: u32,
    samples: usize,
    allocated: usize,
    stored: usize,
    signed: bool,
    /// Màu của từng kênh nằm riêng thay vì xen kẽ.
    planar: bool,
    color: String,
    frames: usize,
    /// Mức sáng giữa và bề rộng vùng sáng.
    window: Option<(f32, f32)>,
    slope: f32,
    intercept: f32,
    palettes: [Vec<u8>; 3],
    pixels: Vec<u8>,
    /// Ảnh nén: từng mảnh.
    fragments: Vec<Vec<u8>>,
}

struct Walker<'a> {
    data: Bytes<'a>,
    at: usize,
    explicit: bool,
    big: bool,
}

const LONG: [&[u8]; 9] = [b"OB", b"OW", b"OF", b"OD", b"OL", b"SQ", b"UN", b"UT", b"UC"];

impl<'a> Walker<'a> {
    fn short(&self, at: usize) -> Result<u16> {
        if self.big { self.data.be16(at) } else { self.data.le16(at) }
    }

    fn long(&self, at: usize) -> Result<u32> {
        if self.big { self.data.be32(at) } else { self.data.le32(at) }
    }

    /// Mã của mục kế tiếp, và độ dài (`None` nếu kéo tới dấu kết thúc).
    fn next(&mut self) -> Result<((u16, u16), Option<usize>)> {
        let tag = (self.short(self.at)?, self.short(self.at + 2)?);
        let length;
        if self.explicit && tag.0 != 0xfffe {
            let kind = self.data.slice(self.at + 4, 2)?;
            if LONG.contains(&kind) {
                length = self.long(self.at + 8)?;
                self.at += 12;
            } else {
                length = self.short(self.at + 6)? as u32;
                self.at += 8;
            }
        } else {
            length = self.long(self.at + 4)?;
            self.at += 8;
        }
        Ok((tag, (length != u32::MAX).then_some(length as usize)))
    }

    /// Bỏ qua một dãy không ghi độ dài.
    fn skip(&mut self) -> Result<()> {
        let mut depth = 1;
        while depth > 0 {
            match self.next()? {
                ((0xfffe, 0xe0dd | 0xe00d), _) => depth -= 1,
                (_, None) => depth += 1,
                // Nội dung của mục con có độ dài thì nhảy qua luôn.
                (_, Some(length)) => self.at = self.at.saturating_add(length),
            }
        }
        Ok(())
    }
}

fn text(body: &[u8]) -> String {
    String::from_utf8_lossy(body).trim_matches(['\0', ' ']).to_owned()
}

fn first_number(body: &[u8]) -> Option<f32> {
    text(body).split('\\').next()?.trim().parse().ok()
}

fn read(data: &[u8]) -> Result<Scan> {
    let mut scan = Scan { samples: 1, frames: 1, slope: 1.0, allocated: 16, ..Default::default() };
    let mut walker = Walker { data: Bytes(data), at: 0, explicit: false, big: false };
    if data.get(128..132) == Some(b"DICM") {
        // Nhóm 0002 luôn ghi kiểu rõ ràng, byte thấp trước.
        (walker.at, walker.explicit) = (132, true);
        while walker.short(walker.at)? == 2 {
            let (tag, length) = walker.next()?;
            let body = walker.data.slice(walker.at, length.context("DICOM")?)?;
            if tag.1 == 0x10 {
                scan.syntax = text(body);
            }
            walker.at += body.len();
        }
        walker.explicit = scan.syntax != "1.2.840.10008.1.2";
        walker.big = scan.syntax == "1.2.840.10008.1.2.2";
    } else {
        // Không có phần đầu: nhìn mục đầu tiên để đoán.
        walker.explicit = data.get(4..6).is_some_and(|k| k.iter().all(u8::is_ascii_uppercase));
        walker.big = data.first() == Some(&0);
    }
    let (mut center, mut width) = (None, None);
    while walker.at + 8 <= data.len() {
        let (tag, length) = walker.next()?;
        let start = walker.at;
        if tag == (0x7fe0, 0x10) {
            match length {
                Some(length) => scan.pixels = data[start.min(data.len())..start.saturating_add(length).min(data.len())].to_vec(),
                None => {
                    while let Ok(((0xfffe, 0xe000), Some(length))) = walker.next() {
                        scan.fragments.push(walker.data.slice(walker.at, length)?.to_vec());
                        walker.at += length;
                    }
                }
            }
            break;
        }
        let Some(length) = length else {
            walker.skip()?;
            continue;
        };
        let body = walker.data.slice(start, length)?;
        let number = || walker.short(start).map(|n| n as usize);
        match tag {
            (0x28, 0x02) => scan.samples = number()?,
            (0x28, 0x04) => scan.color = text(body),
            (0x28, 0x06) => scan.planar = number()? == 1,
            (0x28, 0x08) => scan.frames = first_number(body).unwrap_or(1.0).max(1.0) as usize,
            (0x28, 0x10) => scan.rows = number()? as u32,
            (0x28, 0x11) => scan.columns = number()? as u32,
            (0x28, 0x100) => scan.allocated = number()?,
            (0x28, 0x101) => scan.stored = number()?,
            (0x28, 0x103) => scan.signed = number()? == 1,
            (0x28, 0x1050) => center = first_number(body),
            (0x28, 0x1051) => width = first_number(body),
            (0x28, 0x1052) => scan.intercept = first_number(body).unwrap_or(0.0),
            (0x28, 0x1053) => scan.slope = first_number(body).unwrap_or(1.0),
            // Bảng màu 16 bit, chỉ cần byte cao; có máy ghi thẳng 8 bit.
            (0x28, 0x1201..=0x1203) => scan.palettes[(tag.1 - 0x1201) as usize] = if body.len() > 256 { body.chunks_exact(2).map(|b| b[if walker.big { 0 } else { 1 }]).collect() } else { body.to_vec() },
            _ => {}
        }
        walker.at = start + length;
    }
    scan.window = center.zip(width).filter(|(_, w)| *w >= 1.0);
    if scan.stored == 0 {
        scan.stored = scan.allocated;
    }
    if scan.rows == 0 || scan.columns == 0 || (scan.pixels.is_empty() && scan.fragments.is_empty()) {
        bail!("DICOM: no picture");
    }
    canvas(scan.columns, scan.rows)?;
    // Số khung là chữ do file tự ghi; chỉ tin phần có dữ liệu thật.
    if !(1..=4).contains(&scan.samples) || !(1..=64).contains(&scan.allocated) {
        bail!("DICOM: {} x {} bits", scan.samples, scan.allocated);
    }
    let most = if scan.fragments.is_empty() { scan.pixels.len() / scan.size() } else { scan.fragments.len() - 1 };
    scan.frames = scan.frames.min(most).max(1);
    if walker.big && scan.allocated == 16 {
        scan.pixels.chunks_exact_mut(2).for_each(|b| b.swap(0, 1));
    }
    Ok(scan)
}

impl Scan {
    /// Số byte của một khung chưa nén.
    fn size(&self) -> usize {
        self.rows as usize * self.columns as usize * self.samples * self.allocated.div_ceil(8)
    }

    /// Dữ liệu điểm ảnh của một khung, đã giải nén.
    fn frame(&self, index: usize, ffmpeg: Option<&PathBuf>) -> Result<RgbaImage> {
        let size = self.size();
        if self.fragments.is_empty() {
            return self.paint(self.pixels.get(index * size..).context("DICOM")?);
        }
        // Mảnh đầu là bảng vị trí. Một khung có thể bị chia nhiều mảnh.
        let fragments = &self.fragments[1..];
        let whole = if self.frames == 1 { fragments.concat() } else { fragments.get(index).context("DICOM")?.clone() };
        match self.syntax.as_str() {
            "1.2.840.10008.1.2.5" => self.paint(&self.run_lengths(&whole, size)?),
            syntax if syntax.starts_with("1.2.840.10008.1.2.4.9") => self.shade(with_ffmpeg(&whole, "view.j2k", ffmpeg)?),
            "1.2.840.10008.1.2.4.80" | "1.2.840.10008.1.2.4.81" => self.shade(with_ffmpeg(&whole, "view.jls", ffmpeg)?),
            _ => self.shade(match image::load_from_memory_with_format(&whole, image::ImageFormat::Jpeg) {
                Ok(image) => image,
                Err(_) => with_ffmpeg(&whole, "view.jpg", ffmpeg)?,
            }),
        }
    }

    /// Ảnh đã giải nén bằng bộ đọc ảnh thường; ảnh xám 16 bit vẫn phải chỉnh sáng theo máy chụp.
    fn shade(&self, image: DynamicImage) -> Result<RgbaImage> {
        match image {
            DynamicImage::ImageLuma16(gray) => {
                // ffmpeg kéo giãn 12 bit ra 16 bit.
                let shift = 16 - self.stored.min(16);
                let data: Vec<u8> = gray.into_raw().into_iter().flat_map(|v| (v >> shift).to_le_bytes()).collect();
                Scan { allocated: 16, samples: 1, ..self.described() }.paint(&data)
            }
            image if self.samples == 1 => {
                let data = image.into_luma8().into_raw();
                Scan { allocated: 8, stored: 8, samples: 1, ..self.described() }.paint(&data)
            }
            image => Ok(image.into_rgba8()),
        }
    }

    fn described(&self) -> Scan {
        Scan { rows: self.rows, columns: self.columns, stored: self.stored, signed: self.signed, color: self.color.clone(), window: self.window, slope: self.slope, intercept: self.intercept, palettes: self.palettes.clone(), ..Default::default() }
    }

    fn run_lengths(&self, data: &[u8], size: usize) -> Result<Vec<u8>> {
        let bytes = Bytes(data);
        let planes = bytes.le32(0)? as usize;
        let (pixels, depth) = (self.rows as usize * self.columns as usize, self.allocated.div_ceil(8));
        // Kiểu nén này nở ra nhiều nhất 64 lần.
        if planes != self.samples * depth || size > data.len().saturating_mul(64) {
            bail!("DICOM: RLE");
        }
        let mut plain = vec![0; size];
        for plane in 0..planes {
            let mut at = bytes.le32(4 + plane * 4)? as usize;
            let values = super::unpack_bits(data, &mut at, pixels)?;
            // Byte cao của mỗi kênh ghi trước.
            let (channel, place) = (plane / depth, depth - 1 - plane % depth);
            for (index, value) in values.into_iter().enumerate() {
                let at = if self.planar { (channel * pixels + index) * depth } else { (index * self.samples + channel) * depth };
                plain[at + place] = value;
            }
        }
        Ok(plain)
    }

    fn paint(&self, data: &[u8]) -> Result<RgbaImage> {
        let mut image = canvas(self.columns, self.rows)?;
        let pixels = self.rows as usize * self.columns as usize;
        if self.samples >= 3 {
            let data = Bytes(data).slice(0, pixels * self.samples * self.allocated.div_ceil(8))?;
            let depth = self.allocated.div_ceil(8);
            for (index, pixel) in image.pixels_mut().enumerate() {
                let value = |c: usize| data[if self.planar { (c * pixels + index) * depth } else { (index * self.samples + c) * depth } + depth - 1];
                let [a, b, c] = [value(0), value(1), value(2)];
                pixel.0 = if self.color.starts_with("YBR") {
                    let (y, u, v) = (a as f32, b as f32 - 128.0, c as f32 - 128.0);
                    [(y + 1.402 * v) as u8, (y - 0.344 * u - 0.714 * v) as u8, (y + 1.772 * u) as u8, 255]
                } else {
                    [a, b, c, 255]
                };
            }
            return Ok(image);
        }
        let raw: Vec<i32> = match self.allocated {
            1 => data.iter().flat_map(|b| (0..8).map(move |i| (b >> i & 1) as i32)).take(pixels).collect(),
            8 => data.iter().take(pixels).map(|b| if self.signed { *b as i8 as i32 } else { *b as i32 }).collect(),
            16 => {
                let unused = 16 - self.stored.clamp(1, 16);
                data.chunks_exact(2).take(pixels).map(|b| u16::from_le_bytes([b[0], b[1]])).map(|v| if self.signed { ((v << unused) as i16 >> unused) as i32 } else { (v << unused >> unused) as i32 }).collect()
            }
            32 => data.chunks_exact(4).take(pixels).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect(),
            other => bail!("DICOM: {other} bits"),
        };
        if raw.len() < pixels {
            bail!("DICOM: the file ends too early");
        }
        if self.color.starts_with("PALETTE") && !self.palettes[0].is_empty() {
            for (pixel, value) in image.pixels_mut().zip(&raw) {
                let color = |c: usize| self.palettes[c].get(*value as usize).copied().unwrap_or(0);
                pixel.0 = [color(0), color(1), color(2), 255];
            }
            return Ok(image);
        }
        let values = raw.iter().map(|v| *v as f32 * self.slope + self.intercept);
        // Máy chụp không ghi vùng sáng thì trải từ tối nhất tới sáng nhất.
        let (low, high) = match self.window {
            Some((center, width)) => (center - width / 2.0, center + width / 2.0),
            None => values.clone().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v))),
        };
        let inverted = self.color == "MONOCHROME1";
        for (pixel, value) in image.pixels_mut().zip(values) {
            let gray = ((value - low) / (high - low).max(f32::EPSILON) * 255.0).clamp(0.0, 255.0) as u8;
            let gray = if inverted { 255 - gray } else { gray };
            pixel.0 = [gray, gray, gray, 255];
        }
        Ok(image)
    }
}

pub fn open(data: Vec<u8>, ffmpeg: Option<&Path>) -> Result<Opened> {
    let scan = read(&data)?;
    drop(data);
    let ffmpeg = ffmpeg.map(Path::to_owned);
    Ok(parts(vec![None; scan.frames], move |index| scan.frame(index, ffmpeg.as_ref())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(group: u16, item: u16, kind: &[u8; 2], body: &[u8]) -> Vec<u8> {
        let mut out = [group.to_le_bytes(), item.to_le_bytes()].concat();
        out.extend(kind);
        if LONG.contains(&&kind[..]) {
            out.extend([0, 0]);
            out.extend((body.len() as u32).to_le_bytes());
        } else {
            out.extend((body.len() as u16).to_le_bytes());
        }
        out.extend(body);
        out
    }

    #[test]
    fn slices_are_shown_with_the_right_brightness() {
        let mut file = [vec![0; 128], b"DICM".to_vec(), element(2, 0x10, b"UI", b"1.2.840.10008.1.2.1\0")].concat();
        let number = |item: u16, n: u16| element(0x28, item, b"US", &n.to_le_bytes());
        // Một dãy không ghi độ dài, có mục con bên trong.
        file.extend([&[8, 0, 0x40, 0x11, b'S', b'Q', 0, 0, 255, 255, 255, 255][..], &[0xfe, 0xff, 0, 0xe0, 255, 255, 255, 255], &element(8, 0x1150, b"UI", b"1.2\0"), &[0xfe, 0xff, 0x0d, 0xe0, 0, 0, 0, 0], &[0xfe, 0xff, 0xdd, 0xe0, 0, 0, 0, 0]].concat());
        for (item, n) in [(2, 1), (0x10, 2), (0x11, 3), (0x100, 16), (0x101, 12), (0x103, 1)] {
            file.extend(number(item, n));
        }
        file.extend(element(0x28, 8, b"IS", b"2 "));
        file.extend(element(0x28, 0x1050, b"DS", b"0 "));
        file.extend(element(0x28, 0x1051, b"DS", b"200 "));
        let values: Vec<i16> = vec![-100, 0, 100, -2000, 2000, 50, 1, 2, 3, 4, 5, 6];
        file.extend(element(0x7fe0, 0x10, b"OW", &values.iter().flat_map(|v| ((v & 0xfff) as u16).to_le_bytes()).collect::<Vec<_>>()));
        let scan = read(&file).unwrap();
        assert_eq!((scan.frames, scan.rows, scan.columns), (2, 2, 3));
        let image = scan.frame(0, None).unwrap();
        assert_eq!(image.pixels().map(|p| p.0[0]).collect::<Vec<_>>(), [0, 127, 255, 0, 255, 191]);
        assert!(scan.frame(1, None).is_ok() && scan.frame(2, None).is_err());
    }

    #[test]
    fn the_number_of_frames_is_not_trusted() {
        let mut file = [vec![0; 128], b"DICM".to_vec(), element(2, 0x10, b"UI", b"1.2.840.10008.1.2.1\0")].concat();
        for (item, n) in [(2u16, 1u16), (0x10, 2), (0x11, 2), (0x100, 8)] {
            file.extend(element(0x28, item, b"US", &n.to_le_bytes()));
        }
        file.extend(element(0x28, 8, b"IS", b"999999999999"));
        file.extend(element(0x7fe0, 0x10, b"OW", &[7; 12]));
        assert_eq!(read(&file).unwrap().frames, 3);
    }
}
