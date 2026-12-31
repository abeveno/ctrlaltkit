//! Tách lời và nhạc bằng mô hình MDX-Net của Ultimate Vocal Remover.
//!
//! Mô hình đoán phổ của giọng hát trong từng đoạn chừng 6 giây; nhạc là phần còn lại sau khi trừ giọng.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, bail, ensure};
use fc_capture::tr;
use fc_cut::{Media, run as ffmpeg};
use fc_engine::platform::{TemporaryFile, temporary_file};
use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use crate::neural::Model;
use crate::output::{Draft, beside, size_of};
use crate::{Control, Field, Report, Values};

const RATE: &str = "44100";
const WINDOW: usize = 7680;
const HOP: usize = 1024;
/// Số tần số thấp nhất mà mô hình nhìn tới; phía trên coi như không có giọng.
const BINS: usize = 3072;
const FRAMES: usize = 256;
const CHUNK: usize = HOP * (FRAMES - 1);
/// Hai đầu mỗi đoạn không đáng tin nên bỏ đi.
const TRIM: usize = WINDOW / 2;
const USEFUL: usize = CHUNK - TRIM * 2;
/// Mô hình trả giọng hơi nhỏ hơn thật.
const COMPENSATE: f32 = 1.021;

pub fn fields() -> Vec<Field> {
    vec![
        Field::choice(
            "keep",
            tr("Write", "Lấy ra"),
            &[("both", tr("Vocals and music", "Cả lời và nhạc")), ("vocals", tr("Vocals only", "Chỉ lời")), ("music", tr("Music only (karaoke)", "Chỉ nhạc (karaoke)"))],
            "both",
        ),
        Field::choice("format", tr("Format", "Định dạng"), &[("mp3", "MP3"), ("wav", "WAV"), ("flac", "FLAC"), ("m4a", "M4A")], "mp3"),
    ]
}

pub fn run(files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let mut model = Model::open("vocals")?;
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        let share = (index as f64 / files.len() as f64, (index + 1) as f64 / files.len() as f64);
        let result = separate(file, &mut model, values, share, control);
        control.check()?;
        results.push(result);
        control.set_progress(share.1);
    }
    Ok(Report::collect(files, results))
}

fn separate(file: &Path, model: &mut Model, values: &Values, share: (f64, f64), control: &Control) -> Result<Report> {
    let format = values.text("format");
    let codec: &[&str] = match format {
        "wav" => &["-c:a", "pcm_s24le"],
        "flac" => &["-c:a", "flac"],
        "m4a" => &["-c:a", "aac", "-b:a", "256k"],
        _ => &["-c:a", "libmp3lame", "-b:a", "320k"],
    };
    let wanted = [(true, "vocals", tr("_vocals", "_lời")), (false, "music", tr("_music", "_nhạc"))].into_iter().filter(|(_, name, _)| values.is("keep", "both") || values.is("keep", name));
    let drafts: Vec<(bool, Draft)> = wanted.map(|(vocals, _, suffix)| (vocals, Draft::new(beside(file, suffix, format)))).collect();
    let outputs: Vec<(bool, &Path)> = drafts.iter().map(|(vocals, draft)| (*vocals, draft.temporary.as_path())).collect();
    write(&Media::open(file)?, model, &outputs, codec, share, control)?;
    Ok(Report { files: drafts.into_iter().map(|(_, draft)| draft.keep()).collect::<Result<_>>()?, ..Report::default() })
}

/// Tách tiếng của một file ra các file mới: `true` là lời, `false` là phần còn lại.
pub fn write(media: &Media, model: &mut Model, outputs: &[(bool, &Path)], codec: &[&str], share: (f64, f64), control: &Control) -> Result<()> {
    if media.audio().next().is_none() {
        bail!(tr("There is no sound in this file.", "File này không có tiếng."));
    }
    let at = |part: f64| share.0 + (share.1 - share.0) * part;
    let sound = TemporaryFile(temporary_file("mix.f32"));
    let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
    command.args(["-loglevel", "error", "-i"]).arg(&media.path).args(["-map", "0:a:0", "-af", "aresample=async=1:first_pts=0", "-ac", "2", "-ar", RATE, "-f", "f32le"]).arg(&sound.0);
    ffmpeg::run(&mut command, media.duration, (at(0.0), at(0.05)), control)?;

    let raw: Vec<TemporaryFile> = outputs.iter().map(|_| TemporaryFile(temporary_file("part.f32"))).collect();
    {
        let mut writers = raw.iter().map(|f| Ok(BufWriter::new(File::create(&f.0)?))).collect::<Result<Vec<_>>>()?;
        let total = size_of(&sound.0) / 8;
        let mut done = 0u64;
        let mut run = |input: &[f32]| -> Result<Vec<f32>> {
            let (shape, output) = model.run(&[(&[1, 4, BINS as i64, FRAMES as i64], input)])?;
            ensure!(output.len() == input.len(), "unexpected output {shape:?}");
            Ok(output)
        };
        split(&mut BufReader::with_capacity(1 << 20, File::open(&sound.0)?), &mut run, &mut |mix, vocals| {
            control.check()?;
            for ((is_vocals, _), writer) in outputs.iter().zip(&mut writers) {
                for (m, v) in mix.iter().zip(vocals) {
                    writer.write_all(&if *is_vocals { *v } else { m - v }.to_le_bytes())?;
                }
            }
            done += mix.len() as u64 / 2;
            control.set_progress(at(0.05 + 0.85 * done as f64 / total.max(1) as f64));
            Ok(())
        })?;
        writers.iter_mut().try_for_each(|w| w.flush())?;
    }
    for (index, ((_, output), raw)) in outputs.iter().zip(&raw).enumerate() {
        let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
        command.args(["-loglevel", "error", "-f", "f32le", "-ar", RATE, "-ac", "2", "-i"]).arg(&raw.0).args(codec).arg(output);
        let step = |i: usize| at(0.9 + 0.1 * i as f64 / outputs.len() as f64);
        ffmpeg::run(&mut command, media.duration, (step(index), step(index + 1)), control)?;
    }
    Ok(())
}

struct Fourier {
    forward: Arc<dyn RealToComplex<f32>>,
    backward: Arc<dyn ComplexToReal<f32>>,
    window: Vec<f32>,
}

impl Fourier {
    fn new() -> Fourier {
        let mut planner = RealFftPlanner::new();
        let window = (0..WINDOW).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos()).collect();
        Fourier { forward: planner.plan_fft_forward(WINDOW), backward: planner.plan_fft_inverse(WINDOW), window }
    }

    /// Phổ của một đoạn dài `CHUNK`, chỉ `BINS` tần số đầu: hết phần thực rồi tới phần ảo, mỗi hàng là một tần số.
    fn analyze(&self, sound: &[f32], result: &mut Vec<f32>) {
        let half = WINDOW / 2;
        // Hai đầu được soi gương để khung đầu và khung cuối nằm giữa mép.
        let at = |i: isize| {
            let last = sound.len() as isize - 1;
            let i = if i < 0 { -i } else if i > last { 2 * last - i } else { i };
            sound[i as usize]
        };
        let start = result.len();
        result.resize(start + 2 * BINS * FRAMES, 0.0);
        let (mut input, mut output) = (self.forward.make_input_vec(), self.forward.make_output_vec());
        for frame in 0..FRAMES {
            for (i, value) in input.iter_mut().enumerate() {
                *value = at((frame * HOP + i) as isize - half as isize) * self.window[i];
            }
            self.forward.process(&mut input, &mut output).expect("đúng cỡ");
            // Ba tần số đầu là tiếng ù, mô hình được huấn luyện khi chúng bằng 0.
            for (bin, value) in output.iter().enumerate().take(BINS).skip(3) {
                result[start + bin * FRAMES + frame] = value.re;
                result[start + (BINS + bin) * FRAMES + frame] = value.im;
            }
        }
    }

    fn synthesize(&self, spectrum: &[f32]) -> Vec<f32> {
        let half = WINDOW / 2;
        let mut sound = vec![0.0f32; CHUNK + WINDOW];
        let mut weight = vec![0.0f32; CHUNK + WINDOW];
        let (mut input, mut output) = (self.backward.make_input_vec(), self.backward.make_output_vec());
        for frame in 0..FRAMES {
            input.fill(Complex::default());
            for bin in 0..BINS {
                input[bin] = Complex::new(spectrum[bin * FRAMES + frame], spectrum[(BINS + bin) * FRAMES + frame]);
            }
            input[0].im = 0.0;
            self.backward.process(&mut input, &mut output).expect("đúng cỡ");
            for (i, value) in output.iter().enumerate() {
                sound[frame * HOP + i] += value / WINDOW as f32 * self.window[i];
                weight[frame * HOP + i] += self.window[i] * self.window[i];
            }
        }
        (half..half + CHUNK).map(|i| if weight[i] > 1e-8 { sound[i] / weight[i] } else { 0.0 }).collect()
    }
}

/// Đọc tiếng stereo 32 bit, gọi `write` với từng khúc nối liền nhau: tiếng gốc và giọng trong đó.
fn split(source: &mut impl Read, run: &mut dyn FnMut(&[f32]) -> Result<Vec<f32>>, write: &mut dyn FnMut(&[f32], &[f32]) -> Result<()>) -> Result<()> {
    let fourier = Fourier::new();
    // Đoạn đang xét, từng kênh; đầu file được đệm im lặng cho phần sẽ bỏ đi.
    let mut channels = [vec![0.0f32; TRIM], vec![0.0f32; TRIM]];
    let mut ended = false;
    // Số mẫu thật đã đọc nhưng chưa ghi ra.
    let mut pending = 0;
    loop {
        let mut bytes = vec![0u8; (CHUNK - channels[0].len()) * 8];
        let mut count = 0;
        while !ended && count < bytes.len() {
            match source.read(&mut bytes[count..])? {
                0 => ended = true,
                n => count += n,
            }
        }
        pending += count / 8;
        for pair in bytes[..count / 8 * 8].chunks_exact(8) {
            for (channel, value) in channels.iter_mut().zip(pair.chunks_exact(4)) {
                channel.push(f32::from_le_bytes([value[0], value[1], value[2], value[3]]));
            }
        }
        let real = pending.min(USEFUL);
        if real == 0 {
            return Ok(());
        }
        let mut input = Vec::with_capacity(4 * BINS * FRAMES);
        for channel in &mut channels {
            channel.resize(CHUNK, 0.0);
            fourier.analyze(channel, &mut input);
        }
        let output = run(&input)?;
        let voices: Vec<Vec<f32>> = output.chunks_exact(2 * BINS * FRAMES).map(|s| fourier.synthesize(s)).collect();
        let (mut mix, mut vocals) = (Vec::with_capacity(real * 2), Vec::with_capacity(real * 2));
        for i in TRIM..TRIM + real {
            for c in 0..2 {
                mix.push(channels[c][i]);
                vocals.push(voices[c][i] * COMPENSATE);
            }
        }
        write(&mix, &vocals)?;
        pending -= real;
        // Hai đoạn liền nhau gối lên nhau đúng phần bị bỏ.
        channels.iter_mut().for_each(|c| drop(c.drain(..USEFUL)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Mô hình" trả lại đúng phổ nhận được: giọng phải bằng tiếng gốc (trừ hệ số bù), không lệch mẫu nào, không vấp chỗ nối.
    #[test]
    fn the_same_sound_comes_back() {
        for length in [1000, USEFUL, USEFUL + 1, USEFUL * 2 + 12_345] {
            let samples: Vec<f32> = (0..length).flat_map(|i| [(i as f32 * 0.05).sin() * 0.5, (i as f32 * 0.013).cos() * 0.3]).collect();
            let bytes: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
            let (mut mix, mut vocals) = (Vec::new(), Vec::new());
            split(&mut &bytes[..], &mut |input| Ok(input.to_vec()), &mut |m, v| {
                mix.extend_from_slice(m);
                vocals.extend_from_slice(v);
                Ok(())
            })
            .unwrap();
            assert_eq!(mix.len(), samples.len(), "{length}");
            assert!(mix == samples, "{length}");
            // Tiếng bật lên và tắt phụt ở hai đầu có thành phần gần 0 Hz, đúng phần bị bỏ; chỉ xét quãng giữa.
            let edge = 2 * WINDOW;
            let middle = edge..samples.len().saturating_sub(edge).max(edge);
            let worst = middle.map(|i| (samples[i.min(samples.len() - 1)] * COMPENSATE - vocals[i.min(vocals.len() - 1)]).abs()).fold(0.0, f32::max);
            assert!(worst < 0.02, "{length}: {worst}");
        }
    }
}
