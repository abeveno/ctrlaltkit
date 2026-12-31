//! Lấy dấu ấn giọng của người nói trong video, để giọng AI tiếng Việt nghe giống người ấy.

use anyhow::{Context, Result, bail};

use super::Line;
use super::sound::{Mel, Pcm};
use crate::components;
use crate::narrate::Timbre;
use crate::neural::{Net, cores, numbers, tensor};

/// Bộ mã hoá nhận 48 kHz, mỗi khung 80 ms.
pub const RATE: u32 = 48_000;
const FRAME: usize = 3840;
const BOOKS: usize = 16;
/// Ít tiếng hơn mức này thì giọng không giống.
const LEAST: f64 = 2.5;
const ENOUGH: f64 = 8.0;

/// Những quãng chỉ có một mình người này nói, câu dài trước. Rỗng nếu người ấy nói quá ít.
pub fn ranges(lines: &[Line], person: usize) -> Vec<(f64, f64)> {
    let mut own: Vec<&Line> = lines.iter().filter(|l| l.person == person && l.alone >= 0.8 && l.end - l.start >= 1.0).collect();
    own.sort_by(|a, b| (b.end - b.start).total_cmp(&(a.end - a.start)));
    let mut total = 0.0;
    let mut chosen = Vec::new();
    for line in own {
        if total >= ENOUGH {
            break;
        }
        let end = line.end.min(line.start + ENOUGH - total);
        total += end - line.start;
        chosen.push((line.start, end));
    }
    if total < LEAST {
        return Vec::new();
    }
    chosen.sort_by(|a, b| a.0.total_cmp(&b.0));
    chosen
}

/// `low` là tiếng 16 kHz, `high` là chính tiếng đó ở 48 kHz.
pub fn learn(low: &mut Pcm, high: &mut Pcm, ranges: &[(f64, f64)]) -> Result<Timbre> {
    let folder = components::require("timbre")?;
    let collect = |sound: &mut Pcm| -> Result<Vec<f32>> {
        let mut all = Vec::new();
        for (start, end) in ranges {
            all.extend(sound.seconds(*start, *end)?);
        }
        Ok(all)
    };
    let (small, mut large) = (collect(low)?, collect(high)?);

    let features = Mel::kaldi().normalized(&small);
    let frames = (features.len() / 80) as i64;
    let mut net = Net::open(&folder.join("speaker_encoder.onnx"), cores())?;
    let outputs = net.run(vec![("input", tensor(&[1, frames, 80], features)?.into())])?;
    let speaker = numbers::<f32>(&outputs.first().context("no voice")?.1)?.1.to_vec();

    let peak = large.iter().fold(1e-4f32, |m, v| m.max(v.abs()));
    large.iter_mut().for_each(|v| *v *= 0.7 / peak);
    large.resize(large.len().next_multiple_of(FRAME), 0.0);
    let length = large.len();
    let both: Vec<f32> = large.iter().chain(&large).copied().collect();
    let mut net = Net::open(&folder.join("moss_audio_tokenizer_encode.onnx"), cores())?;
    let outputs = net.run(vec![("waveform", tensor(&[1, 2, length as i64], both)?.into()), ("input_lengths", tensor(&[1], vec![length as i32])?.into())])?;
    let codes = &outputs.first().context("no codes")?.1;
    let mut codes: Vec<usize> = match (numbers::<i64>(codes), numbers::<i32>(codes)) {
        (Ok((_, codes)), _) => codes.iter().map(|c| *c as usize).collect(),
        (_, Ok((_, codes))) => codes.iter().map(|c| *c as usize).collect(),
        _ => bail!("unexpected codes"),
    };
    codes.truncate(length / FRAME * BOOKS);
    Ok(Timbre { speaker, codes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_come_from_clean_lines() {
        let line = |start: f64, end: f64, person, alone| Line { start, end, person, alone, ..Line::default() };
        let lines = [line(0.0, 2.0, 0, 1.0), line(3.0, 9.0, 0, 0.9), line(9.0, 20.0, 0, 0.3), line(20.0, 25.0, 1, 1.0), line(30.0, 32.0, 2, 1.0)];
        assert_eq!(ranges(&lines, 0), [(0.0, 2.0), (3.0, 9.0)]);
        assert_eq!(ranges(&lines, 1), [(20.0, 25.0)]);
        assert!(ranges(&lines, 2).is_empty() && ranges(&lines, 3).is_empty());
        assert_eq!(ranges(&[line(0.0, 30.0, 0, 1.0)], 0), [(0.0, 8.0)]);
    }
}
