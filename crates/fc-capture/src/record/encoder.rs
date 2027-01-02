//! Chạy ffmpeg và chọn bộ nén H.264.

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// Chạy ffmpeg không hiện cửa sổ dòng lệnh.
pub fn ffmpeg_command(ffmpeg: &Path) -> Command {
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner", "-nostdin", "-y"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    fc_engine::platform::hide_window(&mut command);
    command
}

pub(super) fn run_ffmpeg(command: &mut Command) -> Result<()> {
    let result = command.output().context("cannot start ffmpeg")?;
    if !result.status.success() {
        let log = String::from_utf8_lossy(&result.stderr);
        bail!("ffmpeg: {}", log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed"));
    }
    Ok(())
}

/// Các bộ nén H.264 bằng phần cứng, thử theo thứ tự rồi mới tới CPU.
pub fn pick_encoder(ffmpeg: &Path, hardware: bool) -> &'static str {
    static FOUND: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    if !hardware {
        return "libx264";
    }
    FOUND.get_or_init(|| {
        let known: &[&str] = if cfg!(target_os = "macos") { &["h264_videotoolbox"] } else if cfg!(unix) { &["h264_nvenc", "h264_qsv"] } else { &["h264_nvenc", "h264_qsv", "h264_amf"] };
        known
            .iter()
            .copied()
            .find(|encoder| {
                let mut command = ffmpeg_command(ffmpeg);
                command.args(["-f", "lavfi", "-i", "color=s=640x360:r=30", "-frames:v", "3", "-pix_fmt", "yuv420p", "-c:v", encoder, "-f", "null", "-"]);
                run_ffmpeg(&mut command).is_ok()
            })
            .unwrap_or("libx264")
    })
}

/// Tham số chất lượng: 1 thấp, 2 vừa, 3 cao.
pub fn quality_arguments(encoder: &str, quality: u32) -> Vec<String> {
    let level = match quality {
        1 => 28,
        2 => 23,
        _ => 18,
    };
    let text = match encoder {
        "h264_nvenc" => format!("-preset p4 -rc vbr -cq {} -b:v 0", level + 2),
        "h264_qsv" => format!("-preset faster -global_quality {level}"),
        // Thang 1 tới 100, càng cao càng đẹp.
        "h264_videotoolbox" => format!("-q:v {}", 100 - 2 * level),
        "h264_amf" => format!("-quality balanced -rc cqp -qp_i {level} -qp_p {level}"),
        _ => format!("-preset veryfast -crf {level}"),
    };
    text.split(' ').map(str::to_owned).collect()
}
