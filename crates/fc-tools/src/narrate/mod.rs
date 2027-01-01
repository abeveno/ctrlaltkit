//! Đọc chữ thành tiếng bằng mô hình AI: VieNeu-TTS cho tiếng Việt, Supertonic cho tiếng Indonesia, Hàn, Nhật, Bồ Đào Nha, Kokoro cho các tiếng khác.

pub mod chunks;
mod chinese;
mod espeak;
pub mod kokoro;
mod npz;
mod random;
pub mod supertonic;
pub mod turbo;
mod vietnamese;
pub mod voices;

use anyhow::Result;

/// Khoảng nghỉ sau một đoạn đọc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    Clause,
    Sentence,
    Paragraph,
}

impl Gap {
    /// Khoảng nghỉ nghe được, tính bằng giây.
    pub fn seconds(self) -> f64 {
        match self {
            Gap::Clause => 0.3,
            Gap::Sentence => 0.5,
            Gap::Paragraph => 0.7,
        }
    }
}

/// Một đoạn vừa sức mô hình, đã đổi thành âm vị.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub sounds: String,
    pub gap: Gap,
}

pub trait Reader: Send {
    /// Số mẫu tiếng mỗi giây.
    fn rate(&self) -> u32;
    /// Chia một đoạn văn thành các phần để đọc.
    fn pieces(&mut self, paragraph: &str) -> Result<Vec<Piece>>;
    fn say(&mut self, sounds: &str) -> Result<Vec<f32>>;
    /// Đổi giọng mà không phải nạp lại mô hình. Giọng mới phải cùng ngôn ngữ.
    fn change(&mut self, _voice: &str, _timbre: Option<&Timbre>) -> Result<()> {
        anyhow::bail!("this voice cannot be changed")
    }
}

/// Dấu ấn giọng của một người thật, lấy từ vài giây tiếng nói.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Timbre {
    pub speaker: Vec<f32>,
    /// Đoạn tiếng mẫu đã mã hoá, mỗi khung 16 mã.
    pub codes: Vec<usize>,
}
