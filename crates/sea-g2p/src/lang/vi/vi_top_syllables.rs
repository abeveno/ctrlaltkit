// File SINH TỰ ĐỘNG bởi scripts/gen_top_syllables (nguồn: tần suất vi_50k).
// Skeleton (bỏ dấu) của các âm tiết Việt phổ biến nhất — splitter dùng để
// phân định cách cắt: "tin|hoc" (cả hai phổ biến) thắng "ti|nhoc".
//
// Ctrl-Alt-Kit: danh sách nằm trong vi_top_syllables.txt thay vì viết thẳng trong mã,
// vì rustc mất hơn 10 phút để biên dịch một mảng lớn như vậy.
use once_cell::sync::Lazy;
use std::collections::HashSet;

pub static VI_TOP_SYLLABLES: Lazy<HashSet<&'static str>> = Lazy::new(|| include_str!("vi_top_syllables.txt").lines().collect());
