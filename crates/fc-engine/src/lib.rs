//! Bộ chuyển đổi: nhận danh sách file + preset, chạy song song và báo tiến độ.

pub mod books;
pub mod error;
pub mod ffmpeg;
mod heif;
pub mod image_io;
pub mod job;
mod jpeg;
#[cfg(target_os = "macos")]
mod mac;
pub mod office;
pub mod pdf;
pub mod platform;

pub use error::JobError;
pub use job::{Engine, EngineOptions, Job, Phase, State, Status};
