//! Hiệu ứng và chỉnh sửa điểm ảnh. Hàm nào cũng nhận ảnh cũ và trả ảnh mới, để hoàn tác được.

use std::collections::HashMap;

use fast_image_resize::{ResizeOptions, Resizer};
use image::{DynamicImage, Rgba, RgbaImage, imageops};
use rayon::prelude::*;

use crate::annotate::{Color, Style, measure, render_svg, to_image};

fn map(image: &RgbaImage, change: impl Fn([u8; 4]) -> [u8; 4] + Sync) -> RgbaImage {
    let mut output = image.clone();
    output.par_chunks_mut(4 * 1024).for_each(|chunk| {
        for pixel in chunk.chunks_exact_mut(4) {
            pixel.copy_from_slice(&change([pixel[0], pixel[1], pixel[2], pixel[3]]));
        }
    });
    output
}

/// Tạo ảnh bằng cách tính từng điểm, chạy song song theo hàng.
fn build(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4] + Sync) -> RgbaImage {
    let mut output = RgbaImage::new(width, height);
    output.par_chunks_exact_mut(width.max(1) as usize * 4).enumerate().for_each(|(y, row)| {
        for (x, target) in row.chunks_exact_mut(4).enumerate() {
            target.copy_from_slice(&pixel(x as u32, y as u32));
        }
    });
    output
}

fn at(image: &RgbaImage, x: i64, y: i64) -> [u8; 4] {
    image.get_pixel(x.clamp(0, image.width() as i64 - 1) as u32, y.clamp(0, image.height() as i64 - 1) as u32).0
}

pub fn blur(image: &RgbaImage, strength: f32) -> RgbaImage {
    imageops::fast_blur(image, strength.max(0.1))
}

pub fn pixelate(image: &RgbaImage, size: u32) -> RgbaImage {
    let size = size.max(2);
    let (width, height) = image.dimensions();
    let columns = width.div_ceil(size);
    let blocks: Vec<[u8; 4]> = (0..columns * height.div_ceil(size))
        .into_par_iter()
        .map(|index| {
            let (x0, y0) = (index % columns * size, index / columns * size);
            let mut sum = [0u32; 4];
            let mut count = 0;
            for y in y0..(y0 + size).min(height) {
                for x in x0..(x0 + size).min(width) {
                    let pixel = image.get_pixel(x, y);
                    (0..4).for_each(|i| sum[i] += pixel[i] as u32);
                    count += 1;
                }
            }
            sum.map(|s| (s / count.max(1)) as u8)
        })
        .collect();
    build(width, height, |x, y| blocks[(y / size * columns + x / size) as usize])
}

pub fn sharpen(image: &RgbaImage, amount: f32) -> RgbaImage {
    let soft = blur(image, 1.0);
    build(image.width(), image.height(), |x, y| {
        let (a, b) = (image.get_pixel(x, y).0, soft.get_pixel(x, y).0);
        let channel = |i: usize| (a[i] as f32 + (a[i] as f32 - b[i] as f32) * amount).round().clamp(0.0, 255.0) as u8;
        [channel(0), channel(1), channel(2), a[3]]
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adjust {
    /// Mọi giá trị trong khoảng -100..100, 0 là giữ nguyên; `hue` là -180..180 độ.
    pub brightness: f32,
    pub contrast: f32,
    pub gamma: f32,
    pub saturation: f32,
    pub hue: f32,
    pub red: f32,
    pub green: f32,
    pub blue: f32,
}

impl Adjust {
    pub const NONE: Adjust =
        Adjust { brightness: 0.0, contrast: 0.0, gamma: 0.0, saturation: 0.0, hue: 0.0, red: 0.0, green: 0.0, blue: 0.0 };
}

pub fn adjust(image: &RgbaImage, a: Adjust) -> RgbaImage {
    let curve = |offset: f32| -> [f32; 256] {
        std::array::from_fn(|v| {
            let mut v = v as f32 / 255.0;
            v = v.powf(2f32.powf(-a.gamma / 50.0));
            let slope = if a.contrast >= 0.0 { 1.0 + a.contrast / 100.0 * 3.0 } else { 1.0 + a.contrast / 100.0 };
            v = (v - 0.5) * slope + 0.5 + a.brightness / 200.0 + offset / 200.0;
            v.clamp(0.0, 1.0)
        })
    };
    let (red, green, blue) = (curve(a.red), curve(a.green), curve(a.blue));
    let saturation = 1.0 + a.saturation / 100.0 * if a.saturation > 0.0 { 2.0 } else { 1.0 };
    let (sin, cos) = a.hue.to_radians().sin_cos();
    map(image, |p| {
        let (r, g, b) = (red[p[0] as usize], green[p[1] as usize], blue[p[2] as usize]);
        // Xoay sắc độ và đổi độ bão hoà trong không gian YIQ.
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        let i = (0.596 * r - 0.274 * g - 0.322 * b) * saturation;
        let q = (0.211 * r - 0.523 * g + 0.312 * b) * saturation;
        let (i, q) = (i * cos - q * sin, i * sin + q * cos);
        let out = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        [out(y + 0.956 * i + 0.621 * q), out(y - 0.272 * i - 0.647 * q), out(y - 1.106 * i + 1.703 * q), p[3]]
    })
}

fn luma(p: [u8; 4]) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

pub fn grayscale(image: &RgbaImage) -> RgbaImage {
    map(image, |p| {
        let v = luma(p).round() as u8;
        [v, v, v, p[3]]
    })
}

pub fn sepia(image: &RgbaImage) -> RgbaImage {
    map(image, |p| {
        let v = luma(p);
        [(v * 1.07 + 18.0).min(255.0) as u8, (v * 0.95 + 6.0).min(255.0) as u8, (v * 0.76).min(255.0) as u8, p[3]]
    })
}

pub fn negative(image: &RgbaImage) -> RgbaImage {
    map(image, |p| [255 - p[0], 255 - p[1], 255 - p[2], p[3]])
}

pub fn oil_painting(image: &RgbaImage, radius: i64) -> RgbaImage {
    const LEVELS: usize = 24;
    build(image.width(), image.height(), |x, y| {
        let mut bins = [[0u32; 4]; LEVELS];
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let p = at(image, x as i64 + dx, y as i64 + dy);
                let bin = &mut bins[(luma(p) as usize * LEVELS / 256).min(LEVELS - 1)];
                (0..3).for_each(|i| bin[i] += p[i] as u32);
                bin[3] += 1;
            }
        }
        let best = bins.iter().max_by_key(|b| b[3]).expect("có ít nhất một nhóm");
        let n = best[3].max(1);
        [(best[0] / n) as u8, (best[1] / n) as u8, (best[2] / n) as u8, image.get_pixel(x, y)[3]]
    })
}

/// Tranh phác chì: chia ảnh xám cho bản âm làm mờ.
pub fn sketch(image: &RgbaImage) -> RgbaImage {
    let gray = grayscale(image);
    let soft = blur(&negative(&gray), 4.0);
    build(image.width(), image.height(), |x, y| {
        let (g, s) = (gray.get_pixel(x, y).0, soft.get_pixel(x, y).0);
        let v = (g[0] as f32 * 255.0 / (256.0 - s[0] as f32)).min(255.0);
        // Đậm nét hơn một chút cho dễ nhìn.
        let v = ((v / 255.0).powf(1.8) * 255.0) as u8;
        [v, v, v, g[3]]
    })
}

pub fn resize(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let (width, height) = (width.max(1), height.max(1));
    if image.dimensions() == (width, height) {
        return image.clone();
    }
    let mut output = DynamicImage::new_rgba8(width, height);
    match Resizer::new().resize(&DynamicImage::ImageRgba8(image.clone()), &mut output, &ResizeOptions::new()) {
        Ok(()) => output.into_rgba8(),
        Err(_) => imageops::resize(image, width, height, imageops::FilterType::Triangle),
    }
}

/// Xoay góc bất kỳ theo chiều kim đồng hồ; phần trống tô `background`.
pub fn rotate(image: &RgbaImage, degrees: f32, background: Color) -> RgbaImage {
    match degrees.rem_euclid(360.0) {
        0.0 => return image.clone(),
        90.0 => return imageops::rotate90(image),
        180.0 => return imageops::rotate180(image),
        270.0 => return imageops::rotate270(image),
        _ => {}
    }
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (w, h) = (image.width() as f32, image.height() as f32);
    let width = (w * cos.abs() + h * sin.abs()).ceil() as u32;
    let height = (w * sin.abs() + h * cos.abs()).ceil() as u32;
    let blend = |a: [f32; 4], b: [f32; 4], k: f32| -> [f32; 4] { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k) };
    // Nội suy trên giá trị nhân alpha để viền không bị ám màu.
    let sample = |x: i64, y: i64| -> [f32; 4] {
        let inside = x >= 0 && y >= 0 && x < image.width() as i64 && y < image.height() as i64;
        let p = if inside { at(image, x, y) } else { background };
        let a = p[3] as f32 / 255.0;
        [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, a]
    };
    build(width, height, |x, y| {
        let (dx, dy) = (x as f32 + 0.5 - width as f32 / 2.0, y as f32 + 0.5 - height as f32 / 2.0);
        let (sx, sy) = (dx * cos + dy * sin + w / 2.0 - 0.5, -dx * sin + dy * cos + h / 2.0 - 0.5);
        let (x0, y0) = (sx.floor(), sy.floor());
        let (kx, ky, x0, y0) = (sx - x0, sy - y0, x0 as i64, y0 as i64);
        let c = blend(blend(sample(x0, y0), sample(x0 + 1, y0), kx), blend(sample(x0, y0 + 1), sample(x0 + 1, y0 + 1), kx), ky);
        let color = |v: f32| if c[3] > 0.0 { (v / c[3]).round().clamp(0.0, 255.0) as u8 } else { 0 };
        [color(c[0]), color(c[1]), color(c[2]), (c[3] * 255.0).round() as u8]
    })
}

/// Thêm lề (trái, trên, phải, dưới); số âm thì cắt bớt.
pub fn expand(image: &RgbaImage, margins: [i32; 4], color: Color) -> RgbaImage {
    let [l, t, r, b] = margins;
    let width = (image.width() as i32 + l + r).max(1) as u32;
    let height = (image.height() as i32 + t + b).max(1) as u32;
    let mut output = RgbaImage::from_pixel(width, height, Rgba(color));
    imageops::replace(&mut output, image, l as i64, t as i64);
    output
}

pub fn crop(image: &RgbaImage, x: u32, y: u32, width: u32, height: u32) -> RgbaImage {
    imageops::crop_imm(image, x, y, width.max(1), height.max(1)).to_image()
}

/// Bỏ một dải ngang hoặc dọc rồi nối hai phần còn lại.
pub fn cut_out(image: &RgbaImage, from: u32, to: u32, vertical: bool) -> RgbaImage {
    let size = if vertical { image.width() } else { image.height() };
    let (from, to) = (from.min(size), to.min(size));
    if to <= from || to - from >= size {
        return image.clone();
    }
    let removed = to - from;
    let source = |v: u32| if v < from { v } else { v + removed };
    if vertical {
        build(image.width() - removed, image.height(), |x, y| image.get_pixel(source(x), y).0)
    } else {
        build(image.width(), image.height() - removed, |x, y| image.get_pixel(x, source(y)).0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edges {
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
    pub left: bool,
}

impl Edges {
    pub const ALL: Edges = Edges { top: true, right: true, bottom: true, left: true };
}

fn fade(p: [u8; 4], k: f32, background: Color) -> [u8; 4] {
    // Trộn đúng cả khi nền trong suốt.
    let (a, b) = (p[3] as f32 / 255.0 * k, background[3] as f32 / 255.0 * (1.0 - k));
    let total = a + b;
    let mix = |i: usize| if total > 0.0 { ((p[i] as f32 * a + background[i] as f32 * b) / total).round() as u8 } else { 0 };
    [mix(0), mix(1), mix(2), (total * 255.0).round().min(255.0) as u8]
}

/// Mép giấy xé.
pub fn torn_edges(image: &RgbaImage, edges: Edges, size: f32, background: Color) -> RgbaImage {
    let (width, height) = image.dimensions();
    // Đường xé: cộng vài lớp nhiễu mượt có tần số khác nhau.
    let line = |length: u32, seed: u32| -> Vec<f32> {
        let noise = |n: u32| {
            let v = (n.wrapping_mul(374_761_393) ^ seed.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177);
            ((v ^ (v >> 15)) & 0xffff) as f32 / 65535.0
        };
        let layer = |x: u32, step: u32, salt: u32| {
            let k = (x % step) as f32 / step as f32;
            let (a, b) = (noise(x / step + salt), noise(x / step + 1 + salt));
            a + (b - a) * k
        };
        (0..length).map(|x| size * (0.15 + 0.5 * layer(x, 23, 0) + 0.25 * layer(x, 7, 9000) + 0.1 * layer(x, 2, 40000))).collect()
    };
    let (top, bottom, left, right) = (line(width, 1), line(width, 2), line(height, 3), line(height, 4));
    build(width, height, |x, y| {
        let mut distance = f32::MAX;
        let (xi, yi) = (x as usize, y as usize);
        if edges.top {
            distance = distance.min(y as f32 - top[xi]);
        }
        if edges.bottom {
            distance = distance.min((height - 1 - y) as f32 - bottom[xi]);
        }
        if edges.left {
            distance = distance.min(x as f32 - left[yi]);
        }
        if edges.right {
            distance = distance.min((width - 1 - x) as f32 - right[yi]);
        }
        let p = image.get_pixel(x, y).0;
        // Viền hơi tối ngay sát chỗ xé cho giống bề dày của giấy.
        let shade = if distance < 2.5 { 0.8 } else { 1.0 };
        let p = [(p[0] as f32 * shade) as u8, (p[1] as f32 * shade) as u8, (p[2] as f32 * shade) as u8, p[3]];
        fade(p, (distance + 0.5).clamp(0.0, 1.0), background)
    })
}

pub fn fade_edges(image: &RgbaImage, edges: Edges, size: f32, background: Color) -> RgbaImage {
    let (width, height) = image.dimensions();
    build(width, height, |x, y| {
        let mut k = 1f32;
        let mut edge = |on: bool, distance: u32| {
            if on {
                k *= (distance as f32 / size.max(1.0)).min(1.0);
            }
        };
        edge(edges.top, y);
        edge(edges.bottom, height - 1 - y);
        edge(edges.left, x);
        edge(edges.right, width - 1 - x);
        fade(image.get_pixel(x, y).0, k * k * (3.0 - 2.0 * k), background)
    })
}

pub fn drop_shadow(image: &RgbaImage, size: f32, background: Color) -> RgbaImage {
    let margin = (size * 2.0).ceil() as u32;
    let offset = (size * 0.4).round() as i64;
    let (width, height) = (image.width() + margin * 2, image.height() + margin * 2);
    let mut shadow = RgbaImage::new(width, height);
    for (x, y, pixel) in image.enumerate_pixels() {
        shadow.put_pixel((x as i64 + margin as i64 + offset) as u32, (y as i64 + margin as i64 + offset) as u32, Rgba([0, 0, 0, (pixel[3] as f32 * 0.6) as u8]));
    }
    let shadow = blur(&shadow, size / 2.0);
    let mut output = RgbaImage::from_pixel(width, height, Rgba(background));
    imageops::overlay(&mut output, &shadow, 0, 0);
    imageops::overlay(&mut output, image, margin as i64, margin as i64);
    output
}

pub fn frame(image: &RgbaImage, size: u32, color: Color, bevel: bool) -> RgbaImage {
    let (width, height) = (image.width() + size * 2, image.height() + size * 2);
    let mut output = build(width, height, |x, y| {
        if !bevel {
            return color;
        }
        let (l, t, r, b) = (x, y, width - 1 - x, height - 1 - y);
        let near = l.min(t).min(r).min(b);
        let k = if near == t || near == l { 1.18 } else { 0.78 };
        let c = |i: usize| (color[i] as f32 * k).min(255.0) as u8;
        [c(0), c(1), c(2), color[3]]
    });
    imageops::replace(&mut output, image, size as i64, size as i64);
    output
}

pub fn reflection(image: &RgbaImage, percent: f32, background: Color) -> RgbaImage {
    let (width, height) = image.dimensions();
    let extra = ((height as f32 * percent / 100.0) as u32).clamp(1, height);
    build(width, height + extra, |x, y| {
        if y < height {
            return fade(image.get_pixel(x, y).0, 1.0, background);
        }
        let depth = y - height;
        fade(image.get_pixel(x, height - 1 - depth).0, 0.45 * (1.0 - depth as f32 / extra as f32), background)
    })
}

/// Làm tối và mờ phần ngoài vùng chọn (trái, trên, phải, dưới).
pub fn spotlight(image: &RgbaImage, area: [f32; 4], ellipse: bool, darkness: f32, softness: f32) -> RgbaImage {
    let soft = if softness > 0.0 { blur(image, softness) } else { image.clone() };
    let center = [(area[0] + area[2]) / 2.0, (area[1] + area[3]) / 2.0];
    let half = [((area[2] - area[0]) / 2.0).max(1.0), ((area[3] - area[1]) / 2.0).max(1.0)];
    build(image.width(), image.height(), |x, y| {
        let (dx, dy) = ((x as f32 + 0.5 - center[0]).abs(), (y as f32 + 0.5 - center[1]).abs());
        let inside = if ellipse { (dx / half[0]).hypot(dy / half[1]) <= 1.0 } else { dx <= half[0] && dy <= half[1] };
        if inside {
            return image.get_pixel(x, y).0;
        }
        let p = soft.get_pixel(x, y).0;
        let k = 1.0 - darkness.clamp(0.0, 1.0);
        [(p[0] as f32 * k) as u8, (p[1] as f32 * k) as u8, (p[2] as f32 * k) as u8, p[3]]
    })
}

fn distance(a: [u8; 4], b: [u8; 4]) -> i32 {
    (0..4).map(|i| (a[i] as i32 - b[i] as i32).abs()).max().unwrap_or(0)
}

/// Tô loang từ một điểm. `contiguous = false` thì đổi mọi điểm có màu tương tự.
pub fn fill(image: &RgbaImage, x: u32, y: u32, color: Color, tolerance: i32, contiguous: bool) -> RgbaImage {
    let (width, height) = image.dimensions();
    if x >= width || y >= height {
        return image.clone();
    }
    let target = image.get_pixel(x, y).0;
    if !contiguous {
        return map(image, |p| if distance(p, target) <= tolerance { color } else { p });
    }
    let mut output = image.clone();
    let mut seen = vec![false; (width * height) as usize];
    let mut stack = vec![(x, y)];
    while let Some((x, y)) = stack.pop() {
        let matches = |x: u32, seen: &[bool]| !seen[(y * width + x) as usize] && distance(image.get_pixel(x, y).0, target) <= tolerance;
        if !matches(x, &seen) {
            continue;
        }
        let mut left = x;
        while left > 0 && matches(left - 1, &seen) {
            left -= 1;
        }
        let mut right = x;
        while right + 1 < width && matches(right + 1, &seen) {
            right += 1;
        }
        for x in left..=right {
            seen[(y * width + x) as usize] = true;
            output.put_pixel(x, y, Rgba(color));
            if y > 0 {
                stack.push((x, y - 1));
            }
            if y + 1 < height {
                stack.push((x, y + 1));
            }
        }
    }
    output
}

/// Số màu khác nhau (bỏ qua độ trong).
pub fn count_colors(image: &RgbaImage) -> usize {
    let mut seen = vec![0u64; 1 << 18];
    for p in image.pixels() {
        let key = (p[0] as usize) << 16 | (p[1] as usize) << 8 | p[2] as usize;
        seen[key >> 6] |= 1 << (key & 63);
    }
    seen.iter().map(|v| v.count_ones() as usize).sum()
}

/// Giảm số màu bằng cách chia đôi dần khối màu (median cut).
pub fn reduce_colors(image: &RgbaImage, count: usize) -> RgbaImage {
    let mut histogram: HashMap<[u8; 3], u32> = HashMap::new();
    for p in image.pixels() {
        *histogram.entry([p[0] & 0xfc, p[1] & 0xfc, p[2] & 0xfc]).or_default() += 1;
    }
    let mut boxes = vec![histogram.into_iter().collect::<Vec<_>>()];
    let widest = |colors: &[([u8; 3], u32)]| -> (usize, u8) {
        (0..3)
            .map(|i| {
                let (low, high) = colors.iter().fold((255, 0), |(l, h), c| (c.0[i].min(l), c.0[i].max(h)));
                (i, high.saturating_sub(low))
            })
            .max_by_key(|(_, range)| *range)
            .expect("ba kênh")
    };
    while boxes.len() < count.max(2) {
        let candidate = (0..boxes.len())
            .filter(|i| boxes[*i].len() > 1)
            .max_by_key(|i| widest(&boxes[*i]).1 as u64 * boxes[*i].iter().map(|c| c.1 as u64).sum::<u64>().ilog2().max(1) as u64);
        let Some(index) = candidate else { break };
        let mut colors = boxes.swap_remove(index);
        let axis = widest(&colors).0;
        colors.sort_by_key(|c| c.0[axis]);
        let total: u64 = colors.iter().map(|c| c.1 as u64).sum();
        let mut running = 0;
        let middle = colors.iter().position(|c| {
            running += c.1 as u64;
            running * 2 >= total
        });
        let middle = (middle.unwrap_or(0) + 1).min(colors.len() - 1);
        let second = colors.split_off(middle);
        boxes.push(colors);
        boxes.push(second);
    }
    let palette: Vec<[u8; 4]> = boxes
        .iter()
        .map(|colors| {
            let total: u64 = colors.iter().map(|c| c.1 as u64).sum::<u64>().max(1);
            let mean = |i: usize| (colors.iter().map(|c| (c.0[i] as u64 | (c.0[i] >> 6) as u64) * c.1 as u64).sum::<u64>() / total) as u8;
            [mean(0), mean(1), mean(2), 255]
        })
        .collect();
    map(image, |p| {
        let best = palette
            .iter()
            .min_by_key(|c| (0..3).map(|i| (c[i] as i32 - p[i] as i32).pow(2)).sum::<i32>())
            .copied()
            .unwrap_or(p);
        [best[0], best[1], best[2], p[3]]
    })
}

/// Dòng chú thích phía dưới hoặc phía trên ảnh.
pub fn caption(image: &RgbaImage, text: &str, style: &Style, background: Color, top: bool) -> RgbaImage {
    if text.trim().is_empty() {
        return image.clone();
    }
    let (width, height) = measure(text, style);
    let bar = (height + style.size * 0.7).ceil() as i32;
    let total = image.width().max((width + style.size).ceil() as u32);
    let side = total as i32 - image.width() as i32;
    let margins = if top { [side / 2, bar, side - side / 2, 0] } else { [side / 2, 0, side - side / 2, bar] };
    let mut output = expand(image, margins, background);
    let mut label = crate::annotate::Object::new(crate::annotate::Kind::Text, [0.0, 0.0], Style { fill: None, ..style.clone() });
    label.text = text.to_owned();
    label.fit_text();
    let y = if top { 0.0 } else { image.height() as f32 };
    label.translate((total as f32 - width) / 2.0, y + style.size * 0.35);
    output = crate::annotate::flatten(&output, &[label]);
    output
}

/// Đóng dấu chữ mờ ở góc hoặc giữa ảnh. `position`: 0..=8 theo lưới 3x3.
pub fn watermark(image: &RgbaImage, mark: &RgbaImage, position: usize, opacity: f32) -> RgbaImage {
    let mut mark = mark.clone();
    mark.pixels_mut().for_each(|p| p[3] = (p[3] as f32 * opacity.clamp(0.0, 1.0)) as u8);
    let margin = (image.width().min(image.height()) / 40) as i64;
    let place = |index: usize, size: u32, mark: u32| match index {
        0 => margin,
        1 => (size as i64 - mark as i64) / 2,
        _ => size as i64 - mark as i64 - margin,
    };
    let mut output = image.clone();
    imageops::overlay(&mut output, &mark, place(position % 3, image.width(), mark.width()), place(position / 3, image.height(), mark.height()));
    output
}

/// Ghép nhiều ảnh thành một, cách nhau `gap` điểm ảnh.
pub fn join(images: &[RgbaImage], vertical: bool, gap: u32, background: Color) -> Option<RgbaImage> {
    let gaps = gap * images.len().saturating_sub(1) as u32;
    let sum = |size: fn(&RgbaImage) -> u32| images.iter().map(size).sum::<u32>() + gaps;
    let most = |size: fn(&RgbaImage) -> u32| images.iter().map(size).max();
    let (width, height) = if vertical {
        (most(|i| i.width())?, sum(|i| i.height()))
    } else {
        (sum(|i| i.width()), most(|i| i.height())?)
    };
    let mut output = RgbaImage::from_pixel(width, height, Rgba(background));
    let mut offset = 0i64;
    for image in images {
        let (x, y) = if vertical { (0, offset) } else { (offset, 0) };
        imageops::overlay(&mut output, image, x, y);
        offset += (if vertical { image.height() } else { image.width() } + gap) as i64;
    }
    Some(output)
}

/// Vẽ một đoạn SVG lên ảnh mới, dùng cho trang tiêu đề của video.
pub fn title_card(width: u32, height: u32, text: &str, color: Color, background: Color) -> RgbaImage {
    let size = (height as f32 / 9.0).max(16.0);
    let style = Style { size, bold: true, ..Style::default() };
    let (w, h) = measure(text, &style);
    // Chữ quá dài thì thu lại cho vừa khung.
    let size = size * (width as f32 * 0.9 / w).min(height as f32 * 0.8 / h).min(1.0);
    let style = Style { size, bold: true, color, ..Style::default() };
    let mut output = render_svg(width, height, 1.0, "").map_or_else(|| RgbaImage::new(width, height), |p| to_image(&p));
    output.pixels_mut().for_each(|p| *p = Rgba(background));
    let mut lines = Vec::new();
    let line_height = measure("X", &style).1;
    let mut y = (height as f32 - line_height * text.lines().count() as f32) / 2.0;
    for line in text.lines() {
        let mut label = crate::annotate::Object::new(crate::annotate::Kind::Text, [0.0, 0.0], style.clone());
        label.text = line.to_owned();
        label.fit_text();
        label.translate((width as f32 - label.b[0]) / 2.0, y);
        y += line_height;
        lines.push(label);
    }
    crate::annotate::flatten(&output, &lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> RgbaImage {
        RgbaImage::from_fn(97, 61, |x, y| Rgba([(x * 2) as u8, (y * 4) as u8, ((x + y) % 256) as u8, 255]))
    }

    const WHITE: Color = [255, 255, 255, 255];

    #[test]
    fn neutral_settings_change_nothing() {
        let image = picture();
        let same = adjust(&image, Adjust::NONE);
        let worst = image.as_raw().iter().zip(same.as_raw()).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst <= Some(2), "{worst:?}");
        assert_eq!(rotate(&image, 360.0, WHITE), image);
        assert_eq!(negative(&negative(&image)), image);
    }

    #[test]
    fn sizes() {
        let image = picture();
        assert_eq!(rotate(&image, 90.0, WHITE).dimensions(), (61, 97));
        let turned = rotate(&image, 30.0, WHITE);
        assert!(turned.width() > 97 && turned.height() > 61);
        assert_eq!(turned.get_pixel(0, 0).0, WHITE);
        assert_eq!(expand(&image, [5, -10, 5, 0], WHITE).dimensions(), (107, 51));
        assert_eq!(frame(&image, 8, WHITE, true).dimensions(), (113, 77));
        assert_eq!(resize(&image, 200, 10).dimensions(), (200, 10));
        assert_eq!(cut_out(&image, 10, 30, true).dimensions(), (77, 61));
        assert_eq!(cut_out(&image, 10, 30, false).get_pixel(5, 10), image.get_pixel(5, 30));
        assert_eq!(cut_out(&image, 0, 500, true), image);
        assert_eq!(join(&[image.clone(), image.clone()], false, 4, WHITE).unwrap().dimensions(), (198, 61));
        assert!(caption(&image, "Chú thích", &Style::default(), WHITE, false).height() > 61);
        assert_eq!(title_card(320, 180, "Xin chào\nmột tiêu đề rất là dài dòng", [0, 0, 0, 255], WHITE).dimensions(), (320, 180));
    }

    #[test]
    fn effects_run_on_tiny_images() {
        for (w, h) in [(1, 1), (3, 1), (1, 5), (40, 30)] {
            let image = RgbaImage::from_pixel(w, h, Rgba([90, 120, 200, 255]));
            blur(&image, 5.0);
            pixelate(&image, 12);
            sharpen(&image, 1.0);
            oil_painting(&image, 3);
            sketch(&image);
            torn_edges(&image, Edges::ALL, 14.0, WHITE);
            fade_edges(&image, Edges::ALL, 14.0, [0, 0, 0, 0]);
            drop_shadow(&image, 10.0, WHITE);
            reflection(&image, 40.0, WHITE);
            spotlight(&image, [0.0, 0.0, 1.0, 1.0], true, 0.6, 3.0);
            reduce_colors(&image, 16);
            watermark(&image, &image, 8, 0.4);
        }
    }

    #[test]
    fn flood_fill_stops_at_borders() {
        let mut image = RgbaImage::from_pixel(30, 30, Rgba(WHITE));
        (0..30).for_each(|y| image.put_pixel(15, y, Rgba([0, 0, 0, 255])));
        let red = [255, 0, 0, 255];
        let filled = fill(&image, 2, 2, red, 10, true);
        assert_eq!(filled.pixels().filter(|p| p.0 == red).count(), 15 * 30);
        assert_eq!(fill(&image, 2, 2, red, 10, false).pixels().filter(|p| p.0 == red).count(), 29 * 30);
    }

    #[test]
    fn fewer_colors() {
        let image = picture();
        assert!(count_colors(&image) > 1000);
        let reduced = count_colors(&reduce_colors(&image, 16));
        assert!((8..=16).contains(&reduced), "{reduced}");
    }
}
