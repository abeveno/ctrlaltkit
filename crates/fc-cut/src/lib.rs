//! Cắt, ghép và sửa video, âm thanh mà không mã hoá lại, theo các tính năng của LosslessCut.
//!
//! Mọi thời điểm tính bằng giây từ đầu file, giống cách ffmpeg hiểu `-ss`.

pub mod detect;
pub mod export;
pub mod formats;
pub mod images;
mod json5;
pub mod keyframes;
pub mod media;
pub mod merge;
pub mod run;
pub mod segments;
pub mod template;
pub mod time;
pub mod tracks;

pub use media::{Kind, Media, Stream};
pub use run::Control;
pub use segments::Segment;
