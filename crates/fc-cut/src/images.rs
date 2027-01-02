//! Lấy ảnh từ video: chụp một khung hình, xuất hàng loạt, và tách riêng từng track.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_capture::tr;

use crate::media::{Kind, Media};
use crate::run::{self, Control};
use crate::template::safe;
use crate::time::file_clock;
use crate::tracks::{Track, single_extension};

fn quality(extension: &str) -> &'static [&'static str] {
    // JPEG gần như không mất nét.
    if extension == "jpg" { &["-q:v", "2", "-pix_fmt", "yuvj420p"] } else { &[] }
}

/// Ghi khung hình tại `time`, cỡ gốc. Loại ảnh theo đuôi của `output`.
pub fn snapshot(media: &Media, stream: usize, time: f64, output: &Path, control: &Control) -> Result<()> {
    let extension = fc_model::paths::extension_of(output);
    let fps = media.fps();
    let time = time.min(media.duration - 1.0 / fps - 0.01).max(0.0);
    let mut command = run::command(&run::ffmpeg()?);
    command.args(["-loglevel", "error"]);
    run::decode_at(&mut command, media, time);
    command.args(["-map", &format!("0:{stream}"), "-vf", run::TRIM, "-frames:v", "1"]).args(quality(&extension)).args(["-update", "1"]).arg(output);
    run::run(&mut command, 1.0, (0.0, 1.0), control)?;
    if !output.is_file() {
        bail!(tr("There is no picture at this time.", "Không có hình ở thời điểm này."));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    EveryFrames(u32),
    EverySeconds(f64),
    Scenes(f64),
    /// Ảnh đẹp nhất trong mỗi khoảng chừng ấy giây.
    BestOf(f64),
}

/// Xuất ảnh trong khoảng `from..to` vào `folder`, tên file kèm thời điểm gốc.
pub fn extract(media: &Media, stream: usize, range: (f64, f64), pick: Pick, extension: &str, folder: &Path, control: &Control) -> Result<Vec<PathBuf>> {
    let (from, to) = range;
    let filter = match pick {
        Pick::EveryFrames(count) if count <= 1 => "null".to_owned(),
        Pick::EveryFrames(count) => format!("select='not(mod(n,{count}))'"),
        Pick::EverySeconds(seconds) => format!("select='isnan(prev_selected_t)+gte(t-prev_selected_t,{:.4})'", seconds.max(0.01) - 0.001),
        Pick::Scenes(level) => format!("select='gt(scene,{level})'"),
        Pick::BestOf(seconds) => format!("thumbnail={}", (seconds * media.fps()).round().clamp(2.0, 3000.0)),
    };
    let ours = !folder.exists();
    std::fs::create_dir_all(folder).with_context(|| format!("cannot create {}", folder.display()))?;
    let prefix = format!(".fc-{}-", std::process::id());
    let mut command = run::command(&run::ffmpeg()?);
    command.args(["-loglevel", "error"]);
    run::decode_at(&mut command, media, from);
    command.args(["-t", &format!("{:.4}", to - from), "-map", &format!("0:{stream}"), "-vf", &format!("{},{filter},settb=1/1000", run::TRIM)]);
    // Số trong tên file tạm là mili giây tính từ `from`.
    command.args(["-fps_mode", "passthrough", "-enc_time_base", "1:1000", "-frame_pts", "1"]).args(quality(extension));
    // Tên thư mục có dấu `%` thì ffmpeg hiểu nhầm là chỗ điền số, nên chạy ngay trong đó.
    let result = run::run(command.arg(format!("{prefix}%d.{extension}")).current_dir(folder), to - from, (0.0, 1.0), control);

    let stem = media.path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(ms) = name.strip_prefix(&prefix).and_then(|n| n.split('.').next()?.parse::<i64>().ok()) else { continue };
        let path = folder.join(format!("{stem}-{}.{extension}", file_clock(from + ms as f64 / 1000.0)));
        std::fs::rename(entry.path(), &path)?;
        files.push(path);
    }
    if files.is_empty() && ours {
        // Chỉ xoá được khi thư mục trống.
        let _ = std::fs::remove_dir(folder);
    }
    result?;
    if files.is_empty() {
        bail!(tr("No picture matched. Try a lower level or a shorter interval.", "Không có ảnh nào hợp điều kiện. Hãy thử mức thấp hơn hoặc khoảng cách ngắn hơn."));
    }
    files.sort();
    Ok(files)
}

/// Tách từng track đang bật thành file riêng trong `folder`, đọc file nguồn đúng một lần.
pub fn split_tracks(media: &Media, tracks: &[Track], folder: &Path, control: &Control) -> Result<Vec<PathBuf>> {
    let stem = media.path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let mut command = run::command(&run::ffmpeg()?);
    command.args(["-loglevel", "error"]);
    let mut files = Vec::new();
    let path_for = |track: &Track, extension: &str| {
        let language = track.tag("language");
        let language = if language.is_empty() { String::new() } else { format!("-{}", safe(language)) };
        let path = folder.join(format!("{stem}-{}-{}{language}.{extension}", track.stream.index + 1, format!("{:?}", track.stream.kind).to_lowercase()));
        PathBuf::from(fc_model::paths::unique_path(&path.to_string_lossy(), |p| Path::new(p).exists()))
    };
    let chosen: Vec<&Track> = tracks.iter().filter(|t| t.enabled && t.source == 0).collect();
    for track in chosen.iter().filter(|t| t.stream.kind == Kind::Attachment) {
        let name = safe(track.stream.tag("filename").unwrap_or("attachment.bin"));
        let path = PathBuf::from(fc_model::paths::unique_path(&folder.join(format!("{stem}-{name}")).to_string_lossy(), |p| Path::new(p).exists()));
        command.arg(format!("-dump_attachment:{}", track.stream.index)).arg(&path);
        files.push(path);
    }
    command.arg("-i").arg(&media.path);
    let mut outputs = 0;
    for track in chosen.iter().filter(|t| t.stream.kind != Kind::Attachment) {
        let extension = single_extension(&track.stream, track.is_cover());
        let path = path_for(track, extension);
        command.args(["-map", &format!("0:{}", track.stream.index), "-map_metadata", "0"]);
        match (track.stream.kind, extension) {
            (Kind::Video, "png" | "jpg") => command.args(["-c", "copy", "-frames:v", "1", "-update", "1", "-f", "image2"]),
            (Kind::Subtitle, "srt" | "ass" | "vtt") => &mut command,
            (Kind::Data, _) => command.args(["-c", "copy", "-copy_unknown", "-f", "data"]),
            _ => command.args(["-c", "copy"]),
        };
        command.arg(&path);
        files.push(path);
        outputs += 1;
    }
    if files.is_empty() {
        bail!(tr("No track is ticked.", "Chưa chọn track nào."));
    }
    if outputs == 0 {
        // Chỉ có file đính kèm: ffmpeg vẫn cần một đầu ra.
        command.args(["-t", "0", "-map", "0:0", "-c", "copy", "-f", "null", "-"]);
    }
    if let Err(error) = run::run(&mut command, media.duration, (0.0, 1.0), control) {
        files.iter().for_each(|f| drop(std::fs::remove_file(f)));
        return Err(error);
    }
    Ok(files)
}
