//! Đọc chữ trong ảnh bằng bộ OCR có sẵn của hệ điều hành.

use anyhow::Result;
use image::RgbaImage;

#[cfg(not(windows))]
#[path = "ocr/mac.rs"]
mod system;
#[cfg(windows)]
#[path = "ocr/win.rs"]
mod system;

pub use system::{languages, lines};

/// Một từ và khung của nó trên ảnh, tính bằng điểm ảnh.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

type Reader = fn(&RgbaImage) -> Option<Result<Vec<Vec<Word>>>>;
static READER: std::sync::OnceLock<Reader> = std::sync::OnceLock::new();

/// Bộ đọc khác dùng thay bộ của Windows khi không chỉ định ngôn ngữ. Trả về None nếu nó chưa sẵn sàng.
pub fn set_reader(reader: Reader) {
    let _ = READER.set(reader);
}

pub fn recognize(image: &RgbaImage, language: &str) -> Result<String> {
    let other = READER.get().filter(|_| language.is_empty()).and_then(|read| read(image));
    let lines = other.unwrap_or_else(|| lines(image, language))?;
    Ok(lines.iter().map(|line| line.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\r\n"))
}
