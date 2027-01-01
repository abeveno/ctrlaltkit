//! Ảnh động, ảnh nhiều trang, và đổi mọi ảnh về màu của màn hình.

use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use fc_engine::image_io;
use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::{AnimationDecoder, DynamicImage, Frames, ImageDecoder, RgbaImage};

use crate::{Frame, Options, Picture};

/// Ảnh động dài hơn mức này thì chỉ giữ phần đầu.
pub const MEMORY: u64 = 1 << 30;

/// Ánh sáng tuyến tính sang sRGB.
pub fn to_srgb(value: f32) -> f32 {
    let value = if value.is_nan() { 0.0 } else { value.clamp(0.0, 1.0) };
    if value <= 0.003_130_8 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 }
}

pub fn to_screen(picture: image_io::Picture) -> RgbaImage {
    let image_io::Picture { image, icc, .. } = picture;
    let image = match image {
        // EXR, HDR: số là ánh sáng thật, không phải màu đã mã hoá.
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => {
            let image = image.into_rgba32f();
            let (width, height) = image.dimensions();
            let pixels = image.pixels().flat_map(|p| [to_srgb(p.0[0]), to_srgb(p.0[1]), to_srgb(p.0[2]), p.0[3].clamp(0.0, 1.0)]).map(|v| (v * 255.0).round() as u8).collect();
            return RgbaImage::from_raw(width, height, pixels).unwrap_or_default();
        }
        image => image.into_rgba8(),
    };
    match icc {
        Some(profile) => managed(&image, &profile).unwrap_or(image),
        None => image,
    }
}

/// Ảnh Adobe RGB, Display P3... phải đổi sang sRGB, nếu không màu sẽ nhạt đi.
fn managed(image: &RgbaImage, profile: &[u8]) -> Option<RgbaImage> {
    use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
    let source = ColorProfile::new_from_slice(profile).ok()?;
    if source.color_space != DataColorSpace::Rgb {
        return None;
    }
    let transform = source.create_transform_8bit(Layout::Rgba, &ColorProfile::new_srgb(), Layout::Rgba, TransformOptions::default()).ok()?;
    let mut output = RgbaImage::new(image.width(), image.height());
    let stride = image.width() as usize * 4;
    for (from, to) in image.as_raw().chunks_exact(stride).zip(output.chunks_exact_mut(stride)) {
        transform.transform(from, to).ok()?;
    }
    Some(output)
}

/// `None` nếu không phải ảnh động.
pub fn animation(path: &Path, head: &[u8], options: &Options) -> Result<Option<Picture>> {
    let reader = || std::fs::File::open(path).map(BufReader::new);
    let frames = if head.starts_with(b"GIF8") {
        collect(GifDecoder::new(reader()?)?.into_frames(), options)?
    } else if head.starts_with(b"\x89PNG") && head.windows(4).take_while(|w| *w != b"IDAT").any(|w| w == b"acTL") {
        collect(PngDecoder::new(reader()?)?.apng()?.into_frames(), options)?
    } else if head.starts_with(b"RIFF") && head.get(12..16) == Some(b"VP8X") && head.get(20).is_some_and(|f| f & 2 != 0) {
        let mut decoder = WebPDecoder::new(reader()?)?;
        let _ = decoder.set_limits(image::Limits::no_limits());
        collect(decoder.into_frames(), options)?
    } else {
        return Ok(None);
    };
    // GIF một khung là ảnh thường, để bộ đọc chung lo.
    Ok((frames.len() > 1).then_some(Picture { frames, exif: None }))
}

fn collect(source: Frames, options: &Options) -> Result<Vec<Frame>> {
    let mut frames: Vec<Frame> = Vec::new();
    for frame in source {
        options.check()?;
        let frame = match frame {
            Ok(frame) => frame,
            // File tải dở: xem được tới đâu hay tới đó.
            Err(_) if !frames.is_empty() => break,
            Err(error) => return Err(error.into()),
        };
        let (above, below) = frame.delay().numer_denom_ms();
        let delay = above as f32 / below.max(1) as f32;
        let image = frame.into_buffer();
        let size = image.len() as u64;
        // Trình duyệt coi thời gian quá ngắn là 0,1 giây.
        frames.push(Frame { image, delay: Duration::from_secs_f32(if delay < 11.0 { 0.1 } else { delay / 1000.0 }) });
        if size * frames.len() as u64 > MEMORY {
            break;
        }
    }
    Ok(frames)
}

/// Số trang của TIFF nhiều trang; ảnh thu nhỏ đi kèm không tính là trang.
pub fn tiff_pages(path: &Path, head: &[u8]) -> Option<usize> {
    if !head.starts_with(b"II*\0") && !head.starts_with(b"MM\0*") {
        return None;
    }
    use std::io::{Read, Seek, SeekFrom};
    let little = head[0] == b'I';
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let mut at = |place: u64, count: usize| -> Option<Vec<u8>> {
        let mut bytes = vec![0; count];
        file.seek(SeekFrom::Start(place)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    };
    let short = |b: &[u8]| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) };
    let long = |b: &[u8]| if little { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) };
    let (mut next, mut count, mut small) = (long(head.get(4..8)?) as u64, 0, 0);
    while next != 0 && next < length && count < 10_000 {
        let Some(entries) = at(next, 2).map(|b| short(&b) as usize) else { break };
        let Some(table) = at(next + 2, entries * 12 + 4) else { break };
        // Thẻ 254, bit 0: bản thu nhỏ của trang khác.
        small += table.chunks_exact(12).take(entries).any(|e| short(e) == 254 && long(&e[8..]) & 1 == 1) as usize;
        next = long(&table[entries * 12..]) as u64;
        count += 1;
    }
    (count > 1 && small == 0).then_some(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animations_keep_their_frames() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.gif");
        let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&path).unwrap());
        let frames = [[255, 0, 0, 255], [0, 0, 255, 255]].map(|c| image::Frame::from_parts(RgbaImage::from_pixel(20, 10, image::Rgba(c)), 0, 0, image::Delay::from_numer_denom_ms(250, 1)));
        encoder.encode_frames(frames).unwrap();
        drop(encoder);
        let options = Options { ffmpeg: None, canceled: &|| false };
        let opened = crate::open(&path, &options).unwrap();
        let crate::Content::Picture(picture) = opened.content else { panic!() };
        assert_eq!(picture.frames.iter().map(|f| (f.delay.as_millis(), f.image.get_pixel(3, 3).0[2] > 200)).collect::<Vec<_>>(), [(250, false), (250, true)]);
    }

    #[test]
    fn light_is_turned_into_color() {
        let image = image::Rgb32FImage::from_pixel(2, 2, image::Rgb([0.2140, 4.0, 0.0]));
        assert_eq!(to_screen(image_io::Picture::new(image.into())).get_pixel(0, 0).0, [127, 255, 0, 255]);
    }
}
