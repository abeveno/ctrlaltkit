//! Mô hình dữ liệu dùng chung giữa ứng dụng và menu chuột phải.
//!
//! Crate này cố ý rất nhẹ (chỉ phụ thuộc bộ đọc XML) vì nó được nạp vào `explorer.exe`.

pub mod formats;
pub mod lang;
pub mod menu;
pub mod paths;
pub mod preset;
pub mod settings;
pub mod shell;
pub mod tools;

pub use formats::{Category, OutputType};
pub use preset::{PostAction, Preset, keys};
pub use settings::{HardwareAcceleration, Settings};
