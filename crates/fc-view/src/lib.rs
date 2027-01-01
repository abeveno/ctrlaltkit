//! Mở mọi loại file để xem: nhận ra loại file rồi trả về thứ vẽ được (ảnh, trang, chữ, bảng, sách, danh sách).
//!
//! Ở đây không có gì về giao diện. Mọi hàm đều chạy lâu, nên gọi trên luồng riêng.

pub mod exif;
mod formats;
pub mod kind;
mod picture;
mod text;

use std::fs::File;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use fc_book::Book;
use fc_engine::office::{self, OfficeApp};
use fc_engine::platform::{TemporaryFile, temporary_file};
use fc_model::lang::tr;
use fc_model::paths::extension_of;
use fc_tools::archive::Listing;
use fc_tools::table::Sheet;
use image::RgbaImage;

pub use kind::{Kind, kind_of};
pub use text::Text;

/// Chờ bao nhiêu byte đầu là đủ để nhận ra loại file.
const HEAD: usize = 64 << 10;

pub struct Options<'a> {
    pub ffmpeg: Option<&'a Path>,
    pub canceled: &'a dyn Fn() -> bool,
}

impl Options<'_> {
    fn check(&self) -> Result<()> {
        if (self.canceled)() { bail!("canceled") } else { Ok(()) }
    }
}

pub struct Frame {
    pub image: RgbaImage,
    /// Hiện bao lâu; bằng 0 nếu không phải ảnh động.
    pub delay: Duration,
}

/// Ảnh đã giải mã xong, có thể là ảnh động.
pub struct Picture {
    pub frames: Vec<Frame>,
    pub exif: Option<Vec<u8>>,
}

impl Picture {
    pub fn still(image: RgbaImage) -> Picture {
        Picture { frames: vec![Frame { image, delay: Duration::ZERO }], exif: None }
    }
}

/// Nhiều trang, mỗi trang chỉ vẽ khi cần tới.
pub trait Pages {
    fn count(&self) -> usize;

    fn name(&self, _index: usize) -> Option<String> {
        None
    }

    /// `scale` khác 1 chỉ có tác dụng với trang vector.
    fn render(&mut self, index: usize, scale: f32) -> Result<RgbaImage>;

    /// Vẽ lại ở tỉ lệ lớn hơn thì nét hơn.
    fn is_vector(&self) -> bool {
        false
    }
}

pub enum Content {
    Picture(Picture),
    Pages(Box<dyn Pages>),
    /// Phim và nhạc; trình phát tự mở lấy.
    Media,
    Text(Text),
    Table(Vec<Sheet>),
    Book(Box<Book>),
    Archive(Listing),
    Folder,
    /// Không nhận ra: xem từng byte.
    Bytes,
}

pub struct Opened {
    pub content: Content,
    /// Điều người xem nên biết, ví dụ "chỉ có ảnh xem trước".
    pub note: Option<String>,
}

impl From<Content> for Opened {
    fn from(content: Content) -> Opened {
        Opened { content, note: None }
    }
}

/// Mở theo loại đoán được. Loại đoán được mà hỏng thì báo lỗi, vì người dùng vẫn đổi sang xem chữ hay byte được.
pub fn open(path: &Path, options: &Options) -> Result<Opened> {
    let metadata = std::fs::metadata(path).with_context(|| path.display().to_string())?;
    if metadata.is_dir() {
        return Ok(Content::Folder.into());
    }
    let mut head = Vec::new();
    File::open(path).and_then(|f| f.take(HEAD as u64).read_to_end(&mut head)).with_context(|| path.display().to_string())?;
    if head.is_empty() {
        return Ok(Content::Text(Text::default()).into());
    }
    open_as(path, kind_of(path, &head), &head, options)
}

fn open_as(path: &Path, kind: Kind, head: &[u8], options: &Options) -> Result<Opened> {
    options.check()?;
    match kind {
        Kind::Media => Ok(Content::Media.into()),
        Kind::Text => open_text(path),
        Kind::Table => Ok(Content::Table(fc_tools::table::read(path)?).into()),
        Kind::Archive => Ok(Content::Archive(fc_tools::archive::list(path, "")?).into()),
        Kind::Book => {
            let control = fc_book::Control { progress: &|_| {}, canceled: options.canceled };
            let book = fc_book::read(path, &control)?;
            Ok(if book.comic { Content::Pages(Box::new(formats::document::Comic::new(book))) } else { Content::Book(Box::new(book)) }.into())
        }
        Kind::Office => open_office(path),
        Kind::Pdf => Ok(Content::Pages(Box::new(formats::document::Pdf::open(path, None)?)).into()),
        Kind::Picture => open_picture(path, head, options),
        Kind::Bytes => Ok(Content::Bytes.into()),
    }
}

/// Luôn đọc như chữ, kể cả khi không giống chữ.
pub fn open_text(path: &Path) -> Result<Opened> {
    Ok(Content::Text(Text::read(path)?).into())
}

/// Tài liệu Office giữ đúng trình bày khi máy có Office; không có thì chỉ lấy chữ.
fn open_office(path: &Path) -> Result<Opened> {
    let extension = extension_of(path);
    let app = OfficeApp::for_extension(&extension).context("Office")?;
    let pages = TemporaryFile(temporary_file("view.pdf"));
    let made = fc_tools::text::on_apartment(|| office::export_pdf(app, path, &pages.0));
    match made {
        Ok(()) => Ok(Content::Pages(Box::new(formats::document::Pdf::open(&pages.0.clone(), Some(pages))?)).into()),
        Err(error) if matches!(extension.as_str(), "docx" | "pptx" | "odt" | "odp") => {
            let text = fc_tools::text::read(path).map_err(|_| error)?;
            Ok(Opened {
                content: Content::Text(Text { text, encoding: "UTF-8", truncated: false }),
                note: Some(tr("Microsoft Office is needed to show the layout; only the text is shown.", "Cần có Microsoft Office để xem đúng trình bày; ở đây chỉ hiện phần chữ.").to_owned()),
            })
        }
        Err(error) => Err(error),
    }
}

fn open_picture(path: &Path, head: &[u8], options: &Options) -> Result<Opened> {
    // Thư viện đọc định dạng hiếm có thể sập vì file hỏng; đừng để kéo theo cả ứng dụng.
    guarded(|| formats::open(path, head, options)).unwrap_or_else(Err)
}

fn guarded<R>(work: impl FnOnce() -> R) -> Result<R> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|_| anyhow!(tr("The file is damaged.", "File bị hỏng.")))
}

/// Ảnh nhỏ để xem trong danh sách; `None` nếu loại file này không có gì để vẽ.
pub fn thumbnail(path: &Path, size: u32, options: &Options) -> Option<RgbaImage> {
    let mut head = Vec::new();
    File::open(path).ok()?.take(HEAD as u64).read_to_end(&mut head).ok()?;
    let image = match kind_of(path, &head) {
        Kind::Picture => match open_picture(path, &head, options).ok()?.content {
            Content::Picture(mut picture) => picture.frames.swap_remove(0).image,
            Content::Pages(mut pages) => guarded(|| pages.render(0, 1.0)).ok()?.ok()?,
            _ => return None,
        },
        Kind::Pdf => formats::document::Pdf::open(path, None).ok()?.render(0, 0.25).ok()?,
        _ => return None,
    };
    if image.width() <= size && image.height() <= size {
        return Some(image);
    }
    Some(image::DynamicImage::from(image).thumbnail(size, size).into_rgba8())
}

/// Vẽ một trang mà không sợ thư viện đọc bị sập.
pub fn render(pages: &mut dyn Pages, index: usize, scale: f32) -> Result<RgbaImage> {
    guarded(|| pages.render(index, scale)).unwrap_or_else(Err)
}
