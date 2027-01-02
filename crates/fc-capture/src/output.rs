//! Đưa ảnh ra ngoài: file, clipboard, máy in, email, Office và trình sửa ảnh khác.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_engine::image_io::{self, Picture};
use fc_engine::office::{self, OfficeApp};
use fc_engine::platform::{self, ComGuard};
use fc_model::{OutputType, Preset, keys, paths};
use image::{DynamicImage, ImageFormat, RgbaImage};

use crate::config::Config;

#[cfg(target_os = "macos")]
#[path = "output/mac.rs"]
mod system;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "output/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "output/win.rs"]
mod system;

pub use system::*;

/// Định dạng lưu được, theo phần mở rộng.
pub const FORMATS: [&str; 10] = ["png", "jpg", "webp", "bmp", "gif", "tiff", "tga", "avif", "ico", "pdf"];

/// Cạnh dài nhất của một trang PDF theo tỉ lệ bề ngang (khổ A4 đứng).
const PAGE_RATIO: f32 = std::f32::consts::SQRT_2;

pub fn save(image: &RgbaImage, path: &Path, quality: u8) -> Result<()> {
    let extension = paths::extension_of(path);
    // Bộ mã hoá không ghi đè, nên ghi ra file tạm cùng thư mục rồi mới thay thế.
    let temporary = path.with_file_name(format!(".fc-{}-{}.{extension}", std::process::id(), stamp()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let opaque = image.as_raw().chunks_exact(4).all(|p| p[3] == 255);
    let dynamic = if opaque { DynamicImage::from(DynamicImage::ImageRgba8(image.clone()).into_rgb8()) } else { image.clone().into() };
    let result = write(dynamic, &extension, &temporary, quality)
        .and_then(|_| std::fs::rename(&temporary, path).with_context(|| format!("cannot write {}", path.display())));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn stamp() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

fn write(image: DynamicImage, extension: &str, path: &Path, quality: u8) -> Result<()> {
    let output = match extension {
        "png" => OutputType::Png,
        "jpg" | "jpeg" => OutputType::Jpg,
        "webp" => OutputType::Webp,
        "gif" => OutputType::Gif,
        "ico" => OutputType::Ico,
        "avif" => OutputType::Avif,
        "bmp" => return Ok(DynamicImage::from(image_io::flatten(&image)).save_with_format(path, ImageFormat::Bmp)?),
        "tif" | "tiff" => return Ok(image.save_with_format(path, ImageFormat::Tiff)?),
        "tga" => return Ok(image.save_with_format(path, ImageFormat::Tga)?),
        "pdf" => return save_pdf(&[image.into_rgba8()], path),
        other => bail!("unsupported image format: {other}"),
    };
    let mut preset = Preset::new("capture", output);
    preset.set(keys::IMAGE_QUALITY, quality.to_string());
    let ffmpeg = fc_engine::ffmpeg::locate();
    image_io::encode(&Picture::new(image), &preset, path, ffmpeg.as_deref(), &|| false)
}

/// Mỗi ảnh một trang; ảnh cuộn quá dài được chia thành nhiều trang.
pub fn save_pdf(images: &[RgbaImage], path: &Path) -> Result<()> {
    let mut pages = Vec::new();
    for image in images {
        let limit = ((image.width() as f32 * PAGE_RATIO) as u32).max(1);
        if image.height() as f32 <= limit as f32 * 1.5 {
            pages.push(DynamicImage::from(image_io::flatten(&image.clone().into())));
            continue;
        }
        let mut top = 0;
        while top < image.height() {
            let height = limit.min(image.height() - top);
            pages.push(image_io::flatten(&crate::effects::crop(image, 0, top, image.width(), height).into()).into());
            top += height;
        }
    }
    fc_engine::pdf::write_images(&pages, path)
}

pub fn open(path: &Path) -> Result<RgbaImage> {
    let _com = ComGuard::multithreaded();
    let ffmpeg = fc_engine::ffmpeg::locate();
    let (picture, _) = image_io::decode(path, 1.0, ffmpeg.as_deref())?;
    Ok(picture.image.into_rgba8())
}

/// Ảnh động: trình chỉnh sửa chỉ mở khung đầu, lưu đè lên là mất cả đoạn phim.
pub fn is_animated(path: &Path) -> bool {
    use image::AnimationDecoder;
    let Ok(file) = std::fs::File::open(path).map(std::io::BufReader::new) else { return false };
    match paths::extension_of(path).as_str() {
        "gif" => image::codecs::gif::GifDecoder::new(file).is_ok_and(|d| d.into_frames().take(2).filter(Result::is_ok).count() > 1),
        "webp" => image::codecs::webp::WebPDecoder::new(file).is_ok_and(|d| d.has_animation()),
        "png" => image::codecs::png::PngDecoder::new(file).is_ok_and(|d| d.is_apng().unwrap_or(false)),
        _ => false,
    }
}

/// Tên file tự đặt theo mẫu; `(f)` là tiêu đề cửa sổ đã chụp.
pub fn automatic_path(folder: &Path, template: &str, title: &str, extension: &str) -> PathBuf {
    let clean: String = title
        .chars()
        .map(|c| if c < ' ' || "\\/:*?\"<>|".contains(c) { ' ' } else { c })
        .take(60)
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = clean.trim_matches(['.', ' ']);
    let title = if clean.is_empty() { "Screenshot" } else { clean };
    let template = if template.trim().is_empty() { "(f) (d:yyyy-MM-dd HH.mm.ss)" } else { template.trim() };
    // `(f)` lấy phần trước dấu chấm cuối, nên thêm đuôi giả để giữ nguyên tiêu đề có dấu chấm.
    #[cfg(windows)]
    let folder = PathBuf::from(folder.to_string_lossy().replace('/', "\\"));
    let input = folder.join(format!("{title}.x"));
    let template = if template.starts_with("(p") { template.to_owned() } else { format!("(p){template}") };
    let path = paths::expand_template(&template, &input, extension, 1, 1, &platform::template_context());
    let path = if paths::is_valid_path(&path) { path } else { folder.join(format!("{title}.{extension}")).to_string_lossy().into_owned() };
    PathBuf::from(paths::unique_path(&path, |p| Path::new(p).exists()))
}

/// Lưu vào thư mục đã cấu hình và trả về đường dẫn.
pub fn save_automatically(image: &RgbaImage, title: &str, config: &Config) -> Result<PathBuf> {
    let extension = if FORMATS.contains(&config.format.as_str()) { &config.format } else { "png" };
    let path = automatic_path(&config.picture_folder(), &config.template, title, extension);
    save(image, &path, config.quality)?;
    Ok(path)
}

pub fn png_bytes(image: &RgbaImage) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut data = Vec::new();
    PngEncoder::new_with_quality(Cursor::new(&mut data), CompressionType::Fast, FilterType::Sub).write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(data)
}

/// File PNG tạm có tên không dấu, để đưa cho chương trình khác.
pub fn temporary_png(image: &RgbaImage) -> Result<PathBuf> {
    let folder = std::env::temp_dir().join("FileConverter");
    std::fs::create_dir_all(&folder)?;
    clean_temporary(&folder);
    let path = folder.join(format!("capture-{}.png", stamp()));
    std::fs::write(&path, png_bytes(image)?)?;
    Ok(path)
}

/// Xoá ảnh do `temporary_png` tạo. Đường dẫn đến từ dòng lệnh, nên file khác thì không đụng tới.
pub fn remove_temporary(path: &Path) {
    let ours = path.parent() == Some(&std::env::temp_dir().join("FileConverter"));
    if ours && path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("capture-")) {
        let _ = std::fs::remove_file(path);
    }
}

/// Dọn ảnh tạm đã cũ hơn hai ngày.
fn clean_temporary(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 2 * 86400));
        if old && name.starts_with("capture-") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub fn send_to_office(image: &RgbaImage, app: OfficeApp) -> Result<()> {
    let path = temporary_png(image)?;
    std::thread::spawn(move || {
        let _com = ComGuard::apartment();
        office::insert_picture(app, &path)
    })
    .join()
    .unwrap_or_else(|_| bail!("Office stopped unexpectedly"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_our_temporary_pictures_are_removed() {
        let other = std::env::temp_dir().join(format!("capture-{}.png", std::process::id()));
        std::fs::write(&other, "x").unwrap();
        super::remove_temporary(&other);
        assert!(other.exists());
        std::fs::remove_file(&other).unwrap();
        let ours = super::temporary_png(&image::RgbaImage::new(2, 2)).unwrap();
        super::remove_temporary(&ours);
        assert!(!ours.exists());
    }

    use super::*;

    fn picture() -> RgbaImage {
        RgbaImage::from_fn(40, 30, |x, y| image::Rgba([x as u8 * 6, y as u8 * 8, 90, if x < 20 { 255 } else { 120 }]))
    }

    #[test]
    fn every_format_can_be_read_back() {
        let folder = tempfile::tempdir().unwrap();
        let has_ffmpeg = fc_engine::ffmpeg::locate().is_some();
        for format in FORMATS {
            if format == "avif" && !has_ffmpeg {
                continue;
            }
            let path = folder.path().join(format!("ảnh.{format}"));
            for _ in 0..2 {
                save(&picture(), &path, 90).unwrap_or_else(|e| panic!("{format}: {e:#}"));
            }
            if format != "pdf" {
                let size = open(&path).unwrap_or_else(|e| panic!("{format}: {e:#}")).dimensions();
                assert!(size == (40, 30) || format == "ico", "{format} {size:?}");
            }
        }
        let leftovers = std::fs::read_dir(folder.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".fc-")).count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn long_images_become_several_pages() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.pdf");
        save_pdf(&[RgbaImage::from_pixel(100, 1000, image::Rgba([5, 5, 5, 255])), picture()], &path).unwrap();
        let _com = ComGuard::multithreaded();
        assert_eq!(fc_engine::pdf::Document::open(&path).unwrap().page_count().unwrap(), 9);
    }

    #[cfg(not(windows))]
    #[test]
    fn automatic_names() {
        let folder = Path::new("/tmp/Ảnh");
        let name = |title: &str, template: &str| automatic_path(folder, template, title, "png").to_string_lossy().into_owned();
        assert_eq!(name("a/b: c.txt - Notepad", "(f)"), "/tmp/Ảnh/a b c.txt - Notepad.png");
        assert_eq!(name("", "x (f)"), "/tmp/Ảnh/x Screenshot.png");
        assert!(name("..", "").starts_with("/tmp/Ảnh/Screenshot 2"));
    }

    #[cfg(windows)]
    #[test]
    fn automatic_names() {
        let folder = Path::new(r"C:\Ảnh");
        let name = |title: &str, template: &str| automatic_path(folder, template, title, "png").to_string_lossy().into_owned();
        assert_eq!(name("a/b: c.txt - Notepad", "(f)"), r"C:\Ảnh\a b c.txt - Notepad.png");
        assert_eq!(name("", "x (f)"), r"C:\Ảnh\x Screenshot.png");
        assert!(name("..", "").starts_with(r"C:\Ảnh\Screenshot 2"));
        assert_eq!(name("t", "a|b"), r"C:\Ảnh\t.png");
    }
}
