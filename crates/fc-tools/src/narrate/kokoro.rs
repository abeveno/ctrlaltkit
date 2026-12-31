//! Kokoro: một mô hình nhỏ đọc được nhiều thứ tiếng, 24 kHz.
//!
//! Mô hình còn có giọng Nhật, nhưng phải có từ điển mới biết cách đọc chữ Hán trong tiếng Nhật nên chưa dùng.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

use super::chinese::Chinese;
use super::espeak::{self, Espeak};
use super::{Piece, Reader, Timbre, chunks};
use crate::neural::{Net, numbers, tensor};

const RATE: u32 = 24_000;
/// Mô hình nhận nhiều nhất 510 âm vị; dài quá thì giọng nhanh và bẹt dần.
const LONGEST: usize = 510;
const STYLE: usize = 256;

pub struct Kokoro {
    folder: PathBuf,
    language: Language,
    net: Net,
    vocabulary: HashMap<char, i64>,
    /// Với mỗi độ dài đoạn đọc có một dòng riêng.
    voice: Vec<f32>,
}

enum Language {
    English { espeak: Espeak, british: bool },
    Other(Espeak),
    Chinese(Chinese),
}

impl Kokoro {
    /// Chữ đầu trong tên giọng cho biết ngôn ngữ, ví dụ `af_heart` là tiếng Anh Mỹ.
    pub fn open(folder: &Path, voice: &str, threads: usize) -> Result<Kokoro> {
        let espeak = |name: &str| Espeak::open(folder, name);
        let language = match voice.chars().next() {
            Some('a') => Language::English { espeak: espeak("en-us")?, british: false },
            Some('b') => Language::English { espeak: espeak("en")?, british: true },
            Some('e') => Language::Other(espeak("es")?),
            Some('f') => Language::Other(espeak("fr")?),
            Some('h') => Language::Other(espeak("hi")?),
            Some('i') => Language::Other(espeak("it")?),
            Some('p') => Language::Other(espeak("pt-br")?),
            Some('z') => Language::Chinese(Chinese::open(folder)?),
            _ => bail!("unknown voice {voice}"),
        };
        let tokenizer: Value = serde_json::from_slice(&std::fs::read(folder.join("tokenizer.json"))?)?;
        let vocabulary = tokenizer["model"]["vocab"].as_object().context("no vocabulary")?.iter().filter_map(|(k, v)| Some((k.chars().next()?, v.as_i64()?))).collect();
        Ok(Kokoro { folder: folder.to_owned(), language, net: Net::open(&folder.join("model.onnx"), threads)?, vocabulary, voice: read_voice(folder, voice)? })
    }

    fn sounds(&self, text: &str) -> Result<String> {
        let sounds = match &self.language {
            Language::English { espeak, british } => espeak::english(&espeak.phonemize(&espeak::spell_english(&chunks::without_dots(text)))?, *british),
            Language::Other(espeak) => espeak::other(&espeak.phonemize(&chunks::without_dots(text).replace('।', "."))?),
            Language::Chinese(chinese) => chinese.phonemize(text),
        };
        let known: String = sounds.chars().filter(|c| self.vocabulary.contains_key(c)).collect();
        Ok(tidy(&known))
    }
}

fn read_voice(folder: &Path, voice: &str) -> Result<Vec<f32>> {
    let bytes = std::fs::read(folder.join(format!("{voice}.bin"))).with_context(|| voice.to_owned())?;
    let voice: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    ensure!(voice.len() == LONGEST * STYLE, "unexpected voice size");
    Ok(voice)
}

/// Gộp khoảng trắng và bỏ khoảng trắng trước dấu câu.
pub fn tidy(sounds: &str) -> String {
    let mut text = sounds.split_whitespace().collect::<Vec<_>>().join(" ");
    for mark in [",", ".", "!", "?", ":", ";", "”", ")", "…"] {
        text = text.replace(&format!(" {mark}"), mark);
    }
    text.replace("“ ", "“").replace("( ", "(")
}

impl Reader for Kokoro {
    fn rate(&self) -> u32 {
        RATE
    }

    fn pieces(&mut self, paragraph: &str) -> Result<Vec<Piece>> {
        // Mỗi chữ Hán thành nhiều âm vị hơn hẳn chữ Latinh.
        let limit = if matches!(self.language, Language::Chinese(_)) { 60 } else { 250 };
        let mut parts = chunks::pack(&chunks::sentences(paragraph), limit);
        parts.retain(|p| p.chars().any(char::is_alphanumeric));
        chunks::merge_short(&mut parts, limit / 12);
        let mut pieces = Vec::new();
        for part in parts {
            let sounds = self.sounds(&part)?;
            let gap = chunks::gap_after(&part);
            let all: Vec<char> = sounds.chars().collect();
            for piece in all.chunks(LONGEST - 1) {
                pieces.push(Piece { sounds: piece.iter().collect(), gap });
            }
        }
        pieces.retain(|p| p.sounds.chars().any(char::is_alphabetic));
        Ok(pieces)
    }

    fn say(&mut self, sounds: &str) -> Result<Vec<f32>> {
        let mut ids: Vec<i64> = sounds.chars().filter_map(|c| self.vocabulary.get(&c).copied()).collect();
        ids.truncate(LONGEST - 1);
        let style = self.voice[ids.len() * STYLE..(ids.len() + 1) * STYLE].to_vec();
        ids.insert(0, 0);
        ids.push(0);
        let outputs = self.net.run(vec![
            ("input_ids", tensor(&[1, ids.len() as i64], ids)?.into()),
            ("style", tensor(&[1, STYLE as i64], style)?.into()),
            ("speed", tensor(&[1], vec![1f32])?.into()),
        ])?;
        let sound = outputs.first().context("the model returned nothing")?;
        Ok(numbers::<f32>(&sound.1)?.1.to_vec())
    }

    fn change(&mut self, voice: &str, _timbre: Option<&Timbre>) -> Result<()> {
        self.voice = read_voice(&self.folder, voice)?;
        Ok(())
    }
}
