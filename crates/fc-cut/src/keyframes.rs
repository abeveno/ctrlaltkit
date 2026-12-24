//! Tìm keyframe mà không giải mã: chỉ đọc các gói dữ liệu.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result};
use fc_engine::platform::KillOnClose;

use crate::media::Media;
use crate::run::{self, Control};

/// Sai số cho phép khi so hai thời điểm; nhỏ hơn nửa khung hình ở 240 fps.
pub const EPSILON: f64 = 0.002;

/// `origin` là giờ đầu tiên của file. Dùng giờ gốc vì với TS, ffmpeg đổi gốc tuỳ theo track nào đang được đọc.
fn read(path: &Path, origin: f64, stream: usize, from: f64, length: Option<f64>, control: &Control, mut found: impl FnMut(f64)) -> Result<()> {
    let mut command = run::command(&run::ffmpeg()?);
    command.args(["-loglevel", "error", "-copyts"]);
    if from > 0.0 {
        command.args(["-ss", &format!("{from:.4}")]);
    }
    command.arg("-i").arg(path);
    if let Some(length) = length {
        command.args(["-to", &format!("{:.4}", origin + from + length)]);
    }
    command.args(["-map", &format!("0:{stream}"), "-c", "copy", "-bsf:v", "noise=drop=not(key)", "-f", "framecrc", "-flush_packets", "1", "-"]);
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().context("cannot start ffmpeg")?;
    let _job = KillOnClose::attach(&child);
    let mut base = 0.0;
    for line in BufReader::new(child.stdout.take().context("no output pipe")?).lines().map_while(Result::ok) {
        if let Some((a, b)) = line.strip_prefix("#tb 0: ").and_then(|t| t.split_once('/')) {
            base = a.trim().parse::<f64>().unwrap_or(0.0) / b.trim().parse::<f64>().unwrap_or(1.0);
        } else if let Some(pts) = line.split(',').nth(2).and_then(|p| p.trim().parse::<i64>().ok()).filter(|_| !line.starts_with('#')) {
            found(pts as f64 * base - origin);
        }
        if control.is_canceled() {
            let _ = child.kill();
            break;
        }
    }
    let _ = child.wait();
    control.check()
}

/// Đọc cả file, báo kết quả theo từng đợt vì file lớn mất nhiều giây.
pub fn scan(media: &Media, stream: usize, control: &Control, mut found: impl FnMut(&[f64])) -> Result<()> {
    let mut batch = Vec::new();
    let mut last = std::time::Instant::now();
    read(&media.path, media.start, stream, 0.0, None, control, |time| {
        batch.push(time.max(0.0));
        if last.elapsed().as_millis() > 200 {
            control.set_progress(time / media.duration.max(0.01));
            found(&batch);
            batch.clear();
            last = std::time::Instant::now();
        }
    })?;
    found(&batch);
    control.set_progress(1.0);
    Ok(())
}

/// Các keyframe quanh `time`, đủ để biết keyframe liền trước và liền sau. Dùng khi chưa đọc xong cả file.
pub fn around(media: &Media, stream: usize, time: f64, control: &Control) -> Result<Vec<f64>> {
    let duration = media.duration;
    let mut reach = 15.0;
    loop {
        let from = (time - reach).max(0.0);
        let to = (time + reach).min(duration);
        let mut times = Vec::new();
        read(&media.path, media.start, stream, from, Some(to - from), control, |t| times.push(t.max(0.0)))?;
        times.sort_by(f64::total_cmp);
        let complete = (before(&times, time).is_some() || from == 0.0) && (after(&times, time).is_some() || to >= duration);
        if complete || reach > duration {
            return Ok(times);
        }
        reach *= 6.0;
    }
}

pub fn before(times: &[f64], time: f64) -> Option<f64> {
    times[..times.partition_point(|t| *t <= time + EPSILON)].last().copied()
}

pub fn after(times: &[f64], time: f64) -> Option<f64> {
    times.get(times.partition_point(|t| *t < time - EPSILON)).copied()
}

pub fn nearest(times: &[f64], time: f64) -> Option<f64> {
    match (before(times, time), after(times, time)) {
        (Some(a), Some(b)) => Some(if time - a <= b - time { a } else { b }),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours() {
        let times = [0.0, 3.0, 6.0];
        assert_eq!((before(&times, 3.0), after(&times, 3.0)), (Some(3.0), Some(3.0)));
        assert_eq!((before(&times, 2.9), after(&times, 6.5)), (Some(0.0), None));
        assert_eq!((nearest(&times, 1.4), nearest(&times, 1.6), nearest(&[], 1.0)), (Some(0.0), Some(3.0), None));
    }
}
