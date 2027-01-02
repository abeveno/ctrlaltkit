//! Đọc chữ trong ảnh bằng bộ OCR có sẵn của hệ điều hành.

use anyhow::Result;
use image::RgbaImage;

#[cfg(target_os = "macos")]
#[path = "ocr/mac.rs"]
mod system;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "ocr/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "ocr/win.rs"]
mod system;

#[cfg(not(any(windows, target_os = "macos")))]
pub use system::language_name;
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
    Ok(lines.iter().map(|line| join(line)).collect::<Vec<_>>().join("\r\n"))
}

/// Chữ Hán, chữ Nhật và dấu câu của chúng viết liền, không có khoảng trắng ở giữa.
fn is_dense(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}')
}

/// Chữ Nhật, Trung, Hàn.
pub fn is_asian(c: char) -> bool {
    is_dense(c) || matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7af}')
}

/// Nối các từ của một dòng. Bộ đọc trả chữ Hán, chữ Nhật thành từng chữ rời.
pub fn join(line: &[Word]) -> String {
    let mut text = String::new();
    for word in line {
        let close = text.chars().next_back().is_some_and(is_dense) && word.text.chars().next().is_some_and(is_dense);
        if !text.is_empty() && !close {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    text
}

#[cfg(any(windows, target_os = "macos"))]
/// Tên một ngôn ngữ của bộ đọc, như "日本語"; không biết thì giữ mã.
pub fn language_name(code: &str) -> String {
    match fc_model::lang::Language::from_code(code) {
        Some(language) => format!("{} (Windows, {code})", language.name()),
        None => format!("Windows, {code}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_joined_as_they_are_written() {
        let line = |words: &[&str]| join(&words.iter().map(|w| Word { text: (*w).to_owned(), x: 0.0, y: 0.0, width: 1.0, height: 1.0 }).collect::<Vec<_>>());
        assert_eq!(line(&["Xin", "chào"]), "Xin chào");
        assert_eq!(line(&["東", "京", "は", "35", "度", "。"]), "東京は 35 度。");
        assert_eq!(line(&["회의는", "오후", "3시"]), "회의는 오후 3시");
    }
}
