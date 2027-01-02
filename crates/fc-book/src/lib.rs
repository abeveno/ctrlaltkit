//! Đọc sách điện tử vào một mô hình chung rồi ghi ra định dạng khác.
//!
//! Sách có khoá bản quyền (DRM) bị từ chối ngay khi mở; ở đây không có cách nào mở khoá.

pub mod blocks;
mod comic;
mod css;
mod docx;
mod encoding;
mod epub;
mod fb2;
mod html;
mod markup;
mod mobi;
mod model;
mod pdf;
mod plain;
mod print;
mod spoken;

use std::fmt;
use std::path::Path;

use anyhow::{Context, Result};

pub use encoding::{local_encoding, composed, decode, east_asian_name};
pub use model::{latin_language, Book, Chapter, Entry, Meta, Resource, parse_internal};
pub use spoken::{Paragraph, Section};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Epub,
    Mobi,
    Azw3,
    Fb2,
    Docx,
    Html,
    Txt,
    Pdf,
}

/// Các phần mở rộng đọc được. `docx` và `pdf` cũng đọc được nhưng thuộc nhóm tài liệu.
pub const EXTENSIONS: &[&str] = &["azw", "azw3", "cbr", "cbz", "epub", "fb2", "fbz", "htm", "html", "md", "mobi", "prc", "txt", "xhtml"];

pub fn can_read(extension: &str) -> bool {
    EXTENSIONS.contains(&extension) || matches!(extension, "docx" | "pdf")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookError {
    /// Sách bị khoá bản quyền hoặc có mật khẩu.
    Protected,
    /// PDF chỉ có ảnh quét.
    NoText,
    /// Định dạng sách chưa đọc được.
    Unsupported(&'static str),
    Damaged(String),
    BrowserNotFound,
    Canceled,
}

impl fmt::Display for BookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BookError::Protected => write!(f, "The book is protected against copying (DRM) or by a password."),
            BookError::NoText => write!(f, "The document has no text; it is probably a scan."),
            BookError::Unsupported(what) => write!(f, "{what} is not supported."),
            BookError::Damaged(why) => write!(f, "The file is damaged or is not a book: {why}"),
            BookError::BrowserNotFound => write!(f, "Microsoft Edge or Google Chrome is needed to make a PDF."),
            BookError::Canceled => write!(f, "Canceled."),
        }
    }
}

impl std::error::Error for BookError {}

pub(crate) fn damaged(why: impl Into<String>) -> anyhow::Error {
    BookError::Damaged(why.into()).into()
}

/// Cách trình bày trang khi ghi PDF.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageOptions {
    /// Rộng và cao, tính bằng milimét.
    pub size: (f32, f32),
    pub margin: f32,
    /// Cỡ chữ thân bài, tính bằng point.
    pub text_size: f32,
}

impl Default for PageOptions {
    fn default() -> Self {
        PageOptions { size: (148.0, 210.0), margin: 15.0, text_size: 11.0 }
    }
}

/// Nơi báo tiến độ (0 đến 1) và hỏi xem người dùng đã bấm huỷ chưa.
pub struct Control<'a> {
    pub progress: &'a dyn Fn(f32),
    pub canceled: &'a dyn Fn() -> bool,
}

impl Control<'_> {
    fn step(&self, progress: f32) -> Result<()> {
        if (self.canceled)() {
            return Err(BookError::Canceled.into());
        }
        (self.progress)(progress);
        Ok(())
    }
}

pub fn convert(input: &Path, output: &Path, format: Format, pages: &PageOptions, control: &Control) -> Result<()> {
    control.step(0.0)?;
    let book = read(input, control)?;
    control.step(0.5)?;
    write(&book, output, format, pages, control)
}

pub fn read(path: &Path, control: &Control) -> Result<Book> {
    read_named(path, &path.file_stem().unwrap_or_default().to_string_lossy(), control)
}

/// `name` thay cho tên sách khi trong file không ghi.
pub fn read_named(path: &Path, name: &str, control: &Control) -> Result<Book> {
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let read = || std::fs::read(path).with_context(|| format!("cannot read {}", path.display()));
    let mut book = match extension.as_str() {
        "cbr" => comic::read_rar(path)?,
        "pdf" => pdf::read(path, control)?,
        "html" | "htm" | "xhtml" => html::read(&read()?, path)?,
        "md" => plain::read_markdown(&encoding::decode(&read()?), path)?,
        "txt" => plain::read_text(&encoding::decode(&read()?))?,
        // Phần mở rộng của sách hay bị đặt sai, nên nhìn vào nội dung.
        _ => {
            let data = read()?;
            if data.starts_with(b"PK") {
                match extension.as_str() {
                    "docx" => docx::read(data)?,
                    "cbz" => comic::read_zip(data)?,
                    "fbz" => fb2::read_zip(data)?,
                    _ => epub::read(data)?,
                }
            } else if mobi::is_mobi(&data) {
                mobi::read(&data)?
            } else if data.starts_with(b"%PDF") {
                pdf::read(path, control)?
            } else if data.starts_with(b"\xeaDRMION\xee") || data.starts_with(b"CONT") {
                return Err(BookError::Unsupported("KFX").into());
            } else if data.starts_with(b"TPZ") {
                return Err(BookError::Unsupported("Topaz").into());
            } else if extension == "fb2" {
                fb2::read(&data)?
            } else {
                return Err(damaged("unknown format"));
            }
        }
    };
    book.finish(name);
    Ok(book)
}

pub fn write(book: &Book, output: &Path, format: Format, pages: &PageOptions, control: &Control) -> Result<()> {
    let data = match format {
        Format::Epub => epub::write(book)?,
        Format::Mobi => mobi::write_old(book)?,
        Format::Azw3 => mobi::write_new(book)?,
        Format::Fb2 => fb2::write(book)?,
        Format::Docx => docx::write(book)?,
        Format::Html => html::write(book)?,
        Format::Txt => plain::write(book),
        Format::Pdf => return print::write(book, output, pages, control),
    };
    control.step(0.95)?;
    std::fs::write(output, data).with_context(|| format!("cannot write {}", output.display()))
}

/// Chữ của cuốn sách, mỗi đoạn một dòng.
pub fn text(path: &Path) -> Result<String> {
    let book = read(path, &Control { progress: &|_| {}, canceled: &|| false })?;
    Ok(String::from_utf8_lossy(&plain::write(&book)).trim_start_matches('\u{feff}').replace("\r\n", "\n"))
}
