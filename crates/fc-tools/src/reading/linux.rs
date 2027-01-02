//! Đọc chữ trong ảnh: Linux dùng chương trình Tesseract của máy, không có phần tải thêm.

use anyhow::Result;
use fc_capture::ocr::{self, Word};
use fc_model::lang::Language;
use image::RgbaImage;

/// Một thứ chữ có phần tải thêm; ở đây không có.
pub struct Script {
    pub id: &'static str,
    pub component: &'static str,
    pub language: Language,
}

impl Script {
    pub fn find(_: &str) -> Option<&'static Script> {
        None
    }

    pub fn offered() -> impl Iterator<Item = &'static Script> {
        std::iter::empty()
    }
}

/// Ngôn ngữ chọn sẵn: để bộ đọc tự chọn theo giao diện.
pub fn usual(_: &[String]) -> String {
    String::new()
}

pub struct Reader(String);

impl Reader {
    pub fn new(language: &str) -> Result<Reader> {
        Ok(Reader(language.to_owned()))
    }

    pub fn lines(&self, image: &RgbaImage) -> Result<Vec<Vec<Word>>> {
        ocr::lines(image, &self.0)
    }
}

pub fn text(lines: &[Vec<Word>]) -> String {
    lines.iter().map(|line| ocr::join(line)).collect::<Vec<_>>().join("\n")
}

pub fn serve_capture() {}
