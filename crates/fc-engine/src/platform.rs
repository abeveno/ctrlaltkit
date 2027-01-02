//! Các lời gọi hệ điều hành dùng trong bộ chuyển đổi. Hai bản có cùng các hàm.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

#[cfg(target_os = "macos")]
#[path = "platform/mac.rs"]
mod system;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "platform/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "platform/win.rs"]
mod system;

pub use system::*;

/// Đường dẫn tạm chưa tồn tại, không trùng giữa các luồng và các tiến trình.
pub fn temporary_file(suffix: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("fileconverter-{}-{nanos:08x}-{id}-{suffix}", std::process::id()))
}

/// Xoá file tạm khi ra khỏi phạm vi.
pub struct TemporaryFile(pub PathBuf);

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
