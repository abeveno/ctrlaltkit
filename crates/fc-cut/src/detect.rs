//! Tự tìm chỗ cắt: đoạn đen, đoạn lặng và chỗ đổi cảnh.

use anyhow::Result;

use crate::media::Media;
use crate::run::{self, Control};
use crate::segments::Segment;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Detector {
    /// Độ dài tối thiểu, và mức sáng coi là đen (0 tới 1).
    Black { shortest: f64, level: f64 },
    /// Độ dài tối thiểu, và mức âm lượng coi là lặng (dB).
    Silence { shortest: f64, level: f64 },
    /// Mức khác nhau giữa hai khung hình (0 tới 1).
    Scene { level: f64 },
}

fn number_after(line: &str, key: &str) -> Option<f64> {
    line.split(key).nth(1)?.trim_start().split([' ', '|']).next()?.parse().ok()
}

/// Trả các đoạn tìm được; đổi cảnh trả các mốc.
pub fn run(media: &Media, stream: usize, detector: Detector, range: (f64, f64), control: &Control) -> Result<Vec<Segment>> {
    let (from, to) = range;
    let filter = match detector {
        Detector::Black { shortest, level } => format!("blackdetect=d={shortest}:pix_th={level}"),
        Detector::Silence { shortest, level } => format!("silencedetect=d={shortest}:n={level}dB"),
        // Thu nhỏ trước khi so cho nhanh; điểm số gần như không đổi.
        Detector::Scene { level } => format!("scale=320:-2:flags=fast_bilinear,select='gt(scene,{level})',metadata=print"),
    };
    let mut command = run::command(&run::ffmpeg()?);
    command.args(["-loglevel", "info"]);
    run::decode_at(&mut command, media, from);
    command.args(["-t", &format!("{:.4}", to - from), "-map", &format!("0:{stream}")]);
    let (kind, prefix) = if matches!(detector, Detector::Silence { .. }) { ("-af", "a") } else { ("-vf", "") };
    command.args([kind, &format!("{prefix}{},{filter}", run::TRIM), "-f", "null", "-"]);

    let mut found = Vec::new();
    let mut open = None;
    run::run_reading(&mut command, to - from, (0.0, 1.0), control, |line| match detector {
        Detector::Black { .. } => {
            if let (Some(a), Some(b)) = (number_after(line, "black_start:"), number_after(line, "black_end:")) {
                found.push(Segment::new(from + a, from + b));
            }
        }
        Detector::Silence { .. } => {
            if let Some(start) = number_after(line, "silence_start:") {
                open = Some(start.max(0.0));
            } else if let (Some(end), Some(start)) = (number_after(line, "silence_end:"), open) {
                found.push(Segment::new(from + start, from + end));
                open = None;
            }
        }
        Detector::Scene { .. } => {
            if let Some(time) = number_after(line, "pts_time:") {
                found.push(Segment::marker(from + time));
            }
        }
    })?;
    if let Some(start) = open {
        found.push(Segment::new(from + start, to));
    }
    Ok(crate::segments::clean(found, to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(number_after("[blackdetect @ 1] black_start:5.2 black_end:7 black_duration:1.8", "black_end:"), Some(7.0));
        assert_eq!(number_after("silence_end: 8.02 | silence_duration: 3", "silence_end:"), Some(8.02));
        assert_eq!(number_after("abc", "x:"), None);
    }
}
