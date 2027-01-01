//! Supertonic 3: một mô hình đọc thẳng từ chữ viết, không cần bộ phiên âm. Dùng cho tiếng Indonesia, Hàn, Nhật và Bồ Đào Nha.
//!
//! Cách xử lý chữ theo mã mẫu của Supertone (giấy phép MIT).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use super::random::Random;
use super::{Piece, Reader, Timbre, chunks};
use crate::neural::{Net, numbers, tensor};

const RATE: u32 = 44_100;
/// Một khung của mô hình: 512 mẫu, gộp 6 khung làm một.
const FRAME: usize = 512 * 6;
const DEPTH: usize = 24 * 6;
/// Số bước khử nhiễu: nhiều hơn thì chậm hơn mà nghe không khác.
const STEPS: usize = 8;

pub struct Supertonic {
    folder: PathBuf,
    /// Mã ngôn ngữ mà mô hình dùng.
    language: &'static str,
    /// Mã của từng ký tự Unicode; `-1` là mô hình không biết.
    letters: Vec<i64>,
    duration: Net,
    text: Net,
    sound: Net,
    vocoder: Net,
    voice: Voice,
}

struct Voice {
    sound: Style,
    duration: Style,
}

struct Style {
    shape: Vec<i64>,
    data: Vec<f32>,
}

impl Style {
    fn read(value: &Value) -> Result<Style> {
        fn flatten(value: &Value, out: &mut Vec<f32>) {
            match value {
                Value::Array(items) => items.iter().for_each(|v| flatten(v, out)),
                other => out.extend(other.as_f64().map(|v| v as f32)),
            }
        }
        let shape: Vec<i64> = value["dims"].as_array().context("no voice size")?.iter().filter_map(Value::as_i64).collect();
        let mut data = Vec::new();
        flatten(&value["data"], &mut data);
        ensure!(!shape.is_empty() && shape.iter().product::<i64>() == data.len() as i64, "unexpected voice size");
        Ok(Style { shape, data })
    }
}

fn read_voice(folder: &Path, voice: &str) -> Result<Voice> {
    let value: Value = serde_json::from_slice(&std::fs::read(folder.join(format!("{voice}.json"))).with_context(|| voice.to_owned())?)?;
    Ok(Voice { sound: Style::read(&value["style_ttl"])?, duration: Style::read(&value["style_dp"])? })
}

impl Supertonic {
    pub fn open(folder: &Path, voice: &str, language: &'static str, threads: usize) -> Result<Supertonic> {
        let net = |name: &str| Net::open(&folder.join(name), threads);
        Ok(Supertonic {
            language,
            letters: serde_json::from_slice(&std::fs::read(folder.join("unicode_indexer.json"))?)?,
            duration: net("duration_predictor.onnx")?,
            text: net("text_encoder.onnx")?,
            sound: net("vector_estimator.onnx")?,
            vocoder: net("vocoder.onnx")?,
            voice: read_voice(folder, voice)?,
            folder: folder.to_owned(),
        })
    }

    fn code(&self, c: char) -> i64 {
        self.letters.get(c as usize).copied().unwrap_or(-1)
    }
}

/// Đưa chữ về dạng mô hình đã học: tách dấu, đổi ký hiệu lạ thành khoảng trắng hoặc dấu quen thuộc.
fn clean(text: &str) -> String {
    let mut plain = String::new();
    for c in text.nfkd() {
        match c {
            '–' | '‑' | '—' | '−' => plain.push('-'),
            '“' | '”' | '«' | '»' => plain.push('"'),
            '‘' | '’' | '´' | '`' => plain.push('\''),
            '_' | '[' | ']' | '|' | '/' | '#' | '→' | '←' | '\\' | '*' => plain.push(' '),
            c => plain.push(c),
        }
    }
    let mut text = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    for mark in [",", ".", "!", "?", ";", ":"] {
        text = text.replace(&format!(" {mark}"), mark);
    }
    if text.chars().last().is_some_and(char::is_alphanumeric) {
        text.push('.');
    }
    text
}

/// Viết "12,5%", "R$ 45,00", "Rp15.000" thành lời: mô hình đọc ký hiệu cạnh con số rất hay sai.
fn spoken(text: &str, language: &str) -> String {
    let (percent, point) = match language {
        "id" => (" persen", ','),
        "pt" => (" por cento", ','),
        "ko" => ("퍼센트", '.'),
        "ja" => ("パーセント", '.'),
        _ => (" percent", '.'),
    };
    let comma = match language {
        "pt" => Some(" vírgula "),
        "id" => Some(" koma "),
        _ => None,
    };
    let text = text.replace('％', "%").replace('￥', "¥");
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        // "A4" là một tên, còn "は20%" thì con số đứng riêng.
        let inside = at > 0 && chars[at - 1].is_alphanumeric() && !fc_capture::ocr::is_asian(chars[at - 1]) && !out.ends_with("Rp");
        if !chars[at].is_ascii_digit() || inside {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let start = at;
        while at < chars.len() && (chars[at].is_ascii_digit() || matches!(chars[at], '.' | ',') && chars.get(at + 1).is_some_and(char::is_ascii_digit)) {
            at += 1;
        }
        let number: String = chars[start..at].iter().collect();
        let (whole, part) = match number.rsplit_once(point) {
            Some((whole, part)) if !whole.contains(point) => (whole.to_owned(), Some(part.to_owned())),
            _ => (number.clone(), None),
        };
        let before = out.trim_end();
        let money = ["R$", "US$", "Rp", "₩", "¥", "$", "€"].into_iter().find(|m| before.ends_with(m));
        let words = |whole: &str, part: Option<&str>| match (part, comma) {
            (Some(part), Some(comma)) => format!("{whole}{comma}{part}"),
            (Some(part), None) => format!("{whole}{point}{part}"),
            (None, _) => whole.to_owned(),
        };
        if let Some(money) = money {
            let keep = before.len() - money.len();
            out.truncate(keep);
            let name = match (money, language) {
                ("R$", "pt") => "reais",
                ("Rp", _) => "rupiah",
                ("₩", "ko") => "원",
                ("₩", _) => "won",
                ("¥", "ja") => "円",
                ("¥", "ko") => "엔",
                ("¥", _) => "yen",
                ("€", "ko") => "유로",
                ("€", "ja") => "ユーロ",
                ("€", _) => "euro",
                (_, "pt") => "dólares",
                (_, "id") => "dolar",
                (_, "ko") => "달러",
                (_, "ja") => "ドル",
                _ => "dollars",
            };
            let gap = if matches!(language, "ja" | "ko") { "" } else { " " };
            let part = part.filter(|p| p.chars().any(|c| c != '0'));
            match (part.as_deref(), language, money) {
                (Some(cents), "pt", "R$") if cents.len() == 2 => out.push_str(&format!("{whole} reais e {cents} centavos")),
                (part, ..) => {
                    // "R$ 2,5 milhões": tên tiền đứng sau chữ "milhões".
                    let rest: String = chars[at..].iter().collect();
                    let scale = ["milhões", "milhão", "bilhões", "bilhão", "juta", "miliar", "triliun", "ribu", "million", "billion"].into_iter().find(|w| rest.trim_start().starts_with(w));
                    out.push_str(&words(&whole, part));
                    if let Some(scale) = scale {
                        let of = if language == "pt" { " de" } else { "" };
                        out.push_str(&format!(" {scale}{of}"));
                        at += rest.chars().take_while(|c| c.is_whitespace()).count() + scale.chars().count();
                    }
                    out.push_str(&format!("{gap}{name}"));
                }
            }
            continue;
        }
        let sign = chars[at..].iter().position(|c| *c != ' ').filter(|n| *n <= 1 && chars[at + n] == '%');
        match (sign, part.as_deref()) {
            (Some(skip), part) => {
                out.push_str(&words(&whole, part));
                out.push_str(percent);
                at += skip + 1;
            }
            (None, Some(part)) => out.push_str(&words(&whole, Some(part))),
            // Mốc ba chữ số: "1.500".
            (None, None) => out.push_str(&number),
        }
    }
    out
}

impl Reader for Supertonic {
    fn rate(&self) -> u32 {
        RATE
    }

    fn pieces(&mut self, paragraph: &str) -> Result<Vec<Piece>> {
        // Chữ Nhật, chữ Hàn dày hơn. Gộp nhiều câu Nhật vào một lượt thì mô hình hay bỏ mất câu.
        let limit = match self.language {
            "ja" => 50,
            "ko" => 120,
            _ => 280,
        };
        let mut parts = chunks::pack(&chunks::sentences(paragraph), limit);
        parts.retain(|p| p.chars().any(char::is_alphanumeric));
        chunks::merge_short(&mut parts, limit / 12);
        let mut pieces = Vec::new();
        for part in &parts {
            let known: String = clean(&spoken(part, self.language)).chars().filter(|c| self.code(*c) >= 0).collect();
            if known.chars().any(char::is_alphanumeric) {
                // Thẻ ngôn ngữ nằm luôn trong chữ, nên cùng một câu mà khác tiếng thì không lấy nhầm tiếng đã đọc.
                pieces.push(Piece { sounds: format!("<{0}>{known}</{0}>", self.language), gap: chunks::gap_after(part) });
            }
        }
        Ok(pieces)
    }

    fn say(&mut self, sounds: &str) -> Result<Vec<f32>> {
        let ids: Vec<i64> = sounds.chars().map(|c| self.code(c)).collect();
        let length = ids.len() as i64;
        let ids = || tensor(&[1, length], ids.clone());
        let mask = || tensor(&[1, 1, length], vec![1f32; length as usize]);
        let style = |style: &Style| tensor(&style.shape, style.data.clone());

        let outputs = self.duration.run(vec![("text_ids", ids()?.into()), ("style_dp", style(&self.voice.duration)?.into()), ("text_mask", mask()?.into())])?;
        let seconds = *numbers::<f32>(&outputs.first().context("no duration")?.1)?.1.first().context("no duration")?;
        ensure!(seconds.is_finite() && seconds > 0.0, "no duration");
        // Câu dài nhất chỉ chừng nửa phút; số lớn hơn hẳn là mô hình đoán sai.
        let samples = (seconds.min(120.0) * RATE as f32) as usize;
        let frames = samples.div_ceil(FRAME).max(1);

        let outputs = self.text.run(vec![("text_ids", ids()?.into()), ("style_ttl", style(&self.voice.sound)?.into()), ("text_mask", mask()?.into())])?;
        let (shape, meaning) = numbers::<f32>(&outputs.first().context("no text")?.1)?;

        let mut random = Random::new(sounds, 0);
        let mut latent: Vec<f32> = (0..DEPTH * frames).map(|_| random.normal()).collect();
        let size = [1, DEPTH as i64, frames as i64];
        for step in 0..STEPS {
            let outputs = self.sound.run(vec![
                ("noisy_latent", tensor(&size, latent)?.into()),
                ("text_emb", tensor(&shape, meaning.to_vec())?.into()),
                ("style_ttl", style(&self.voice.sound)?.into()),
                ("latent_mask", tensor(&[1, 1, frames as i64], vec![1f32; frames])?.into()),
                ("text_mask", mask()?.into()),
                ("current_step", tensor(&[1], vec![step as f32])?.into()),
                ("total_step", tensor(&[1], vec![STEPS as f32])?.into()),
            ])?;
            latent = numbers::<f32>(&outputs.first().context("no sound")?.1)?.1.to_vec();
        }
        let outputs = self.vocoder.run(vec![("latent", tensor(&size, latent)?.into())])?;
        let sound = numbers::<f32>(&outputs.first().context("no sound")?.1)?.1;
        Ok(sound[..samples.min(sound.len())].to_vec())
    }

    fn change(&mut self, voice: &str, _timbre: Option<&Timbre>) -> Result<()> {
        self.voice = read_voice(&self.folder, voice)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_are_read_as_words() {
        for (language, text, expected) in [
            ("pt", "O café subiu 12,5% e custa R$ 45,00.", "O café subiu 12 vírgula 5 por cento e custa 45 reais."),
            ("pt", "R$ 1.299,90 ou R$ 2,5 milhões", "1.299 reais e 90 centavos ou 2 vírgula 5 milhões de reais"),
            ("id", "Naik 3 % menjadi Rp15.000 per kilo, Rp 2,5 juta", "Naik 3 persen menjadi 15.000 rupiah per kilo, 2 koma 5 juta rupiah"),
            ("ja", "確率は20％、￥1,500です。", "確率は20パーセント、1,500円です。"),
            ("ko", "₩5,000, 3.5%", "5,000원, 3.5퍼센트"),
            ("en", "It costs $5.20, up 3%. Model A4, version 1.2.3", "It costs 5.20 dollars, up 3 percent. Model A4, version 1.2.3"),
        ] {
            assert_eq!(spoken(text, language), expected);
        }
    }

    #[test]
    fn text_is_cleaned() {
        assert_eq!(clean("Halo , dunia  – “apa kabar”"), "Halo, dunia - \"apa kabar\"");
        assert_eq!(clean("Selamat pagi"), "Selamat pagi.");
        assert_eq!(clean("「本」を読む。"), "「本」を読む。");
        // Chữ Hàn và chữ có dấu được tách rời từng nét.
        assert_eq!(clean("한").chars().count(), 4);
        assert_eq!(clean("ação.").chars().count(), 7);
    }
}
