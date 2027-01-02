//! Đọc, biến đổi và ghi ảnh ngay trong tiến trình, không cần ImageMagick.
//!
//! Thứ tự đọc: thư viện Rust, rồi bộ đọc của hệ điều hành (HEIC, RAW, AVIF...), rồi ffmpeg (PSD...).

use std::fs::File;
use std::io::{BufWriter, Cursor, Write};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use fast_image_resize::{ResizeOptions, Resizer};
use fc_model::{OutputType, Preset, keys};
use image::metadata::Orientation;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageEncoder, ImageReader, RgbImage};

use crate::error::JobError;
use crate::platform::{TemporaryFile, temporary_file};

pub struct Picture {
    pub image: DynamicImage,
    pub icc: Option<Vec<u8>>,
    pub exif: Option<Vec<u8>>,
    /// Kiểu lấy mẫu màu của JPEG nguồn, để ghi lại JPEG không làm giảm thêm độ nét màu.
    pub sampling: Option<(u8, u8)>,
}

impl Picture {
    pub fn new(image: DynamicImage) -> Self {
        Picture { image, icc: None, exif: None, sampling: None }
    }
}

/// Ảnh RAW của máy ảnh.
pub const RAW: &[&str] = &["3fr", "arw", "cr2", "cr3", "crw", "dcr", "dng", "erf", "iiq", "k25", "kdc", "mef", "mos", "mrw", "nef", "nrw", "orf", "pef", "raf", "rw2", "rwl", "sr2", "srf", "srw", "x3f"];

/// `scale` chỉ là gợi ý để ảnh vector được vẽ đúng kích thước cuối; trả về tỉ lệ còn phải áp dụng.
pub fn decode(path: &Path, scale: f32, ffmpeg: Option<&Path>) -> Result<(Picture, f32)> {
    let extension = fc_model::paths::extension_of(path);

    if extension == "svg" {
        return Ok((decode_svg(path, scale)?, 1.0));
    }

    if RAW.contains(&extension.as_str()) {
        // File RAW trông giống TIFF nên phải tránh bộ đọc TIFF (chỉ thấy ảnh thu nhỏ).
        let picture = system::decode(path, true, 0)
            .or_else(|error| embedded_preview(path, 640 * 480).ok_or(error))
            .context("cannot read the RAW image")?;
        return Ok((picture, scale));
    }

    // Windows đọc được AVIF nhưng bỏ mất kênh trong suốt. Chỉ ảnh có hộp "auxC" mới có thể có alpha.
    if let (Some(ffmpeg), true) = (ffmpeg, extension == "avif" && has_auxiliary_image(path)) {
        if let Ok(png) = crate::ffmpeg::decode_avif_with_alpha(ffmpeg, path) {
            return Ok((decode_bytes(png)?, scale));
        }
    }

    let native_error = match decode_native(path) {
        Ok(picture) => return Ok((picture, scale)),
        Err(error) => error,
    };
    let layout = if matches!(extension.as_str(), "heic" | "heif") { crate::heif::read_file(path).ok() } else { None };
    if let Ok(mut picture) = system::decode(path, false, 0) {
        // Hệ điều hành đã xoay ảnh cho đúng chiều, chỉ thiếu ngày chụp và thông tin máy ảnh.
        picture.exif = layout.and_then(|l| upright_exif(l.exif));
        return Ok((picture, scale));
    }
    if let (Some(ffmpeg), Some(layout)) = (ffmpeg, layout) {
        if let Ok(png) = crate::ffmpeg::decode_heic(ffmpeg, path, &layout) {
            let picture = decode_bytes(png)?;
            return Ok((Picture { icc: layout.icc.or(picture.icc), exif: upright_exif(layout.exif), ..picture }, scale));
        }
    }
    if let Some(ffmpeg) = ffmpeg {
        if let Ok(png) = crate::ffmpeg::decode_still(ffmpeg, path) {
            return Ok((decode_bytes(png)?, scale));
        }
    }
    Err(native_error)
}

/// Một khung của ảnh nhiều trang (TIFF...), nhờ bộ đọc của hệ điều hành.
pub fn decode_page(path: &Path, index: usize) -> Result<Picture> {
    system::decode(path, true, index)
}

/// EXIF của ảnh đã được xoay thẳng: bỏ thẻ hướng để không bị xoay hai lần.
fn upright_exif(exif: Option<Vec<u8>>) -> Option<Vec<u8>> {
    let mut exif = exif?;
    let _ = Orientation::remove_from_exif_chunk(&mut exif);
    Some(exif)
}

fn has_auxiliary_image(path: &Path) -> bool {
    use std::io::Read;
    let mut header = Vec::new();
    File::open(path)
        .and_then(|file| file.take(64 * 1024).read_to_end(&mut header))
        .is_ok_and(|_| header.windows(4).any(|w| w == b"auxC"))
}

fn decode_native(path: &Path) -> Result<Picture> {
    let reader = ImageReader::open(path)?;
    // Phần mở rộng có thể sai (vd. WebP lưu tên .jpg): ưu tiên nội dung file. TGA không có chữ ký nên giữ tên.
    let reader = reader.with_guessed_format()?;
    let is_jpeg = reader.format() == Some(image::ImageFormat::Jpeg);
    let mut picture = read_picture(reader)?;
    if is_jpeg {
        picture.sampling = jpeg_sampling(path);
    }
    Ok(picture)
}

fn jpeg_sampling(path: &Path) -> Option<(u8, u8)> {
    use std::io::Read;
    // EXIF và ảnh thu nhỏ nằm trước phần cần đọc, thường dưới 1 MB.
    let mut header = Vec::new();
    File::open(path).ok()?.take(1 << 20).read_to_end(&mut header).ok()?;
    crate::jpeg::parse_header(&header)?.sampling
}

pub fn decode_bytes(bytes: Vec<u8>) -> Result<Picture> {
    read_picture(ImageReader::new(Cursor::new(bytes)).with_guessed_format()?)
}

fn read_picture<R: std::io::BufRead + std::io::Seek>(mut reader: ImageReader<R>) -> Result<Picture> {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(4 << 30);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let icc = decoder.icc_profile().ok().flatten().filter(|p| !p.is_empty());
    let mut exif = decoder.exif_metadata().ok().flatten().filter(|e| !e.is_empty());
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)?;
    // Xoay điểm ảnh rồi xoá thẻ hướng, để không bị xoay hai lần.
    image.apply_orientation(orientation);
    if let Some(exif) = &mut exif {
        let _ = Orientation::remove_from_exif_chunk(exif);
    }
    Ok(Picture { image, icc, exif, sampling: None })
}

fn decode_svg(path: &Path, scale: f32) -> Result<Picture> {
    let (data, options) = open_svg(path)?;
    draw_svg(&data, &options, scale)
}

/// SVG đã giải nén và cách đọc nó: chỉ thấy được ảnh nằm trong chính file hoặc trong thư mục của file.
pub fn open_svg(path: &Path) -> Result<(Vec<u8>, resvg::usvg::Options<'static>)> {
    let data = plain_svg(std::fs::read(path)?)?;
    let mut options = svg_options(path.parent());
    // Nạp font hệ thống khá chậm nên chỉ làm khi cần.
    if data.windows(5).any(|w| w == b"<text") {
        options.fontdb_mut().load_system_fonts();
    }
    Ok((data, options))
}

/// Chữ SVG dài hơn mức này là file nén cố ý phá, không phải hình vẽ.
const LARGEST_SVG: u64 = 256 << 20;

/// Giải nén `.svgz`; `usvg` tự làm được nhưng không giới hạn, file vài MB nở ra hết bộ nhớ.
fn plain_svg(data: Vec<u8>) -> Result<Vec<u8>> {
    use std::io::Read;
    if !data.starts_with(&[0x1f, 0x8b]) {
        return Ok(data);
    }
    let mut plain = Vec::new();
    flate2::read::GzDecoder::new(&data[..]).take(LARGEST_SVG + 1).read_to_end(&mut plain)?;
    if plain.len() as u64 > LARGEST_SVG {
        bail!("SVG image is too large");
    }
    Ok(plain)
}

/// Mặc định `usvg` mở bất cứ đường dẫn nào ghi trong `<image>`. SVG của người lạ trỏ tới `\\máy\thư mục` là đủ để
/// Windows gửi mật khẩu đã băm của người dùng đi, nên chỉ nhận ảnh nằm trong `folder`.
pub fn svg_options(folder: Option<&Path>) -> resvg::usvg::Options<'static> {
    use resvg::usvg::{ImageHrefResolver, Options};
    use std::sync::Arc;

    let folder = folder.map(|f| if f.as_os_str().is_empty() { Path::new(".").to_owned() } else { f.to_owned() });
    let embedded = ImageHrefResolver::default_data_resolver();
    let beside = ImageHrefResolver::default_data_resolver();
    Options {
        image_href_resolver: ImageHrefResolver {
            // Ảnh SVG nhúng bên trong cũng có thể là file nén.
            resolve_data: Box::new(move |mime, data, options| {
                let data = if data.starts_with(&[0x1f, 0x8b]) { Arc::new(plain_svg(data.to_vec()).ok()?) } else { data };
                embedded(mime, data, options)
            }),
            resolve_string: Box::new(move |link, options| {
                let data = plain_svg(read_beside(folder.as_deref()?, link)?).ok()?;
                // "text/plain" là để tự đoán loại ảnh theo nội dung.
                beside("text/plain", Arc::new(data), options)
            }),
        },
        ..Default::default()
    }
}

/// Đọc file ảnh mà SVG nhắc tới, chỉ khi nó nằm trong `folder`. Đường dẫn lạ bị loại trước khi chạm tới ổ đĩa.
fn read_beside(folder: &Path, link: &str) -> Option<Vec<u8>> {
    use std::path::Component;
    if link.contains(':') || !Path::new(link).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return None;
    }
    let (folder, file) = (folder.canonicalize().ok()?, folder.join(link).canonicalize().ok()?);
    let size = file.metadata().ok().filter(|m| m.is_file())?.len();
    (file.starts_with(&folder) && size <= LARGEST_SVG).then(|| std::fs::read(&file).ok()).flatten()
}

/// Vẽ ảnh SVG đã nằm trong bộ nhớ.
pub fn draw_svg(data: &[u8], options: &resvg::usvg::Options, scale: f32) -> Result<Picture> {
    use resvg::{tiny_skia, usvg};

    let tree = match data.starts_with(&[0x1f, 0x8b]) {
        true => usvg::Tree::from_data(&plain_svg(data.to_vec())?, options)?,
        false => usvg::Tree::from_data(data, options)?,
    };
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let width = (tree.size().width() * scale).round().max(1.0);
    let height = (tree.size().height() * scale).round().max(1.0);
    if width > 32768.0 || height > 32768.0 {
        bail!("SVG image is too large ({width}x{height})");
    }
    let mut pixmap = tiny_skia::Pixmap::new(width as u32, height as u32).context("SVG image is too large")?;
    let transform =
        tiny_skia::Transform::from_scale(width / tree.size().width(), height / tree.size().height());
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let mut rgba = Vec::with_capacity(pixmap.data().len());
    for pixel in pixmap.pixels() {
        let color = pixel.demultiply();
        rgba.extend([color.red(), color.green(), color.blue(), color.alpha()]);
    }
    let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba).expect("đúng kích thước");
    Ok(Picture::new(image.into()))
}

/// Ảnh JPEG lớn nhất nhúng sẵn trong file, như máy ảnh vẫn kèm theo ảnh RAW; `minimum` là số điểm ảnh ít nhất.
pub fn embedded_preview(path: &Path, minimum: u64) -> Option<Picture> {
    let data = std::fs::read(path).ok()?;
    let mut best: Option<(u64, usize)> = None;
    let mut position = 0;
    while let Some(offset) = data[position..].windows(3).position(|w| w == [0xff, 0xd8, 0xff]) {
        let start = position + offset;
        position = start + 3;
        let size = ImageReader::with_format(Cursor::new(&data[start..]), image::ImageFormat::Jpeg)
            .into_dimensions()
            .map_or(0, |(w, h)| w as u64 * h as u64);
        if size > best.map_or(0, |b| b.0) {
            best = Some((size, start));
        }
    }
    let (size, start) = best?;
    if size < minimum {
        return None;
    }
    decode_bytes(data[start..].to_vec()).ok()
}

/// Bộ đọc ảnh của hệ điều hành.
#[cfg(target_os = "macos")]
#[path = "image_io/mac.rs"]
mod system;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "image_io/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "image_io/win.rs"]
mod system;

fn has_transparency(image: &DynamicImage) -> bool {
    match image {
        DynamicImage::ImageRgba8(buffer) => buffer.as_raw().chunks_exact(4).any(|p| p[3] != 255),
        DynamicImage::ImageLumaA8(buffer) => buffer.as_raw().chunks_exact(2).any(|p| p[1] != 255),
        DynamicImage::ImageRgba16(buffer) => buffer.as_raw().chunks_exact(4).any(|p| p[3] != u16::MAX),
        DynamicImage::ImageLumaA16(buffer) => buffer.as_raw().chunks_exact(2).any(|p| p[1] != u16::MAX),
        DynamicImage::ImageRgba32F(buffer) => buffer.as_raw().chunks_exact(4).any(|p| p[3] < 1.0),
        _ => false,
    }
}

fn resize(image: &DynamicImage, width: u32, height: u32) -> Result<DynamicImage> {
    if image.dimensions() == (width, height) {
        return Ok(image.clone());
    }
    let mut output = DynamicImage::new(width, height, image.color());
    Resizer::new()
        .resize(image, &mut output, &ResizeOptions::new())
        .map_err(|e| anyhow!("cannot resize the image: {e}"))?;
    Ok(output)
}

fn scaled(value: u32, factor: f64) -> u32 {
    ((value as f64 * factor).round() as u32).max(1)
}

/// Co ảnh vừa khung, giữ tỉ lệ.
fn fit(image: &DynamicImage, max_width: u32, max_height: u32) -> Result<DynamicImage> {
    let (width, height) = image.dimensions();
    let factor = (max_width as f64 / width as f64).min(max_height as f64 / height as f64);
    resize(image, scaled(width, factor).min(max_width), scaled(height, factor).min(max_height))
}

fn largest_power_of_two(value: u32) -> u32 {
    if value < 2 { 1 } else { 1 << value.ilog2() }
}

/// Áp dụng tỉ lệ, xoay và giới hạn kích thước theo đúng thứ tự của bản gốc.
pub fn transform(picture: &mut Picture, preset: &Preset, scale: f32) -> Result<()> {
    if scale > 0.0 && (scale - 1.0).abs() >= 0.005 {
        let (width, height) = picture.image.dimensions();
        picture.image =
            resize(&picture.image, scaled(width, scale as f64), scaled(height, scale as f64))?;
    }

    let rotation = if preset.output() == OutputType::Gif { keys::VIDEO_ROTATION } else { keys::IMAGE_ROTATION };
    // Preset tính góc ngược chiều kim đồng hồ.
    match preset.get_f32(rotation).round() as i32 {
        90 => picture.image = picture.image.rotate270(),
        180 => picture.image = picture.image.rotate180(),
        270 => picture.image = picture.image.rotate90(),
        _ => {}
    }

    if preset.get_bool(keys::IMAGE_CLAMP_POWER_OF_2) {
        let (width, height) = picture.image.dimensions();
        let size = largest_power_of_two(width.min(height));
        picture.image = fit(&picture.image, size, size)?;
    }

    let maximum = preset.get_i32(keys::IMAGE_MAXIMUM_SIZE);
    if maximum > 0 {
        let (width, height) = picture.image.dimensions();
        if width.max(height) > maximum as u32 {
            picture.image = fit(&picture.image, maximum as u32, maximum as u32)?;
        }
    }
    Ok(())
}

pub fn scale_setting(preset: &Preset) -> f32 {
    let key = if preset.output() == OutputType::Gif { keys::VIDEO_SCALE } else { keys::IMAGE_SCALE };
    if preset.has(key) { preset.get_f32(key) } else { 1.0 }
}

/// Tạo file mới; báo lỗi thay vì ghi đè nếu file đã tồn tại.
fn create(path: &Path) -> Result<BufWriter<File>> {
    let file = File::options().write(true).create_new(true).open(path)?;
    Ok(BufWriter::with_capacity(1 << 20, file))
}

pub fn encode(
    picture: &Picture,
    preset: &Preset,
    output: &Path,
    ffmpeg: Option<&Path>,
    canceled: &dyn Fn() -> bool,
) -> Result<()> {
    let quality = preset.get_i32(keys::IMAGE_QUALITY).clamp(0, 100);
    match preset.output() {
        OutputType::Jpg => write_jpeg(picture, output, quality as u8),
        OutputType::Png => write_png(picture, output),
        OutputType::Webp => write_webp(picture, output, quality as f32),
        OutputType::Avif => {
            let ffmpeg = ffmpeg.ok_or(JobError::FfmpegNotFound)?;
            let temporary = TemporaryFile(temporary_file("avif.png"));
            let has_alpha = has_transparency(&picture.image);
            write_fast_png(picture, &temporary.0, has_alpha)?;
            crate::ffmpeg::encode_avif(ffmpeg, &temporary.0, output, quality, has_alpha, canceled)
        }
        OutputType::Jxl => {
            let ffmpeg = ffmpeg.ok_or(JobError::FfmpegNotFound)?;
            let temporary = TemporaryFile(temporary_file("jxl.png"));
            write_png(picture, &temporary.0)?;
            crate::ffmpeg::encode_jxl(ffmpeg, &temporary.0, output, quality, canceled)
        }
        OutputType::Heic => write_heic(picture, output, quality, ffmpeg.ok_or(JobError::FfmpegNotFound)?, canceled),
        OutputType::Tiff => write_tiff(picture, output),
        OutputType::Bmp => write_bmp(picture, output),
        OutputType::Ico => write_ico(picture, output),
        OutputType::Gif => write_gif(picture, output),
        other => bail!("unsupported image format: {}", other.name()),
    }
}

/// Bỏ kênh trong suốt bằng cách đặt ảnh lên nền trắng.
pub fn flatten(image: &DynamicImage) -> RgbImage {
    if !has_transparency(image) {
        return image.to_rgb8();
    }
    let rgba = image.to_rgba8();
    let mut rgb = Vec::with_capacity(rgba.as_raw().len() / 4 * 3);
    for pixel in rgba.as_raw().chunks_exact(4) {
        let alpha = pixel[3] as u32;
        rgb.extend(pixel[..3].iter().map(|c| ((*c as u32 * alpha + 255 * (255 - alpha) + 127) / 255) as u8));
    }
    RgbImage::from_raw(rgba.width(), rgba.height(), rgb).expect("đúng kích thước")
}

pub fn is_gray(image: &DynamicImage) -> bool {
    matches!(image, DynamicImage::ImageLuma8(_) | DynamicImage::ImageLuma16(_))
}

fn write_jpeg(picture: &Picture, output: &Path, quality: u8) -> Result<()> {
    use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

    let (width, height) = picture.image.dimensions();
    let (Ok(width), Ok(height)) = (u16::try_from(width), u16::try_from(height)) else {
        bail!("JPEG is limited to 65535 pixels per side ({width}x{height})");
    };

    let mut writer = create(output)?;
    let mut encoder = Encoder::new(&mut writer, quality.max(1));
    // Giống ImageMagick: theo JPEG nguồn, còn ảnh loại khác thì chỉ giữ đủ màu ở chất lượng cao.
    encoder.set_sampling_factor(match picture.sampling {
        Some((1, 1)) => SamplingFactor::R_4_4_4,
        Some((2, 1)) => SamplingFactor::R_4_2_2,
        Some((2, 2)) => SamplingFactor::R_4_2_0,
        _ if quality >= 90 => SamplingFactor::R_4_4_4,
        _ => SamplingFactor::R_4_2_0,
    });
    encoder.set_optimized_huffman_tables(true);
    if let Some(exif) = &picture.exif {
        // Một đoạn APP1 chỉ chứa được 64 KB; EXIF lớn hơn thì bỏ.
        if exif.len() < 65_000 {
            let mut segment = b"Exif\0\0".to_vec();
            segment.extend(exif);
            encoder.add_app_segment(1, &segment)?;
        }
    }
    if let Some(icc) = &picture.icc {
        encoder.add_icc_profile(icc)?;
    }
    if is_gray(&picture.image) {
        encoder.encode(picture.image.to_luma8().as_raw(), width, height, ColorType::Luma)?;
    } else {
        encoder.encode(flatten(&picture.image).as_raw(), width, height, ColorType::Rgb)?;
    }
    writer.flush()?;
    Ok(())
}

/// PNG chỉ lưu số nguyên: ảnh HDR được đưa về 16 bit.
fn png_compatible(image: &DynamicImage) -> std::borrow::Cow<'_, DynamicImage> {
    use std::borrow::Cow;
    match image {
        DynamicImage::ImageRgb32F(_) => Cow::Owned(image.to_rgb16().into()),
        DynamicImage::ImageRgba32F(_) => Cow::Owned(image.to_rgba16().into()),
        _ => Cow::Borrowed(image),
    }
}

fn write_png(picture: &Picture, output: &Path) -> Result<()> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};

    let image = png_compatible(&picture.image);
    let mut writer = create(output)?;
    let mut encoder =
        PngEncoder::new_with_quality(&mut writer, CompressionType::Default, FilterType::Adaptive);
    if let Some(icc) = &picture.icc {
        let _ = encoder.set_icc_profile(icc.clone());
    }
    if let Some(exif) = &picture.exif {
        let _ = encoder.set_exif_metadata(exif.clone());
    }
    image.write_with_encoder(encoder)?;
    writer.flush()?;
    Ok(())
}

/// PNG trung gian cho ffmpeg: ưu tiên tốc độ hơn dung lượng.
fn write_fast_png(picture: &Picture, output: &Path, has_alpha: bool) -> Result<()> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};

    let image: DynamicImage =
        if has_alpha { picture.image.to_rgba8().into() } else { picture.image.to_rgb8().into() };
    let mut writer = create(output)?;
    let mut encoder = PngEncoder::new_with_quality(&mut writer, CompressionType::Fast, FilterType::Up);
    if let Some(icc) = &picture.icc {
        let _ = encoder.set_icc_profile(icc.clone());
    }
    image.write_with_encoder(encoder)?;
    writer.flush()?;
    Ok(())
}

/// HEIC không giữ nền trong suốt: ảnh được đặt lên nền trắng.
fn write_heic(picture: &Picture, output: &Path, quality: i32, ffmpeg: &Path, canceled: &dyn Fn() -> bool) -> Result<()> {
    use crate::heif;
    let tiling = heif::Tiling::new(picture.image.width(), picture.image.height());
    let (png, mp4) = (TemporaryFile(temporary_file("heic.png")), TemporaryFile(temporary_file("heic.mp4")));
    write_fast_png(&Picture::new(tiling.fit(flatten(&picture.image)).into()), &png.0, false)?;
    crate::ffmpeg::encode_hevc_tiles(ffmpeg, &png.0, &mp4.0, quality, &tiling, canceled)?;
    let data = heif::build(&std::fs::read(&mp4.0)?, &tiling, picture.icc.as_deref(), picture.exif.as_deref())?;
    let mut writer = create(output)?;
    writer.write_all(&data)?;
    writer.flush()?;
    Ok(())
}

/// TIFF nén LZW, giữ 16 bit mỗi màu, nền trong suốt và hồ sơ màu.
fn write_tiff(picture: &Picture, output: &Path) -> Result<()> {
    use tiff::encoder::colortype::{ColorType, Gray8, Gray16, RGB8, RGB16, RGBA8, RGBA16};
    use tiff::encoder::{Compression, Predictor, TiffEncoder, TiffValue};
    use tiff::tags::Tag;

    fn write<C: ColorType>(output: &Path, size: (u32, u32), data: &[C::Inner], icc: Option<&[u8]>) -> Result<()>
    where
        [C::Inner]: TiffValue,
    {
        let mut writer = create(output)?;
        let mut encoder = TiffEncoder::new(&mut writer)?.with_compression(Compression::Lzw).with_predictor(Predictor::Horizontal);
        let mut image = encoder.new_image::<C>(size.0, size.1)?;
        if C::BITS_PER_SAMPLE.len() == 4 {
            // Kênh thứ tư là độ trong suốt, màu chưa nhân sẵn.
            image.encoder().write_tag(Tag::ExtraSamples, &[2u16][..])?;
        }
        if let Some(icc) = icc {
            image.encoder().write_tag(Tag::IccProfile, icc)?;
        }
        image.write_data(data)?;
        writer.flush()?;
        Ok(())
    }

    let (size, icc) = (picture.image.dimensions(), picture.icc.as_deref());
    match &*png_compatible(&picture.image) {
        DynamicImage::ImageLuma8(i) => write::<Gray8>(output, size, i.as_raw(), icc),
        DynamicImage::ImageLuma16(i) => write::<Gray16>(output, size, i.as_raw(), icc),
        DynamicImage::ImageRgb8(i) => write::<RGB8>(output, size, i.as_raw(), icc),
        DynamicImage::ImageRgb16(i) => write::<RGB16>(output, size, i.as_raw(), icc),
        DynamicImage::ImageRgba16(i) => write::<RGBA16>(output, size, i.as_raw(), icc),
        DynamicImage::ImageLumaA16(_) => write::<RGBA16>(output, size, picture.image.to_rgba16().as_raw(), icc),
        other => write::<RGBA8>(output, size, other.to_rgba8().as_raw(), icc),
    }
}

/// BMP 24 bit, loại mọi chương trình đều đọc được.
fn write_bmp(picture: &Picture, output: &Path) -> Result<()> {
    let mut writer = create(output)?;
    flatten(&picture.image).write_to(&mut writer, image::ImageFormat::Bmp)?;
    writer.flush()?;
    Ok(())
}

fn write_webp(picture: &Picture, output: &Path, quality: f32) -> Result<()> {
    let (width, height) = picture.image.dimensions();
    if width > 16383 || height > 16383 {
        bail!("WebP is limited to 16383 pixels per side ({width}x{height})");
    }
    let mut config = webp::WebPConfig::new().map_err(|_| anyhow!("cannot initialize libwebp"))?;
    config.quality = quality;
    config.thread_level = 1;

    let has_alpha = has_transparency(&picture.image);
    let encoded = if has_alpha {
        let rgba = picture.image.to_rgba8();
        webp::Encoder::from_rgba(rgba.as_raw(), width, height).encode_advanced(&config)
    } else {
        let rgb = picture.image.to_rgb8();
        webp::Encoder::from_rgb(rgb.as_raw(), width, height).encode_advanced(&config)
    }
    .map_err(|e| anyhow!("libwebp: {e:?}"))?;

    let data = webp_with_metadata(
        &encoded,
        width,
        height,
        has_alpha,
        picture.icc.as_deref(),
        picture.exif.as_deref(),
    );
    let mut writer = create(output)?;
    writer.write_all(&data)?;
    writer.flush()?;
    Ok(())
}

/// Bọc dữ liệu WebP vào khung mở rộng (VP8X) để kèm hồ sơ màu và EXIF.
fn webp_with_metadata(
    encoded: &[u8],
    width: u32,
    height: u32,
    has_alpha: bool,
    icc: Option<&[u8]>,
    exif: Option<&[u8]>,
) -> Vec<u8> {
    if (icc.is_none() && exif.is_none()) || encoded.len() < 12 {
        return encoded.to_vec();
    }

    fn chunk(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
        out.extend(name);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
    }

    const ICC: u8 = 0x20;
    const ALPHA: u8 = 0x10;
    const EXIF: u8 = 0x08;
    let mut flags = 0;
    if icc.is_some() {
        flags |= ICC;
    }
    if exif.is_some() {
        flags |= EXIF;
    }
    if has_alpha {
        flags |= ALPHA;
    }

    let mut header = vec![flags, 0, 0, 0];
    header.extend(&(width - 1).to_le_bytes()[..3]);
    header.extend(&(height - 1).to_le_bytes()[..3]);

    let mut body = b"WEBP".to_vec();
    chunk(&mut body, b"VP8X", &header);
    if let Some(icc) = icc {
        chunk(&mut body, b"ICCP", icc);
    }
    // Chép các khối ảnh, bỏ khung VP8X cũ nếu libwebp đã tạo.
    let mut rest = &encoded[12..];
    while rest.len() >= 8 {
        let size = u32::from_le_bytes(rest[4..8].try_into().expect("4 byte")) as usize;
        let end = (8 + size + size % 2).min(rest.len());
        if &rest[..4] != b"VP8X" {
            body.extend(&rest[..end]);
        }
        rest = &rest[end..];
    }
    if let Some(exif) = exif {
        chunk(&mut body, b"EXIF", exif);
    }

    let mut out = b"RIFF".to_vec();
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

/// ICO gồm nhiều cỡ (16 đến 256) để biểu tượng sắc nét ở mọi kích thước hiển thị.
fn write_ico(picture: &Picture, output: &Path) -> Result<()> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};

    let (width, height) = picture.image.dimensions();
    let largest = largest_power_of_two(width.min(height)).min(256);
    let mut sizes: Vec<u32> = [256, 128, 64, 48, 32, 16].into_iter().filter(|s| *s <= largest).collect();
    if sizes.is_empty() {
        sizes.push(largest);
    }

    let source = DynamicImage::from(picture.image.to_rgba8());
    let mut frames = Vec::new();
    for size in sizes {
        let frame = fit(&source, size, size)?;
        frames.push(IcoFrame::as_png(
            frame.as_bytes(),
            frame.width(),
            frame.height(),
            image::ExtendedColorType::Rgba8,
        )?);
    }
    let mut writer = create(output)?;
    IcoEncoder::new(&mut writer).encode_images(&frames)?;
    writer.flush()?;
    Ok(())
}

fn write_gif(picture: &Picture, output: &Path) -> Result<()> {
    let rgba = picture.image.to_rgba8();
    if rgba.width() > u16::MAX as u32 || rgba.height() > u16::MAX as u32 {
        bail!("GIF is limited to 65535 pixels per side");
    }
    let mut writer = create(output)?;
    image::codecs::gif::GifEncoder::new_with_speed(&mut writer, 10).encode(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn gradient(width: u32, height: u32) -> DynamicImage {
        RgbaImage::from_fn(width, height, |x, y| {
            Rgba([(x * 255 / width) as u8, (y * 255 / height) as u8, 90, 255])
        })
        .into()
    }

    #[test]
    fn svg_only_sees_pictures_in_its_own_folder() {
        let folder = tempfile::tempdir().unwrap();
        let inside = folder.path().join("hình");
        std::fs::create_dir_all(inside.join("con")).unwrap();
        let red = RgbaImage::from_pixel(4, 4, Rgba([255, 0, 0, 255]));
        for path in [folder.path().join("ngoài.png"), inside.join("a.png"), inside.join("con/b.png")] {
            red.save(path).unwrap();
        }
        let seen = |link: &str| {
            let svg = inside.join("x.svg");
            std::fs::write(&svg, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image width="4" height="4" href="{link}"/></svg>"#)).unwrap();
            decode(&svg, 1.0, None).unwrap().0.image.get_pixel(1, 1).0[3] > 0
        };
        assert!(seen("a.png") && seen("./con/b.png"));
        let absolute = folder.path().join("ngoài.png").display().to_string();
        for link in ["../ngoài.png", &absolute, &format!("file:///{absolute}"), &absolute.replace('\\', "/")] {
            assert!(!seen(link), "{link}");
        }
        // Không được chạm tới máy khác: bị loại ngay từ cách viết.
        for link in [r"\\may-la\thu-muc\x.png", "//may-la/thu-muc/x.png", r"\\?\UNC\may-la\x.png", r"\\.\pipe\x", "con/../../ngoài.png"] {
            assert_eq!(read_beside(&inside, link), None, "{link}");
        }
    }

    #[test]
    fn packed_svg_cannot_grow_without_end() {
        let pack = |data: &[u8]| {
            let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            writer.write_all(data).unwrap();
            writer.finish().unwrap()
        };
        let small = pack(br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="6"/>"#);
        assert_eq!(draw_svg(&small, &svg_options(None), 1.0).unwrap().image.dimensions(), (8, 6));
        assert!(plain_svg(pack(&vec![b' '; LARGEST_SVG as usize + 1])).is_err());
    }

    #[test]
    fn transform_order_and_rotation_direction() {
        // Chấm đỏ ở góc trên bên phải phải về góc trên bên trái khi xoay trái 90 độ.
        let mut image = RgbaImage::from_pixel(40, 20, Rgba([255; 4]));
        image.put_pixel(39, 0, Rgba([255, 0, 0, 255]));
        let mut picture = Picture::new(image.into());
        let mut preset = Preset::new("x", OutputType::Png);
        preset.set(keys::IMAGE_ROTATION, "90");
        transform(&mut picture, &preset, 1.0).unwrap();
        assert_eq!(picture.image.dimensions(), (20, 40));
        assert_eq!(picture.image.get_pixel(0, 0), Rgba([255, 0, 0, 255]));
    }

    #[test]
    fn size_limits_keep_aspect_ratio() {
        let mut preset = Preset::new("x", OutputType::Png);
        preset.set(keys::IMAGE_MAXIMUM_SIZE, "100");
        let mut picture = Picture::new(gradient(400, 200));
        transform(&mut picture, &preset, 1.0).unwrap();
        assert_eq!(picture.image.dimensions(), (100, 50));

        // Không phóng to ảnh nhỏ hơn giới hạn.
        let mut picture = Picture::new(gradient(40, 20));
        transform(&mut picture, &preset, 1.0).unwrap();
        assert_eq!(picture.image.dimensions(), (40, 20));

        assert_eq!(largest_power_of_two(300), 256);
        assert_eq!(largest_power_of_two(256), 256);
    }

    #[test]
    fn transparent_pixels_become_white() {
        let image = RgbaImage::from_pixel(2, 2, Rgba([0, 0, 0, 0])).into();
        assert!(flatten(&image).as_raw().iter().all(|c| *c == 255));
    }

    #[test]
    fn metadata_survives_every_format() {
        let folder = tempfile::tempdir().unwrap();
        let icc = vec![7u8; 301];
        for output in [OutputType::Jpg, OutputType::Png, OutputType::Webp] {
            for alpha in [255, 100] {
                let mut picture = Picture::new(RgbaImage::from_pixel(33, 17, Rgba([200, 10, 10, alpha])).into());
                picture.icc = Some(icc.clone());
                let path = folder.path().join(format!("{alpha}.{}", output.extension()));
                encode(&picture, &Preset::new("x", output), &path, None, &|| false).unwrap();
                let (decoded, _) = decode(&path, 1.0, None).unwrap();
                assert_eq!(decoded.image.dimensions(), (33, 17), "{output:?}");
                assert_eq!(decoded.icc.as_deref(), Some(&icc[..]), "{output:?} {alpha}");
                assert_eq!(has_transparency(&decoded.image), alpha != 255 && output != OutputType::Jpg);
            }
        }
    }

    #[test]
    fn jpeg_keeps_source_chroma_sampling() {
        let folder = tempfile::tempdir().unwrap();
        for sampling in [(1, 1), (2, 1), (2, 2)] {
            let source = folder.path().join(format!("{sampling:?}.jpg"));
            let copy = folder.path().join(format!("{sampling:?} copy.jpg"));
            let mut picture = Picture::new(gradient(64, 48));
            picture.sampling = Some(sampling);
            write_jpeg(&picture, &source, 80).unwrap();
            let (decoded, _) = decode(&source, 1.0, None).unwrap();
            assert_eq!(decoded.sampling, Some(sampling));
            write_jpeg(&decoded, &copy, 40).unwrap();
            assert_eq!(jpeg_sampling(&copy), Some(sampling));
        }
    }

    /// Sai khác trung bình mỗi kênh màu.
    fn difference(a: &DynamicImage, b: &DynamicImage) -> f64 {
        assert_eq!(a.dimensions(), b.dimensions());
        let (a, b) = (a.to_rgb8(), b.to_rgb8());
        a.as_raw().iter().zip(b.as_raw()).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / a.as_raw().len() as f64
    }

    #[test]
    fn new_formats_survive_a_round_trip() {
        let ffmpeg = crate::ffmpeg::locate().expect("cần ffmpeg.exe trong PATH");
        let folder = tempfile::tempdir().unwrap();
        // Thẻ hướng "xoay 90 độ" phải biến mất vì ảnh đã thẳng.
        let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
        let picture = Picture { icc: Some(vec![7; 300]), exif: Some(exif.clone()), ..Picture::new(gradient(300, 200)) };
        for (output, limit) in [(OutputType::Tiff, 0.0), (OutputType::Bmp, 0.0), (OutputType::Heic, 2.0), (OutputType::Jxl, 2.0)].into_iter().filter(|(o, _)| o.is_available()) {
            let path = folder.path().join(format!("a.{}", output.extension()));
            // Hồ sơ màu giả làm libjxl từ chối.
            let source = if output == OutputType::Jxl { Picture::new(picture.image.clone()) } else { Picture { icc: picture.icc.clone(), exif: picture.exif.clone(), ..Picture::new(picture.image.clone()) } };
            encode(&source, &Preset::new("x", output), &path, Some(&ffmpeg), &|| false).unwrap();
            let (decoded, _) = decode(&path, 1.0, Some(&ffmpeg)).unwrap();
            let difference = difference(&decoded.image, &picture.image);
            assert!(difference <= limit, "{} {difference}", output.name());
            if matches!(output, OutputType::Tiff | OutputType::Heic) {
                // Hồ sơ giả: macOS thay bằng sRGB.
                assert!(decoded.icc == picture.icc || cfg!(target_os = "macos") && decoded.icc.is_some(), "{}", output.name());
            }
            if output == OutputType::Heic {
                let kept = decoded.exif.unwrap();
                assert_eq!(kept.len(), exif.len());
                assert_ne!(kept, exif);
            }
        }
    }

    #[test]
    fn heic_of_every_size() {
        let ffmpeg = crate::ffmpeg::locate().expect("cần ffmpeg.exe trong PATH");
        let folder = tempfile::tempdir().unwrap();
        // Ảnh lẻ, ảnh tí hon, và ảnh lớn phải chia ô như ảnh iPhone.
        // Ảnh tí hon đổi màu gắt nên lệch nhiều hơn, vì HEIC lưu màu thưa một nửa.
        for (width, height, limit) in [(301, 201, 2.0), (17, 9, 9.0), (5000, 2300, 2.0)] {
            let source = gradient(width, height);
            let path = folder.path().join(format!("{width}.heic"));
            encode(&Picture::new(source.clone()), &Preset::new("x", OutputType::Heic), &path, Some(&ffmpeg), &|| false).unwrap();
            let (decoded, _) = decode(&path, 1.0, Some(&ffmpeg)).unwrap();
            let expected = source.crop_imm(0, 0, width / 2 * 2, height / 2 * 2);
            let difference = difference(&decoded.image, &expected);
            assert!(difference < limit, "{width}x{height}: {difference}");
        }
    }

    #[test]
    fn tiff_keeps_transparency_and_depth() {
        let folder = tempfile::tempdir().unwrap();
        let clear = DynamicImage::from(RgbaImage::from_fn(20, 10, |x, _| Rgba([x as u8, 9, 200, (x * 12) as u8])));
        let deep = DynamicImage::from(image::ImageBuffer::from_fn(20, 10, |x, y| image::Rgb([(x * 3001) as u16, (y * 6007) as u16, 5])));
        for (name, image) in [("a.tiff", clear), ("b.tiff", deep), ("c.tiff", gradient(9, 9).to_luma8().into())] {
            let path = folder.path().join(name);
            encode(&Picture::new(image.clone()), &Preset::new("x", OutputType::Tiff), &path, None, &|| false).unwrap();
            assert_eq!(decode(&path, 1.0, None).unwrap().0.image, image);
        }
    }

    #[test]
    fn never_overwrites() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.png");
        std::fs::write(&path, "gốc").unwrap();
        let picture = Picture::new(gradient(8, 8));
        assert!(encode(&picture, &Preset::new("x", OutputType::Png), &path, None, &|| false).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "gốc");
    }

    #[test]
    fn ico_has_all_sizes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.ico");
        let picture = Picture::new(gradient(300, 300));
        encode(&picture, &Preset::new("x", OutputType::Ico), &path, None, &|| false).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 6);
        assert_eq!(decode(&path, 1.0, None).unwrap().0.image.dimensions(), (256, 256));
    }

    #[test]
    fn svg_is_rendered_at_target_scale() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.svg");
        std::fs::write(
            &path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="#0f0"/></svg>"##,
        )
        .unwrap();
        let (picture, remaining) = decode(&path, 2.0, None).unwrap();
        assert_eq!(picture.image.dimensions(), (200, 100));
        assert_eq!(remaining, 1.0);
        assert_eq!(picture.image.get_pixel(5, 5), Rgba([0, 255, 0, 255]));
    }
}
