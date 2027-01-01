//! Bộ gõ cho từng ngôn ngữ. Không gọi Windows, nên mọi luật gõ thử được bằng test; `fc-keys` đưa phím vào và gửi chữ ra.

pub mod accents;
pub mod charset;
pub mod compose;
pub mod hangul;
pub mod import;
pub mod vietnamese;
pub mod dictionary;
pub mod romaji;
pub mod sentence;
pub mod chinese;
pub mod convert;
pub mod japanese;
pub mod config;
pub mod typist;

pub use config::{Charset, Macro, Method, Toggle, Typing};
