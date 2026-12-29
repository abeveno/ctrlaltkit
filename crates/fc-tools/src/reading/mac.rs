//! Đọc chữ trong ảnh: bản macOS chưa có.

use anyhow::Result;
use fc_capture::ocr::{self, Word};
use image::RgbaImage;

pub const VIETNAMESE: &str = "vietnamese";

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
    lines.iter().map(|line| line.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n")
}

pub fn serve_capture() {}
