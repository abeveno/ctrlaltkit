//! Các định dạng nhỏ: FLIF, WSQ, Cineon, clipboard, và file nén có sẵn ảnh ghép bên trong.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use image::{Rgba, RgbaImage};

use super::{Bytes, canvas, only_preview, parts, still, with_ffmpeg};
use crate::{Content, Opened, Text};

pub fn flif(data: &[u8]) -> Result<RgbaImage> {
    let image = flif::Flif::decode(data)?;
    let header = &image.info().header;
    let (width, height) = (header.width, header.height);
    let mut screen = canvas(width, height)?;
    let raw = image.raw();
    // Ảnh động thì chỉ lấy khung đầu.
    let count = raw.len() / (width as usize * height as usize * header.num_frames.max(1) as usize);
    for (pixel, value) in screen.pixels_mut().zip(raw.chunks_exact(count.max(1))) {
        pixel.0 = match value {
            [g] => [*g, *g, *g, 255],
            [r, g, b] => [*r, *g, *b, 255],
            [r, g, b, a] => [*r, *g, *b, *a],
            _ => bail!("FLIF"),
        };
    }
    Ok(screen)
}

/// Ảnh vân tay của FBI.
pub fn wsq(data: &[u8]) -> Result<RgbaImage> {
    let image = wsq_codec::decode(data)?;
    let mut screen = canvas(image.width as u32, image.height as u32)?;
    screen.pixels_mut().zip(&image.pixels).for_each(|(p, v)| p.0 = [*v, *v, *v, 255]);
    Ok(screen)
}

/// Phim quét Kodak: 10 bit mỗi kênh theo thang log.
pub fn cineon(data: &[u8]) -> Result<RgbaImage> {
    let bytes = Bytes(data);
    let big = data.starts_with(&[0x80, 0x2a]);
    let number = |at: usize| if big { bytes.be32(at) } else { bytes.le32(at) };
    let (start, channels, depth) = (number(4)? as usize, bytes.byte(193)? as usize, bytes.byte(198)?);
    let (width, height) = (number(200)?, number(204)?);
    if depth != 10 || !matches!(channels, 1 | 3) {
        bail!("Cineon: {channels} × {depth} bit");
    }
    let mut image = canvas(width, height)?;
    // Điểm trắng 685, điểm đen 95, mỗi bậc 0,002 mật độ, phim có gamma 0,6.
    let table: Vec<u8> = (0..1024).map(|code| {
        let light = |code: f32| 10f32.powf((code - 685.0) * 0.002 / 0.6);
        let black = light(95.0);
        (crate::picture::to_srgb((light(code as f32) - black) / (1.0 - black)) * 255.0).round() as u8
    }).collect();
    for (index, pixel) in image.pixels_mut().enumerate() {
        let sample = |channel: usize| -> Result<u8> {
            let at = index * channels + channel;
            Ok(table[(number(start + at / 3 * 4)? >> (22 - at % 3 * 10) & 1023) as usize])
        };
        *pixel = if channels == 3 { Rgba([sample(0)?, sample(1)?, sample(2)?, 255]) } else { let v = sample(0)?; Rgba([v, v, v, 255]) };
    }
    Ok(image)
}

/// DIB là BMP thiếu phần đầu file.
pub fn bitmap(body: &[u8]) -> Result<RgbaImage> {
    let info = Bytes(body);
    let (header, depth, used) = (info.le32(0)?, info.le16(14)?, info.le32(32)?);
    if !(40..=124).contains(&header) || depth > 32 || used > 256 && depth <= 8 {
        bail!("DIB");
    }
    let colors = if depth <= 8 { if used == 0 { 1 << depth } else { used } } else { 0 } * 4;
    let masks = if header == 40 && info.le32(16)? == 3 { 12 } else { 0 };
    let mut file = b"BM".to_vec();
    file.extend([body.len() as u32 + 14, 0, 14 + header + masks + colors].iter().flat_map(|n| n.to_le_bytes()));
    file.extend(body);
    Ok(image::load_from_memory_with_format(&file, image::ImageFormat::Bmp)?.into_rgba8())
}

/// Nội dung clipboard do Clipboard Viewer lưu lại.
pub fn clipboard(data: &[u8]) -> Result<Opened> {
    let bytes = Bytes(data);
    let old = match bytes.le16(0)? {
        0xc350 => true,
        0xc351..=0xc353 => false,
        _ => bail!("CLP"),
    };
    let mut text = None;
    for index in 0..bytes.le16(2)? as usize {
        let (kind, length, offset) = if old {
            let at = 4 + index * 89;
            (bytes.le16(at)? as u32, bytes.le32(at + 2)?, bytes.le32(at + 6)?)
        } else {
            let at = 4 + index * 172;
            (bytes.le32(at)?, bytes.le32(at + 4)?, bytes.le32(at + 8)?)
        };
        let Ok(body) = bytes.slice(offset as usize, length as usize) else { continue };
        match kind {
            8 | 17 => return bitmap(body).map(still),
            13 => text = Some((String::from_utf16_lossy(&body.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>()), "UTF-16 LE")),
            1 if text.is_none() => text = Some((fc_book::decode(body), "ANSI")),
            _ => {}
        }
    }
    let (text, encoding) = text.context("CLP")?;
    Ok(Content::Text(Text { text: text.trim_end_matches('\0').replace("\r\n", "\n"), encoding, truncated: false }).into())
}

/// Krita và OpenRaster luôn lưu kèm ảnh đã ghép các lớp.
pub fn zipped(path: &Path) -> Result<Opened> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    for (name, full) in [("mergedimage.png", true), ("preview.png", false), ("Thumbnails/thumbnail.png", false)] {
        let Ok(entry) = archive.by_name(name) else { continue };
        let mut data = Vec::new();
        entry.take(1 << 30).read_to_end(&mut data)?;
        let image = image::load_from_memory_with_format(&data, image::ImageFormat::Png)?.into_rgba8();
        return Ok(Opened { note: (!full).then(only_preview), ..still(image) });
    }
    bail!("no merged picture")
}

/// Paint.NET ghi các lớp theo kiểu riêng của .NET; phần đầu có một ảnh thu nhỏ.
pub fn paint_net(data: &[u8]) -> Result<Opened> {
    let length = Bytes(data).le32(3)? as usize >> 8;
    let length = if length == 0 { 64 << 10 } else { length };
    let header = String::from_utf8_lossy(data.get(7..(7 + length).min(data.len())).context("PDN")?).into_owned();
    let encoded = header.split("png=\"").nth(1).and_then(|r| r.split('"').next()).context("PDN: no preview")?;
    let image = image::load_from_memory_with_format(&base64(encoded), image::ImageFormat::Png)?.into_rgba8();
    Ok(Opened { note: Some(only_preview()), ..still(image) })
}

fn base64(text: &str) -> Vec<u8> {
    let digit = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let digits: Vec<u32> = text.bytes().filter_map(digit).map(u32::from).collect();
    digits.chunks(4).flat_map(|c| {
        let value = c.iter().enumerate().fold(0, |v, (i, d)| v | d << (18 - i * 6));
        value.to_be_bytes()[1..c.len().max(1)].to_vec()
    }).collect()
}

/// Nhiều trang PCX gộp lại.
pub fn dcx(data: &[u8], ffmpeg: Option<PathBuf>) -> Result<Opened> {
    let bytes = Bytes(data);
    if bytes.le32(0)? != 987_654_321 {
        bail!("DCX");
    }
    let mut places: Vec<usize> = (0..1023).map_while(|i| bytes.le32(4 + i * 4).ok().filter(|p| *p != 0)).map(|p| p as usize).collect();
    places.push(data.len());
    let pages: Vec<Vec<u8>> = places.windows(2).filter_map(|w| data.get(w[0]..w[1]).or_else(|| data.get(w[0]..))).map(<[u8]>::to_vec).collect();
    if pages.is_empty() {
        bail!("DCX: no page");
    }
    Ok(parts(vec![None; pages.len()], move |index| Ok(with_ffmpeg(&pages[index], "view.pcx", ffmpeg.as_ref())?.into_rgba8())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_and_clipboards_are_read() {
        assert_eq!(base64("aGVsbG8gd29ybGQ="), b"hello world");
        assert_eq!(base64("aGk="), b"hi");
        let mut bmp = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(3, 2, image::Rgb([9, 99, 199])).write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
        let dib = &bmp.get_ref()[14..];
        let mut file = vec![0x50, 0xc3, 1, 0, 8, 0];
        file.extend((dib.len() as u32).to_le_bytes());
        file.extend(93u32.to_le_bytes());
        file.resize(93, 0);
        file.extend(dib);
        let Content::Picture(picture) = clipboard(&file).unwrap().content else { panic!() };
        assert_eq!(picture.frames[0].image.get_pixel(2, 1).0, [9, 99, 199, 255]);
    }

    #[test]
    fn film_scans_are_read() {
        let mut file = vec![0u8; 256];
        file[..4].copy_from_slice(&[0x80, 0x2a, 0x5f, 0xd7]);
        file[4..8].copy_from_slice(&256u32.to_be_bytes());
        (file[193], file[198]) = (3, 10);
        file[200..204].copy_from_slice(&2u32.to_be_bytes());
        file[204..208].copy_from_slice(&1u32.to_be_bytes());
        for [r, g, b] in [[685u32, 685, 685], [95, 445, 685]] {
            file.extend((r << 22 | g << 12 | b << 2).to_be_bytes());
        }
        let image = cineon(&file).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [255, 255, 255, 255]);
        let [r, g, b, _] = image.get_pixel(1, 0).0;
        assert!(r == 0 && (90..160).contains(&g) && b == 255, "{g}");
    }
}
