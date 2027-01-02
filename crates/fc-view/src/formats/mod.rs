//! Chọn bộ đọc cho từng loại ảnh. Định dạng phổ biến do `fc_engine` đọc; ở đây lo phần còn lại.

mod cad_text;
mod dicom;
pub mod document;
mod fax;
mod font;
mod game;
mod icon;
#[cfg_attr(target_os = "macos", path = "metafile/mac.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "metafile/linux.rs")]
mod metafile;
mod misc;
mod mng;
mod psp;
mod retro;
mod xcf;

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_engine::image_io;
use fc_model::lang::tr;
use fc_model::paths::extension_of;
use image::{DynamicImage, RgbaImage};

use crate::{Content, Opened, Options, Pages, Picture, picture};

/// Đọc số ở một vị trí; ngoài phạm vi thì báo lỗi chứ không sập.
#[derive(Clone, Copy)]
pub struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn slice(self, at: usize, length: usize) -> Result<&'a [u8]> {
        at.checked_add(length).and_then(|end| self.0.get(at..end)).context("the file ends too early")
    }

    pub fn byte(self, at: usize) -> Result<u8> {
        Ok(self.slice(at, 1)?[0])
    }

    pub fn le16(self, at: usize) -> Result<u16> {
        self.slice(at, 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    pub fn be16(self, at: usize) -> Result<u16> {
        self.slice(at, 2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }

    pub fn le32(self, at: usize) -> Result<u32> {
        self.slice(at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn be32(self, at: usize) -> Result<u32> {
        self.slice(at, 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn be64(self, at: usize) -> Result<u64> {
        Ok((self.be32(at)? as u64) << 32 | self.be32(at + 4)? as u64)
    }
}

/// Khung ảnh trống; kích thước lấy từ file nên phải chặn số vô lý trước khi xin bộ nhớ.
pub fn canvas(width: u32, height: u32) -> Result<RgbaImage> {
    if width == 0 || height == 0 || width > 60_000 || height > 60_000 || width as u64 * height as u64 > 400_000_000 {
        bail!("invalid image size {width}x{height}");
    }
    Ok(RgbaImage::new(width, height))
}

/// Nhiều hình giải mã khi cần tới.
struct Parts {
    names: Vec<Option<String>>,
    decode: Box<dyn Fn(usize) -> Result<RgbaImage>>,
}

impl Pages for Parts {
    fn count(&self) -> usize {
        self.names.len()
    }

    fn name(&self, index: usize) -> Option<String> {
        self.names.get(index).cloned().flatten()
    }

    fn render(&mut self, index: usize, _scale: f32) -> Result<RgbaImage> {
        (self.decode)(index)
    }
}

fn parts(names: Vec<Option<String>>, decode: impl Fn(usize) -> Result<RgbaImage> + 'static) -> Opened {
    Content::Pages(Box::new(Parts { names, decode: Box::new(decode) })).into()
}

/// Hình vẽ bằng nét, dựng thành SVG.
pub struct Vector {
    pub sources: Vec<(Option<String>, Vec<u8>)>,
    pub options: resvg::usvg::Options<'static>,
}

impl Pages for Vector {
    fn count(&self) -> usize {
        self.sources.len()
    }

    fn name(&self, index: usize) -> Option<String> {
        self.sources.get(index)?.0.clone()
    }

    fn render(&mut self, index: usize, scale: f32) -> Result<RgbaImage> {
        Ok(image_io::draw_svg(&self.sources[index].1, &self.options, scale)?.image.into_rgba8())
    }

    fn is_vector(&self) -> bool {
        true
    }
}

fn svg(path: &Path) -> Result<Opened> {
    let data = std::fs::read(path)?;
    let mut options = resvg::usvg::Options { resources_dir: path.parent().map(Path::to_owned), ..Default::default() };
    if data.starts_with(&[0x1f, 0x8b]) || data.windows(5).any(|w| w == b"<text") {
        options.fontdb_mut().load_system_fonts();
    }
    let mut pages = Vector { sources: vec![(None, data)], options };
    // Hỏng thì báo ngay lúc mở.
    pages.render(0, 0.1)?;
    Ok(Content::Pages(Box::new(pages)).into())
}

fn still(image: RgbaImage) -> Opened {
    Content::Picture(Picture::still(image)).into()
}

pub fn open(path: &Path, head: &[u8], options: &Options) -> Result<Opened> {
    let extension = extension_of(path);
    let read = || std::fs::read(path).with_context(|| path.display().to_string());
    match extension.as_str() {
        "svg" | "svgz" => return svg(path),
        "dxf" | "dwg" => return Ok(Content::Pages(document::drawing(path)?).into()),
        "ttf" | "otf" | "ttc" | "otc" => return font::open(read()?),
        "emf" | "wmf" | "emz" | "wmz" => return metafile::open(path).map(|p| Content::Pages(p).into()),
        "hpgl" | "hpg" | "plt" => return cad_text::hpgl(&read()?),
        "ai" | "eps" | "epsf" | "epsi" | "ps" => return postscript(path, read()?, options),
        "dcm" | "dicom" | "dic" | "acr" | "ima" => return dicom::open(read()?, options.ffmpeg),
        "wad" => return game::wad(read()?),
        "wal" => return game::wal(&read()?).map(still),
        "g3" => return fax::g3(&read()?).map(still),
        "sff" => return fax::sff(read()?),
        "pi1" | "pi2" | "pi3" | "pc1" | "pc2" | "pc3" => return retro::degas(&read()?).map(still),
        "neo" => return retro::neochrome(&read()?).map(still),
        "koa" | "kla" => return retro::koala(&read()?).map(still),
        "mac" => return retro::macpaint(&read()?).map(still),
        "img" | "gem" => return retro::gem(&read()?).map(still),
        "scr" if !head.starts_with(b"MZ") => return retro::spectrum(&read()?).map(still),
        "dib" if head.starts_with(&[40, 0, 0, 0]) => return misc::bitmap(&read()?).map(still),
        "clp" => return misc::clipboard(&read()?),
        "kra" | "ora" => return misc::zipped(path),
        "dcx" => return misc::dcx(&read()?, options.ffmpeg.map(Path::to_owned)),
        "cin" if head.starts_with(&[0x80, 0x2a, 0x5f, 0xd7]) || head.starts_with(&[0xd7, 0x5f, 0x2a, 0x80]) => return misc::cineon(&read()?).map(still),
        _ => {}
    }
    match head {
        [b'M', b'Z', ..] => {
            let groups = icon::in_program(&read()?)?;
            if groups.is_empty() {
                // Chương trình không có biểu tượng: còn gì để xem ngoài từng byte.
                return Ok(Content::Bytes.into());
            }
            return Ok(parts(vec![None; groups.len()], move |i| icon::decode(&icon::sizes(&groups[i])?[0])));
        }
        [0, 0, 1 | 2, 0, ..] if matches!(extension.as_str(), "ico" | "cur" | "icl") => {
            let sizes = icon::sizes(&read()?)?;
            return Ok(parts(vec![None; sizes.len()], move |i| icon::decode(&sizes[i])));
        }
        [b'F', b'L', b'I', b'F', ..] => return misc::flif(&read()?).map(still),
        [0xff, 0xa0, ..] if extension == "wsq" => return misc::wsq(&read()?).map(still),
        [b'P', b'D', b'N', b'3', ..] => return misc::paint_net(&read()?),
        _ if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"ACON") => return icon::animated(&read()?).map(|p| Content::Picture(p).into()),
        _ if head.starts_with(b"gimp xcf") => return xcf::decode(&read()?).map(still),
        _ if head.starts_with(b"Paint Shop Pro Image File") => return psp::decode(&read()?),
        _ if head.starts_with(b"\x8aMNG") => return mng::decode(&read()?).map(|p| Content::Picture(p).into()),
        _ if head.starts_with(b"\x8bJNG") => return mng::decode_jng(&read()?).map(still),
        _ if head.starts_with(b"AT&TFORM") => return Ok(Content::Pages(document::djvu(path)?).into()),
        _ if head.get(128..132) == Some(b"DICM") => return dicom::open(read()?, options.ffmpeg),
        _ => {}
    }
    common(path, head, &extension, options)
}

/// Ảnh thường: thử ảnh động, ảnh nhiều trang, rồi tới bộ đọc chung.
fn common(path: &Path, head: &[u8], extension: &str, options: &Options) -> Result<Opened> {
    if let Some(picture) = picture::animation(path, head, options)? {
        return Ok(Content::Picture(picture).into());
    }
    if let Some(count) = picture::tiff_pages(path, head).filter(|_| !image_io::RAW.contains(&extension)) {
        let source = path.to_owned();
        let first = |path: &Path| -> Result<RgbaImage> { Ok(picture::to_screen(image_io::decode(path, 1.0, None)?.0)) };
        return Ok(parts(vec![None; count], move |i| if i == 0 { first(&source) } else { Ok(picture::to_screen(image_io::decode_page(&source, i)?)) }));
    }
    let _com = fc_engine::platform::ComGuard::multithreaded();
    match image_io::decode(path, 1.0, options.ffmpeg) {
        Ok((mut found, _)) => {
            let exif = found.exif.take();
            let preview = image_io::RAW.contains(&extension) && exif.is_none();
            let exif = exif.or_else(|| crate::exif::in_file(path).filter(|_| preview));
            let mut picture = Picture::still(picture::to_screen(found));
            picture.exif = exif;
            Ok(Content::Picture(picture).into())
        }
        Err(error) => match image_io::embedded_preview(path, 64 * 64) {
            Some(found) => Ok(Opened { content: Content::Picture(Picture::still(picture::to_screen(found))), note: Some(only_preview()) }),
            None => Err(error),
        },
    }
}

fn only_preview() -> String {
    tr("Only the preview picture inside the file is shown.", "Chỉ hiện được ảnh xem trước nằm trong file.").to_owned()
}

fn postscript(path: &Path, data: Vec<u8>, options: &Options) -> Result<Opened> {
    let error = match document::postscript(path, options) {
        Ok(pages) => return Ok(Content::Pages(pages).into()),
        Err(error) => error,
    };
    options.check()?;
    if let Some((_, Some(preview))) = document::dos_eps(&data) {
        let suffix = if preview.starts_with(b"II") || preview.starts_with(b"MM") { "view.tif" } else { "view.wmf" };
        let file = fc_engine::platform::TemporaryFile(fc_engine::platform::temporary_file(suffix));
        std::fs::write(&file.0, preview)?;
        let image = if suffix.ends_with("tif") { image_io::decode(&file.0, 1.0, options.ffmpeg).map(|p| picture::to_screen(p.0)) } else { metafile::open(&file.0).and_then(|mut p| p.render(0, 1.0)) };
        if let Ok(image) = image {
            return Ok(Opened { note: Some(only_preview()), ..still(image) });
        }
    }
    if let Some(image) = cad_text::epsi(&data) {
        return Ok(Opened { note: Some(only_preview()), ..still(image) });
    }
    match image_io::embedded_preview(path, 64 * 64) {
        Some(found) => Ok(Opened { note: Some(only_preview()), ..still(picture::to_screen(found)) }),
        None => Err(error),
    }
}

/// Nhờ ffmpeg đọc một ảnh đang nằm trong bộ nhớ.
fn with_ffmpeg(data: &[u8], name: &str, ffmpeg: Option<&PathBuf>) -> Result<DynamicImage> {
    let ffmpeg = ffmpeg.context("ffmpeg")?;
    let file = fc_engine::platform::TemporaryFile(fc_engine::platform::temporary_file(name));
    std::fs::write(&file.0, data)?;
    Ok(image_io::decode_bytes(fc_engine::ffmpeg::decode_still(ffmpeg, &file.0)?)?.image)
}

/// Giải nén zlib, không vượt quá kích thước đã biết.
fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(limit as u64).read_to_end(&mut output)?;
    Ok(output)
}

/// PackBits, dùng trong MacPaint, Degas.
fn unpack_bits(data: &[u8], at: &mut usize, length: usize) -> Result<Vec<u8>> {
    let mut output = Vec::with_capacity(length);
    while output.len() < length {
        let code = Bytes(data).byte(*at)? as i8;
        *at += 1;
        match code {
            0.. => {
                let count = code as usize + 1;
                output.extend(Bytes(data).slice(*at, count)?);
                *at += count;
            }
            -128 => {}
            _ => {
                output.extend(std::iter::repeat_n(Bytes(data).byte(*at)?, 1 + code.unsigned_abs() as usize));
                *at += 1;
            }
        }
    }
    output.truncate(length);
    Ok(output)
}
