// File SINH TỰ ĐỘNG bởi scripts/gen_en_top_words (nguồn: google-10000-english).
// Top từ tiếng Anh phổ biến — segment_oov ưu tiên biên cắt tạo từ thật
// ("fine|tune" thắng "fin|etune", "family|app" thắng "famil|yapp").
//
// Ctrl-Alt-Kit: danh sách nằm trong top_words.txt thay vì viết thẳng trong mã,
// vì rustc mất hơn 10 phút để biên dịch một mảng lớn như vậy.
use once_cell::sync::Lazy;
use std::collections::HashSet;

pub static EN_TOP_WORDS: Lazy<HashSet<&'static str>> = Lazy::new(|| include_str!("top_words.txt").lines().collect());
