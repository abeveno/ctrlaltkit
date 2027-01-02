//! XCF của GIMP: ghép các lớp đang hiện thành một ảnh.

use anyhow::{Context, Result, bail};
use image::RgbaImage;

use super::{Bytes, canvas, inflate};

const TILE: u32 = 64;

struct Header {
    /// Con trỏ 64 bit từ bản 11.
    wide: bool,
    compression: u8,
    palette: Vec<[u8; 3]>,
    /// Số byte mỗi kênh, số thực hay không, có phải đổi từ tuyến tính sang sRGB không.
    sample: (usize, bool, bool),
}

#[derive(Default)]
struct Properties {
    opacity: Option<f32>,
    hidden: bool,
    offset: (i32, i32),
    mode: u32,
    group: bool,
    mask: bool,
    path: Vec<u32>,
    compression: u8,
    palette: Vec<[u8; 3]>,
}

struct Reader<'a> {
    data: Bytes<'a>,
    at: usize,
}

impl Reader<'_> {
    fn number(&mut self) -> Result<u32> {
        self.at += 4;
        self.data.be32(self.at - 4)
    }

    fn pointer(&mut self, wide: bool) -> Result<usize> {
        if wide {
            self.at += 8;
            Ok(usize::try_from(self.data.be64(self.at - 8)?)?)
        } else {
            Ok(self.number()? as usize)
        }
    }

    fn properties(&mut self) -> Result<Properties> {
        let mut found = Properties::default();
        loop {
            let (kind, length) = (self.number()?, self.number()? as usize);
            let body = self.data.slice(self.at, length)?;
            self.at += length;
            let word = |index: usize| Bytes(body).be32(index * 4);
            match kind {
                0 => return Ok(found),
                1 => found.palette = body.get(4..).unwrap_or_default().chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
                6 => found.opacity = found.opacity.or(Some(word(0)? as f32 / 255.0)),
                7 => found.mode = word(0)?,
                8 => found.hidden = word(0)? == 0,
                11 => found.mask = word(0)? != 0,
                15 => found.offset = (word(0)? as i32, word(1)? as i32),
                17 => found.compression = Bytes(body).byte(0)?,
                29 => found.group = true,
                30 => found.path = body.chunks_exact(4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).collect(),
                33 => found.opacity = Some(f32::from_bits(word(0)?)),
                _ => {}
            }
        }
    }
}

struct Layer {
    width: u32,
    height: u32,
    kind: u32,
    properties: Properties,
    pixels: usize,
    mask: usize,
}

pub fn decode(data: &[u8]) -> Result<RgbaImage> {
    let bytes = Bytes(data);
    let version = match bytes.slice(9, 4)? {
        b"file" => 0,
        text => std::str::from_utf8(&text[1..])?.parse::<u32>()?,
    };
    let mut reader = Reader { data: bytes, at: 14 };
    let (width, height, _base) = (reader.number()?, reader.number()?, reader.number()?);
    let precision = if version >= 4 { reader.number()? } else { 150 };
    let sample = match (version, precision) {
        (4, 0) | (5.., 100..=175) | (0..=3, _) => (1, false),
        (4, 1) | (5.., 200..=275) => (2, false),
        (4, 2) | (5.., 300..=375) => (4, false),
        (4, 3) | (5..=6, 400..=450) | (7.., 500..=575) => (2, true),
        (4, 4) | (5..=6, 500..=550) | (7.., 600..=675) => (4, true),
        (7.., 700..=775) => (8, true),
        _ => bail!("XCF: precision {precision}"),
    };
    let linear = if version == 4 { precision >= 2 } else { version > 4 && precision % 100 == 0 };
    let properties = reader.properties()?;
    let header = Header { wide: version >= 11, compression: properties.compression, palette: properties.palette, sample: (sample.0, sample.1, linear) };

    let mut layers = Vec::new();
    loop {
        let place = reader.pointer(header.wide)?;
        if place == 0 {
            break;
        }
        let mut inner = Reader { data: bytes, at: place };
        let (width, height, kind) = (inner.number()?, inner.number()?, inner.number()?);
        let name = inner.number()? as usize;
        inner.at += name;
        let properties = inner.properties()?;
        layers.push(Layer { width, height, kind, properties, pixels: inner.pointer(header.wide)?, mask: inner.pointer(header.wide)? });
    }

    let hidden: Vec<Vec<u32>> = layers.iter().filter(|l| l.properties.group && l.properties.hidden).map(|l| l.properties.path.clone()).collect();
    let mut image = canvas(width, height)?;
    // Một ô 64×64 tốn ít nhất 8 byte, nên lớp nào lớn hơn mức này là nhiều lớp cùng trỏ vào một chỗ.
    let mut room = data.len() as u64 * 512 + 100_000_000;
    // Lớp trên cùng ghi trước.
    for layer in layers.iter().rev() {
        let inside = |group: &Vec<u32>| !group.is_empty() && layer.properties.path.len() > group.len() && layer.properties.path.starts_with(group);
        if layer.properties.hidden || layer.properties.group || hidden.iter().any(inside) {
            continue;
        }
        room = room.checked_sub(layer.width as u64 * layer.height as u64).context("XCF")?;
        let pixels = layer_pixels(bytes, layer, &header)?;
        let mask = if layer.mask != 0 && layer.properties.mask {
            let mut inner = Reader { data: bytes, at: layer.mask };
            let (width, height, name) = (inner.number()?, inner.number()?, inner.number()? as usize);
            inner.at += name;
            inner.properties()?;
            let place = inner.pointer(header.wide)?;
            Some(channels(bytes, place, (width, height), 1, &header)?)
        } else {
            None
        };
        blend(&mut image, &pixels, mask.as_deref(), layer);
    }
    Ok(image)
}

/// Mỗi kênh một số từ 0 đến 1, đã là sRGB.
fn channels(data: Bytes, place: usize, (width, height): (u32, u32), count: usize, header: &Header) -> Result<Vec<f32>> {
    canvas(width, height)?;
    let mut reader = Reader { data, at: place };
    let (_, _, depth) = (reader.number()?, reader.number()?, reader.number()? as usize);
    let (size, real, linear) = header.sample;
    if depth != size * count {
        bail!("XCF: {depth} bytes per pixel");
    }
    let level = reader.pointer(header.wide)?;
    let mut reader = Reader { data, at: level + 8 };
    let mut values = vec![0f32; width as usize * height as usize * count];
    for top in (0..height).step_by(TILE as usize) {
        for left in (0..width).step_by(TILE as usize) {
            let (across, down) = ((width - left).min(TILE) as usize, (height - top).min(TILE) as usize);
            let tile = reader.pointer(header.wide)?;
            if tile == 0 {
                return Ok(values);
            }
            let total = across * down * depth;
            let plain = match header.compression {
                0 => data.slice(tile, total)?.to_vec(),
                1 => run_lengths(data, tile, across * down, depth)?,
                2 => inflate(data.0.get(tile..).context("XCF")?, total)?,
                other => bail!("XCF: compression {other}"),
            };
            for (index, sample) in plain.chunks_exact(size).enumerate() {
                let value = match (size, real) {
                    (1, _) => sample[0] as f32 / 255.0,
                    (2, false) => u16::from_be_bytes([sample[0], sample[1]]) as f32 / 65535.0,
                    (2, true) => half(u16::from_be_bytes([sample[0], sample[1]])),
                    (4, false) => (u32::from_be_bytes([sample[0], sample[1], sample[2], sample[3]]) as f64 / u32::MAX as f64) as f32,
                    (4, true) => f32::from_be_bytes([sample[0], sample[1], sample[2], sample[3]]),
                    _ => f64::from_be_bytes(sample.try_into()?) as f32,
                };
                let (pixel, channel) = (index / count, index % count);
                let is_alpha = matches!(count, 2 | 4) && channel == count - 1;
                let at = ((top as usize + pixel / across) * width as usize + left as usize + pixel % across) * count + channel;
                values[at] = if linear && !is_alpha { crate::picture::to_srgb(value) } else { value.clamp(0.0, 1.0) };
            }
        }
    }
    Ok(values)
}

fn half(bits: u16) -> f32 {
    let (sign, exponent, fraction) = (if bits >> 15 == 1 { -1.0 } else { 1.0 }, (bits >> 10 & 31) as i32, (bits & 1023) as f32);
    sign * match exponent {
        0 => fraction * 2f32.powi(-24),
        31 => 1.0,
        _ => (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// Từng byte của điểm ảnh được nén riêng.
fn run_lengths(data: Bytes, mut at: usize, pixels: usize, depth: usize) -> Result<Vec<u8>> {
    let mut plain = vec![0; pixels * depth];
    for plane in 0..depth {
        let mut done = 0;
        while done < pixels {
            let code = data.byte(at)? as usize;
            at += 1;
            let long = |at: &mut usize| -> Result<usize> {
                *at += 2;
                Ok(data.be16(*at - 2)? as usize)
            };
            let (count, same) = match code {
                0..=126 => (code + 1, true),
                127 => (long(&mut at)?, true),
                128 => (long(&mut at)?, false),
                _ => (256 - code, false),
            };
            if count == 0 || done + count > pixels {
                bail!("XCF: damaged tile");
            }
            let source = data.slice(at, if same { 1 } else { count })?;
            for index in 0..count {
                plain[(done + index) * depth + plane] = if same { source[0] } else { source[index] };
            }
            at += source.len();
            done += count;
        }
    }
    Ok(plain)
}

fn layer_pixels(data: Bytes, layer: &Layer, header: &Header) -> Result<Vec<[f32; 4]>> {
    let count = match layer.kind {
        0 => 3,
        1 => 4,
        2 | 4 => 1,
        3 | 5 => 2,
        other => bail!("XCF: layer type {other}"),
    };
    let values = channels(data, layer.pixels, (layer.width, layer.height), count, header)?;
    let color = |index: f32| header.palette.get((index * 255.0).round() as usize).map_or([0.0; 3], |c| c.map(|v| v as f32 / 255.0));
    Ok(values
        .chunks_exact(count)
        .map(|v| match layer.kind {
            0 => [v[0], v[1], v[2], 1.0],
            1 => [v[0], v[1], v[2], v[3]],
            2 => [v[0], v[0], v[0], 1.0],
            3 => [v[0], v[0], v[0], v[1]],
            kind => {
                let [r, g, b] = color(v[0]);
                [r, g, b, if kind == 5 { v[1] } else { 1.0 }]
            }
        })
        .collect())
}

fn blend(image: &mut RgbaImage, pixels: &[[f32; 4]], mask: Option<&[f32]>, layer: &Layer) {
    let opacity = layer.properties.opacity.unwrap_or(1.0);
    let (left, top) = layer.properties.offset;
    for (index, pixel) in pixels.iter().enumerate() {
        let (x, y) = (left as i64 + (index % layer.width as usize) as i64, top as i64 + (index / layer.width as usize) as i64);
        if x < 0 || y < 0 || x >= image.width() as i64 || y >= image.height() as i64 {
            continue;
        }
        let alpha = pixel[3] * opacity * mask.and_then(|m| m.get(index)).copied().unwrap_or(1.0);
        if alpha <= 0.0 {
            continue;
        }
        let below = &mut image.get_pixel_mut(x as u32, y as u32).0;
        let behind = below[3] as f32 / 255.0;
        let total = alpha + behind * (1.0 - alpha);
        for channel in 0..3 {
            let (source, old) = (pixel[channel], below[channel] as f32 / 255.0);
            // Các chế độ hoà trộn hay gặp; chế độ khác coi như bình thường.
            let mixed = match layer.properties.mode {
                3 | 30 => source * old,
                4 | 31 => 1.0 - (1.0 - source) * (1.0 - old),
                5 | 23 => if old < 0.5 { 2.0 * source * old } else { 1.0 - 2.0 * (1.0 - source) * (1.0 - old) },
                7 | 33 => (source + old).min(1.0),
                9 | 35 => source.min(old),
                10 | 36 => source.max(old),
                _ => source,
            };
            let source = source * (1.0 - behind) + mixed * behind;
            below[channel] = (((source * alpha + old * behind * (1.0 - alpha)) / total) * 255.0).round() as u8;
        }
        below[3] = (total * 255.0).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hai lớp 80×70 (hơn một ô): nền xanh không nén, và lớp đỏ nửa trong suốt lệch (70, 0), nén RLE.
    #[test]
    fn layers_are_put_together() {
        fn words(list: &[u32]) -> Vec<u8> {
            list.iter().flat_map(|n| n.to_be_bytes()).collect()
        }
        for compression in [0u8, 1, 2] {
            let mut file = b"gimp xcf v003\0".to_vec();
            file.extend(words(&[80, 70, 0, 17, 1]));
            file.push(compression);
            file.extend(words(&[0, 0]));
            let pointers = file.len();
            file.extend([0; 16]);
            let add = |file: &mut Vec<u8>, slot: usize, color: [u8; 3], opacity: u32, left: u32| {
                let place = file.len() as u32;
                file[pointers + slot * 4..][..4].copy_from_slice(&place.to_be_bytes());
                file.extend(words(&[80, 70, 0, 2]));
                file.extend(b"a\0");
                file.extend(words(&[6, 4, opacity, 8, 4, 1, 15, 8, left, 0, 0, 0]));
                let hierarchy = file.len() as u32 + 8;
                file.extend(words(&[hierarchy, 0, 80, 70, 3, hierarchy + 20, 0, 80, 70]));
                let tiles = file.len();
                file.extend([0; 20]);
                for (index, pixels) in [64 * 64, 16 * 64, 64 * 6, 16 * 6].into_iter().enumerate() {
                    let place = file.len() as u32;
                    file[tiles + index * 4..][..4].copy_from_slice(&place.to_be_bytes());
                    let plain: Vec<u8> = color.iter().copied().cycle().take(pixels * 3).collect();
                    match compression {
                        0 => file.extend(plain),
                        1 => color.iter().for_each(|c| {
                            file.push(127);
                            file.extend((pixels as u16).to_be_bytes());
                            file.push(*c);
                        }),
                        _ => {
                            let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
                            std::io::Write::write_all(&mut packer, &plain).unwrap();
                            file.extend(packer.finish().unwrap());
                        }
                    }
                }
            };
            add(&mut file, 0, [255, 0, 0], 128, 70);
            add(&mut file, 1, [0, 0, 255], 255, 0);
            let image = decode(&file).unwrap();
            assert_eq!(image.dimensions(), (80, 70));
            assert_eq!(image.get_pixel(5, 68).0, [0, 0, 255, 255]);
            assert_eq!(image.get_pixel(75, 68).0, [128, 0, 127, 255]);
        }
    }
}
