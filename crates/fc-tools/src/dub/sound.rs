//! Đọc tiếng trong file tạm và đổi thành phổ mel cho các mô hình.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, ensure};
use fc_cut::run as ffmpeg;
use fc_engine::platform::{TemporaryFile, temporary_file};
use realfft::{RealFftPlanner, RealToComplex};

use crate::Control;

/// Tiếng một kênh, 16 bit, nằm trong file tạm: phim dài mấy giờ cũng không tốn bộ nhớ.
pub struct Pcm {
    file: File,
    pub rate: u32,
    pub samples: usize,
    _temporary: TemporaryFile,
}

impl Pcm {
    pub fn decode(source: &Path, rate: u32, duration: f64, share: (f64, f64), control: &Control) -> Result<Pcm> {
        let temporary = TemporaryFile(temporary_file("sound.pcm"));
        let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
        command.args(["-loglevel", "error", "-i"]).arg(source);
        command.args(["-map", "0:a:0", "-af", "aresample=async=1:first_pts=0", "-ac", "1", "-ar", &rate.to_string(), "-f", "s16le"]).arg(&temporary.0);
        ffmpeg::run(&mut command, duration, share, control)?;
        let file = File::open(&temporary.0)?;
        let samples = file.metadata()?.len() as usize / 2;
        Ok(Pcm { file, rate, samples, _temporary: temporary })
    }

    /// `count` mẫu bắt đầu từ `from`; phần nằm ngoài file là im lặng.
    pub fn read(&mut self, from: isize, count: usize) -> Result<Vec<f32>> {
        let mut sound = vec![0f32; count];
        let start = from.max(0) as usize;
        let end = (from + count as isize).clamp(0, self.samples as isize) as usize;
        if start < end {
            let mut bytes = vec![0u8; (end - start) * 2];
            self.file.seek(SeekFrom::Start(start as u64 * 2))?;
            self.file.read_exact(&mut bytes)?;
            let place = (start as isize - from) as usize;
            for (value, pair) in sound[place..].iter_mut().zip(bytes.chunks_exact(2)) {
                *value = f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0;
            }
        }
        Ok(sound)
    }

    pub fn seconds(&mut self, start: f64, end: f64) -> Result<Vec<f32>> {
        let at = |time: f64| (time * f64::from(self.rate)).round() as isize;
        let (from, to) = (at(start), at(end));
        self.read(from, (to - from).max(0) as usize)
    }
}

/// Độ to trung bình, chỉ tính những quãng 20 ms có tiếng.
pub fn loudness(sound: &[f32], rate: u32) -> f32 {
    let frames = sound.chunks((rate / 50) as usize).map(|f| f.iter().map(|v| v * v).sum::<f32>() / f.len() as f32);
    let frames: Vec<f32> = frames.collect();
    let top = frames.iter().copied().fold(0f32, f32::max);
    // Nhỏ hơn chỗ to nhất 25 dB thì coi là khoảng nghỉ.
    let (sum, count) = frames.iter().filter(|p| **p > top * 0.003).fold((0f32, 0usize), |(s, n), p| (s + p, n + 1));
    if count == 0 { 0.0 } else { (sum / count as f32).sqrt() }
}

/// Cao độ giọng nói (Hz), lấy ở giữa mọi quãng có thanh. `None` khi quá ít.
pub fn pitch(sound: &[f32], rate: u32) -> Option<f32> {
    let (window, hop) = ((rate as f32 * 0.04) as usize, (rate as f32 * 0.02) as usize);
    let (shortest, longest) = ((rate / 400) as usize, (rate / 70) as usize);
    let mut found = Vec::new();
    let mut at = 0;
    let level = loudness(sound, rate);
    while at + window + longest < sound.len() {
        let one = &sound[at..at + window];
        at += hop;
        let energy: f32 = one.iter().map(|v| v * v).sum();
        if (energy / window as f32).sqrt() < level * 0.4 || energy < 1e-6 {
            continue;
        }
        let start = at - hop;
        let score = |lag: usize| -> f32 {
            let other = &sound[start + lag..start + lag + window];
            let power: f32 = other.iter().map(|v| v * v).sum();
            one.iter().zip(other).map(|(a, b)| a * b).sum::<f32>() / (energy * power).sqrt().max(1e-9)
        };
        let scores: Vec<f32> = (shortest..longest).map(score).collect();
        let best = scores.iter().copied().fold(0f32, f32::max);
        if best < 0.6 {
            continue;
        }
        // Chu kỳ gấp đôi cũng khớp gần bằng: lấy đỉnh đầu tiên đủ cao.
        let lag = (1..scores.len() - 1).find(|i| scores[*i] > best * 0.9 && scores[*i] >= scores[i - 1] && scores[*i] >= scores[i + 1]);
        found.extend(lag.map(|l| rate as f32 / (l + shortest) as f32));
    }
    found.sort_by(f32::total_cmp);
    (found.len() >= 8).then(|| found[found.len() / 2])
}

/// Đổi tiếng 16 kHz thành phổ mel.
pub struct Mel {
    fourier: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// Mỗi dải: tần số đầu tiên và các hệ số.
    bands: Vec<(usize, Vec<f32>)>,
}

const SIZE: usize = 512;
const WINDOW: usize = 400;
pub const HOP: usize = 160;

impl Mel {
    fn new(window: impl Fn(f64) -> f64, bands: Vec<Vec<f32>>) -> Mel {
        let window = (0..WINDOW).map(|i| window(0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (WINDOW - 1) as f64).cos()) as f32).collect();
        let bands = bands.into_iter().map(|b| {
            let first = b.iter().position(|v| *v > 0.0).unwrap_or(0);
            let last = b.iter().rposition(|v| *v > 0.0).map_or(first, |l| l + 1);
            (first, b[first..last].to_vec())
        });
        Mel { fourier: RealFftPlanner::new().plan_fft_forward(SIZE), window, bands: bands.collect() }
    }

    /// 128 dải theo thang Slaney, cho mô hình nhận người nói.
    pub fn slaney() -> Mel {
        const COUNT: usize = 128;
        let hertz = |mel: f64| if mel < 15.0 { mel * 200.0 / 3.0 } else { 1000.0 * ((mel - 15.0) * 6.4f64.ln() / 27.0).exp() };
        let top = 15.0 + 8f64.ln() * 27.0 / 6.4f64.ln();
        let points: Vec<f64> = (0..COUNT + 2).map(|i| hertz(top * i as f64 / (COUNT + 1) as f64)).collect();
        let band = |b: usize| -> Vec<f32> {
            let (low, middle, high) = (points[b], points[b + 1], points[b + 2]);
            (0..=SIZE / 2).map(|i| i as f64 * 16_000.0 / SIZE as f64).map(|f| (((f - low) / (middle - low)).min((high - f) / (high - middle)).max(0.0) * 2.0 / (high - low)) as f32).collect()
        };
        Mel::new(|v| v, (0..COUNT).map(band).collect())
    }

    /// 80 dải kiểu Kaldi, cho mô hình lấy dấu ấn giọng.
    pub fn kaldi() -> Mel {
        const COUNT: usize = 80;
        let mel = |f: f64| 1127.0 * (1.0 + f / 700.0).ln();
        let (low, high) = (mel(20.0), mel(8000.0));
        let step = (high - low) / (COUNT + 1) as f64;
        let band = |b: usize| -> Vec<f32> {
            let left = low + step * b as f64;
            // Kaldi không dùng tần số cuối cùng.
            (0..SIZE / 2).map(|i| mel(i as f64 * 16_000.0 / SIZE as f64)).map(|m| ((m - left) / step).min((left + 2.0 * step - m) / step).max(0.0) as f32).collect()
        };
        Mel::new(|v| v.powf(0.85), (0..COUNT).map(band).collect())
    }

    fn add(&self, input: &mut [f32], output: &mut [realfft::num_complex::Complex<f32>], floor: f32, add: bool, result: &mut Vec<f32>) {
        self.fourier.process(input, output).expect("đúng cỡ");
        for (first, weights) in &self.bands {
            let power: f32 = weights.iter().zip(&output[*first..]).map(|(w, v)| w * v.norm_sqr()).sum();
            result.push(if add { power + floor } else { power.max(floor) }.ln());
        }
    }

    /// Khung thứ `from` trở đi của cả file, mỗi khung 10 ms và nằm giữa mốc của nó.
    pub fn centered(&self, sound: &mut Pcm, from: usize, count: usize) -> Result<Vec<f32>> {
        ensure!(sound.rate == 16_000, "wrong rate");
        let start = (from * HOP) as isize - (SIZE / 2) as isize;
        // Thêm một mẫu đứng trước để lọc, vì mỗi mẫu trừ đi 0,97 lần mẫu ngay trước nó.
        let raw = sound.read(start - 1, count * HOP + SIZE + 1)?;
        let filtered: Vec<f32> = (1..raw.len()).map(|i| if start + (i as isize) - 1 < 0 { 0.0 } else { raw[i] - 0.97 * raw[i - 1] }).collect();
        let (mut input, mut output) = (self.fourier.make_input_vec(), self.fourier.make_output_vec());
        let mut result = Vec::with_capacity(count * self.bands.len());
        let edge = (SIZE - WINDOW) / 2;
        for frame in 0..count {
            input.fill(0.0);
            for (i, weight) in self.window.iter().enumerate() {
                input[edge + i] = filtered[frame * HOP + edge + i] * weight;
            }
            self.add(&mut input, &mut output, 2f32.powi(-24), true, &mut result);
        }
        Ok(result)
    }

    /// Kiểu Kaldi: chỉ những khung nằm trọn trong tiếng, mỗi dải trừ đi trung bình của nó.
    pub fn normalized(&self, sound: &[f32]) -> Vec<f32> {
        let count = if sound.len() < WINDOW { 0 } else { 1 + (sound.len() - WINDOW) / HOP };
        let (mut input, mut output) = (self.fourier.make_input_vec(), self.fourier.make_output_vec());
        let bands = self.bands.len();
        let mut result = Vec::with_capacity(count * bands);
        for frame in 0..count {
            let piece = &sound[frame * HOP..frame * HOP + WINDOW];
            let mean = piece.iter().sum::<f32>() / WINDOW as f32;
            input.fill(0.0);
            for i in 0..WINDOW {
                let before = piece[i.saturating_sub(1)] - mean;
                input[i] = (piece[i] - mean - 0.97 * before) * self.window[i];
            }
            self.add(&mut input, &mut output, f32::EPSILON, false, &mut result);
        }
        for band in 0..bands {
            let mean = (0..count).map(|f| result[f * bands + band]).sum::<f32>() / count.max(1) as f32;
            (0..count).for_each(|f| result[f * bands + band] -= mean);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tiếng rung thanh có hoạ âm, giống giọng người.
    fn voice(hertz: f32, seconds: f32) -> Vec<f32> {
        (0..(seconds * 16_000.0) as usize).map(|i| (1..6).map(|k| (std::f32::consts::TAU * hertz * k as f32 * i as f32 / 16_000.0).sin() / k as f32).sum::<f32>() * 0.1).collect()
    }

    #[test]
    fn pitch_tells_low_from_high() {
        for hertz in [95.0, 130.0, 210.0, 300.0] {
            let found = pitch(&voice(hertz, 1.0), 16_000).unwrap();
            assert!((found - hertz).abs() < hertz * 0.03, "{hertz}: {found}");
        }
        assert_eq!(pitch(&vec![0.0; 16_000], 16_000), None);
    }

    #[test]
    fn loudness_ignores_pauses() {
        let mut sound = voice(120.0, 1.0);
        let level = loudness(&sound, 16_000);
        sound.extend(vec![0.0; 48_000]);
        assert!((loudness(&sound, 16_000) / level - 1.0).abs() < 0.01 && loudness(&[0.0; 999], 16_000) == 0.0);
    }

    #[test]
    fn bands_follow_the_tone() {
        for (mel, bands) in [(Mel::slaney(), 128), (Mel::kaldi(), 80)] {
            assert_eq!(mel.bands.len(), bands);
            // Dải nào cũng phải bắt được một vài tần số, và không vượt ra ngoài phổ.
            assert!(mel.bands.iter().all(|(first, w)| !w.is_empty() && first + w.len() <= SIZE / 2 + 1));
        }
        assert!(Mel::kaldi().normalized(&[0.0; 100]).is_empty());
        assert_eq!(Mel::kaldi().normalized(&voice(200.0, 1.0)).len(), 98 * 80);
    }
}
