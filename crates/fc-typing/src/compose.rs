//! Một từ đang gõ dở.

/// Bộ gõ thay chữ ngay tại chỗ: mỗi phím làm từ đang gõ thành một dãy chữ khác.
pub trait Compose: Send {
    /// Thêm một phím. `false`: phím này kết thúc từ, chưa được thêm.
    fn push(&mut self, c: char) -> bool;
    fn text(&self) -> String;
    /// Xoá chữ cuối đang thấy.
    fn backspace(&mut self);
    fn is_empty(&self) -> bool;
    /// Khi từ đã xong: chữ cần thay vào nếu từ đang thấy là sai.
    fn corrected(&self) -> Option<String> {
        None
    }
    /// Từ đang thấy đúng là một từ của ngôn ngữ này.
    fn is_word(&self) -> bool {
        false
    }
}
