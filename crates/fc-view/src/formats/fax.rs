//! Fax: G3 thô và SFF của phần mềm fax.

use anyhow::{Context, Result, bail};
use fax::maps;
use image::{Rgba, RgbaImage};

use super::{Bytes, canvas, parts};
use crate::Opened;

/// Vẽ các dòng, mỗi dòng là những chỗ đổi màu, bắt đầu bằng trắng.
fn paint(lines: &[Vec<u16>], width: u32) -> Result<RgbaImage> {
    let mut image = canvas(width, lines.len() as u32)?;
    for (y, line) in lines.iter().enumerate() {
        let mut edges = line.iter().peekable();
        let mut black = false;
        for x in 0..width {
            while edges.next_if(|e| **e as u32 <= x).is_some() {
                black = !black;
            }
            let shade = if black { 0 } else { 255 };
            image.put_pixel(x, y as u32, Rgba([shade, shade, shade, 255]));
        }
    }
    Ok(image)
}

/// Bản gửi ở độ mịn thường có số dòng bằng nửa số cột, nên kéo cao lên cho đúng tỉ lệ.
fn proportioned(image: RgbaImage) -> RgbaImage {
    if image.height() * 10 < image.width() * 9 {
        let (width, height) = image.dimensions();
        return RgbaImage::from_fn(width, height * 2, |x, y| *image.get_pixel(x, y / 2));
    }
    image
}

pub fn g3(data: &[u8]) -> Result<RgbaImage> {
    let decode = |data: Vec<u8>| {
        let mut lines: Vec<Vec<u16>> = Vec::new();
        fax::decoder::decode_g3(data.into_iter(), |line| lines.push(line.to_vec()));
        lines
    };
    // Có modem ghi bit thấp trước.
    let (plain, turned) = (decode(data.to_vec()), decode(data.iter().map(|b| b.reverse_bits()).collect()));
    let lines = if turned.len() > plain.len() { turned } else { plain };
    let width = lines.iter().filter_map(|l| l.last()).max().copied().unwrap_or(0);
    if lines.is_empty() || width < 8 {
        bail!("not a fax");
    }
    Ok(proportioned(paint(&lines, width as u32)?))
}

/// Một dòng MH không có dấu kết thúc.
fn modified_huffman(data: &[u8], width: u16) -> Vec<u16> {
    let turned: Vec<u8> = data.iter().map(|b| b.reverse_bits()).chain([0; 4]).collect();
    let mut reader = fax::slice_reader(&turned);
    let (mut edges, mut at, mut black) = (Vec::new(), 0u16, false);
    while at < width {
        let Some(run) = (if black { maps::black::decode(&mut reader) } else { maps::white::decode(&mut reader) }) else { break };
        at = at.saturating_add(run);
        edges.push(at.min(width));
        black = !black;
    }
    edges
}

pub fn sff(data: Vec<u8>) -> Result<Opened> {
    let bytes = Bytes(&data);
    if bytes.slice(0, 4)? != b"Sfff" {
        bail!("SFF");
    }
    let mut at = bytes.le16(10)? as usize;
    let mut pages: Vec<(u16, Vec<Vec<u16>>)> = Vec::new();
    while let Ok(kind) = bytes.byte(at) {
        at += 1;
        match kind {
            254 => {
                let length = bytes.byte(at)? as usize;
                if length == 0 {
                    break;
                }
                pages.push((bytes.le16(at + 5)?, Vec::new()));
                at += 1 + length;
            }
            255 => at += 1 + bytes.byte(at)? as usize,
            217..=253 => {
                let page = pages.last_mut().context("SFF")?;
                page.1.extend(std::iter::repeat_n(Vec::new(), kind as usize - 216));
            }
            _ => {
                let length = if kind == 0 { bytes.le16(at)? as usize } else { kind as usize };
                at += if kind == 0 { 2 } else { 0 };
                let page = pages.last_mut().context("SFF")?;
                page.1.push(modified_huffman(bytes.slice(at, length)?, page.0));
                at += length;
            }
        }
    }
    pages.retain(|p| !p.1.is_empty() && p.0 > 0);
    if pages.is_empty() {
        bail!("SFF: no page");
    }
    Ok(parts(vec![None; pages.len()], move |index| Ok(proportioned(paint(&pages[index].1, pages[index].0 as u32)?))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Content;

    #[test]
    fn structured_fax_pages_are_drawn() {
        // 16 điểm: 4 trắng (1011), 4 đen (011), 8 trắng (10011); bit thấp trước.
        let line = 0b1011_0111_0011_0000u16.to_be_bytes().map(u8::reverse_bits);
        let mut file = b"Sfff\x01\0\0\0\x01\0\x14\0\0\0\0\0\0\0\0\0".to_vec();
        file.extend([254, 16, 1, 0, 0, 0, 16, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        file.extend([217, 2]);
        file.extend(line);
        file.extend(std::iter::repeat_n([2, line[0], line[1]], 17).flatten());
        file.extend([254, 0]);
        let Content::Pages(mut pages) = sff(file).unwrap().content else { panic!() };
        let image = pages.render(0, 1.0).unwrap();
        assert_eq!(image.dimensions(), (16, 19));
        assert_eq!([(5, 0), (3, 1), (4, 1), (7, 1), (8, 1)].map(|(x, y)| image.get_pixel(x, y).0[0]), [255, 255, 0, 0, 255]);
    }
}
