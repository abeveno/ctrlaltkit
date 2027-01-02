//! Chụp và quay màn hình: vùng chọn, chụp cuộn, thanh công cụ, chú thích và bộ quay.

pub mod annotate;
#[cfg(windows)]
pub mod capture;
mod color;
pub mod config;
pub mod effects;
mod geometry;
pub mod icons;
pub mod ocr;
pub mod output;
#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub mod panel;
#[cfg(windows)]
pub mod record;
#[cfg(not(windows))]
#[path = "record/encoder.rs"]
pub mod record;
#[cfg(windows)]
pub mod screen;
#[cfg(windows)]
pub mod scroll;
pub mod stitch;
#[cfg(windows)]
pub mod tools;
#[cfg(target_os = "macos")]
#[path = "tools/mac.rs"]
pub mod tools;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "tools/linux.rs"]
pub mod tools;
#[cfg(windows)]
pub mod window;

pub use geometry::Rect;

pub use fc_model::lang::tr;
