//! Chạy ffmpeg: tiến độ, huỷ và nhật ký lệnh.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anyhow::{Context, Result, bail};
use fc_capture::tr;
use fc_engine::platform::KillOnClose;

use crate::media::Media;

/// Trạng thái của một việc chạy nền, dùng chung giữa luồng làm việc và giao diện.
#[derive(Default)]
pub struct Control {
    progress: AtomicU32,
    cancel: AtomicBool,
    /// Các lệnh đã chạy, để người dùng xem và chạy lại.
    commands: Mutex<Vec<String>>,
}

impl Control {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn is_canceled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn progress(&self) -> f32 {
        self.progress.load(Ordering::Relaxed) as f32 / 10_000.0
    }

    pub fn set_progress(&self, value: f64) {
        self.progress.store((value.clamp(0.0, 1.0) * 10_000.0) as u32, Ordering::Relaxed);
    }

    pub fn commands(&self) -> Vec<String> {
        self.commands.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn check(&self) -> Result<()> {
        if self.is_canceled() {
            bail!(tr("Canceled.", "Đã huỷ."));
        }
        Ok(())
    }
}

pub fn ffmpeg() -> Result<PathBuf> {
    fc_engine::ffmpeg::locate().context(tr("ffmpeg.exe was not found.", "Không tìm thấy ffmpeg.exe."))
}

pub fn command(ffmpeg: &Path) -> Command {
    fc_capture::record::ffmpeg_command(ffmpeg)
}

/// Mở file để đọc từ `seek`; trong file ra, giờ 0 ứng với giờ `zero` của file này.
///
/// Dùng giờ tuyệt đối vì với TS có track không dùng tới, ffmpeg tính sai gốc thời gian sau khi tua. ffmpeg cũng tua
/// tới keyframe gần đó chứ không đúng chỗ, nên lệnh gọi phải tự bỏ phần đầu bằng `-ss` của file ra hoặc bộ lọc gói.
pub fn open_at(command: &mut Command, media: &Media, seek: f64, zero: f64) {
    command.args(["-copyts", "-noaccurate_seek"]);
    if seek > 0.0 {
        command.args(["-ss", &format!("{seek:.4}")]);
    }
    command.args(["-itsoffset", &format!("{:.6}", -(media.start + zero)), "-i"]).arg(&media.path);
}

/// Bộ lọc bỏ phần nằm trước chỗ cần; phải đứng đầu, vì `-ss` của file ra chỉ cắt sau khi mọi bộ lọc đã chạy.
pub const TRIM: &str = "trim=start=-0.002";

/// Mở file để giải mã từ `time`, thành giờ 0 của file ra. Hình phải đi qua `TRIM` (tiếng là `a` cộng `TRIM`).
pub fn decode_at(command: &mut Command, media: &Media, time: f64) {
    // TS chỉ tua được gần đúng, nên phải tua sớm rồi giải mã tới chỗ cần.
    let early = if media.is_format("mpegts") || media.is_format("mpeg") { 3.0 } else { 0.0 };
    open_at(command, media, (time - early).max(0.0), time);
}

fn quoted(command: &Command) -> String {
    std::iter::once("ffmpeg".to_owned())
        .chain(command.get_args().map(|a| {
            let text = a.to_string_lossy();
            if text.is_empty() || text.contains([' ', '&', '(', ')', '\'', ';', '|']) { format!("\"{text}\"") } else { text.into_owned() }
        }))
        .collect::<Vec<_>>()
        .join(" ")
}

fn last_error(log: &str) -> String {
    let lines: Vec<&str> = log.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    // Dòng đầu tiên thường nói rõ nguyên nhân, dòng cuối nói bước nào hỏng.
    match lines[..] {
        [] => "ffmpeg failed".into(),
        [only] => format!("ffmpeg: {only}"),
        [first, .., last] => format!("ffmpeg: {first}\n{last}"),
    }
}

/// Chạy tới khi xong. `length` là số giây đầu ra dự kiến, `share` là phần tiến độ mà lệnh này chiếm.
pub fn run(command: &mut Command, length: f64, share: (f64, f64), control: &Control) -> Result<String> {
    run_reading(command, length, share, control, |_| {})
}

/// Như `run`, và gọi `line` cho từng dòng nhật ký.
pub fn run_reading(command: &mut Command, length: f64, share: (f64, f64), control: &Control, mut line: impl FnMut(&str) + Send) -> Result<String> {
    control.check()?;
    fc_engine::ffmpeg::check_inputs(command)?;
    control.commands.lock().unwrap_or_else(|e| e.into_inner()).push(quoted(command));
    let mut child = command.args(["-progress", "pipe:1", "-nostats"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("cannot start ffmpeg")?;
    let _job = KillOnClose::attach(&child);
    let errors = child.stderr.take().context("no error pipe")?;
    let output = child.stdout.take().context("no output pipe")?;
    let log = std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            let mut log = String::new();
            let mut errors = BufReader::new(errors);
            let mut bytes = Vec::new();
            while errors.read_until(b'\n', &mut bytes).is_ok_and(|n| n > 0) {
                let text = String::from_utf8_lossy(&bytes);
                line(text.trim_end());
                // Nhật ký của file dài có thể rất lớn; chỉ giữ phần đầu cho thông báo lỗi.
                if log.len() < 1 << 20 {
                    log += &text;
                }
                bytes.clear();
            }
            log
        });
        for text in BufReader::new(output).lines().map_while(Result::ok) {
            if let Some(time) = text.strip_prefix("out_time_us=").and_then(|t| t.trim().parse::<f64>().ok()) {
                control.set_progress(share.0 + (share.1 - share.0) * (time / 1e6 / length.max(0.01)).clamp(0.0, 1.0));
            }
            if control.is_canceled() {
                let _ = child.kill();
            }
        }
        reader.join().unwrap_or_default()
    });
    let status = child.wait()?;
    control.check()?;
    if !status.success() {
        bail!(last_error(&log));
    }
    control.set_progress(share.1);
    Ok(log)
}

/// Chạy ffmpeg và đọc dữ liệu nó ghi ra ống, từng khối một. Trả `false` từ `take` để dừng.
pub fn pipe(command: &mut Command, block: usize, mut take: impl FnMut(&[u8]) -> bool) -> Result<()> {
    let mut child = command.arg("-").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().context("cannot start ffmpeg")?;
    let _job = KillOnClose::attach(&child);
    let mut output = child.stdout.take().context("no output pipe")?;
    let mut buffer = vec![0; block];
    loop {
        match output.read(&mut buffer) {
            Ok(count) if count > 0 && take(&buffer[..count]) => {}
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}
