//! Chữ tiếng Việt thành âm vị cho VieNeu-TTS: đọc số, ngày tháng, chữ viết tắt rồi tra từ điển.

use std::path::Path;

use anyhow::{Context, Result};
use sea_g2p_rs::g2p::G2PEngine;
use sea_g2p_rs::lang::vi::Normalizer;
use sea_g2p_rs::punc::apply_punc_norm;

use super::{Piece, chunks};

pub struct Phonemes {
    normalizer: Normalizer,
    engine: G2PEngine,
}

impl Phonemes {
    pub fn open(dictionary: &Path) -> Result<Phonemes> {
        let path = dictionary.to_str().context("unusual path")?;
        let engine = G2PEngine::new(path).with_context(|| dictionary.display().to_string())?;
        Ok(Phonemes { normalizer: Normalizer::new("vi", Some(path)), engine })
    }

    /// `limit` là số ký tự nhiều nhất mỗi phần, tính trên chữ đã đổi số thành lời.
    pub fn pieces(&self, paragraph: &str, limit: usize) -> Vec<Piece> {
        // Dấu câu cuối chỉ chốt một lần cho cả phần, nếu không "Thế à?" nằm giữa phần sẽ mất giọng hỏi.
        let sentences: Vec<String> = chunks::sentences(paragraph).iter().map(|s| self.normalizer.normalize(&chunks::without_dots(s), false)).collect();
        let mut parts: Vec<String> = chunks::pack(&sentences, limit).iter().map(|c| apply_punc_norm(c)).collect();
        parts.retain(|p| p.chars().any(char::is_alphanumeric));
        chunks::merge_short(&mut parts, 20);
        parts.iter().map(|p| Piece { sounds: apply_punc_norm(&self.engine.phonemize(p)), gap: chunks::gap_after(p) }).collect()
    }
}
