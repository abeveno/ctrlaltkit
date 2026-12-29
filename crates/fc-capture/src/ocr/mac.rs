//! Bản macOS chưa đọc chữ trong ảnh.

use anyhow::{Result, bail};
use image::RgbaImage;

use super::Word;
use crate::tr;

pub fn languages() -> Vec<String> {
    Vec::new()
}

pub fn lines(_: &RgbaImage, _: &str) -> Result<Vec<Vec<Word>>> {
    bail!(tr("Reading text in pictures is not available on macOS yet.", "Bản macOS chưa đọc được chữ trong ảnh."))
}
