//! Hình vẽ ghi bằng chữ: HP-GL của máy vẽ, ảnh xem trước EPSI.

use std::fmt::Write;

use anyhow::{Result, bail};
use image::{Rgba, RgbaImage};

use super::Vector;
use crate::{Content, Opened};

const PENS: [&str; 8] = ["#000000", "#d02020", "#109030", "#b09000", "#2040d0", "#c020b0", "#0090a0", "#707070"];

/// Máy vẽ có 1016 đơn vị mỗi inch.
const UNITS: f64 = 1016.0 / 96.0;

#[derive(Default)]
struct Plotter {
    at: (f64, f64),
    down: bool,
    relative: bool,
    pen: usize,
    line: Vec<(f64, f64)>,
    /// Nét và chữ, toạ độ máy vẽ.
    lines: Vec<(usize, Vec<(f64, f64)>)>,
    labels: Vec<(usize, (f64, f64), f64, String)>,
    height: f64,
}

impl Plotter {
    fn flush(&mut self) {
        let line = std::mem::take(&mut self.line);
        if line.len() > 1 {
            self.lines.push((self.pen, line));
        }
    }

    fn go(&mut self, x: f64, y: f64, relative: bool) {
        let to = if relative { (self.at.0 + x, self.at.1 + y) } else { (x, y) };
        if self.down {
            if self.line.is_empty() {
                self.line.push(self.at);
            }
            self.line.push(to);
        } else {
            self.flush();
        }
        self.at = to;
    }

    fn arc(&mut self, center: (f64, f64), degrees: f64) {
        let (radius, start) = ((self.at.0 - center.0).hypot(self.at.1 - center.1), (self.at.1 - center.1).atan2(self.at.0 - center.0));
        let steps = (degrees.abs() / 5.0).ceil().clamp(1.0, 720.0) as usize;
        for step in 1..=steps {
            let angle = start + degrees.to_radians() * step as f64 / steps as f64;
            self.go(center.0 + radius * angle.cos(), center.1 + radius * angle.sin(), false);
        }
    }

    /// Lệnh PE của HP-GL/2: toạ độ nén thành từng ký tự.
    fn encoded(&mut self, data: &[u8]) {
        let (mut base, mut fraction, mut absolute, mut up) = (6u32, 0u32, false, false);
        let (mut value, mut shift, mut waiting, mut numbers) = (0u64, 0u32, 0u8, Vec::new());
        for &byte in data {
            if shift == 0 && waiting == 0 && numbers.is_empty() {
                match byte {
                    b'<' => up = true,
                    b'=' => absolute = true,
                    b'7' => base = 5,
                    b':' | b'>' => waiting = byte,
                    _ => {}
                }
                if matches!(byte, b'<' | b'=' | b'7' | b':' | b'>') {
                    continue;
                }
            }
            let digit = if base == 5 { (byte & 0x7f) as i32 - 63 } else { byte as i32 - 63 };
            if digit < 0 {
                continue;
            }
            let (digit, last) = if base == 5 { (digit % 32, digit >= 32) } else { (digit % 128, digit >= 128) };
            if shift < 58 {
                value |= (digit as u64) << shift;
            }
            shift += base;
            if !last {
                continue;
            }
            let number = (value >> 1) as f64 * if value & 1 == 1 { -1.0 } else { 1.0 };
            (value, shift) = (0, 0);
            match std::mem::take(&mut waiting) {
                b':' => fraction = number.clamp(0.0, 30.0) as u32,
                b'>' => {
                    self.flush();
                    self.pen = number.max(0.0) as usize;
                }
                _ => numbers.push(number / f64::from(1u32 << fraction)),
            }
            if let [x, y] = numbers[..] {
                self.down = !up;
                self.go(x, y, !absolute);
                (up, absolute) = (false, false);
                self.down = true;
                numbers.clear();
            }
        }
    }
}

pub fn hpgl(data: &[u8]) -> Result<Opened> {
    let mut plotter = Plotter { height: 0.27 / 2.54 * 1016.0, pen: 1, ..Default::default() };
    let mut at = 0;
    while at + 1 < data.len() {
        if !data[at].is_ascii_alphabetic() || !data[at + 1].is_ascii_alphabetic() {
            at += 1;
            continue;
        }
        let name = [data[at].to_ascii_uppercase(), data[at + 1].to_ascii_uppercase()];
        at += 2;
        if name == *b"LB" {
            let end = data[at..].iter().position(|b| *b == 3).map_or(data.len(), |p| at + p);
            let text = String::from_utf8_lossy(&data[at..end]).into_owned();
            plotter.flush();
            plotter.labels.push((plotter.pen, plotter.at, plotter.height, text));
            at = end + 1;
            continue;
        }
        let start = at;
        if name == *b"PE" {
            at += data[at..].iter().position(|b| *b == b';').unwrap_or(data.len() - at);
            plotter.flush();
            plotter.encoded(&data[start..at]);
            continue;
        }
        while at < data.len() && !data[at].is_ascii_alphabetic() && data[at] != b';' {
            at += 1;
        }
        let numbers: Vec<f64> = String::from_utf8_lossy(&data[start..at]).split(|c: char| c == ',' || c.is_whitespace()).filter_map(|n| n.parse().ok()).collect();
        match &name {
            b"IN" | b"DF" => (plotter.relative, plotter.down) = (false, false),
            b"SP" => {
                plotter.flush();
                plotter.pen = numbers.first().map_or(0, |n| n.max(0.0) as usize);
            }
            b"PU" | b"PD" | b"PA" | b"PR" => {
                match &name {
                    b"PU" => plotter.down = false,
                    b"PD" => plotter.down = true,
                    b"PA" => plotter.relative = false,
                    _ => plotter.relative = true,
                }
                if !plotter.down {
                    plotter.flush();
                }
                for pair in numbers.chunks_exact(2) {
                    let relative = plotter.relative;
                    plotter.go(pair[0], pair[1], relative);
                }
            }
            b"CI" => {
                if let Some(radius) = numbers.first() {
                    let center = plotter.at;
                    plotter.flush();
                    plotter.line = (0..=72).map(|i| f64::from(i * 5).to_radians()).map(|a| (center.0 + radius * a.cos(), center.1 + radius * a.sin())).collect();
                    plotter.flush();
                }
            }
            b"AA" | b"AR" => {
                if let [x, y, degrees, ..] = numbers[..] {
                    let center = if name == *b"AR" { (plotter.at.0 + x, plotter.at.1 + y) } else { (x, y) };
                    plotter.arc(center, degrees);
                }
            }
            b"SI" => {
                if let Some(height) = numbers.get(1) {
                    plotter.height = height / 2.54 * 1016.0;
                }
            }
            _ => {}
        }
    }
    plotter.flush();
    let points = plotter.lines.iter().flat_map(|l| &l.1).chain(plotter.labels.iter().map(|l| &l.1));
    let bounds = points.fold(None, |b: Option<[f64; 4]>, p| Some(b.map_or([p.0, p.1, p.0, p.1], |b| [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)])));
    let Some([left, top, right, bottom]) = bounds.filter(|b| b.iter().all(|n| n.is_finite())) else { bail!("HP-GL: nothing is drawn") };
    let (width, height) = (right - left, bottom - top);
    let margin = width.max(height).max(1.0) * 0.03 + plotter.height;
    let (width, height) = (width + margin * 2.0, height + margin * 2.0);
    // Bản vẽ khổ lớn thì thu về cỡ màn hình; phóng to vẫn vẽ lại đủ nét.
    let factor = (1.0 / UNITS).min(1800.0 / width.max(height));
    let mut svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {width} {height}"><rect width="100%" height="100%" fill="#fff"/><g fill="none" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round">"##, width * factor, height * factor, 1.2 / factor);
    let place = |p: &(f64, f64)| (p.0 - left + margin, height - (p.1 - top + margin));
    for (pen, line) in &plotter.lines {
        write!(svg, r#"<polyline stroke="{}" points=""#, PENS[pen.saturating_sub(1) % PENS.len()])?;
        for point in line {
            let (x, y) = place(point);
            write!(svg, "{x:.2},{y:.2} ")?;
        }
        svg.push_str("\"/>");
    }
    svg.push_str("</g>");
    for (pen, point, size, text) in &plotter.labels {
        let (x, y) = place(point);
        let text = text.replace('&', "&amp;").replace('<', "&lt;").chars().filter(|c| !c.is_control()).collect::<String>();
        write!(svg, r#"<text x="{x:.2}" y="{y:.2}" font-family="Arial" font-size="{}" fill="{}">{text}</text>"#, size * 1.35, PENS[pen.saturating_sub(1) % PENS.len()])?;
    }
    svg.push_str("</svg>");
    let mut options = fc_engine::image_io::svg_options(None);
    if !plotter.labels.is_empty() {
        options.fontdb_mut().load_system_fonts();
    }
    Ok(Content::Pages(Box::new(Vector { sources: vec![(None, svg.into_bytes())], options })).into())
}

/// Ảnh xem trước dạng số 16 trong chú thích `%%BeginPreview: rộng cao bit dòng`.
pub fn epsi(data: &[u8]) -> Option<RgbaImage> {
    let marker = b"%%BeginPreview:";
    let start = data.windows(marker.len()).position(|w| w == marker)? + marker.len();
    let end = start + data[start..].windows(12).position(|w| w == b"%%EndPreview")?;
    let text = String::from_utf8_lossy(&data[start..end]);
    let (first, rest) = text.split_once(['\n', '\r'])?;
    let numbers: Vec<u32> = first.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    let [width, height, depth, ..] = numbers[..] else { return None };
    let digits: Vec<u8> = rest.chars().filter_map(|c| c.to_digit(16)).map(|d| d as u8).collect();
    let bytes: Vec<u8> = digits.chunks_exact(2).map(|d| d[0] << 4 | d[1]).collect();
    if !matches!(depth, 1 | 2 | 4 | 8) {
        return None;
    }
    let stride = (width as usize * depth as usize).div_ceil(8);
    let mut image = super::canvas(width, height).ok()?;
    let most = (1u32 << depth) - 1;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let bit = x as usize * depth as usize;
        let byte = *bytes.get(y as usize * stride + bit / 8)? as u32;
        let value = byte >> (8 - depth as usize - bit % 8) & most;
        // 0 là trắng.
        let gray = 255 - (value * 255 / most) as u8;
        *pixel = Rgba([gray, gray, gray, 255]);
    }
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dark(image: &RgbaImage) -> usize {
        image.pixels().filter(|p| p.0[0] < 128).count()
    }

    #[test]
    fn plots_are_drawn() {
        let draw = |data: &[u8]| {
            let Content::Pages(mut pages) = hpgl(data).unwrap().content else { panic!() };
            pages.render(0, 1.0).unwrap()
        };
        let square = draw(b"IN;SP1;PU0,0;PD4000,0,4000,4000,0,4000,0,0;PU;CI500;LBxin ch\xc3\xa0o\x03;");
        assert!(square.width() > 300 && dark(&square) > 1000, "{} {}", square.width(), dark(&square));
        // Cùng một hình vuông, ghi bằng lệnh nén: 63 cộng chữ số, chữ số cuối cộng thêm 128.
        let number = |n: i32| {
            let mut value = (n.unsigned_abs() << 1) | (n < 0) as u32;
            let mut bytes = Vec::new();
            while value >= 64 {
                bytes.push(63 + (value & 63) as u8);
                value >>= 6;
            }
            bytes.push(191 + value as u8);
            bytes
        };
        let mut packed = b"IN;SP1;PE<=".to_vec();
        [0, 0, 4000, 0, 0, 4000, -4000, 0, 0, -4000].into_iter().for_each(|n| packed.extend(number(n)));
        packed.extend(b";");
        let encoded = draw(&packed);
        assert!((350..500).contains(&encoded.width()) && encoded.width() == encoded.height() && dark(&encoded) > 1000, "{} {}", encoded.width(), dark(&encoded));
        assert!(hpgl(b"IN;SP1;").is_err());
    }

    #[test]
    fn hex_previews_are_read() {
        let image = epsi(b"%!PS\n%%BeginPreview: 8 2 1 2\n% F0\n% 0F\n%%EndPreview\n").unwrap();
        assert_eq!((image.dimensions(), image.get_pixel(0, 0).0[0], image.get_pixel(7, 0).0[0], image.get_pixel(0, 1).0[0]), ((8, 2), 0, 255, 255));
    }
}
