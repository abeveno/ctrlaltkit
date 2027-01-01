//! Xếp các câu đã đọc vào đúng chỗ rồi ghép với nhạc nền và hình.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use anyhow::{Context, Result};
use fc_cut::{Media, run as ffmpeg};
use fc_engine::platform::{TemporaryFile, temporary_file};

use super::project::Work;
use super::sound::loudness;
use super::speech::Spoken;
use super::{Line, Project};
use crate::media::{audio_format, keep_cover, video_format};
use crate::output::{Draft, beside, each};
use crate::Control;
use fc_capture::tr;

/// Nhanh hơn mức này nghe như bị tua.
pub const NATURAL: f64 = 1.35;
/// Chỉ dùng khi lời đã trễ quá nhiều so với hình.
const HURRIED: f64 = 1.7;
const LATE: f64 = 1.5;
const GAP: f64 = 0.06;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub start: f64,
    pub speed: f64,
}

/// Chỗ đứng và tốc độ của từng câu. `lengths` là số giây khi đọc bình thường.
///
/// Các câu không bao giờ đè lên nhau: câu dài thì đọc nhanh hơn, vẫn không vừa thì lấn sang khoảng nghỉ và đẩy câu sau lùi lại.
pub fn plan(lines: &[Line], lengths: &[Option<f64>], duration: f64) -> Vec<Option<Place>> {
    let mut free = 0.0f64;
    let mut places = Vec::with_capacity(lines.len());
    for (index, (line, length)) in lines.iter().zip(lengths).enumerate() {
        let Some(length) = length else {
            places.push(None);
            continue;
        };
        let start = line.start.max(free);
        let next = (index + 1..lines.len()).find(|i| lengths[*i].is_some()).map_or(duration, |i| lines[i].start);
        // Hai người nói chen nhau thì câu này vẫn phải có đủ chỗ của nó.
        let end = (next - GAP).max(line.end.min(next + 1.0)).min(line.end + 1.5);
        let room = (end - start).max(0.3);
        let late = start - line.start > LATE;
        let speed = (length / room).clamp(1.0, if late { HURRIED } else { NATURAL });
        places.push(Some(Place { start, speed }));
        free = start + length / speed + GAP;
    }
    places
}

/// Nhanh lên mà không đổi cao độ.
fn faster(spoken: &Spoken, speed: f64) -> Result<Vec<f32>> {
    if speed < 1.02 {
        return spoken.sound();
    }
    let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
    command.args(["-loglevel", "error", "-i"]).arg(&spoken.path).args(["-af", &format!("atempo={speed:.4}"), "-f", "s16le"]);
    let mut bytes = Vec::new();
    ffmpeg::pipe(&mut command, 1 << 16, |block| {
        bytes.extend_from_slice(block);
        true
    })?;
    Ok(bytes.chunks_exact(2).map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0).collect())
}

/// Độ to cần có của từng câu: giữ chỗ nói khẽ, chỗ hét của bản gốc nhưng không chênh quá 5 dB.
fn levels(lines: &[Line]) -> Vec<f32> {
    let mut all: Vec<f32> = lines.iter().map(|l| l.loud).filter(|l| *l > 0.001).collect();
    all.sort_by(f32::total_cmp);
    let middle = all.get(all.len() / 2).copied().unwrap_or(0.08).clamp(0.03, 0.2);
    lines.iter().map(|l| if l.loud > 0.001 { l.loud.clamp(middle / 1.78, middle * 1.78) } else { middle }).collect()
}

/// Rãnh lời dài bằng cả file, một kênh, mỗi mẫu 32 bit.
fn track(project: &Project, spoken: &[Option<Spoken>], places: &[Option<Place>], rate: u32, control: &Control) -> Result<TemporaryFile> {
    let file = TemporaryFile(temporary_file("voice.f32"));
    let mut writer = BufWriter::with_capacity(1 << 20, File::create(&file.0)?);
    let levels = levels(&project.lines);
    let total = (project.duration * f64::from(rate)) as usize;
    let mut written = 0usize;
    let silence = |writer: &mut BufWriter<File>, count: usize| (0..count).try_for_each(|_| writer.write_all(&[0; 4]));
    let ready: Vec<(usize, &Spoken, Place)> = spoken.iter().zip(places).enumerate().filter_map(|(i, (s, p))| Some((i, s.as_ref()?, (*p)?))).collect();
    let quiet = Control::default();
    for group in ready.chunks(48) {
        control.check()?;
        let sounds = each(group, &quiet, |(_, spoken, place)| faster(spoken, place.speed))?;
        for ((index, _, place), sound) in group.iter().zip(sounds) {
            let sound = sound?;
            let start = ((place.start * f64::from(rate)) as usize).max(written);
            silence(&mut writer, start - written)?;
            let count = sound.len().min(total.saturating_sub(start));
            let gain = levels[*index] / loudness(&sound, rate).max(0.005);
            for value in &sound[..count] {
                writer.write_all(&(value * gain).to_le_bytes())?;
            }
            written = start + count;
        }
    }
    silence(&mut writer, total.saturating_sub(written))?;
    writer.flush()?;
    Ok(file)
}

/// Mã ba chữ mà trình phát dùng để hiện tên tiếng.
fn code(language: &str) -> &'static str {
    match language.split('-').next().unwrap_or_default() {
        "vi" => "vie",
        "en" => "eng",
        "es" => "spa",
        "fr" => "fra",
        "hi" => "hin",
        "it" => "ita",
        "pt" => "por",
        "zh" => "zho",
        "id" => "ind",
        "ja" => "jpn",
        "ko" => "kor",
        _ => "und",
    }
}

/// Ghép và ghi ra file cạnh file gốc. Trả về file mới và chỗ đứng của từng câu.
pub fn write(project: &Project, work: &Work, spoken: &[Option<Spoken>], share: (f64, f64), control: &Control) -> Result<(PathBuf, Vec<Option<Place>>)> {
    let places = plan(&project.lines, &spoken.iter().map(|s| s.as_ref().map(Spoken::seconds)).collect::<Vec<_>>(), project.duration);
    let rate = spoken.iter().flatten().next().context(tr("There is nothing to read.", "Không có lời nào để đọc."))?.rate;
    let voice = track(project, spoken, &places, rate, control)?;
    let media = Media::open(&project.file)?;
    let audio = media.audio().next().context(tr("There is no sound in this file.", "File này không có tiếng."))?.index;
    let shape = "aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo";
    let over = project.is_over();
    let middle = share.0 + (share.1 - share.0) * 0.3;
    control.set_progress(middle);

    let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
    command.args(["-loglevel", "error", "-i"]).arg(&media.path).args(["-f", "f32le", "-ar", &rate.to_string(), "-ac", "1", "-i"]).arg(&voice.0);
    let filter = if over {
        // Tiếng gốc nhỏ lại mỗi khi có người đọc, rồi trở lại như cũ. Bộ nén bỏ mất khoảng một giây cuối khi hết tiếng,
        // nên hai đầu vào được nối thêm khoảng lặng rồi cắt lại cho đúng độ dài.
        format!(
            "[1:a]{shape},asplit[v][k];[k]apad[key];[0:{audio}]aresample=async=1:first_pts=0,{shape},volume=0.8,apad[m];\
             [m][key]sidechaincompress=threshold=0.008:ratio=9:attack=40:release=700[d];[d][v]amix=inputs=2:normalize=0:duration=first,alimiter=limit=0.95:level=false,atrim=end={:.3}[o]",
            project.duration
        )
    } else {
        command.arg("-i").arg(work.music());
        format!("[1:a]{shape}[v];[2:a]{shape}[m];[m][v]amix=inputs=2:normalize=0:duration=first,alimiter=limit=0.95:level=false[o]")
    };
    command.args(["-filter_complex", &filter, "-map", "[o]"]);
    let suffix = if over { tr("_voice-over", "_thuyết minh") } else { tr("_dubbed", "_lồng tiếng") };
    let target = if media.video().is_some() {
        let (extension, codec) = video_format(&media.path);
        command.args(["-map", "0:V", "-c:v", "copy"]).args(codec);
        beside(&media.path, suffix, extension)
    } else {
        let (extension, codec) = audio_format(&media.path);
        command.args(codec);
        keep_cover(&mut command, extension);
        beside(&media.path, suffix, extension)
    };
    // Ghi rõ là giọng AI, để người nghe biết.
    let engine = project.voices().map_or("", |l| l.engine());
    command.args(["-metadata:s:a:0", &format!("language={}", code(&project.target)), "-metadata", &format!("comment={} {engine} - Ctrl-Alt-Kit", tr("Read by an AI voice:", "Đọc bằng giọng AI:"))]);
    if ["mp4", "mov", "m4a"].contains(&target.extension().and_then(|e| e.to_str()).unwrap_or_default()) {
        command.args(["-movflags", "+faststart"]);
    }
    let draft = Draft::new(target);
    ffmpeg::run(command.arg(&draft.temporary), project.duration, (middle, share.1), control)?;
    Ok((draft.keep()?, places))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start: f64, end: f64) -> Line {
        Line { start, end, ..Line::default() }
    }

    #[test]
    fn lines_never_overlap() {
        let lines = [line(1.0, 3.0), line(3.1, 4.0), line(4.1, 5.0), line(4.6, 6.0), line(20.0, 21.0), line(22.0, 23.0)];
        let lengths = [Some(1.5), Some(3.0), Some(2.0), Some(1.0), Some(2.2), None];
        let places = plan(&lines, &lengths, 30.0);
        let mut free = 0.0;
        for ((line, place), length) in lines.iter().zip(&places).zip(lengths) {
            let (Some(place), Some(length)) = (place, length) else { continue };
            assert!(place.start >= free && place.start >= line.start && (1.0..=HURRIED).contains(&place.speed), "{places:?}");
            free = place.start + length / place.speed;
        }
        assert_eq!(places[0], Some(Place { start: 1.0, speed: 1.0 }));
        // Câu quá dài đọc nhanh tới mức còn tự nhiên, phần dư đẩy câu sau lùi lại.
        assert_eq!(places[1].unwrap().speed, NATURAL);
        assert!(places[2].unwrap().start > 5.0);
        // Sau câu có khoảng trống thì không cần đọc nhanh, và hết trễ.
        assert_eq!((places[4], places[5]), (Some(Place { start: 20.0, speed: 1.0 }), None));
    }

    #[test]
    fn whispers_stay_quieter() {
        let loud = |loud: f32| Line { loud, ..Line::default() };
        let found = levels(&[loud(0.1), loud(0.01), loud(0.1), loud(0.5), loud(0.0)]);
        assert!(found[1] < found[0] && found[3] > found[0] && found[4] == found[0], "{found:?}");
        assert!(found[3] / found[1] < 3.2);
    }
}
