//! Video gửi lên Telegram: MP4 xem được ngay trong khung chat, và không vượt cỡ file mà tài khoản được gửi.

use std::io::{Read, Seek, SeekFrom};

use super::*;

/// Telegram tính theo mảnh 512 KB: tài khoản thường gửi được 4000 mảnh, Premium 8000. Bot chỉ gửi được 50 MB.
const LIMITS: [(&str, u64); 3] = [("free", 4000 * 512 * 1024), ("premium", 8000 * 512 * 1024), ("bot", 50_000_000)];

pub fn fields() -> Vec<Field> {
    vec![
        Field::choice(
            "account",
            tr("Account", "Tài khoản"),
            &[
                ("free", tr("Telegram, at most 2 GB", "Telegram thường, tối đa 2 GB")),
                ("premium", tr("Telegram Premium, at most 4 GB", "Telegram Premium, tối đa 4 GB")),
                ("bot", tr("Sent by a bot, at most 50 MB", "Gửi bằng bot, tối đa 50 MB")),
            ],
            "free",
        ),
        Field::choice(
            "over",
            tr("When it is too large", "Khi quá cỡ"),
            &[("compress", tr("Compress until it fits", "Nén lại cho vừa")), ("split", tr("Cut into parts, same quality", "Chia thành nhiều phần, giữ chất lượng"))],
            "compress",
        ),
        Field::choice("height", tr("Largest height", "Chiều cao tối đa"), &[("auto", tr("As the original", "Như bản gốc")), ("1080", "1080"), ("720", "720"), ("480", "480")], "auto"),
    ]
}

/// Mục lục của file MP4 nằm trước phần hình, nên xem được ngay khi chưa tải hết.
fn starts_fast(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut at = 0u64;
    for _ in 0..64 {
        let mut head = [0u8; 16];
        if file.seek(SeekFrom::Start(at)).is_err() || file.read_exact(&mut head[..8]).is_err() {
            return false;
        }
        let size = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            1 if file.read_exact(&mut head[8..]).is_ok() => u64::from_be_bytes(head[8..].try_into().unwrap_or_default()),
            size => size as u64,
        };
        match &head[4..8] {
            b"moov" => return true,
            b"mdat" => return false,
            _ if size < 8 => return false,
            _ => at += size,
        }
    }
    false
}

/// Cạnh ngắn sau khi thu nhỏ theo lựa chọn của người dùng.
fn side(height: &str, size: (u32, u32)) -> u32 {
    let short = size.0.min(size.1);
    height.parse().map_or(short, |h: u32| h.min(short))
}

impl Job<'_> {
    pub(super) fn telegram(&self, media: &Media) -> Result<Report> {
        let limit = LIMITS.iter().find(|(id, _)| *id == self.values.text("account")).map_or(LIMITS[0].1, |l| l.1);
        self.fit_telegram(media, limit)
    }

    fn fit_telegram(&self, media: &Media, limit: u64) -> Result<Report> {
        let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
        let audio = media.audio().next();
        let size = video.display_size();
        let side = side(self.values.text("height"), size);
        // Chỉ loại này mọi ứng dụng Telegram, kể cả bản web, đều phát được.
        let plays = video.codec == "h264" && video.pixel_format.starts_with("yuv420p") && !video.pixel_format.contains("10") && !video.interlaced && side == size.0.min(size.1);
        let sound_plays = audio.is_none_or(|a| a.codec == "aac");
        let splitting = self.values.text("over") == "split";
        let name = output::name(&media.path);
        if plays && sound_plays && media.size <= limit && extension_of(&media.path) == "mp4" && starts_fast(&media.path) {
            return Ok(Report { notes: vec![format!("{name}: {}", tr("already right for Telegram", "đã hợp với Telegram sẵn rồi"))], ..Report::default() });
        }
        let target = beside(&media.path, "_Telegram", "mp4");
        let sound = |command: &mut Command, copy: bool| {
            if let Some(audio) = audio {
                command.args(["-map", &format!("0:{}", audio.index)]);
                command.args(if copy { &["-c:a", "copy"][..] } else { &["-c:a", "aac", "-b:a", "160k", "-ac", "2"] });
            }
        };
        let draft = Draft::new(target.clone());
        if plays && (media.size <= limit || splitting) {
            let mut command = self.command(media)?;
            command.args(["-map", &format!("0:{}", video.index), "-c:v", "copy"]);
            sound(&mut command, sound_plays);
            command.args(["-movflags", "+faststart"]).arg(&draft.temporary);
            ffmpeg::run(&mut command, media.duration, self.part(0.0, if splitting { 0.6 } else { 1.0 }), self.control)?;
        } else {
            let (width, height) = size;
            let long = width.max(height) as f64 / width.min(height).max(1) as f64;
            let pixels = side as f64 * side as f64 * long;
            let fps = media.fps().clamp(1.0, 60.0);
            // Chừa 3% cho phần vỏ file.
            let allowed = limit as f64 * 8.0 * 0.97 / media.duration.max(0.1) / 1000.0 - if audio.is_some() { 160.0 } else { 0.0 };
            if !splitting && allowed < pixels * fps * 0.06 / 1000.0 {
                // Chật: hai lượt chia dung lượng cho cảnh khó, cảnh dễ đều tay hơn.
                drop(draft);
                return self.squeeze(media, limit as f64, self.values.text("height"), 160.0, target);
            }
            let mut filter = if width >= height { format!("scale=-2:{}", side / 2 * 2) } else { format!("scale={}:-2", side / 2 * 2) };
            filter += ":flags=lanczos,setsar=1";
            if (video.sample_aspect - 1.0).abs() > 0.001 {
                filter = format!("scale=trunc(iw*sar/2)*2:ih,setsar=1,{filter}");
            }
            if video.interlaced {
                filter = format!("bwdif,{filter}");
            }
            if media.fps() > 61.0 {
                filter += ",fps=60";
            }
            let mut command = self.command(media)?;
            command.args(["-map", &format!("0:{}", video.index), "-vf", &filter, "-c:v", "libx264", "-preset", "medium", "-crf", "20", "-pix_fmt", "yuv420p"]);
            if !splitting {
                // Trần tốc độ giữ cho cả file không vượt cỡ, mà cảnh dễ vẫn không tốn hơn mức cần.
                // Video ngắn được phép tới hàng Gbit/s: ffmpeg không nhận số lớn vậy, và trần quá cao làm x264
                // ghi level mà điện thoại không giải mã được.
                let enough = (pixels * fps * 0.4 / 1000.0).max(2000.0);
                command.args(["-maxrate", &format!("{:.0}k", allowed.min(enough)), "-bufsize", &format!("{:.0}k", enough.min(allowed * 2.0))]);
            }
            sound(&mut command, false);
            command.args(["-movflags", "+faststart"]).arg(&draft.temporary);
            ffmpeg::run(&mut command, media.duration, self.part(0.0, if splitting { 0.9 } else { 1.0 }), self.control)?;
        }
        let written = size_of(&draft.temporary);
        if written <= limit {
            let path = draft.keep()?;
            return self.told(media, path);
        }
        if !splitting {
            drop(draft);
            return self.squeeze(media, limit as f64, self.values.text("height"), 160.0, target);
        }
        let files = self.split(&draft.temporary, media, written, limit)?;
        let note = format!("{name}: {} {}", files.len(), tr("parts", "phần"));
        Ok(Report { files, notes: vec![note], ..Report::default() })
    }

    /// Cắt ở khung hình chính, không nén lại. Phần nào lỡ vượt cỡ thì chia nhỏ hơn rồi làm lại.
    fn split(&self, source: &Path, media: &Media, size: u64, limit: u64) -> Result<Vec<PathBuf>> {
        let mut count = (size as f64 / limit as f64 * 1.03).ceil().max(2.0);
        for _ in 0..8 {
            let folder = output::unused(output::parent(&media.path).join(format!(".ctrlaltkit-{}", std::process::id())));
            std::fs::create_dir_all(&folder)?;
            let folder = Folder(folder);
            let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
            command.args(["-loglevel", "error", "-i"]).arg(source).args(["-map", "0", "-c", "copy", "-f", "segment", "-segment_time", &format!("{:.3}", media.duration / count)]);
            command.args(["-reset_timestamps", "1", "-segment_format_options", "movflags=+faststart", "-segment_start_number", "1"]).arg("%03d.mp4");
            // Tên thư mục có dấu `%` thì ffmpeg hiểu nhầm là chỗ điền số, nên chạy ngay trong đó.
            command.current_dir(&folder.0);
            ffmpeg::run(&mut command, media.duration, self.part(0.9, 1.0), self.control)?;
            let mut parts: Vec<PathBuf> = std::fs::read_dir(&folder.0)?.flatten().map(|e| e.path()).collect();
            parts.sort();
            if parts.iter().any(|p| size_of(p) > limit) {
                count = (count * 1.3).ceil();
                continue;
            }
            let mut files = Vec::new();
            for (index, part) in parts.iter().enumerate() {
                let path = beside(&media.path, &format!("_Telegram_{}", index + 1), "mp4");
                std::fs::rename(part, &path)?;
                files.push(path);
            }
            return Ok(files);
        }
        bail!("{} {}", tr("Cannot get below", "Không xuống được dưới"), readable_size(limit))
    }
}

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videos_fit_telegram() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        let make = |arguments: &[&str], path: &Path| {
            let mut command = ffmpeg::command(&ffmpeg::ffmpeg().unwrap());
            command.args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=320x240:r=25:d=8", "-f", "lavfi", "-i", "sine=440:d=8", "-map", "0", "-map", "1"]);
            assert!(command.args(arguments).arg(path).status().unwrap().success());
        };
        make(&["-c:v", "libx264", "-g", "25", "-b:v", "1500k", "-c:a", "aac"], &at("phim.mkv"));
        make(&["-c:v", "mpeg4", "-q:v", "2", "-c:a", "libmp3lame"], &at("cũ.avi"));
        make(&["-c:v", "libx264", "-c:a", "aac", "-movflags", "+faststart"], &at("sẵn.mp4"));
        assert!(starts_fast(&at("sẵn.mp4")) && !starts_fast(&at("phim.mkv")));
        let fit = |file: &str, choices: &[(&str, &str)], limit: u64| {
            let fields = fields();
            let mut values = Values::default();
            fields.iter().for_each(|f| values.set(&fields, f.key, &f.default).unwrap());
            choices.iter().for_each(|(k, v)| values.set(&fields, k, v).unwrap());
            let control = Control::default();
            let job = Job { values: &values, control: &control, share: (0.0, 1.0) };
            let report = job.fit_telegram(&Media::open(&at(file)).unwrap(), limit).unwrap();
            for path in &report.files {
                let media = Media::open(path).unwrap();
                assert_eq!((media.video().unwrap().codec.as_str(), media.audio().next().unwrap().codec.as_str()), ("h264", "aac"), "{path:?}");
                assert!(media.size <= limit && starts_fast(path), "{path:?} {} > {limit}", media.size);
            }
            assert!(!std::fs::read_dir(folder.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".ctrlaltkit")));
            report
        };
        let big = LIMITS[1].1;
        // Đã hợp thì không đụng tới; H.264 thì chỉ đổi vỏ, không nén lại.
        assert!(fit("sẵn.mp4", &[], big).files.is_empty());
        let copied = fit("phim.mkv", &[], big).files;
        assert_eq!(copied, [at("phim_Telegram.mp4")]);
        let (before, after) = (size_of(&at("phim.mkv")) as f64, size_of(&copied[0]) as f64);
        assert!((before - after).abs() / before < 0.05, "{before} {after}");
        assert_eq!(fit("cũ.avi", &[], big).files.len(), 1);
        // Chật thì nén lại; muốn giữ chất lượng thì chia phần, tổng thời lượng không đổi.
        assert_eq!(fit("phim.mkv", &[], 600_000).files.len(), 1);
        std::fs::create_dir(at("100%d")).unwrap();
        std::fs::copy(at("phim.mkv"), at("100%d/phim.mkv")).unwrap();
        assert!(fit("100%d/phim.mkv", &[("over", "split")], 600_000).files.len() >= 3);
        let parts = fit("phim.mkv", &[("over", "split")], 600_000).files;
        let length: f64 = parts.iter().map(|p| Media::open(p).unwrap().duration).sum();
        assert!(parts.len() >= 3 && (length - 8.0).abs() < 0.5, "{} {length}", parts.len());
        assert_eq!(parts[0], at("phim_Telegram_1.mp4"));
        let small = fit("cũ.avi", &[("height", "480")], big).files;
        assert_eq!(Media::open(&small[0]).unwrap().video().unwrap().display_size(), (320, 240));
    }
}
