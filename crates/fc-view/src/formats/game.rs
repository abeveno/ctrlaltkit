//! Hình trong WAD của Doom, Half-Life, Quake và ảnh WAL của Quake 2.

use anyhow::{Context, Result, bail};
use image::{Rgba, RgbaImage};

use super::{Bytes, canvas, parts};
use crate::Opened;

#[derive(Clone)]
enum Lump {
    /// Hình của Doom: từng cột gồm các đoạn.
    Patch(Vec<u8>),
    /// Nền 64×64.
    Flat(Vec<u8>),
    /// Hoạ tiết của Quake, Half-Life.
    Texture(Vec<u8>),
}

fn gray() -> Vec<u8> {
    (0..=255u8).flat_map(|v| [v; 3]).collect()
}

fn name_of(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw.split(|b| *b == 0).next().unwrap_or_default()).into_owned()
}

fn color(palette: &[u8], index: u8) -> Rgba<u8> {
    let at = index as usize * 3;
    palette.get(at..at + 3).map_or(Rgba([0, 0, 0, 255]), |c| Rgba([c[0], c[1], c[2], 255]))
}

fn patch(data: &[u8], palette: &[u8]) -> Result<RgbaImage> {
    let bytes = Bytes(data);
    let (width, height) = (bytes.le16(0)? as u32, bytes.le16(2)? as u32);
    if width > 4096 || height > 4096 {
        bail!("not a picture");
    }
    let mut image = canvas(width, height)?;
    // Các cột dài hơn hẳn chiều cao hình nghĩa là đây không phải hình.
    let mut room = (width as usize + 1) * (height as usize + 64) * 4;
    for x in 0..width {
        let mut at = bytes.le32(8 + x as usize * 4)? as usize;
        while bytes.byte(at)? != 255 {
            let (top, count) = (data[at] as u32, bytes.byte(at + 1)? as usize);
            room = room.checked_sub(count + 1).context("not a picture")?;
            for (index, value) in bytes.slice(at + 3, count)?.iter().enumerate() {
                let y = top + index as u32;
                if y < height {
                    image.put_pixel(x, y, color(palette, *value));
                }
            }
            at += count + 4;
        }
    }
    Ok(image)
}

/// Hoạ tiết có 4 cỡ; sau cỡ nhỏ nhất của Half-Life là bảng màu riêng.
fn texture(data: &[u8], palette: &[u8]) -> Result<RgbaImage> {
    let bytes = Bytes(data);
    let (width, height) = (bytes.le32(16)?, bytes.le32(20)?);
    let (first, last) = (bytes.le32(24)? as usize, bytes.le32(36)? as usize);
    let mut image = canvas(width, height)?;
    let own = last + (width as usize / 8) * (height as usize / 8);
    let palette = if bytes.le16(own).is_ok_and(|n| n == 256) { bytes.slice(own + 2, 768).unwrap_or(palette) } else { palette };
    // Tên bắt đầu bằng "{": màu cuối bảng là trong suốt.
    let masked = data.first() == Some(&b'{');
    let pixels = bytes.slice(first, width as usize * height as usize)?;
    for (pixel, value) in image.pixels_mut().zip(pixels) {
        *pixel = if masked && *value == 255 { Rgba([0; 4]) } else { color(palette, *value) };
    }
    Ok(image)
}

pub fn wad(data: Vec<u8>) -> Result<Opened> {
    let bytes = Bytes(&data);
    let (count, directory) = (bytes.le32(4)? as usize, bytes.le32(8)? as usize);
    let mut palette = gray();
    let (mut names, mut lumps) = (Vec::new(), Vec::new());
    // Các mục có thể cùng trỏ vào một chỗ để làm đầy bộ nhớ.
    let mut room = data.len().saturating_mul(4);
    match &data[..4] {
        b"WAD2" | b"WAD3" => {
            for index in 0..count {
                let entry = Bytes(bytes.slice(directory + index * 32, 32)?);
                let body = bytes.slice(entry.le32(0)? as usize, entry.le32(4)? as usize)?;
                room = room.checked_sub(body.len()).context("WAD")?;
                let name = name_of(&entry.0[16..]);
                match entry.byte(12)? {
                    0x40 if body.len() >= 768 => palette = body[..768].to_vec(),
                    0x43 | 0x44 if entry.byte(13)? == 0 => {
                        names.push(Some(name));
                        lumps.push(Lump::Texture(body.to_vec()));
                    }
                    _ => {}
                }
            }
        }
        b"IWAD" | b"PWAD" => {
            let mut flats = false;
            for index in 0..count {
                let entry = Bytes(bytes.slice(directory + index * 16, 16)?);
                let name = name_of(&entry.0[8..]);
                let Ok(body) = bytes.slice(entry.le32(0)? as usize, entry.le32(4)? as usize) else { continue };
                room = room.checked_sub(body.len()).context("WAD")?;
                match name.as_str() {
                    "PLAYPAL" if body.len() >= 768 => palette = body[..768].to_vec(),
                    "F_START" | "FF_START" => flats = true,
                    "F_END" | "FF_END" => flats = false,
                    _ if flats && body.len() == 4096 => {
                        names.push(Some(name));
                        lumps.push(Lump::Flat(body.to_vec()));
                    }
                    // Không có gì ghi lump nào là hình, nên thử đọc.
                    _ if body.len() > 16 && patch(body, &palette).is_ok() => {
                        names.push(Some(name));
                        lumps.push(Lump::Patch(body.to_vec()));
                    }
                    _ => {}
                }
            }
        }
        _ => bail!("WAD"),
    }
    if lumps.is_empty() {
        bail!("WAD: no picture");
    }
    Ok(parts(names, move |index| match &lumps[index] {
        Lump::Patch(data) => patch(data, &palette),
        Lump::Texture(data) => texture(data, &palette),
        Lump::Flat(data) => Ok(RgbaImage::from_fn(64, 64, |x, y| color(&palette, data[(y * 64 + x) as usize]))),
    }))
}

/// Bảng màu của Quake 2 nằm trong trò chơi chứ không trong file, nên chỉ hiện được độ sáng.
pub fn wal(data: &[u8]) -> Result<RgbaImage> {
    let bytes = Bytes(data);
    let (width, height, first) = (bytes.le32(32)?, bytes.le32(36)?, bytes.le32(40)? as usize);
    let mut image = canvas(width, height)?;
    let pixels = bytes.slice(first, width as usize * height as usize).context("WAL")?;
    let palette = gray();
    image.pixels_mut().zip(pixels).for_each(|(p, v)| *p = color(&palette, *v));
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Content;

    #[test]
    fn entries_sharing_one_place_cannot_fill_the_memory() {
        let mut file = b"WAD3".to_vec();
        file.extend(1000u32.to_le_bytes());
        file.extend((12u32 + 65536).to_le_bytes());
        file.extend(vec![0; 65536]);
        for _ in 0..1000 {
            file.extend(12u32.to_le_bytes());
            file.extend(65536u32.to_le_bytes());
            file.extend([0, 0, 0, 0, 0x43, 0, 0, 0]);
            file.extend([b'a'; 16]);
        }
        assert!(wad(file).is_err());
    }

    #[test]
    fn doom_pictures_are_found() {
        let palette: Vec<u8> = (0..=255u8).flat_map(|v| [v, 0, 255 - v]).collect();
        // Hình 2×3, mỗi cột một đoạn hai điểm bắt đầu từ dòng 1.
        let mut picture = vec![2, 0, 3, 0, 0, 0, 0, 0, 16, 0, 0, 0, 23, 0, 0, 0];
        picture.extend([1, 2, 0, 10, 20, 0, 255, 1, 2, 0, 30, 40, 0, 255]);
        let mut file = b"PWAD\x02\0\0\0".to_vec();
        file.extend((12 + palette.len() as u32 + picture.len() as u32).to_le_bytes());
        file.extend(&palette);
        file.extend(&picture);
        for (at, length, name) in [(12u32, 768u32, b"PLAYPAL\0"), (780, picture.len() as u32, b"TITLE\0\0\0")] {
            file.extend(at.to_le_bytes());
            file.extend(length.to_le_bytes());
            file.extend(name);
        }
        let Content::Pages(mut pages) = wad(file).unwrap().content else { panic!() };
        assert_eq!((pages.count(), pages.name(0).as_deref()), (1, Some("TITLE")));
        let image = pages.render(0, 1.0).unwrap();
        assert_eq!((image.get_pixel(0, 0).0, image.get_pixel(1, 2).0), ([0; 4], [40, 0, 215, 255]));
    }
}
