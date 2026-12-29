// File SINH TỰ ĐỘNG bởi scripts/gen_top_syllables (nguồn: Viet74K).
// Bigram skeleton của từ ghép 2 âm tiết ("tin hoc", "khi tuong") — splitter
// cộng điểm khi cách cắt tạo đúng từ ghép, phân định "tin|hoc" vs "ti|nhoc".
//
// Ctrl-Alt-Kit: danh sách nằm trong vi_bigrams.txt thay vì viết thẳng trong mã,
// vì rustc mất hơn 10 phút để biên dịch một mảng lớn như vậy.
use once_cell::sync::Lazy;
use std::collections::HashSet;

pub static VI_BIGRAMS: Lazy<HashSet<&'static str>> = Lazy::new(|| include_str!("vi_bigrams.txt").lines().collect());
