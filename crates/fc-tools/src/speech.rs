//! Đọc chữ thành tiếng bằng giọng đọc có sẵn của Windows.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use fc_capture::tr;
use fc_model::lang::{self, Language};
use windows::Media::SpeechSynthesis::{SpeechSynthesizer, VoiceInformation};
use windows::Storage::Streams::DataReader;
use windows::core::HSTRING;

use crate::Control;

#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub id: String,
    pub name: String,
    pub language: String,
}

pub fn voices() -> Vec<Voice> {
    let read = |v: VoiceInformation| -> windows::core::Result<Voice> {
        Ok(Voice { id: v.Id()?.to_string(), name: v.DisplayName()?.to_string(), language: v.Language()?.to_string() })
    };
    SpeechSynthesizer::AllVoices().map(|list| list.into_iter().filter_map(|v| read(v).ok()).collect()).unwrap_or_default()
}

/// Giọng hợp với ngôn ngữ của chữ.
pub fn voice_for(text: &str) -> Result<Voice> {
    let voices = voices();
    let wanted = crate::text::language_of(text);
    let speaks = |v: &&Voice| v.language.to_lowercase().split('-').next() == Some(wanted);
    // Tiếng Trung, Bồ Đào Nha có nhiều vùng: ưu tiên vùng của người dùng.
    let here = |v: &&Voice| Language::from_code(&v.language) == Some(lang::current());
    if let Some(voice) = voices.iter().filter(speaks).find(here).or(voices.iter().find(speaks)) {
        return Ok(voice.clone());
    }
    if wanted != "en" {
        let text = tr(
            "Windows has no voice for this language yet ({language}). Add it in Settings > Time & language > Speech > Add voices, then try again.",
            "Windows chưa có giọng đọc thứ tiếng này ({language}). Hãy thêm trong Cài đặt > Thời gian và ngôn ngữ > Giọng nói > Thêm giọng nói, rồi thử lại.",
        );
        bail!(text.replace("{language}", &crate::language_name(wanted)));
    }
    voices.into_iter().next().context(tr("Windows has no voice installed.", "Windows chưa cài giọng đọc nào."))
}

/// Chia ở cuối câu; bộ đọc giới hạn độ dài mỗi lần.
fn chunks(text: &str, limit: usize) -> Vec<String> {
    let mut chunks = vec![String::new()];
    for sentence in text.split_inclusive(['.', '!', '?', '\n', ';', '…']) {
        let mut rest = sentence;
        while !rest.is_empty() {
            let last = chunks.last_mut().expect("luôn có một đoạn");
            if last.len() + rest.len() <= limit {
                last.push_str(rest);
                break;
            }
            if last.is_empty() {
                // Một câu dài quá giới hạn: cắt ở khoảng trắng.
                let mut end = limit;
                while !rest.is_char_boundary(end) {
                    end -= 1;
                }
                let end = rest[..end].rfind(' ').filter(|i| *i > 0).unwrap_or(end);
                last.push_str(&rest[..end]);
                rest = &rest[end..];
            }
            chunks.push(String::new());
        }
    }
    chunks.retain(|c| c.chars().any(char::is_alphanumeric));
    chunks
}

/// Ghi WAV. Gọi trên luồng đã khởi tạo COM.
pub fn speak(text: &str, voice: &str, speed: f64, output: &Path, control: &Control) -> Result<()> {
    let synthesizer = SpeechSynthesizer::new()?;
    let found = SpeechSynthesizer::AllVoices()?.into_iter().find(|v| v.Id().is_ok_and(|id| id == voice));
    synthesizer.SetVoice(&found.context(tr("This voice is not installed.", "Giọng đọc này chưa được cài."))?)?;
    synthesizer.Options()?.SetSpeakingRate(speed.clamp(0.5, 6.0))?;

    let chunks = chunks(text, 3000);
    if chunks.is_empty() {
        bail!(tr("There is no text to read.", "Không có chữ để đọc."));
    }
    let mut file = std::io::BufWriter::new(std::fs::File::create(output)?);
    let mut header: Option<Vec<u8>> = None;
    let mut length = 0u64;
    for (index, chunk) in chunks.iter().enumerate() {
        control.check()?;
        let stream = synthesizer.SynthesizeTextToStreamAsync(&HSTRING::from(chunk.as_str()))?.get()?;
        let size = u32::try_from(stream.Size()?)?;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(size)?.get()?;
        let mut bytes = vec![0; size as usize];
        reader.ReadBytes(&mut bytes)?;
        let at = data_chunk(&bytes).context("unexpected speech format")?;
        if header.is_none() {
            file.write_all(&bytes[..at])?;
            header = Some(bytes[..at].to_vec());
        }
        file.write_all(&bytes[at..])?;
        length += (bytes.len() - at) as u64;
        control.set_progress((index + 1) as f64 / chunks.len() as f64 * 0.9);
    }
    file.flush()?;
    drop(file);
    // Sửa lại độ dài vì tiếng được nối từ nhiều đoạn.
    let mut header = header.unwrap_or_default();
    let count = header.len();
    header[count - 4..].copy_from_slice(&u32::try_from(length).unwrap_or(u32::MAX).to_le_bytes());
    header[4..8].copy_from_slice(&u32::try_from(length + count as u64 - 8).unwrap_or(u32::MAX).to_le_bytes());
    let mut file = std::fs::File::options().write(true).open(output)?;
    file.write_all(&header)?;
    Ok(())
}

/// Vị trí mẫu tiếng đầu tiên trong WAV.
fn data_chunk(bytes: &[u8]) -> Option<usize> {
    let mut at = 12;
    loop {
        let length = u32::from_le_bytes(bytes.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        if &bytes[at..at + 4] == b"data" {
            return Some(at + 8);
        }
        at += 8 + length + length % 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voices_survive_com_shutdown() {
        // Danh sách giọng được đọc nhiều lần, mỗi lần trên một luồng tự mở và đóng COM.
        for _ in 0..4 {
            std::thread::spawn(|| {
                let _com = fc_engine::platform::ComGuard::multithreaded();
                voices().len()
            })
            .join()
            .unwrap();
        }
    }

    #[test]
    fn long_text_is_split() {
        let text = "Câu một. Câu hai dài hơn một chút! ".repeat(20) + &"từ ".repeat(200);
        let parts = chunks(&text, 100);
        assert!(parts.iter().all(|p| p.len() <= 100));
        let letters = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).count();
        assert_eq!(parts.iter().map(|p| letters(p)).sum::<usize>(), letters(&text));
    }
}
