//! Ghép nhiều file cùng thông số thành một, không mã hoá lại; và tải luồng phát từ mạng.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_capture::tr;

use crate::export::{chapter_file, concat_line};
use crate::media::{Chapter, Kind, Media, Stream};
use crate::run::{self, Control};
use crate::tracks::{Fit, Track, fit, same_container};

/// Những khác biệt khiến file ghép có thể hỏng, viết cho người dùng đọc.
pub fn differences(files: &[Media]) -> Vec<String> {
    let mut notes = Vec::new();
    let Some((first, others)) = files.split_first() else { return notes };
    let name = |m: &Media| m.path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    fn main(media: &Media) -> Vec<&Stream> {
        media.streams.iter().filter(|s| matches!(s.kind, Kind::Video | Kind::Audio) && !s.is_cover()).collect()
    }
    let wanted = main(first);
    for other in others {
        let streams = main(other);
        if streams.len() != wanted.len() || streams.iter().zip(&wanted).any(|(a, b)| a.kind != b.kind) {
            notes.push(format!("{}: {}", name(other), tr("different number or order of tracks", "khác số lượng hoặc thứ tự track")));
            continue;
        }
        for (a, b) in streams.iter().zip(&wanted) {
            let mut check = |same: bool, what: &str, a: String, b: String| {
                if !same {
                    notes.push(format!("{}: {what} {a} ≠ {b}", name(other)));
                }
            };
            check(a.codec == b.codec, "codec", a.codec.clone(), b.codec.clone());
            if a.kind == Kind::Video {
                check((a.width, a.height) == (b.width, b.height), tr("size", "cỡ hình"), format!("{}x{}", a.width, a.height), format!("{}x{}", b.width, b.height));
                check(a.pixel_format == b.pixel_format, tr("pixel format", "kiểu điểm ảnh"), a.pixel_format.clone(), b.pixel_format.clone());
                check(a.rotation == b.rotation, tr("rotation", "góc xoay"), a.rotation.to_string(), b.rotation.to_string());
            } else {
                check(a.sample_rate == b.sample_rate, tr("sample rate", "tần số lấy mẫu"), a.sample_rate.to_string(), b.sample_rate.to_string());
            }
        }
    }
    notes
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MergeOptions {
    /// Mỗi file thành một chương mang tên file.
    pub chapters: bool,
    pub keep_metadata: bool,
}

/// Ghép theo thứ tự đã cho. Đuôi của `output` quyết định kiểu file.
pub fn merge(files: &[Media], options: MergeOptions, output: &Path, control: &Control) -> Result<()> {
    let first = files.first().context("no file")?;
    if files.iter().any(|f| f.path == output) {
        bail!(tr("Choose another file name: the original is still in use.", "Hãy chọn tên khác, vì file gốc đang được dùng."));
    }
    let extension = fc_model::paths::extension_of(output);
    let folder = output.parent().unwrap_or(Path::new("."));
    let temporary = |suffix: &str| folder.join(format!(".fc-merge-{}.{suffix}", std::process::id()));
    let (list, chapters, partial) = (temporary("txt"), temporary("meta"), temporary(&extension));
    // Khi nối, ffmpeg dùng đồng hồ của file đầu cho mọi file; file có đồng hồ khác sẽ chạy sai tốc độ.
    let scales = |f: &Media| f.streams.iter().map(|s| (s.time_scale, s.sample_rate)).collect::<Vec<_>>();
    let mixed = files.iter().any(|f| scales(f) != scales(first) || f.formats != first.formats);
    let copies: Vec<PathBuf> = if mixed { (0..files.len()).map(|i| temporary(&format!("{i}.mkv"))).collect() } else { Vec::new() };
    let start = if mixed { 0.5 } else { 0.0 };
    let result = (|| {
        // MKV chứa được gần như mọi loại hình, tiếng và luôn đếm bằng mili giây.
        for (index, (file, copy)) in files.iter().zip(&copies).enumerate() {
            let mut command = run::command(&run::ffmpeg()?);
            command.args(["-loglevel", "error", "-i"]).arg(&file.path);
            for stream in first.streams.iter().filter(|s| !s.is_cover()).filter(|s| Track::new(0, (*s).clone()).enabled) {
                command.args(["-map", &format!("0:{}", stream.index)]);
            }
            let share = |i: usize| start * i as f64 / files.len() as f64;
            command.args(["-map_chapters", "-1", "-c", "copy", "-c:s", "srt"]).arg(copy);
            run::run(&mut command, file.duration, (share(index), share(index + 1)), control)?;
        }
        let parts: Vec<&Path> = if mixed { copies.iter().map(PathBuf::as_path).collect() } else { files.iter().map(|f| f.path.as_path()).collect() };
        std::fs::write(&list, parts.iter().fold("ffconcat version 1.0\n".to_owned(), |text, p| text + &concat_line(p)))?;
        let mut command = run::command(&run::ffmpeg()?);
        command.args(["-loglevel", "error", "-f", "concat", "-safe", "0", "-i"]).arg(&list).arg("-i").arg(&first.path);
        if options.chapters {
            let mut at = 0.0;
            let mut found = Vec::new();
            for file in files {
                let title = file.path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                found.push(Chapter { start: at, end: at + file.duration, title });
                at += file.duration;
            }
            std::fs::write(&chapters, chapter_file(&found))?;
            command.args(["-f", "ffmetadata", "-i"]).arg(&chapters);
        }
        let (mut out, mut from_copy) = (0, 0);
        for stream in first.streams.iter().filter(|s| Track::new(0, (*s).clone()).enabled) {
            let position = from_copy;
            from_copy += usize::from(!stream.is_cover());
            let codec = match fit(&extension, stream, stream.is_cover()) {
                Fit::No => continue,
                Fit::Copy => "copy",
                Fit::Convert(codec) => codec,
            };
            // Ảnh bìa lấy từ file đầu; danh sách nối chỉ mang hình và tiếng.
            let input = match (stream.is_cover(), mixed) {
                (true, _) => format!("1:{}", stream.index),
                (false, true) => format!("0:{position}"),
                (false, false) => format!("0:{}", stream.index),
            };
            command.args(["-map", &input, &format!("-c:{out}"), codec]);
            if options.keep_metadata {
                command.args([format!("-map_metadata:s:{out}"), format!("1:s:{}", stream.index)]);
            }
            if stream.codec == "hevc" && ["mp4", "mov", "m4v"].contains(&extension.as_str()) {
                command.args([format!("-tag:{out}"), "hvc1".into()]);
            }
            out += 1;
        }
        if out == 0 {
            bail!("{} {}", tr("No enabled track can be written to", "Không có track nào ghi được vào"), extension.to_uppercase());
        }
        command.args(["-map_metadata", if options.keep_metadata { "1" } else { "-1" }, "-map_chapters", if options.chapters { "2" } else { "-1" }]);
        if ["mp4", "mov", "m4v", "m4a"].contains(&extension.as_str()) {
            command.args(["-movflags", "+faststart"]);
        }
        let length = files.iter().map(|f| f.duration).sum();
        run::run(command.arg(&partial), length, (start, 1.0), control)?;
        std::fs::rename(&partial, output).with_context(|| format!("{} {}", tr("Cannot write", "Không ghi được"), output.display()))
    })();
    for file in [&list, &chapters, &partial].into_iter().chain(&copies) {
        let _ = std::fs::remove_file(file);
    }
    result
}

/// Tên gợi ý cho file ghép: cạnh file đầu tiên, cùng kiểu file nếu được.
pub fn suggested_output(files: &[Media]) -> Option<PathBuf> {
    let first = files.first()?;
    let extension = same_container(&first.path, &Track::of(0, first));
    let values = crate::template::Values { source: &first.path, extension: &extension, segment: None };
    let path = first.path.parent()?.join(crate::template::expand(crate::template::FILES, &values)?);
    Some(PathBuf::from(fc_model::paths::unique_path(&path.to_string_lossy(), |p| Path::new(p).exists())))
}

/// Chỉ nhận địa chỉ web, để chuỗi lạ không thành tham số hay giao thức khác của ffmpeg.
pub fn is_web_address(address: &str) -> bool {
    let address = address.trim();
    ["http://", "https://"].iter().any(|p| address.get(..p.len()).is_some_and(|a| a.eq_ignore_ascii_case(p)) && address.len() > p.len()) && !address.contains(char::is_whitespace)
}

/// Tải luồng phát (như HLS `.m3u8`) về MKV, giữ nguyên chất lượng.
pub fn download(address: &str, output: &Path, control: &Control) -> Result<()> {
    if !is_web_address(address) {
        bail!(tr("Enter an address that starts with http:// or https://.", "Hãy nhập địa chỉ bắt đầu bằng http:// hoặc https://."));
    }
    // Tải vào file tạm: hỏng giữa chừng thì file cũ cùng tên vẫn còn nguyên.
    let partial = output.with_file_name(format!(".fc-download-{}.{}", std::process::id(), fc_model::paths::extension_of(output)));
    let mut command = run::command(&run::ffmpeg()?);
    command.args(["-loglevel", "error", "-i", address.trim(), "-map", "0:v?", "-map", "0:a?", "-c", "copy"]).arg(&partial);
    // Không biết trước độ dài: tiến độ do giao diện hiện dạng chờ.
    let result = run::run(&mut command, f64::MAX, (0.0, 1.0), control)
        .and_then(|_| std::fs::rename(&partial, output).with_context(|| format!("{} {}", tr("Cannot write", "Không ghi được"), output.display())));
    let _ = std::fs::remove_file(&partial);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_addresses() {
        assert!(is_web_address(" HTTPS://a.b/c.m3u8 "));
        for bad in ["file:///c:/a", "-i x", "http://", "https://a b", "concat:a|b", "đường"] {
            assert!(!is_web_address(bad), "{bad}");
        }
    }
}
