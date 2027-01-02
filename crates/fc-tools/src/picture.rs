//! Công cụ ảnh.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_capture::{effects, ocr, output as capture_output, tr};
use fc_engine::image_io::{self, Picture};
use fc_engine::platform::ComGuard;
use fc_model::paths::extension_of;
use fc_model::{OutputType, Preset, keys};
use image::{DynamicImage, GenericImageView, RgbaImage, imageops};

use crate::output::{self, Draft, beside, readable_size, size_of};
use crate::reading;
use crate::{Control, Field, Input, Report, Values, metadata};

pub const PICTURES: &[&str] = &["png", "jpg", "jpeg", "webp", "svg", "bmp", "heic", "tif", "tiff"];

pub fn fields(id: &str, files: &[PathBuf]) -> Vec<Field> {
    match id {
        "crop-ratio" => vec![
            Field::choice(
                "ratio",
                tr("Frame", "Khung"),
                &[
                    ("1:1", "1:1"),
                    ("4:5", "4:5"),
                    ("9:16", "9:16"),
                    ("16:9", "16:9"),
                    ("3:4", "3:4"),
                    ("4:3", "4:3"),
                    ("2:3", "2:3"),
                    ("3:2", "3:2"),
                    ("custom", tr("Other", "Khác")),
                ],
                "1:1",
            ),
            Field::new("custom", tr("Other ratio", "Tỉ lệ khác"), Input::Text("1200:628"), "1200:628").when("ratio", &["custom"]),
            Field::choice(
                "mode",
                tr("How", "Cách làm"),
                &[
                    ("crop", tr("Crop", "Cắt bớt")),
                    ("blur", tr("Keep all, blurred bars", "Giữ đủ ảnh, nền mờ")),
                    ("white", tr("Keep all, white bars", "Giữ đủ ảnh, nền trắng")),
                ],
                "crop",
            ),
            Field::number("position", tr("Part to keep (0 = left/top, 100 = right/bottom)", "Phần giữ lại (0 = trái/trên, 100 = phải/dưới)"), (0.0, 100.0, 1.0), "%", 50.0)
                .when("mode", &["crop"]),
            Field::number("width", tr("Width in pixels (0 = keep)", "Chiều ngang, điểm ảnh (0 = giữ nguyên)"), (0.0, 20000.0, 10.0), "px", 0.0),
        ],
        "add-logo" => vec![
            Field::new("logo", tr("Logo picture", "Ảnh logo"), Input::File(PICTURES), ""),
            Field::new("position", tr("Position", "Vị trí"), Input::Grid, 8),
            Field::number("size", tr("Width, % of the picture", "Bề ngang, % so với ảnh"), (1.0, 100.0, 1.0), "%", 18.0),
            Field::number("margin", tr("Distance from the edge", "Cách mép"), (0.0, 30.0, 0.5), "%", 3.0),
            Field::number("opacity", tr("Opacity", "Độ đậm"), (5.0, 100.0, 5.0), "%", 100.0),
        ],
        "compress-image" => vec![
            Field::number("size", tr("At most", "Tối đa"), (5.0, 100_000.0, 10.0), "KB", 200.0),
            Field::choice(
                "format",
                tr("Format", "Định dạng"),
                &[("jpg", "JPEG"), ("webp", "WebP"), ("keep", tr("Same as the original", "Như ảnh gốc"))],
                "jpg",
            ),
            Field::switch("shrink", tr("Reduce the dimensions if needed", "Thu nhỏ kích thước ảnh nếu cần"), true),
        ],
        "ocr" => {
            let languages = ocr::languages();
            let mut options: Vec<(String, String)> = reading::Script::offered().map(|s| (s.id.to_owned(), format!("{} ({})", s.language.name(), tr("extra component", "thành phần tải thêm")))).collect();
            options.push((String::new(), if cfg!(windows) { tr("Windows language", "Theo Windows") } else { tr("Automatic", "Tự động") }.to_owned()));
            options.extend(languages.iter().map(|l| (l.clone(), ocr::language_name(l))));
            let usual = reading::usual(&languages);
            let mut fields = vec![Field::new("language", tr("Language of the text", "Ngôn ngữ của chữ"), Input::Choice(options), usual)];
            if files.iter().any(|f| extension_of(f) == "pdf") {
                fields.push(Field::switch("searchable", tr("Also write a searchable PDF", "Ghi thêm PDF tìm và bôi được chữ"), true));
            }
            fields.push(Field::switch("save", tr("Also save the text in a .txt file", "Lưu thêm file .txt"), false));
            fields
        }
        _ => vec![Field::choice(
            "target",
            tr("Result", "Kết quả"),
            &[
                ("copy", tr("New file next to the original", "File mới cạnh file gốc")),
                ("replace", tr("Replace the original (kept in the Recycle Bin)", "Thay file gốc (bản cũ vào Thùng rác)")),
            ],
            "copy",
        )],
    }
}

pub fn run(id: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    if id == "ocr" {
        return recognize(files, values, control);
    }
    // Đọc logo một lần cho mọi ảnh, và báo lỗi trước khi làm.
    let logo = if id == "add-logo" { Some(open_logo(values)?) } else { None };
    if id == "crop-ratio" {
        ratio(values)?;
    }
    let results = output::each(files, control, |file| match id {
        "crop-ratio" => transform(file, "_crop", |image| crop(image, values)),
        "add-logo" => transform(file, "_logo", |image| Ok(place_logo(image, logo.as_ref().expect("đã đọc"), values))),
        "compress-image" => compress(file, values, control),
        _ => strip(file, values),
    })?;
    Ok(Report::collect(files, results))
}

/// Ảnh sau khi áp dụng, để xem trước trong cửa sổ.
pub fn preview(id: &str, image: &RgbaImage, values: &Values) -> Option<RgbaImage> {
    match id {
        "crop-ratio" => {
            let mut values = values.clone();
            values.0.insert("width".into(), "0".into());
            crop(image, &values).ok()
        }
        "add-logo" => Some(place_logo(image, &open_logo(values).ok()?, values)),
        "burn-subtitles" => crate::captions::preview(image, values),
        _ => None,
    }
}

pub fn decode(path: &Path) -> Result<Picture> {
    let ffmpeg = fc_engine::ffmpeg::locate();
    Ok(image_io::decode(path, 1.0, ffmpeg.as_deref())?.0)
}

/// Ghi ảnh, giữ hồ sơ màu và EXIF khi định dạng cho phép.
pub fn save(picture: &Picture, path: &Path, quality: u8) -> Result<()> {
    let output = match extension_of(path).as_str() {
        "png" => OutputType::Png,
        "jpg" | "jpeg" | "jfif" => OutputType::Jpg,
        "webp" => OutputType::Webp,
        _ => return capture_output::save(&picture.image.to_rgba8(), path, quality),
    };
    let mut preset = Preset::new("tools", output);
    preset.set(keys::IMAGE_QUALITY, quality.to_string());
    image_io::encode(picture, &preset, path, None, &|| false)
}

/// Phần mở rộng ghi được gần nhất với file nguồn.
pub fn writable(path: &Path) -> &'static str {
    match extension_of(path).as_str() {
        "png" | "svg" | "psd" => "png",
        "webp" => "webp",
        "bmp" => "bmp",
        "tif" | "tiff" => "tiff",
        "tga" => "tga",
        _ => "jpg",
    }
}

fn transform(file: &Path, suffix: &str, apply: impl Fn(&RgbaImage) -> Result<RgbaImage>) -> Result<Report> {
    let mut picture = decode(file)?;
    let opaque = !picture.image.color().has_alpha();
    let image = apply(&picture.image.to_rgba8())?;
    picture.image = if opaque { DynamicImage::from(DynamicImage::from(image).into_rgb8()) } else { image.into() };
    let draft = Draft::new(beside(file, suffix, writable(file)));
    save(&picture, &draft.temporary, 92)?;
    Ok(Report { files: vec![draft.keep()?], ..Report::default() })
}

fn ratio(values: &Values) -> Result<f64> {
    let text = if values.is("ratio", "custom") { values.text("custom") } else { values.text("ratio") };
    let mut parts = text.split([':', 'x', '/']).map(|p| p.trim().parse::<f64>().ok().filter(|v| *v > 0.0));
    match (parts.next().flatten(), parts.next().flatten(), parts.next()) {
        (Some(width), Some(height), None) if (0.05..=20.0).contains(&(width / height)) => Ok(width / height),
        _ => bail!("{} \"{text}\"", tr("Invalid ratio", "Tỉ lệ không hợp lệ")),
    }
}

pub fn crop(image: &RgbaImage, values: &Values) -> Result<RgbaImage> {
    let ratio = ratio(values)?;
    let (width, height) = (image.width() as f64, image.height() as f64);
    let wide = width / height > ratio;
    let result = if values.is("mode", "crop") {
        let (w, h) = if wide { ((height * ratio).round().max(1.0), height) } else { (width, (width / ratio).round().max(1.0)) };
        let place = |room: f64| (room * values.number("position") / 100.0).round() as u32;
        effects::crop(image, place(width - w), place(height - h), w as u32, h as u32)
    } else {
        let (w, h) = if wide { (width, (width / ratio).round().max(1.0)) } else { ((height * ratio).round().max(1.0), height) };
        if w * h > 400e6 {
            bail!(tr("The result would be too large.", "Ảnh ra sẽ quá lớn."));
        }
        let (w, h) = (w as u32, h as u32);
        let mut canvas = if values.is("mode", "white") {
            RgbaImage::from_pixel(w, h, image::Rgba([255; 4]))
        } else {
            // Làm mờ trên bản nhỏ rồi phóng to: vừa nhanh vừa mịn.
            let shrink = (w.max(h) as f64 / 240.0).max(1.0);
            let (sw, sh) = (((w as f64 / shrink) as u32).max(1), ((h as f64 / shrink) as u32).max(1));
            let cover = (sw as f64 / width).max(sh as f64 / height);
            let (cw, ch) = (((width * cover).ceil() as u32).max(sw), ((height * cover).ceil() as u32).max(sh));
            let small = effects::resize(image, cw, ch);
            let small = effects::crop(&small, (cw - sw) / 2, (ch - sh) / 2, sw, sh);
            let mut blurred = effects::blur(&small, 9.0);
            blurred.pixels_mut().for_each(|p| *p = image::Rgba([(p[0] as f32 * 0.8) as u8, (p[1] as f32 * 0.8) as u8, (p[2] as f32 * 0.8) as u8, 255]));
            effects::resize(&blurred, w, h)
        };
        imageops::overlay(&mut canvas, image, (w as i64 - image.width() as i64) / 2, (h as i64 - image.height() as i64) / 2);
        canvas
    };
    let target = values.number("width") as u32;
    if target == 0 || target == result.width() {
        return Ok(result);
    }
    let height = (target as f64 / ratio).round().max(1.0) as u32;
    Ok(effects::resize(&result, target, height))
}

fn open_logo(values: &Values) -> Result<RgbaImage> {
    let path = values.path("logo").context(tr("Choose the logo picture first.", "Hãy chọn ảnh logo trước."))?;
    let _com = ComGuard::multithreaded();
    // Logo vector được vẽ lớn để không vỡ khi đặt lên ảnh to.
    let scale = if extension_of(&path) == "svg" {
        let small = decode(&path)?.image.dimensions();
        (2400.0 / small.0.max(small.1) as f32).max(1.0)
    } else {
        1.0
    };
    let picture = image_io::decode(&path, scale, fc_engine::ffmpeg::locate().as_deref()).with_context(|| format!("{} {}", tr("Cannot open", "Không mở được"), path.display()))?;
    Ok(picture.0.image.into_rgba8())
}

pub fn place_logo(image: &RgbaImage, logo: &RgbaImage, values: &Values) -> RgbaImage {
    let (width, height) = (image.width() as f64, image.height() as f64);
    let margin = width.min(height) * values.number("margin") / 100.0;
    let wanted = width * values.number("size") / 100.0;
    // Logo không bao giờ tràn ra ngoài ảnh.
    let scale = (wanted / logo.width() as f64).min((width - margin * 2.0) / logo.width() as f64).min((height - margin * 2.0) / logo.height() as f64).max(0.0);
    let (w, h) = (((logo.width() as f64 * scale) as u32).max(1), ((logo.height() as f64 * scale) as u32).max(1));
    let mut logo = effects::resize(logo, w, h);
    let opacity = (values.number("opacity") / 100.0).clamp(0.0, 1.0);
    logo.pixels_mut().for_each(|p| p[3] = (p[3] as f64 * opacity).round() as u8);
    let position = values.number("position") as usize;
    let place = |index: usize, room: f64, size: u32| match index {
        0 => margin,
        1 => (room - size as f64) / 2.0,
        _ => room - size as f64 - margin,
    };
    let mut result = image.clone();
    imageops::overlay(&mut result, &logo, place(position % 3, width, w).round() as i64, place(position / 3, height, h).round() as i64);
    result
}

fn compress(file: &Path, values: &Values, control: &Control) -> Result<Report> {
    let limit = (values.number("size") * 1024.0) as u64;
    let before = size_of(file);
    let extension = match values.text("format") {
        "keep" => writable(file),
        other => if other == "webp" { "webp" } else { "jpg" },
    };
    let same = extension == extension_of(file) || (extension == "jpg" && extension_of(file) == "jpeg");
    if same && before <= limit {
        return Ok(Report { notes: vec![format!("{}: {} ({})", output::name(file), tr("already small enough", "đã đủ nhỏ"), readable_size(before))], ..Report::default() });
    }
    let mut picture = decode(file)?;
    picture.exif = None;
    if picture.icc.as_ref().is_some_and(|icc| icc.len() as u64 > limit / 4) {
        picture.icc = None;
    }
    if extension == "jpg" {
        picture.image = image_io::flatten(&picture.image).into();
    }
    let draft = Draft::new(beside(file, &format!("_{}KB", values.number("size")), extension));
    let write = |picture: &Picture, quality: u8| -> Result<u64> {
        control.check()?;
        let _ = std::fs::remove_file(&draft.temporary);
        save(picture, &draft.temporary, quality)?;
        Ok(size_of(&draft.temporary))
    };
    let lossy = matches!(extension, "jpg" | "webp");
    let original = picture.image.clone();
    let shrink = values.on("shrink");
    let resized = |scale: f64| -> Result<DynamicImage> {
        let (width, height) = ((original.width() as f64 * scale) as u32, (original.height() as f64 * scale) as u32);
        if width < 16 || height < 16 {
            bail!(tr("This size is too small for the picture.", "Dung lượng này quá nhỏ cho ảnh."));
        }
        let small = effects::resize(&original.to_rgba8(), width, height);
        Ok(if original.color().has_alpha() { small.into() } else { DynamicImage::from(small).into_rgb8().into() })
    };
    let (mut scale, mut above) = (1.0f64, 1.0f64);
    let done = loop {
        if lossy {
            // Dưới mức này ảnh vỡ khối rõ; thu nhỏ kích thước cho đẹp hơn.
            let lowest = if shrink { 45 } else { 5 };
            let (mut low, mut high, mut best) = (lowest, 95u8, None);
            while low <= high {
                let middle = (low + high) / 2;
                if write(&picture, middle)? <= limit {
                    best = Some(middle);
                    low = middle + 1;
                } else {
                    high = middle - 1;
                }
            }
            if let Some(best) = best {
                break write(&picture, best)?;
            }
        } else if write(&picture, 100)? <= limit {
            // Ảnh không mất nét chỉ có một núm chỉnh là kích thước: dò lại vài bước cho khỏi thu nhỏ quá tay.
            for _ in 0..4 {
                if above - scale < 0.02 {
                    break;
                }
                let middle = (above + scale) / 2.0;
                let larger = Picture { image: resized(middle)?, icc: picture.icc.clone(), exif: None, sampling: picture.sampling };
                if write(&larger, 100)? <= limit {
                    (picture, scale) = (larger, middle);
                } else {
                    above = middle;
                }
            }
            break write(&picture, 100)?;
        }
        let size = write(&picture, 45)?;
        if !shrink {
            bail!("{} {}", tr("Cannot get below", "Không xuống được dưới"), readable_size(size));
        }
        // Số byte gần như tỉ lệ với số điểm ảnh.
        above = scale;
        scale *= (limit as f64 / size as f64).sqrt().clamp(0.3, 0.93);
        picture.image = resized(scale)?;
    };
    if before <= limit && done >= before {
        // Đổi định dạng mà lại to hơn thì giữ file gốc.
        return Ok(Report { notes: vec![format!("{}: {} ({})", output::name(file), tr("already small enough", "đã đủ nhỏ"), readable_size(before))], ..Report::default() });
    }
    let (width, height) = picture.image.dimensions();
    let path = draft.keep()?;
    let note = format!("{}: {} → {}, {width}x{height}", output::name(&path), readable_size(before), readable_size(done));
    Ok(Report { files: vec![path], notes: vec![note], ..Report::default() })
}

fn strip(file: &Path, values: &Values) -> Result<Report> {
    let cleaned = metadata::strip(&std::fs::read(file)?)?;
    if cleaned.removed.is_empty() {
        return Ok(Report { notes: vec![format!("{}: {}", output::name(file), tr("nothing to remove", "không có gì để xoá"))], ..Report::default() });
    }
    let draft = Draft::new(beside(file, "_clean", &extension_of(file)));
    std::fs::write(&draft.temporary, &cleaned.bytes)?;
    let path = if values.is("target", "replace") { draft.replace(file)? } else { draft.keep()? };
    let note = format!("{}: {} {}", output::name(&path), tr("removed", "đã xoá"), cleaned.removed.join(", "));
    Ok(Report { files: vec![path], notes: vec![note], ..Report::default() })
}

fn recognize(files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let _com = ComGuard::multithreaded();
    let language = values.text("language");
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        let share = (index as f64 / files.len() as f64, (index + 1) as f64 / files.len() as f64);
        results.push((|| {
            let mut report = Report::default();
            let text = if extension_of(file) == "pdf" {
                let (text, path) = crate::pdf::recognize(file, language, values.on("searchable"), share, control)?;
                report.files.extend(path);
                text
            } else {
                reading::text(&reading::Reader::new(language)?.lines(&decode(file)?.image.to_rgba8())?)
            };
            if text.trim().is_empty() {
                report.notes.push(format!("{}: {}", output::name(file), tr("no text was found", "không thấy chữ nào")));
            } else if values.on("save") {
                let draft = Draft::new(beside(file, "", "txt"));
                std::fs::write(&draft.temporary, format!("\u{feff}{}", text.replace('\n', "\r\n")))?;
                report.files.push(draft.keep()?);
            }
            report.text = if files.len() > 1 && !text.is_empty() { format!("== {} ==\n{text}", output::name(file)) } else { text };
            Ok(report)
        })());
        control.set_progress(share.1);
    }
    Ok(Report::collect(files, results))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(id: &str, pairs: &[(&str, &str)]) -> Values {
        let fields = fields(id, &[]);
        let mut values = Values::defaults(&fields);
        pairs.iter().for_each(|(k, v)| values.set(&fields, k, v).unwrap());
        values
    }

    fn sample(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| image::Rgba([(x * 255 / width) as u8, (y * 255 / height) as u8, ((x * 7 + y * 13) % 256) as u8, 255]))
    }

    #[test]
    fn crops() {
        let image = sample(400, 300);
        assert_eq!(crop(&image, &values("crop-ratio", &[])).unwrap().dimensions(), (300, 300));
        let right = crop(&image, &values("crop-ratio", &[("ratio", "9:16"), ("position", "100")])).unwrap();
        assert_eq!(right.dimensions(), (169, 300));
        assert_eq!(right.get_pixel(168, 5), image.get_pixel(399, 5));
        let blurred = crop(&image, &values("crop-ratio", &[("ratio", "9:16"), ("mode", "blur")])).unwrap();
        assert_eq!(blurred.dimensions(), (400, 711));
        assert_eq!(blurred.get_pixel(200, 355), image.get_pixel(200, 150));
        let sized = crop(&image, &values("crop-ratio", &[("ratio", "custom"), ("custom", "2:1"), ("width", "1000")])).unwrap();
        assert_eq!(sized.dimensions(), (1000, 500));
        assert!(crop(&image, &values("crop-ratio", &[("ratio", "custom"), ("custom", "0:1")])).is_err());
    }

    #[test]
    fn logo_stays_inside() {
        let (image, logo) = (sample(400, 100), RgbaImage::from_pixel(50, 200, image::Rgba([255, 0, 0, 255])));
        let result = place_logo(&image, &logo, &values("add-logo", &[("size", "100"), ("margin", "0"), ("position", "0")]));
        assert_eq!(result.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(result.get_pixel(24, 99).0, [255, 0, 0, 255]);
        assert_eq!(result.get_pixel(26, 50), image.get_pixel(26, 50));
    }

    #[test]
    fn a_small_picture_never_grows() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.png");
        RgbaImage::from_fn(64, 64, |x, _| image::Rgba([if x % 2 == 0 { 0 } else { 255 }, 0, 0, 255])).save(&file).unwrap();
        let report = run("compress-image", &[file], &values("compress-image", &[("size", "200"), ("format", "jpg")]), &Control::default()).unwrap();
        assert!(report.files.is_empty() && report.errors.is_empty() && report.notes.len() == 1, "{report:?}");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn exact_size() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ảnh.png");
        sample(1200, 900).save(&file).unwrap();
        for (format, size) in [("jpg", 60), ("webp", 40), ("keep", 30)] {
            let values = values("compress-image", &[("size", &size.to_string()), ("format", format)]);
            let report = run("compress-image", &[file.clone()], &values, &Control::default()).unwrap();
            assert_eq!(report.errors, [] as [String; 0]);
            let written = size_of(&report.files[0]);
            assert!(written <= size * 1024 && written > size * 1024 / 2, "{format} {written}");
        }
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 4);
    }
}
