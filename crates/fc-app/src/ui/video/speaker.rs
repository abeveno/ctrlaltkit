//! Phát tiếng PCM 16 bit, hai kênh, 48 kHz ra loa. Hai bản có cùng các hàm.

#[cfg(target_os = "macos")]
#[path = "speaker/mac.rs"]
mod system;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "speaker/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "speaker/win.rs"]
mod system;

pub use system::Speaker;

/// Một phần hai mươi giây.
const BLOCK: usize = 48_000 * 4 / 20;
const BLOCKS: usize = 6;
