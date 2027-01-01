//! Ảnh của máy tính đời cũ: Atari ST, Commodore 64, ZX Spectrum, Macintosh, GEM.

use anyhow::{Result, bail};
use image::{Rgba, RgbaImage};

use super::{Bytes, canvas, unpack_bits};

fn rgb(value: u32) -> Rgba<u8> {
    Rgba([(value >> 16) as u8, (value >> 8) as u8, value as u8, 255])
}

/// Bảng màu Atari ST: 3 bit mỗi kênh, máy STE thêm một bit thấp nằm ở đầu.
fn atari_palette(data: Bytes, at: usize) -> Result<Vec<Rgba<u8>>> {
    let level = |n: u16| {
        let value = (n & 7) << 1 | (n >> 3 & 1);
        (value * 255 / 15) as u8
    };
    let colors: Vec<u16> = (0..16).map(|i| data.be16(at + i * 2)).collect::<Result<_>>()?;
    // Ảnh của máy ST không dùng bit thấp: 7 phải là sáng nhất.
    let plain = colors.iter().all(|c| c & 0x888 == 0);
    Ok(colors.iter().map(|c| [c >> 8, c >> 4, *c].map(|n| if plain { ((n & 7) * 255 / 7) as u8 } else { level(n) })).map(|[r, g, b]| Rgba([r, g, b, 255])).collect())
}

/// Màn hình Atari: 16 điểm một nhóm, mỗi mặt phẳng bit một từ.
fn atari_screen(screen: &[u8], mode: u16, palette: &[Rgba<u8>]) -> Result<RgbaImage> {
    let (width, height, planes) = match mode {
        0 => (320, 200, 4),
        1 => (640, 200, 2),
        2 => (640, 400, 1),
        _ => bail!("unknown screen mode"),
    };
    let screen = Bytes(screen).slice(0, 32_000)?;
    let mut image = canvas(width, height)?;
    let stride = width as usize / 8 * planes;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let word = y as usize * stride + x as usize / 16 * planes * 2;
        let index = (0..planes).map(|p| (screen[word + p * 2 + (x as usize % 16) / 8] >> (7 - x % 8) & 1) as usize * (1 << p)).sum::<usize>();
        *pixel = if planes == 1 && palette[0] == palette[1] { rgb(if index == 0 { 0xffffff } else { 0 }) } else { palette[index] };
    }
    Ok(image)
}

/// Degas (PI1–3) và Degas Elite nén (PC1–3).
pub fn degas(data: &[u8]) -> Result<RgbaImage> {
    let bytes = Bytes(data);
    let mode = bytes.be16(0)?;
    let palette = atari_palette(bytes, 2)?;
    if mode & 0x8000 == 0 {
        return atari_screen(bytes.slice(34, 32_000)?, mode, &palette);
    }
    let (planes, line, rows) = match mode & 3 {
        0 => (4, 40, 200),
        1 => (2, 80, 200),
        _ => (1, 80, 400),
    };
    let (mut at, mut screen) = (34, vec![0; 32_000]);
    for row in 0..rows {
        for plane in 0..planes {
            for (index, value) in unpack_bits(data, &mut at, line)?.into_iter().enumerate() {
                screen[row * line * planes + index / 2 * planes * 2 + plane * 2 + index % 2] = value;
            }
        }
    }
    atari_screen(&screen, mode & 3, &palette)
}

pub fn neochrome(data: &[u8]) -> Result<RgbaImage> {
    let bytes = Bytes(data);
    atari_screen(bytes.slice(128, 32_000)?, bytes.be16(2)?, &atari_palette(bytes, 4)?)
}

const C64: [u32; 16] = [0x000000, 0xffffff, 0x883932, 0x67b6bd, 0x8b3f96, 0x55a049, 0x40318d, 0xbfce72, 0x8b5429, 0x574200, 0xb86962, 0x505050, 0x787878, 0x94e089, 0x7869c4, 0x9f9f9f];

/// Koala Painter: điểm ảnh rộng gấp đôi, mỗi ô 4×8 có ba màu riêng và một màu nền chung.
pub fn koala(data: &[u8]) -> Result<RgbaImage> {
    let start = if data.len() >= 10_003 { 2 } else { 0 };
    let data = Bytes(data).slice(start, 10_001)?;
    let mut image = canvas(320, 200)?;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let cell = (y / 8 * 40 + x / 8) as usize;
        let bits = data[cell * 8 + y as usize % 8] >> (6 - x % 8 / 2 * 2) & 3;
        let index = match bits {
            0 => data[10_000],
            1 => data[8000 + cell] >> 4,
            2 => data[8000 + cell],
            _ => data[9000 + cell],
        };
        *pixel = rgb(C64[index as usize & 15]);
    }
    Ok(image)
}

/// Bộ nhớ màn hình ZX Spectrum: thứ tự dòng bị xáo, màu theo ô 8×8.
pub fn spectrum(data: &[u8]) -> Result<RgbaImage> {
    if data.len() != 6912 {
        bail!("not a screen");
    }
    let mut image = canvas(256, 192)?;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let row = (y & 0xc0) << 5 | (y & 7) << 8 | (y & 0x38) << 2;
        let lit = data[(row + x / 8) as usize] >> (7 - x % 8) & 1 == 1;
        let look = data[(6144 + y / 8 * 32 + x / 8) as usize];
        let color = if lit { look & 7 } else { look >> 3 & 7 };
        let level = if look & 64 != 0 { 255 } else { 215 };
        *pixel = Rgba([(color >> 1 & 1) * level, (color >> 2 & 1) * level, (color & 1) * level, 255]);
    }
    Ok(image)
}

/// MacPaint: 576×720 đen trắng, có thể có thêm phần đầu MacBinary.
pub fn macpaint(data: &[u8]) -> Result<RgbaImage> {
    let binary = data.get(65..69) == Some(b"PNTG");
    let mut at = if binary { 640 } else { 512 };
    let mut image = canvas(576, 720)?;
    for y in 0..720 {
        for (index, byte) in unpack_bits(data, &mut at, 72)?.into_iter().enumerate() {
            for bit in 0..8 {
                image.put_pixel(index as u32 * 8 + bit, y, rgb(if byte >> (7 - bit) & 1 == 1 { 0 } else { 0xffffff }));
            }
        }
    }
    Ok(image)
}

/// GEM Raster của Atari và Ventura Publisher.
pub fn gem(data: &[u8]) -> Result<RgbaImage> {
    let bytes = Bytes(data);
    let (version, header, planes, pattern) = (bytes.be16(0)?, bytes.be16(2)? as usize * 2, bytes.be16(4)? as usize, bytes.be16(6)? as usize);
    let (width, height) = (bytes.be16(12)? as u32, bytes.be16(14)? as u32);
    if version > 3 || !(1..=8).contains(&planes) || !(1..=8).contains(&pattern) || !(16..=4096).contains(&header) {
        bail!("not a GEM picture");
    }
    let mut image = canvas(width, height)?;
    let stride = (width as usize).div_ceil(8);
    // XIMG kèm bảng màu theo phần nghìn.
    let palette: Option<Vec<Rgba<u8>>> = (data.get(16..20) == Some(b"XIMG")).then(|| (0..1usize << planes).filter_map(|i| Some(Rgba([bytes.be16(22 + i * 6).ok()?, bytes.be16(24 + i * 6).ok()?, bytes.be16(26 + i * 6).ok()?, 1000].map(|v| (v.min(1000) as u32 * 255 / 1000) as u8)))).collect());
    let (mut at, mut y) = (header, 0);
    while y < height {
        let mut repeat = 1;
        if data.get(at..at + 3) == Some(&[0, 0, 255]) {
            repeat = (bytes.byte(at + 3)? as u32).max(1);
            at += 4;
        }
        let mut row = Vec::with_capacity(stride * planes);
        for plane in 0..planes {
            let end = (plane + 1) * stride;
            while row.len() < end {
                match bytes.byte(at)? {
                    0 => {
                        let count = bytes.byte(at + 1)? as usize;
                        let unit = bytes.slice(at + 2, pattern)?;
                        (0..count).for_each(|_| row.extend(unit));
                        at += 2 + pattern;
                    }
                    0x80 => {
                        let count = bytes.byte(at + 1)? as usize;
                        row.extend(bytes.slice(at + 2, count)?);
                        at += 2 + count;
                    }
                    run => {
                        row.extend(std::iter::repeat_n(if run & 0x80 != 0 { 255 } else { 0 }, (run & 0x7f) as usize));
                        at += 1;
                    }
                }
            }
            row.truncate(end);
        }
        for line in y..(y + repeat).min(height) {
            for x in 0..width {
                let index = (0..planes).map(|p| (row[p * stride + x as usize / 8] >> (7 - x % 8) & 1) as usize * (1 << p)).sum::<usize>();
                let shade = 255 - (index * 255 / ((1 << planes) - 1)) as u8;
                image.put_pixel(x, line, palette.as_ref().and_then(|p| p.get(index)).copied().unwrap_or(Rgba([shade, shade, shade, 255])));
            }
        }
        y += repeat;
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_screens_are_decoded() {
        let mut atari = vec![0, 0, 0, 0, 7, 0x70, 0, 7, 7, 0];
        atari.resize(34, 0);
        atari.resize(34 + 32_000, 0);
        // Điểm đầu tiên: bit của mặt phẳng 0 và 1, tức là màu 3.
        (atari[34], atari[36]) = (0x80, 0x80);
        let image = degas(&atari).unwrap();
        assert_eq!((image.dimensions(), image.get_pixel(0, 0).0, image.get_pixel(1, 0).0), ((320, 200), [255, 0, 0, 255], [0, 0, 0, 255]));

        let mut zx = vec![0u8; 6912];
        zx[256] = 0x80;
        zx[6144] = 64 | 2;
        let image = spectrum(&zx).unwrap();
        assert_eq!((image.get_pixel(0, 1).0, image.get_pixel(0, 0).0), ([255, 0, 0, 255], [0, 0, 0, 255]));

        let mut koala_file = vec![0u8; 10_003];
        koala_file[2] = 0b0100_0000;
        koala_file[2 + 8000] = 0x10;
        koala_file[2 + 10_000] = 6;
        let image = koala(&koala_file).unwrap();
        assert_eq!((image.get_pixel(1, 0).0, image.get_pixel(2, 0).0), ([255, 255, 255, 255], [0x40, 0x31, 0x8d, 255]));

        let mut mac = vec![0u8; 512];
        (0..720).for_each(|_| mac.extend([0xb9u8, 0xff]));
        assert_eq!(macpaint(&mac).unwrap().get_pixel(575, 719).0, [0, 0, 0, 255]);

        // 16×3: hai dòng đen lặp lại, rồi một dòng chép thẳng.
        let gem_file = [&[0, 1, 0, 8, 0, 1, 0, 1, 0, 85, 0, 85, 0, 16, 0, 3][..], &[0, 0, 255, 2, 0x82], &[0x80, 2, 0x0f, 0xf0]].concat();
        let image = gem(&gem_file).unwrap();
        assert_eq!([(0, 1), (0, 2), (15, 2), (5, 2)].map(|(x, y)| image.get_pixel(x, y).0[0]), [0, 255, 255, 0]);
    }
}
