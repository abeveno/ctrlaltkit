//! Mô hình dữ liệu dùng chung giữa ứng dụng và menu chuột phải.
//!
//! Crate này cố ý rất nhẹ (chỉ phụ thuộc bộ đọc XML) vì nó được nạp vào `explorer.exe`.

pub mod formats;
pub mod lang;
pub mod menu;
pub mod paths;
pub mod preset;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod programs;
pub mod recipe;
pub mod settings;
pub mod shell;
pub mod store;
pub mod tools;
pub mod watch;

pub use formats::{Category, OutputType};
pub use preset::{PostAction, Preset, keys};
pub use recipe::Recipe;
pub use settings::{HardwareAcceleration, Settings};

/// Các tên gần với chữ đã gõ, giống nhất trước, để gợi ý khi gõ sai.
pub fn closest(typed: &str, names: impl IntoIterator<Item = String>) -> Vec<String> {
    let wanted = typed.trim().to_lowercase();
    let score = |name: &str| if name.contains(&wanted) || wanted.contains(name) { 0 } else { distance(name, &wanted) };
    let mut found: Vec<(usize, String)> = names.into_iter().map(|n| (score(&n.to_lowercase()), n)).filter(|(d, _)| *d <= 1 + wanted.chars().count() / 5).collect();
    found.sort_by_key(|(distance, _)| *distance);
    found.into_iter().map(|(_, name)| name).take(5).collect()
}

/// Số chữ phải thêm, bớt hoặc đổi để thành chữ kia.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let changed = corner + usize::from(x != *y);
            corner = row[j + 1];
            row[j + 1] = changed.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
