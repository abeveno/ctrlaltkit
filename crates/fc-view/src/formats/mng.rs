//! MNG (ảnh động) và JNG (JPEG có độ trong suốt).

use std::time::Duration;

use anyhow::{Context, Result, bail};
use image::{DynamicImage, ImageFormat, RgbaImage};

use super::{Bytes, canvas};
use crate::{Frame, Picture};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Tên khối, nội dung, và cả khối nguyên vẹn.
fn chunks(data: &[u8]) -> Vec<(&[u8], &[u8], &[u8])> {
    let mut found = Vec::new();
    let mut at = 8;
    while let Ok(length) = Bytes(data).be32(at) {
        let Ok(whole) = Bytes(data).slice(at, length as usize + 12) else { break };
        found.push((&whole[4..8], &whole[8..whole.len() - 4], whole));
        at += whole.len();
    }
    found
}

fn png_chunk(name: &[u8], body: &[u8]) -> Vec<u8> {
    let mut crc = flate2::Crc::new();
    crc.update(name);
    crc.update(body);
    [&(body.len() as u32).to_be_bytes()[..], name, body, &crc.sum().to_be_bytes()].concat()
}

pub fn decode_jng(data: &[u8]) -> Result<RgbaImage> {
    jng(&chunks(data))
}

fn jng(chunks: &[(&[u8], &[u8], &[u8])]) -> Result<RgbaImage> {
    let header = Bytes(chunks.iter().find(|c| c.0 == b"JHDR").context("JNG")?.1);
    let gather = |name: &[u8]| chunks.iter().filter(|c| c.0 == name).flat_map(|c| c.1).copied().collect::<Vec<u8>>();
    let mut image = image::load_from_memory_with_format(&gather(b"JDAT"), ImageFormat::Jpeg)?.into_rgba8();
    let (width, height) = image.dimensions();
    if header.byte(8)? >= 12 {
        let alpha = if header.byte(13)? == 8 {
            image::load_from_memory_with_format(&gather(b"JDAA"), ImageFormat::Jpeg)?
        } else {
            let size = [width.to_be_bytes(), height.to_be_bytes()].concat();
            let png = [PNG, &png_chunk(b"IHDR", &[&size[..], &[header.byte(12)?, 0, 0, 0, 0]].concat()), &png_chunk(b"IDAT", &gather(b"IDAT")), &png_chunk(b"IEND", b"")].concat();
            image::load_from_memory_with_format(&png, ImageFormat::Png)?
        };
        let alpha = DynamicImage::from(alpha).into_luma8();
        if alpha.dimensions() == image.dimensions() {
            image.pixels_mut().zip(alpha.pixels()).for_each(|(p, a)| p.0[3] = a.0[0]);
        }
    }
    Ok(image)
}

pub fn decode(data: &[u8]) -> Result<Picture> {
    let chunks = chunks(data);
    let header = Bytes(chunks.first().filter(|c| c.0 == b"MHDR").context("MNG")?.1);
    let (width, height, ticks) = (header.be32(0)?, header.be32(4)?, header.be32(8)?.max(1));
    let mut screen = canvas(width, height)?;
    let mut frames: Vec<Frame> = Vec::new();
    let (mut mode, mut delay, mut place, mut palette, mut start) = (1, 1u32, (0i64, 0i64), &[][..], None);
    let show = |frames: &mut Vec<Frame>, screen: &RgbaImage, delay: u32| frames.push(Frame { image: screen.clone(), delay: Duration::from_millis(delay as u64 * 1000 / ticks as u64) });
    for (index, (name, body, whole)) in chunks.iter().enumerate() {
        match *name {
            b"FRAM" => {
                // Chế độ 2 và 4 gom nhiều hình vào một khung, hết khi gặp FRAM kế tiếp.
                if matches!(mode, 2 | 4) && start.is_none() && !frames.is_empty() {
                    show(&mut frames, &screen, delay);
                }
                if let Some(new) = body.first().filter(|m| **m != 0) {
                    mode = *new;
                }
                let flags = body.iter().skip(1).position(|b| *b == 0).map(|p| p + 2);
                if let Some(at) = flags.filter(|at| body.get(*at).is_some_and(|f| *f != 0)) {
                    delay = Bytes(body).be32(at + 4).unwrap_or(delay);
                }
                if mode >= 3 {
                    screen.fill(0);
                }
            }
            b"DEFI" if body.len() >= 12 => place = (Bytes(body).be32(4)? as i32 as i64, Bytes(body).be32(8)? as i32 as i64),
            b"PLTE" if start.is_none() => palette = whole,
            b"IHDR" | b"JHDR" => start = Some(index),
            b"IEND" => {
                let Some(first) = start.take() else { continue };
                let inner = &chunks[first..=index];
                let image = if inner[0].0 == b"JHDR" {
                    jng(inner)?
                } else {
                    let parts = inner.iter().flat_map(|c| if c.0 == b"PLTE" && c.1.is_empty() { palette } else { c.2 });
                    let png: Vec<u8> = PNG.iter().chain(parts).copied().collect();
                    image::load_from_memory_with_format(&png, ImageFormat::Png)?.into_rgba8()
                };
                if mode == 3 {
                    screen.fill(0);
                }
                image::imageops::overlay(&mut screen, &image, place.0, place.1);
                if matches!(mode, 1 | 3) || frames.is_empty() {
                    show(&mut frames, &screen, delay);
                }
                if frames.len() as u64 * screen.len() as u64 > crate::picture::MEMORY {
                    break;
                }
            }
            _ => {}
        }
    }
    if frames.is_empty() {
        bail!("MNG: no frame");
    }
    if let [only] = &mut frames[..] {
        only.delay = Duration::ZERO;
    }
    Ok(Picture { frames, exif: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_drawn_over_each_other() {
        let png = |side: u32, color: [u8; 4]| {
            let mut data = std::io::Cursor::new(Vec::new());
            RgbaImage::from_pixel(side, side, image::Rgba(color)).write_to(&mut data, ImageFormat::Png).unwrap();
            data.into_inner()[8..].to_vec()
        };
        let words = |list: &[u32]| list.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<_>>();
        let file = [
            b"\x8aMNG\r\n\x1a\n".to_vec(),
            png_chunk(b"MHDR", &words(&[8, 8, 100, 0, 0, 0, 0])),
            png_chunk(b"FRAM", &[&[1, 0, 2, 0, 0, 0][..], &words(&[25])].concat()),
            png(8, [0, 255, 0, 255]),
            png_chunk(b"DEFI", &[&[0, 0, 0, 1][..], &words(&[4, 4])].concat()),
            png(2, [255, 0, 0, 255]),
            png_chunk(b"MEND", b""),
        ]
        .concat();
        let picture = decode(&file).unwrap();
        assert_eq!(picture.frames.iter().map(|f| f.delay.as_millis()).collect::<Vec<_>>(), [250, 250]);
        assert_eq!((picture.frames[0].image.get_pixel(5, 5).0, picture.frames[1].image.get_pixel(5, 5).0, picture.frames[1].image.get_pixel(0, 0).0), ([0, 255, 0, 255], [255, 0, 0, 255], [0, 255, 0, 255]));
    }

    #[test]
    fn jpeg_with_transparency() {
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([200, 30, 30])).write_to(&mut jpeg, ImageFormat::Jpeg).unwrap();
        let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        (0..8).for_each(|_| std::io::Write::write_all(&mut packer, &[0, 0, 0, 0, 0, 255, 255, 255, 255]).unwrap());
        let header = [&8u32.to_be_bytes()[..], &8u32.to_be_bytes(), &[14, 8, 8, 0, 8, 0, 0, 0]].concat();
        let file = [b"\x8bJNG\r\n\x1a\n".to_vec(), png_chunk(b"JHDR", &header), png_chunk(b"IDAT", &packer.finish().unwrap()), png_chunk(b"JDAT", jpeg.get_ref()), png_chunk(b"IEND", b"")].concat();
        let image = decode_jng(&file).unwrap();
        assert_eq!((image.get_pixel(0, 0).0[3], image.get_pixel(7, 7).0[3]), (0, 255));
        assert!(image.get_pixel(7, 7).0[0] > 180);
    }
}
