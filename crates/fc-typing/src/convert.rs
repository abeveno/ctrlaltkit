//! Bộ gõ phải chọn chữ: tiếng Nhật, tiếng Trung. Chữ đang gõ nằm trong một bảng nhỏ cạnh con trỏ, chọn xong mới vào ứng dụng.

use crate::sentence::Learned;

/// Phím đã hiểu theo bàn phím của người dùng.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Backspace,
    Enter,
    Escape,
    Tab,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Function(u8),
    /// Phím khác, ví dụ Home hay Delete.
    Other,
}

/// Điều bộ gõ làm với một phím.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// Phím đã dùng xong, ứng dụng không được thấy nó.
    pub taken: bool,
    /// Chữ đưa vào ứng dụng.
    pub commit: String,
}

impl Step {
    pub fn pass() -> Step {
        Step::default()
    }

    pub fn taken() -> Step {
        Step { taken: true, commit: String::new() }
    }

    pub fn commit(text: String) -> Step {
        Step { taken: true, commit: text }
    }
}

/// Số lựa chọn hiện một lần, chọn bằng phím 1 đến 9.
pub const PAGE: usize = 9;

/// Nội dung bảng cạnh con trỏ.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    /// Dòng đang gõ, chia thành đoạn; đoạn đang sửa có dấu `true`.
    pub line: Vec<(String, bool)>,
    /// Chỉ trang đang xem.
    pub choices: Vec<String>,
    pub chosen: usize,
    pub page: usize,
    pub pages: usize,
}

impl Panel {
    pub fn new(line: Vec<(String, bool)>, choices: &[String], chosen: usize) -> Panel {
        let page = chosen / PAGE;
        Panel { line, choices: choices.iter().skip(page * PAGE).take(PAGE).cloned().collect(), chosen: chosen % PAGE, page, pages: choices.len().div_ceil(PAGE) }
    }
}

pub trait Convert: Send {
    fn key(&mut self, key: Key, shift: bool) -> Step;
    /// `None` khi không gõ dở gì.
    fn panel(&self) -> Option<Panel>;
    /// Bỏ phần đang gõ dở.
    fn clear(&mut self);
    fn learned(&self) -> &Learned;
    fn learn(&mut self, learned: Learned);
}

/// Vị trí trong danh sách khi bấm số trên trang đang xem.
pub(crate) fn numbered(digit: char, chosen: usize, count: usize) -> Option<usize> {
    let index = chosen / PAGE * PAGE + digit.to_digit(10).filter(|d| *d > 0)? as usize - 1;
    (index < count).then_some(index)
}

pub(crate) fn add_new(list: &mut Vec<String>, text: impl Into<String>) {
    let text = text.into();
    if !text.is_empty() && !list.contains(&text) {
        list.push(text);
    }
}
