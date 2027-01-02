//! Công cụ ảnh dùng mô hình AI: tách nền, phóng nét, xoá vật thể.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail, ensure};
use fc_capture::{effects, tr};
use image::{DynamicImage, GrayImage, Luma, Rgba, RgbaImage, imageops};

use crate::neural::Model;
use crate::output::{self, Draft, beside};
use crate::{Control, Field, Input, Report, Values, picture};

pub fn fields(id: &str) -> Vec<Field> {
    match id {
        "remove-background" => vec![
            Field::choice(
                "background",
                tr("New background", "Nền mới"),
                &[("none", tr("Transparent (PNG)", "Trong suốt (PNG)")), ("white", tr("White", "Trắng")), ("color", tr("Another colour", "Màu khác"))],
                "none",
            ),
            Field::new("color", tr("Colour", "Mã màu"), Input::Text("#ED2125"), "#ED2125").when("background", &["color"]),
            Field::switch("trim", tr("Trim the empty space around", "Cắt bỏ khoảng trống xung quanh"), false),
        ],
        "upscale" => vec![Field::choice("scale", tr("Enlarge", "Phóng to"), &[("2", "2x"), ("3", "3x"), ("4", "4x")], "2")],
        _ => vec![
            Field::new("mask", tr("Paint over what to erase", "Tô lên thứ cần xoá"), Input::Mask, "").transient(),
        ],
    }
}

pub fn run(id: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let color = background(values)?;
    let mask = parse_mask(values.text("mask"))?;
    if id == "erase-object" && mask.is_empty() {
        bail!(tr("Paint over what to erase first.", "Hãy tô lên thứ cần xoá trước."));
    }
    let model = Mutex::new(Model::open(match id {
        "remove-background" => "background",
        "upscale" => "upscale",
        _ => "erase",
    })?);
    // Mô hình đã dùng nhiều luồng, nên làm lần lượt từng ảnh.
    let _com = fc_engine::platform::ComGuard::multithreaded();
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        let share = (index as f64 / files.len() as f64, 1.0 / files.len() as f64);
        let progress = |part: f64| control.set_progress(share.0 + share.1 * part);
        let model = &mut *model.lock().unwrap_or_else(|e| e.into_inner());
        let result = match id {
            "remove-background" => remove_background(file, model, color, values.on("trim")),
            "upscale" => enlarge(file, model, values.number("scale") as u32, control, &progress),
            _ => erase_file(file, model, &mask, control, &progress),
        };
        control.check()?;
        results.push(result);
        progress(1.0);
    }
    Ok(Report::collect(files, results))
}

fn background(values: &Values) -> Result<Option<Rgba<u8>>> {
    match values.text("background") {
        "white" => Ok(Some(Rgba([255; 4]))),
        "color" => parse_color(values.text("color")).map(|[r, g, b]| Some(Rgba([r, g, b, 255]))),
        _ => Ok(None),
    }
}

/// Mã màu như `#ED2125`.
pub fn parse_color(text: &str) -> Result<[u8; 3]> {
    let text = text.trim().trim_start_matches('#');
    let parsed = (text.len() == 6).then(|| u32::from_str_radix(text, 16).ok()).flatten();
    let value = parsed.with_context(|| format!("{} \"{text}\"", tr("Invalid colour; write it like #ED2125:", "Mã màu không hợp lệ, viết như #ED2125:")))?;
    Ok([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

fn save(picture: &mut fc_engine::image_io::Picture, image: DynamicImage, file: &Path, suffix: &str, extension: &str) -> Result<Report> {
    picture.image = image;
    let draft = Draft::new(beside(file, suffix, extension));
    picture::save(picture, &draft.temporary, 94)?;
    Ok(Report { files: vec![draft.keep()?], ..Report::default() })
}

/// Các kênh đỏ, lục, lam nằm riêng từng lớp, như mô hình cần.
fn planes(image: &RgbaImage, value: impl Fn(usize, u8) -> f32) -> Vec<f32> {
    (0..3).flat_map(|channel| image.pixels().map(move |p| (channel, p[channel])).collect::<Vec<_>>()).map(|(c, v)| value(c, v)).collect()
}

// ---------------------------------------------------------------- tách nền

fn remove_background(file: &Path, model: &mut Model, color: Option<Rgba<u8>>, trim: bool) -> Result<Report> {
    let mut picture = picture::decode(file)?;
    let image = picture.image.to_rgba8();
    let alpha = foreground(&image, model)?;
    ensure!(alpha.pixels().any(|p| p[0] > 127), tr("No clear subject was found in this picture.", "Không thấy vật thể nào rõ ràng trong ảnh này."));
    let mut result = cut_out(&image, &alpha);
    if trim {
        let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
        for (x, y, _) in result.enumerate_pixels().filter(|(.., p)| p[3] > 12) {
            (left, top, right, bottom) = (left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1));
        }
        // Vật thể nằm trong phần vốn đã trong suốt thì không còn gì để cắt theo.
        ensure!(left < right, tr("No clear subject was found in this picture.", "Không thấy vật thể nào rõ ràng trong ảnh này."));
        result = effects::crop(&result, left, top, right - left, bottom - top);
    }
    let Some(color) = color else { return save(&mut picture, result.into(), file, "_nobg", "png") };
    let mut canvas = RgbaImage::from_pixel(result.width(), result.height(), color);
    imageops::overlay(&mut canvas, &result, 0, 0);
    save(&mut picture, DynamicImage::from(canvas).into_rgb8().into(), file, "_nobg", picture::writable(file))
}

/// Độ đậm của vật thể tại từng điểm ảnh.
fn foreground(image: &RgbaImage, model: &mut Model) -> Result<GrayImage> {
    const SIZE: u32 = 1024;
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const DEVIATION: [f32; 3] = [0.229, 0.224, 0.225];
    // Chỗ trong suốt sẵn có được coi như nền trắng.
    let mut flat = RgbaImage::from_pixel(image.width(), image.height(), Rgba([255; 4]));
    imageops::overlay(&mut flat, image, 0, 0);
    let small = effects::resize(&flat, SIZE, SIZE);
    let input = planes(&small, |c, v| (v as f32 / 255.0 - MEAN[c]) / DEVIATION[c]);
    let (shape, output) = model.run(&[(&[1, 3, SIZE as i64, SIZE as i64], &input)])?;
    ensure!(output.len() == (SIZE * SIZE) as usize, "unexpected output {shape:?}");
    // Có bản mô hình trả thẳng xác suất, có bản trả số chưa qua hàm sigmoid.
    let raw = output.iter().any(|v| !(-0.01..=1.01).contains(v));
    let mask = GrayImage::from_fn(SIZE, SIZE, |x, y| {
        let value = output[(y * SIZE + x) as usize];
        Luma([((if raw { 1.0 / (1.0 + (-value).exp()) } else { value }).clamp(0.0, 1.0) * 255.0).round() as u8])
    });
    Ok(imageops::resize(&mask, image.width(), image.height(), imageops::FilterType::CatmullRom))
}

/// Áp độ đậm vào ảnh. Ở viền, màu nền cũ còn lẫn trong điểm ảnh; kéo màu từ phần chắc chắn là vật thể ra để không còn quầng.
fn cut_out(image: &RgbaImage, alpha: &GrayImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    // Màu trung bình của phần chắc chắn quanh mỗi điểm, tính trên bản thu nhỏ cho nhanh.
    let shrink = (width.max(height) as f32 / 700.0).max(1.0);
    let (w, h) = (((width as f32 / shrink) as u32).max(1), ((height as f32 / shrink) as u32).max(1));
    let small = effects::resize(image, w, h);
    let solid = imageops::resize(alpha, w, h, imageops::FilterType::Triangle);
    let mut weighted: image::Rgba32FImage = image::ImageBuffer::from_fn(w, h, |x, y| {
        let (p, a) = (small.get_pixel(x, y), ((solid.get_pixel(x, y)[0] as f32 - 230.0) / 25.0).clamp(0.0, 1.0));
        Rgba([p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, a])
    });
    weighted = imageops::blur(&weighted, 3.0);
    let mut result = image.clone();
    for (x, y, pixel) in result.enumerate_pixels_mut() {
        let a = alpha.get_pixel(x, y)[0];
        pixel[3] = (pixel[3] as u32 * a as u32 / 255) as u8;
        if a == 0 || a >= 250 {
            continue;
        }
        let near = weighted.get_pixel(((x as f32 / shrink) as u32).min(w - 1), ((y as f32 / shrink) as u32).min(h - 1));
        if near[3] > 0.02 {
            let keep = a as f32 / 255.0;
            for c in 0..3 {
                pixel[c] = (pixel[c] as f32 * keep + near[c] / near[3] * (1.0 - keep)).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    result
}

// ---------------------------------------------------------------- phóng nét

/// Mô hình luôn phóng 4 lần.
const FACTOR: u32 = 4;

fn enlarge(file: &Path, model: &mut Model, scale: u32, control: &Control, progress: &dyn Fn(f64)) -> Result<Report> {
    let mut picture = picture::decode(file)?;
    let image = picture.image.to_rgba8();
    let (width, height) = (image.width() as u64 * scale as u64, image.height() as u64 * scale as u64);
    if width * height > 250_000_000 {
        bail!("{} ({width}x{height})", tr("The result would be too large.", "Ảnh ra sẽ quá lớn."));
    }
    let transparent = picture.image.color().has_alpha();
    let shape = model.input_shape(0);
    // Có bản mô hình chỉ nhận ô đúng một cỡ.
    let fixed = shape.get(2).copied().filter(|v| *v > 0).map(|v| v as u32);
    let result = upscale(&image, scale, fixed, control, progress, &mut |tile, side| {
        let (shape, output) = model.run(&[(&[1, 3, side.1 as i64, side.0 as i64], tile)])?;
        ensure!(output.len() as u32 == 3 * side.0 * side.1 * FACTOR * FACTOR, "unexpected output {shape:?}");
        Ok(output)
    })?;
    let image = if transparent { result.into() } else { DynamicImage::from(result).into_rgb8().into() };
    let mut report = save(&mut picture, image, file, &format!("_{scale}x"), picture::writable(file))?;
    report.notes.push(format!("{}: {width}x{height}", output::name(file)));
    Ok(report)
}

type RunTile<'a> = &'a mut dyn FnMut(&[f32], (u32, u32)) -> Result<Vec<f32>>;

/// Làm từng ô có viền thừa để chỗ nối không lộ; mỗi ô thu về đúng cỡ cần rồi mới đặt vào, nên không bao giờ giữ cả ảnh 4 lần.
fn upscale(image: &RgbaImage, scale: u32, fixed: Option<u32>, control: &Control, progress: &dyn Fn(f64), run: RunTile) -> Result<RgbaImage> {
    const MARGIN: u32 = 12;
    let side = fixed.unwrap_or(256);
    let step = side - MARGIN * 2;
    let (width, height) = image.dimensions();
    // Màu của điểm trong suốt là vô nghĩa nhưng vẫn lem sang bên cạnh khi phóng, nên phóng độ đậm riêng.
    let mut result = effects::resize(image, width * scale, height * scale);
    let (columns, rows) = (width.div_ceil(step), height.div_ceil(step));
    for index in 0..columns * rows {
        control.check()?;
        let (left, top) = ((index % columns) * step, (index / columns) * step);
        let (w, h) = (step.min(width - left), step.min(height - top));
        // Ngoài mép ảnh thì lặp lại điểm ảnh ở mép.
        let tile = RgbaImage::from_fn(side, side, |x, y| {
            let at = |origin: u32, offset: u32, limit: u32| (origin as i64 + offset as i64 - MARGIN as i64).clamp(0, limit as i64 - 1) as u32;
            *image.get_pixel(at(left, x, width), at(top, y, height))
        });
        let output = run(&planes(&tile, |_, v| v as f32 / 255.0), (side, side))?;
        let (big, plane) = (side * FACTOR, (side * side * FACTOR * FACTOR) as usize);
        let (inner_width, inner_height) = (w * FACTOR, h * FACTOR);
        let inner = RgbaImage::from_fn(inner_width, inner_height, |x, y| {
            let place = ((y + MARGIN * FACTOR) * big + x + MARGIN * FACTOR) as usize;
            let value = |c: usize| (output[plane * c + place].clamp(0.0, 1.0) * 255.0).round() as u8;
            Rgba([value(0), value(1), value(2), 255])
        });
        let inner = if scale == FACTOR { inner } else { imageops::resize(&inner, w * scale, h * scale, imageops::FilterType::CatmullRom) };
        for (x, y, pixel) in inner.enumerate_pixels() {
            let target = result.get_pixel_mut(left * scale + x, top * scale + y);
            *target = Rgba([pixel[0], pixel[1], pixel[2], target[3]]);
        }
        progress((index + 1) as f64 / (columns * rows) as f64 * 0.95);
    }
    Ok(result)
}

// ---------------------------------------------------------------- xoá vật thể

/// Một nét tô hoặc một khung. Toạ độ tính theo phần của chiều ngang và chiều dọc ảnh, từ 0 tới 1.
#[derive(Clone, Debug, PartialEq)]
pub enum Stroke {
    /// Bán kính tính theo phần của chiều ngang.
    Brush { radius: f32, points: Vec<(f32, f32)> },
    Box { from: (f32, f32), to: (f32, f32) },
}

impl std::fmt::Display for Stroke {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Stroke::Brush { radius, points } => {
                write!(f, "brush {radius:.5}")?;
                points.iter().try_for_each(|(x, y)| write!(f, " {x:.5},{y:.5}"))
            }
            Stroke::Box { from, to } => write!(f, "box {:.5},{:.5} {:.5},{:.5}", from.0, from.1, to.0, to.1),
        }
    }
}

/// Mỗi dòng một nét: `brush <bán kính> x,y x,y...` hoặc `box x,y x,y`.
pub fn parse_mask(text: &str) -> Result<Vec<Stroke>> {
    let point = |word: &str| -> Option<(f32, f32)> {
        let (x, y) = word.split_once(',')?;
        Some((x.trim().parse().ok().filter(|v: &f32| v.is_finite())?, y.trim().parse().ok().filter(|v: &f32| v.is_finite())?))
    };
    let parse = |line: &str| -> Option<Stroke> {
        let mut words = line.split_whitespace();
        match words.next()? {
            "brush" => {
                let radius = words.next()?.parse().ok().filter(|r| *r > 0.0 && *r <= 1.0)?;
                let points = words.map(point).collect::<Option<Vec<_>>>().filter(|p| !p.is_empty())?;
                Some(Stroke::Brush { radius, points })
            }
            "box" => {
                let (from, to) = (point(words.next()?)?, point(words.next()?)?);
                Some(Stroke::Box { from, to })
            }
            _ => None,
        }
    };
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    lines.map(|l| parse(l).with_context(|| format!("{} \"{l}\" (brush 0.05 0.3,0.4 0.5,0.4 | box 0.1,0.1 0.3,0.2)", tr("Invalid mask", "Vùng xoá không hợp lệ")))).collect()
}

/// Vẽ các nét thành ảnh trắng trên nền đen.
pub fn draw_mask(strokes: &[Stroke], width: u32, height: u32) -> GrayImage {
    let mut mask = GrayImage::new(width, height);
    let (w, h) = (width as f32, height as f32);
    let mut fill = |left: f32, top: f32, right: f32, bottom: f32, inside: &dyn Fn(f32, f32) -> bool| {
        for y in top.max(0.0) as u32..(bottom.ceil().max(0.0) as u32).min(height) {
            for x in left.max(0.0) as u32..(right.ceil().max(0.0) as u32).min(width) {
                if inside(x as f32 + 0.5, y as f32 + 0.5) {
                    mask.put_pixel(x, y, Luma([255]));
                }
            }
        }
    };
    for stroke in strokes {
        match stroke {
            Stroke::Box { from, to } => {
                let (x, y) = ((from.0.min(to.0) * w, from.0.max(to.0) * w), (from.1.min(to.1) * h, from.1.max(to.1) * h));
                fill(x.0, y.0, x.1, y.1, &|_, _| true);
            }
            Stroke::Brush { radius, points } => {
                let radius = (radius * w).max(1.0);
                let ends = points.iter().zip(points.iter().skip(1).chain(points.last()));
                for (a, b) in ends {
                    let (a, b) = ((a.0 * w, a.1 * h), (b.0 * w, b.1 * h));
                    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                    let length = dx * dx + dy * dy;
                    fill(a.0.min(b.0) - radius, a.1.min(b.1) - radius, a.0.max(b.0) + radius, a.1.max(b.1) + radius, &|x, y| {
                        let t = if length == 0.0 { 0.0 } else { (((x - a.0) * dx + (y - a.1) * dy) / length).clamp(0.0, 1.0) };
                        let (ex, ey) = (x - a.0 - dx * t, y - a.1 - dy * t);
                        ex * ex + ey * ey <= radius * radius
                    });
                }
            }
        }
    }
    mask
}

/// Khung của từng vùng tô rời nhau, tìm trên bản thu nhỏ. Vùng gần nhau được gộp lại.
fn regions(mask: &GrayImage) -> Vec<[u32; 4]> {
    let cell = (mask.width().max(mask.height()) / 200).max(1);
    let (w, h) = (mask.width().div_ceil(cell), mask.height().div_ceil(cell));
    let mut marked = vec![false; (w * h) as usize];
    for (x, y, _) in mask.enumerate_pixels().filter(|(.., p)| p[0] > 0) {
        marked[(y / cell * w + x / cell) as usize] = true;
    }
    let mut found = Vec::new();
    for start in 0..marked.len() {
        if !std::mem::take(&mut marked[start]) {
            continue;
        }
        let mut waiting = vec![start];
        let mut area = [u32::MAX, u32::MAX, 0, 0];
        while let Some(index) = waiting.pop() {
            let (x, y) = (index as u32 % w, index as u32 / w);
            area = [area[0].min(x * cell), area[1].min(y * cell), area[2].max(((x + 1) * cell).min(mask.width())), area[3].max(((y + 1) * cell).min(mask.height()))];
            for ny in y.saturating_sub(4)..(y + 5).min(h) {
                for nx in x.saturating_sub(4)..(x + 5).min(w) {
                    if std::mem::take(&mut marked[(ny * w + nx) as usize]) {
                        waiting.push((ny * w + nx) as usize);
                    }
                }
            }
        }
        found.push(area);
    }
    found
}

fn erase_file(file: &Path, model: &mut Model, strokes: &[Stroke], control: &Control, progress: &dyn Fn(f64)) -> Result<Report> {
    let mut picture = picture::decode(file)?;
    let opaque = !picture.image.color().has_alpha();
    let mut image = picture.image.to_rgba8();
    let mask = draw_mask(strokes, image.width(), image.height());
    ensure!(mask.pixels().any(|p| p[0] > 0), tr("Paint over what to erase first.", "Hãy tô lên thứ cần xoá trước."));
    let side = model.input_shape(0).get(2).copied().filter(|v| *v > 0).unwrap_or(512) as u32;
    let mut fill = |picture: &[f32], hole: &[f32]| {
        let side = side as i64;
        Ok(model.run(&[(&[1, 3, side, side], picture), (&[1, 1, side, side], hole)])?.1)
    };
    let areas = regions(&mask);
    for (index, area) in areas.iter().enumerate() {
        control.check()?;
        erase(&mut image, &mask, *area, side, &mut fill)?;
        progress((index + 1) as f64 / areas.len() as f64 * 0.95);
    }
    let image = if opaque { DynamicImage::from(image).into_rgb8().into() } else { image.into() };
    save(&mut picture, image, file, "_erased", picture::writable(file))
}

/// Vẽ bù một vùng: lấy vùng ấy cùng cảnh xung quanh, thu về cỡ của mô hình, rồi chỉ chép phần đã tô trở lại.
fn erase(image: &mut RgbaImage, mask: &GrayImage, area: [u32; 4], side: u32, run: &mut dyn FnMut(&[f32], &[f32]) -> Result<Vec<f32>>) -> Result<()> {
    let (width, height) = image.dimensions();
    let (w, h) = (area[2] - area[0], area[3] - area[1]);
    let wanted = ((w.max(h) as f32 * 2.2) as u32).max(side);
    let place = |from: u32, to: u32, limit: u32| {
        let size = wanted.min(limit);
        ((from + to) / 2).saturating_sub(size / 2).min(limit - size)
    };
    let (left, top, cw, ch) = (place(area[0], area[2], width), place(area[1], area[3], height), wanted.min(width), wanted.min(height));
    let part = effects::crop(image, left, top, cw, ch);
    // Tô rộng thêm một chút: viền và bóng của vật thể hay còn sót ngay ngoài nét tô.
    let grow = (w.max(h) as f32 * 0.03).clamp(3.0, 24.0) as i64;
    let raw = imageops::crop_imm(mask, left, top, cw, ch).to_image();
    let hole = dilate(&raw, grow);
    let small = effects::resize(&part, side, side);
    let small_hole = imageops::resize(&hole, side, side, imageops::FilterType::Triangle);
    let hole_input: Vec<f32> = small_hole.pixels().map(|p| if p[0] > 0 { 1.0 } else { 0.0 }).collect();
    let output = run(&planes(&small, |_, v| v as f32 / 255.0), &hole_input)?;
    let plane = (side * side) as usize;
    ensure!(output.len() == plane * 3, "unexpected output size {}", output.len());
    // Bản mô hình này trả 0..255; bản khác trả 0..1.
    let scale = if output.iter().copied().fold(0.0f32, f32::max) > 2.0 { 1.0 } else { 255.0 };
    let filled = RgbaImage::from_fn(side, side, |x, y| {
        let value = |c: usize| (output[plane * c + (y * side + x) as usize] * scale).round().clamp(0.0, 255.0) as u8;
        Rgba([value(0), value(1), value(2), 255])
    });
    let filled = effects::resize(&filled, cw, ch);
    let soft = imageops::blur(&hole, (grow as f32 / 2.0).max(1.0));
    for (x, y, new) in filled.enumerate_pixels() {
        // Trong nét tô thì thay hẳn, ngoài nét tô thì mờ dần.
        let amount = if raw.get_pixel(x, y)[0] > 0 { 255 } else { soft.get_pixel(x, y)[0] } as f32 / 255.0;
        if amount > 0.0 {
            let old = image.get_pixel_mut(left + x, top + y);
            for c in 0..3 {
                old[c] = (old[c] as f32 * (1.0 - amount) + new[c] as f32 * amount).round() as u8;
            }
        }
    }
    Ok(())
}

fn dilate(mask: &GrayImage, radius: i64) -> GrayImage {
    // Nới theo chiều ngang rồi chiều dọc: thành hình vuông, đủ tốt cho việc này và rất nhanh.
    let (width, height) = mask.dimensions();
    let pass = |source: &GrayImage, horizontal: bool| {
        let mut result = GrayImage::new(width, height);
        let (lines, length) = if horizontal { (height, width) } else { (width, height) };
        for line in 0..lines {
            let at = |i: u32| if horizontal { (i, line) } else { (line, i) };
            let mut last = i64::MIN / 2;
            for forward in [true, false] {
                if !forward {
                    last = i64::MAX / 2;
                }
                for step in 0..length {
                    let i = if forward { step } else { length - 1 - step };
                    let (x, y) = at(i);
                    if source.get_pixel(x, y)[0] > 0 {
                        last = i as i64;
                    }
                    if (i as i64 - last).abs() <= radius {
                        result.put_pixel(x, y, Luma([255]));
                    }
                }
            }
        }
        result
    };
    pass(&pass(mask, true), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_join_without_seams() {
        // "Mô hình" giả phóng 4 lần bằng cách lặp điểm ảnh: kết quả phải khớp với phóng cả ảnh một lượt.
        let image = RgbaImage::from_fn(300, 251, |x, y| Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, if x < 10 { 0 } else { 255 }]));
        let run = &mut |tile: &[f32], (w, h): (u32, u32)| {
            let mut output = Vec::new();
            for c in 0..3 {
                for y in 0..h * 4 {
                    for x in 0..w * 4 {
                        output.push(tile[(c * w * h + y / 4 * w + x / 4) as usize]);
                    }
                }
            }
            Ok(output)
        };
        for fixed in [None, Some(64)] {
            let result = upscale(&image, 4, fixed, &Control::default(), &|_| (), run).unwrap();
            assert_eq!(result.dimensions(), (1200, 1004));
            for (x, y, p) in result.enumerate_pixels() {
                assert_eq!(p.0[..3], image.get_pixel(x / 4, y / 4).0[..3], "{x} {y}");
            }
            assert_eq!((result.get_pixel(5, 5)[3], result.get_pixel(600, 5)[3]), (0, 255));
        }
        assert_eq!(upscale(&image, 2, None, &Control::default(), &|_| (), run).unwrap().dimensions(), (600, 502));
    }

    #[test]
    fn masks() {
        let strokes = parse_mask("brush 0.1 0.5,0.5 0.7,0.5\nbox 0,0 0.1,0.2\n").unwrap();
        assert_eq!(parse_mask(&strokes.iter().map(|s| s.to_string()).collect::<Vec<_>>().join("\n")).unwrap(), strokes);
        for bad in ["brush", "brush 0 1,1", "brush 0.1", "box 1,1", "x", "brush 0.1 a,b", "box NaN,0 1,1"] {
            assert!(parse_mask(bad).is_err(), "{bad}");
        }
        let mask = draw_mask(&strokes, 200, 100);
        let on = |x, y| mask.get_pixel(x, y)[0] == 255;
        assert!(on(100, 50) && on(120, 50) && on(159, 50) && !on(162, 50) && on(120, 69) && !on(120, 72) && on(10, 10) && !on(21, 10));
        assert_eq!(regions(&mask).len(), 2);
        assert_eq!(regions(&mask)[0], [0, 0, 20, 20]);
    }

    #[test]
    fn only_the_painted_place_changes() {
        let original = RgbaImage::from_fn(900, 700, |x, y| Rgba([(x / 4) as u8, (y / 3) as u8, 90, 255]));
        let mask = draw_mask(&parse_mask("box 0.8,0.8 0.99,0.95").unwrap(), 900, 700);
        for bright in [1.0, 255.0] {
            let mut image = original.clone();
            let area = regions(&mask)[0];
            erase(&mut image, &mask, area, 512, &mut |picture, hole| {
                assert_eq!((picture.len(), hole.len()), (512 * 512 * 3, 512 * 512));
                assert!(hole.contains(&1.0) && hole.contains(&0.0));
                Ok(vec![bright; picture.len()])
            }).unwrap();
            assert_eq!(image.get_pixel(800, 600).0, [255, 255, 255, 255]);
            assert_eq!(image.get_pixel(600, 500), original.get_pixel(600, 500));
            assert_eq!(image.get_pixel(10, 10), original.get_pixel(10, 10));
        }
    }

    #[test]
    fn edges_lose_the_old_background() {
        // Vật thể đỏ trên nền xanh, viền nửa trong suốt: màu viền phải ngả về đỏ.
        let image = RgbaImage::from_fn(100, 100, |x, _| if x < 50 { Rgba([200, 0, 0, 255]) } else if x < 53 { Rgba([100, 0, 100, 255]) } else { Rgba([0, 0, 200, 255]) });
        let alpha = GrayImage::from_fn(100, 100, |x, _| Luma([if x < 50 { 255 } else if x < 53 { 128 } else { 0 }]));
        let result = cut_out(&image, &alpha);
        let edge = result.get_pixel(51, 50);
        assert!(edge[0] > 140 && edge[2] < 60 && edge[3] == 128, "{edge:?}");
        assert_eq!(result.get_pixel(10, 10).0, [200, 0, 0, 255]);
        assert_eq!(result.get_pixel(90, 10)[3], 0);
    }

    #[test]
    fn colours() {
        let mut values = Values::defaults(&fields("remove-background"));
        assert_eq!(background(&values).unwrap(), None);
        values.0.insert("background".into(), "color".into());
        assert_eq!(background(&values).unwrap(), Some(Rgba([0xed, 0x21, 0x25, 255])));
        values.0.insert("color".into(), "đỏ".into());
        assert!(background(&values).is_err());
    }
}
