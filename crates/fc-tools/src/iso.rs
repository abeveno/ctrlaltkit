//! Đọc file ISO bằng cách gắn nó thành đĩa chỉ đọc. Cách này đọc được cả UDF, thứ mà `tar` không đọc.

#[cfg(target_os = "macos")]
#[path = "iso/mac.rs"]
mod system;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "iso/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "iso/win.rs"]
mod system;

pub use system::Disc;
