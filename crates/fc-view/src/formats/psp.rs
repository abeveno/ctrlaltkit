//! Paint Shop Pro: ghép các lớp ảnh; lớp vẽ vector thì bỏ qua.

use anyhow::{Context, Result, bail};
use image::{DynamicImage, RgbaImage};

use super::{Bytes, canvas, inflate, only_preview, still};
use crate::Opened;

struct Info {
    /// Phiên bản lớn: 3 là PSP 5, từ 4 trở đi mỗi khối có thêm độ dài phần đầu.
    major: u16,
    width: u32,
    height: u32,
    compression: u16,
    depth: u16,
    gray: bool,
    palette: Vec<[u8; 3]>,
}

/// Các khối `~BK` liền nhau: mã khối, phần đầu, toàn bộ nội dung.
fn blocks(data: &[u8], major: u16) -> Vec<(u16, usize, &[u8])> {
    let mut found = Vec::new();
    let mut at = 0;
    while data.get(at..at + 4) == Some(b"~BK\0") {
        let bytes = Bytes(data);
        let Ok(kind) = bytes.le16(at + 4) else { break };
        let (Ok(first), Ok(second)) = (bytes.le32(at + 6), if major < 4 { bytes.le32(at + 10) } else { Ok(0) }) else { break };
        let (start, head, total) = if major < 4 { (at + 14, first as usize, second as usize) } else { (at + 10, 0, first as usize) };
        let Some(body) = data.get(start..start.saturating_add(total).min(data.len())) else { break };
        found.push((kind, head, body));
        at = start.saturating_add(total);
    }
    found
}

pub fn decode(data: &[u8]) -> Result<Opened> {
    match layers(data) {
        Ok(image) => Ok(still(image)),
        Err(error) => match preview(data) {
            Some(image) => Ok(Opened { note: Some(only_preview()), ..still(image) }),
            None => Err(error),
        },
    }
}

fn preview(data: &[u8]) -> Option<RgbaImage> {
    let images = (0..data.len().saturating_sub(3)).filter(|i| data[*i..].starts_with(&[0xff, 0xd8, 0xff]));
    images.filter_map(|i| image::load_from_memory_with_format(&data[i..], image::ImageFormat::Jpeg).ok()).max_by_key(|i| i.width() * i.height()).map(DynamicImage::into_rgba8)
}

fn layers(data: &[u8]) -> Result<RgbaImage> {
    let major = Bytes(data).le16(32)?;
    let all = blocks(data.get(36..).context("PSP")?, major);
    let skip = if major >= 4 { 4 } else { 0 };
    let general = Bytes(all.iter().find(|b| b.0 == 0).context("PSP: no image block")?.2);
    let mut info = Info {
        major,
        width: general.le32(skip)?,
        height: general.le32(skip + 4)?,
        compression: general.le16(skip + 17)?,
        depth: general.le16(skip + 19)?,
        gray: general.byte(skip + 27)? != 0,
        palette: Vec::new(),
    };
    if let Some((_, head, body)) = all.iter().find(|b| b.0 == 2) {
        let start = if major >= 4 { Bytes(body).le32(0)? as usize } else { *head };
        info.palette = body.get(start..).unwrap_or_default().chunks_exact(4).map(|c| [c[2], c[1], c[0]]).collect();
    }
    let mut image = canvas(info.width, info.height)?;
    let mut drawn = false;
    for (_, _, body) in all.iter().filter(|b| b.0 == 3) {
        for (kind, head, layer) in blocks(body, major) {
            if kind == 4 {
                drawn |= draw(&mut image, layer, head, &info)?;
            }
        }
    }
    if !drawn {
        bail!("PSP: no picture layer");
    }
    Ok(image)
}

fn draw(image: &mut RgbaImage, layer: &[u8], head: usize, info: &Info) -> Result<bool> {
    let bytes = Bytes(layer);
    // Tên dài 256 byte ở bản cũ, có ghi độ dài ở bản mới.
    let fields = if info.major >= 4 { 6 + bytes.le16(4)? as usize } else { 256 };
    let corner = |index: usize| bytes.le32(fields + 17 + index * 4).map(|n| n as i32);
    let (left, top, right, bottom) = (corner(0)?, corner(1)?, corner(2)?, corner(3)?);
    let (opacity, visible) = (bytes.byte(fields + 33)? as u32, bytes.byte(fields + 35)? != 0);
    let (width, height) = ((right - left).max(0) as usize, (bottom - top).max(0) as usize);
    if !visible || width == 0 || height == 0 {
        return Ok(false);
    }
    canvas(width as u32, height as u32)?;
    let start = if info.major >= 4 {
        let first = bytes.le32(0)? as usize;
        first + bytes.le32(first)? as usize
    } else {
        head
    };
    let size = if info.depth == 48 || (info.gray && info.depth == 16) { 2 } else { 1 };
    let mut planes: [Option<(Vec<u8>, usize)>; 5] = Default::default();
    for (kind, head, channel) in blocks(layer.get(start..).context("PSP")?, info.major) {
        if kind != 5 {
            continue;
        }
        let (fields, body) = if info.major >= 4 { (4, Bytes(channel).le32(0)? as usize) } else { (0, head) };
        let (packed, plain, bitmap, color) = (Bytes(channel).le32(fields)? as usize, Bytes(channel).le32(fields + 4)? as usize, Bytes(channel).le16(fields + 8)?, Bytes(channel).le16(fields + 10)? as usize);
        // 0 là ảnh, 1 là độ trong suốt; mặt nạ của người dùng thì bỏ qua.
        let slot = match bitmap {
            0 if color < 4 => color,
            1 => 4,
            _ => continue,
        };
        let source = channel.get(body..body.saturating_add(packed).min(channel.len())).context("PSP")?;
        let plain = plain.min(width * height * 8 + height * 8);
        let data = match info.compression {
            0 => source.to_vec(),
            1 => run_lengths(source, plain)?,
            2 => inflate(source, plain)?,
            other => bail!("PSP: compression {other}"),
        };
        let stride = data.len() / height;
        planes[slot] = Some((data, stride));
    }
    let sample = |slot: usize, x: usize, y: usize| -> Option<u8> {
        let (data, stride) = planes[slot].as_ref()?;
        // Số 16 bit ghi byte thấp trước nên lấy byte sau.
        data.get(y * stride + x * size + size - 1).copied()
    };
    let indexed = planes[0].is_some();
    let bits = if indexed && info.depth < 8 { info.depth as usize } else { 8 };
    for y in 0..height {
        for x in 0..width {
            let (px, py) = (left as i64 + x as i64, top as i64 + y as i64);
            if px < 0 || py < 0 || px >= image.width() as i64 || py >= image.height() as i64 {
                continue;
            }
            let color = if indexed {
                let (data, stride) = planes[0].as_ref().context("PSP")?;
                let value = if bits == 8 { sample(0, x, y) } else { data.get(y * stride + x * bits / 8).map(|b| b >> (8 - bits - x * bits % 8) & ((1 << bits) - 1)) };
                let value = value.context("PSP")?;
                if info.gray { [value; 3] } else { info.palette.get(value as usize).copied().unwrap_or([value; 3]) }
            } else {
                [sample(1, x, y).unwrap_or(0), sample(2, x, y).unwrap_or(0), sample(3, x, y).unwrap_or(0)]
            };
            let alpha = sample(4, x, y).unwrap_or(255) as u32 * opacity / 255;
            let pixel = image::Rgba([color[0], color[1], color[2], alpha as u8]);
            image::Pixel::blend(image.get_pixel_mut(px as u32, py as u32), &pixel);
        }
    }
    Ok(planes.iter().any(Option::is_some))
}

fn run_lengths(data: &[u8], length: usize) -> Result<Vec<u8>> {
    let mut plain = Vec::with_capacity(length);
    let mut at = 0;
    while plain.len() < length && at < data.len() {
        let count = data[at] as usize;
        if count > 128 {
            plain.extend(std::iter::repeat_n(Bytes(data).byte(at + 1)?, count - 128));
            at += 2;
        } else {
            plain.extend(Bytes(data).slice(at + 1, count)?);
            at += 1 + count;
        }
    }
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_is_placed_on_the_page() {
        let block = |kind: u16, body: &[u8]| [b"~BK\0", &kind.to_le_bytes()[..], &(body.len() as u32).to_le_bytes(), body].concat();
        let chunk = |body: &[u8]| [&(body.len() as u32 + 4).to_le_bytes()[..], body].concat();
        let words = |list: &[u32]| list.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>();
        let general = [words(&[20, 10]), vec![0; 8], vec![1, 1, 0, 24, 0, 1, 0], words(&[1 << 24]), vec![0], words(&[600, 0]), vec![1, 0]].concat();
        // Lớp 4×2 đặt ở (3, 5), màu cam.
        let fields = [&[2, 0][..], b"ab", &[1], &words(&[0, 0, 20, 10, 3, 5, 7, 7]), &[255, 0, 1]].concat();
        let channels = [(1u16, 250u8), (2, 120), (3, 10)].map(|(color, value)| {
            let data = [128 + 8, value];
            block(5, &[chunk(&[words(&[2, 8]), vec![0, 0], color.to_le_bytes().to_vec()].concat()), data.to_vec()].concat())
        });
        let layer = [chunk(&fields), chunk(&[1, 0, 3, 0]), channels.concat()].concat();
        let mut file = b"Paint Shop Pro Image File\n\x1a\0\0\0\0\0".to_vec();
        file.extend([6, 0, 0, 0]);
        file.extend(block(0, &chunk(&general)));
        file.extend(block(3, &block(4, &layer)));
        let image = layers(&file).unwrap();
        assert_eq!((image.dimensions(), image.get_pixel(3, 5).0, image.get_pixel(6, 6).0, image.get_pixel(7, 5).0), ((20, 10), [250, 120, 10, 255], [250, 120, 10, 255], [0; 4]));
    }
}
