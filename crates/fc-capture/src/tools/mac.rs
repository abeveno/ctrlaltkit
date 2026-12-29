//! Trên macOS chưa có các công cụ màn hình; chỉ giữ những gì phần khác của ứng dụng dùng tới.

use std::process::{Command, Stdio};

pub use crate::color::{COLOR_FORMATS, format_color};

/// Thông báo ngắn của hệ thống.
pub fn toast(text: &str, _milliseconds: u64) {
    // Nội dung đi qua tham số, không ghép vào câu lệnh.
    let script = "on run arguments\ndisplay notification (item 1 of arguments) with title \"Ctrl-Alt-Kit\"\nend run";
    let _ = Command::new("/usr/bin/osascript").args(["-e", script, "--", text]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}
