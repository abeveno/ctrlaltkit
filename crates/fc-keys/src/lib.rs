//! Đổi phím, phím tắt riêng, bộ gõ và giữ máy thức: những việc cần một chương trình chạy nền suốt.
//!
//! `engine` quyết định một phím thành gì mà không đụng tới Windows; `hook` bắt phím thật và gửi kết quả.

#[cfg(windows)]
pub mod awake;
pub mod config;
pub mod engine;
#[cfg(windows)]
pub mod hook;
pub mod keys;
pub mod powertoys;
#[cfg(windows)]
pub mod recorder;
#[cfg(windows)]
mod secret;
#[cfg(windows)]
mod typing;

pub use config::{Awake, Combo, Config, Mode, Remap, Shortcut, Target};
