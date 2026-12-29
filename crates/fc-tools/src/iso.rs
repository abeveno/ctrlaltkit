//! Đọc file ISO bằng cách gắn nó thành đĩa chỉ đọc. Cách này đọc được cả UDF, thứ mà `tar` không đọc.

#[cfg(not(windows))]
#[path = "iso/mac.rs"]
mod system;
#[cfg(windows)]
#[path = "iso/win.rs"]
mod system;

pub use system::Disc;
