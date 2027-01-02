//! Công cụ video và âm thanh, chạy bằng ffmpeg.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use fc_capture::tr;
use fc_cut::detect::{self, Detector};
use fc_cut::media::Stream;
use fc_cut::tracks::single_extension;
use fc_cut::{Media, Segment, images, run as ffmpeg, segments};
use fc_engine::platform::{TemporaryFile, temporary_file};
use fc_model::paths::extension_of;

use crate::output::{self, Draft, beside, readable_size, size_of};
use crate::{Control, Field, Report, Values};

mod telegram;

pub fn fields(id: &str) -> Vec<Field> {
    match id {
        "extract-audio" => vec![
            Field::choice(
                "format",
                tr("Format", "Định dạng"),
                &[
                    ("mp3", "MP3"),
                    ("original", tr("Original sound, no quality loss", "Giữ tiếng gốc, không giảm chất lượng")),
                    ("m4a", "M4A (AAC)"),
                    ("wav", "WAV"),
                    ("flac", "FLAC"),
                ],
                "mp3",
            ),
            Field::choice("bitrate", tr("Quality", "Chất lượng"), &[("320", "320 kbps"), ("256", "256 kbps"), ("192", "192 kbps"), ("128", "128 kbps")], "256").when("format", &["mp3", "m4a"]),
            Field::choice(
                "tracks",
                tr("When there are several sound tracks", "Khi video có nhiều track tiếng"),
                &[("main", tr("Take the main one", "Lấy track chính")), ("all", tr("One file for each", "Mỗi track một file"))],
                "main",
            ),
        ],
        "cut-silence" => vec![
            Field::number("level", tr("Silence is quieter than", "Coi là lặng khi nhỏ hơn"), (-80.0, -10.0, 1.0), "dB", -35.0),
            Field::number("shortest", tr("Cut silences longer than", "Cắt khoảng lặng dài hơn"), (0.1, 30.0, 0.1), tr("s", "giây"), 0.6),
            Field::number("margin", tr("Keep around the speech", "Chừa lại quanh tiếng nói"), (0.0, 5.0, 0.05), tr("s", "giây"), 0.15),
        ],
        "vertical" => vec![
            Field::choice("ratio", tr("Frame", "Khung"), &[("9:16", "9:16 (TikTok, Reels, Shorts)"), ("4:5", "4:5"), ("1:1", "1:1")], "9:16"),
            Field::choice(
                "mode",
                tr("How", "Cách làm"),
                &[
                    ("blur", tr("Keep all, blurred background", "Giữ đủ hình, nền mờ")),
                    ("crop", tr("Fill the frame, crop the sides", "Lấp đầy khung, cắt hai bên")),
                    ("black", tr("Keep all, black background", "Giữ đủ hình, nền đen")),
                ],
                "blur",
            ),
            Field::number("position", tr("Part to keep (0 = left, 100 = right)", "Phần giữ lại (0 = trái, 100 = phải)"), (0.0, 100.0, 1.0), "%", 50.0).when("mode", &["crop"]),
            Field::choice("width", tr("Width", "Chiều ngang"), &[("1080", "1080"), ("720", "720"), ("2160", "2160")], "1080"),
        ],
        "loudness" => vec![
            Field::number("target", tr("Loudness", "Âm lượng"), (-30.0, -8.0, 0.5), "LUFS", -14.0),
            Field::number("peak", tr("Highest peak", "Đỉnh cao nhất"), (-9.0, 0.0, 0.5), "dBTP", -1.0),
        ],
        "thumbnails" => vec![
            Field::number("count", tr("Number of frames", "Số khung hình"), (1.0, 60.0, 1.0), "", 9.0),
            Field::choice("size", tr("Size", "Cỡ"), &[("original", tr("Original", "Cỡ gốc")), ("1280", "1280x720 (YouTube)"), ("1920", "1920x1080")], "original"),
            Field::choice("format", tr("Format", "Định dạng"), &[("jpg", "JPEG"), ("png", "PNG")], "jpg"),
        ],
        "proxy" => vec![
            Field::choice("height", tr("Height", "Chiều cao"), &[("540", "540"), ("720", "720"), ("1080", "1080"), ("0", tr("Same", "Như gốc"))], "720"),
            Field::choice("codec", tr("Codec", "Kiểu nén"), &[("h264", "H.264 (.mp4)"), ("prores", "ProRes Proxy (.mov)"), ("dnxhr", "DNxHR LB (.mov)")], "h264"),
        ],
        "telegram-video" => telegram::fields(),
        "compress-video" => vec![
            Field::number("size", tr("At most", "Tối đa"), (1.0, 4000.0, 1.0), "MB", 25.0),
            Field::choice(
                "height",
                tr("Largest height", "Chiều cao tối đa"),
                &[("auto", tr("Automatic", "Tự chọn")), ("1080", "1080"), ("720", "720"), ("480", "480")],
                "auto",
            ),
        ],
        _ => vec![Field::choice(
            "strength",
            tr("Strength", "Mức lọc"),
            &[("light", tr("Light", "Nhẹ")), ("medium", tr("Medium", "Vừa")), ("strong", tr("Strong", "Mạnh"))],
            "medium",
        )],
    }
}

pub fn run(id: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        let job = Job { values, control, share: (index as f64 / files.len() as f64, (index + 1) as f64 / files.len() as f64) };
        let result = Media::open(file).and_then(|media| match id {
            "extract-audio" => job.extract_audio(&media),
            "cut-silence" => job.cut_silence(&media),
            "vertical" => job.vertical(&media),
            "loudness" => job.loudness(&media),
            "thumbnails" => job.thumbnails(&media),
            "proxy" => job.proxy(&media),
            "compress-video" => job.compress(&media),
            "telegram-video" => job.telegram(&media),
            _ => job.denoise(&media),
        });
        control.check()?;
        results.push(result);
    }
    Ok(Report::collect(files, results))
}

/// Đuôi file và bộ nén cho kết quả âm thanh, theo loại của file nguồn.
pub fn audio_format(path: &Path) -> (&'static str, &'static [&'static str]) {
    match extension_of(path).as_str() {
        "wav" => ("wav", &["-c:a", "pcm_s24le"]),
        "flac" | "ape" => ("flac", &["-c:a", "flac"]),
        "aiff" => ("aiff", &["-c:a", "pcm_s24be"]),
        "ogg" | "oga" => ("ogg", &["-c:a", "libvorbis", "-q:a", "7"]),
        "opus" => ("opus", &["-c:a", "libopus", "-b:a", "160k"]),
        "mp3" => ("mp3", &["-c:a", "libmp3lame", "-b:a", "256k"]),
        _ => ("m4a", &["-c:a", "aac", "-b:a", "256k"]),
    }
}

/// Ảnh bìa: WAV, OGG và Opus không nhận luồng hình, đưa vào là ffmpeg dừng.
pub fn keep_cover(command: &mut Command, extension: &str) {
    if ["mp3", "m4a", "flac", "aiff"].contains(&extension) {
        command.args(["-map", "0:v?", "-c:v", "copy"]);
        if extension == "aiff" {
            command.args(["-write_id3v2", "1"]);
        }
    }
}

/// Đuôi file giữ được hình y nguyên, và bộ nén tiếng hợp với nó.
pub fn video_format(path: &Path) -> (&'static str, &'static [&'static str]) {
    match extension_of(path).as_str() {
        "mp4" | "m4v" => ("mp4", &["-c:a", "aac", "-b:a", "256k"]),
        "mov" => ("mov", &["-c:a", "aac", "-b:a", "256k"]),
        "webm" => ("webm", &["-c:a", "libopus", "-b:a", "192k"]),
        _ => ("mkv", &["-c:a", "aac", "-b:a", "256k"]),
    }
}

/// Bộ nén và đuôi file khi tách tiếng mà không làm giảm chất lượng.
fn original_audio(stream: &Stream) -> (&'static str, &'static str) {
    match (single_extension(stream, false), stream.codec.strip_prefix("pcm_")) {
        // PCM kiểu khác của MOV, DVD, Blu-ray: đổi sang kiểu mà WAV chứa được, từng mẫu vẫn y nguyên.
        ("mka", Some("s16be")) => ("wav", "pcm_s16le"),
        ("mka", Some("s32be")) => ("wav", "pcm_s32le"),
        ("mka", Some("f32be")) => ("wav", "pcm_f32le"),
        ("mka", Some("f64be")) => ("wav", "pcm_f64le"),
        ("mka", Some(_)) => ("wav", "pcm_s24le"),
        (extension, _) => (extension, "copy"),
    }
}

pub const H264: &[&str] = &["-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p"];

struct Job<'a> {
    values: &'a Values,
    control: &'a Control,
    share: (f64, f64),
}

impl Job<'_> {
    fn part(&self, from: f64, to: f64) -> (f64, f64) {
        let length = self.share.1 - self.share.0;
        (self.share.0 + length * from, self.share.0 + length * to)
    }

    fn command(&self, media: &Media) -> Result<Command> {
        let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
        command.args(["-loglevel", "error", "-i"]).arg(&media.path);
        Ok(command)
    }

    /// Chạy lệnh ghi ra `target`; file chỉ xuất hiện khi đã xong hẳn.
    fn write(&self, command: &mut Command, target: PathBuf, length: f64, share: (f64, f64)) -> Result<PathBuf> {
        let draft = Draft::new(target);
        ffmpeg::run(command.arg(&draft.temporary), length, share, self.control)?;
        if size_of(&draft.temporary) == 0 {
            bail!(tr("ffmpeg wrote nothing.", "ffmpeg không ghi ra gì."));
        }
        draft.keep()
    }

    fn extract_audio(&self, media: &Media) -> Result<Report> {
        let tracks: Vec<&Stream> = media.audio().collect();
        let first = *tracks.first().context(tr("There is no sound.", "File không có tiếng."))?;
        let main = tracks.iter().copied().find(|t| t.dispositions.iter().any(|d| d == "default")).unwrap_or(first);
        let all = self.values.text("tracks") == "all" && tracks.len() > 1;
        let chosen = if all { tracks.clone() } else { vec![main] };
        let bitrate = format!("{}k", self.values.text("bitrate"));
        let mut report = Report::default();
        for (index, track) in chosen.iter().enumerate() {
            // Tiếng 24 bit thì giữ đủ 24 bit; còn lại 16 bit là đủ, để file không to vô ích.
            let deep = track.codec.contains("s24") || track.codec.contains("s32") || track.details.contains("s32");
            let (extension, codec): (&str, Vec<&str>) = match self.values.text("format") {
                "original" => {
                    let (extension, codec) = original_audio(track);
                    (extension, vec!["-c:a", codec])
                }
                "m4a" => ("m4a", vec!["-c:a", "aac", "-b:a", &bitrate]),
                "wav" => ("wav", vec!["-c:a", if deep { "pcm_s24le" } else { "pcm_s16le" }]),
                "flac" => ("flac", vec!["-c:a", "flac", "-sample_fmt", if deep { "s32" } else { "s16" }]),
                // Windows chỉ đọc được thẻ ID3 đời 2.3.
                _ => ("mp3", vec!["-c:a", "libmp3lame", "-b:a", &bitrate, "-id3v2_version", "3"]),
            };
            let suffix = match (all, track.language.as_str()) {
                (false, _) => String::new(),
                (true, "") => format!("_{}", index + 1),
                (true, language) => format!("_{}-{language}", index + 1),
            };
            let mut command = self.command(media)?;
            command.args(["-map", &format!("0:{}", track.index)]).args(codec);
            let share = self.part(index as f64 / chosen.len() as f64, (index + 1) as f64 / chosen.len() as f64);
            report.files.push(self.write(&mut command, beside(&media.path, &suffix, extension), media.duration, share)?);
        }
        if !all && tracks.len() > 1 {
            report.notes.push(format!("{}: {} {}", output::name(&media.path), tracks.len(), tr("sound tracks, only the main one was taken", "track tiếng, chỉ lấy track chính")));
        }
        Ok(report)
    }

    fn cut_silence(&self, media: &Media) -> Result<Report> {
        let audio = media.audio().next().context(tr("There is no sound.", "File không có tiếng."))?;
        let video = media.video();
        let detector = Detector::Silence { shortest: self.values.number("shortest"), level: self.values.number("level") };
        let silences = {
            // `detect` báo tiến độ 0..1 cho riêng nó, nên dùng bộ điều khiển phụ khi có nhiều file.
            let found = detect::run(media, audio.index, detector, (0.0, media.duration), self.control)?;
            self.control.set_progress(self.part(0.0, 0.15).1);
            found
        };
        let margin = self.values.number("margin");
        let cuts: Vec<Segment> = silences
            .iter()
            .filter_map(Segment::range)
            .map(|(from, to)| {
                // Đầu và cuối file không có tiếng nói phía ngoài để chừa.
                let from = if from <= 0.01 { 0.0 } else { from + margin };
                let to = if to >= media.duration - 0.05 { media.duration } else { to - margin };
                (from, to)
            })
            .filter(|(from, to)| to - from > 0.05)
            .map(|(from, to)| Segment::new(from, to))
            .collect();
        let name = output::name(&media.path);
        if cuts.is_empty() {
            return Ok(Report { notes: vec![format!("{name}: {}", tr("no silence was found", "không có khoảng lặng nào"))], ..Report::default() });
        }
        let fps = video.map(|_| media.fps());
        let mut keep: Vec<(f64, f64)> = segments::invert(&cuts, media.duration).iter().filter_map(Segment::range).collect();
        if let Some(fps) = fps {
            // Hình chỉ cắt được ở ranh giới khung, nên tiếng cũng cắt đúng chỗ ấy để không lệch dần.
            keep.iter_mut().for_each(|(from, to)| (*from, *to) = ((*from * fps).round() / fps, (*to * fps).round() / fps));
        }
        keep.retain(|(from, to)| to - from > 0.02);
        if keep.is_empty() {
            bail!(tr("Everything is quieter than this level.", "Toàn bộ file đều nhỏ hơn mức này."));
        }
        let length: f64 = keep.iter().map(|(from, to)| to - from).sum();

        let mut graph = String::new();
        if let (Some(video), Some(fps)) = (video, fps) {
            // Dịch nửa khung để làm tròn số không quyết định khung ở ranh giới.
            let half = 0.5 / fps;
            let ranges: Vec<_> = keep.iter().map(|(from, to)| (from - half, to - half)).collect();
            graph += &format!("[0:{}]setpts=PTS-STARTPTS,fps={fps:.6}:start_time=0,select='{}',setpts=N/{fps:.6}/TB,format=yuv420p[v];", video.index, inside(&ranges));
        }
        graph += &format!(
            "[0:{}]aresample=async=1:first_pts=0,asetnsamples=n=32:p=0,aselect='{}',asetpts=N/SR/TB,asetnsamples=n=1024:p=0[a]",
            audio.index,
            inside(&keep)
        );
        // Video dài có thể có hàng nghìn đoạn, quá giới hạn độ dài dòng lệnh.
        let script = TemporaryFile(temporary_file("filter.txt"));
        std::fs::write(&script.0, graph)?;
        let mut command = self.command(media)?;
        command.arg("-/filter_complex").arg(&script.0);
        let target = if video.is_some() {
            command.args(["-map", "[v]", "-map", "[a]"]).args(H264).args(["-c:a", "aac", "-b:a", "256k", "-movflags", "+faststart"]);
            beside(&media.path, "_no-silence", "mp4")
        } else {
            let (extension, codec) = audio_format(&media.path);
            command.args(["-map", "[a]"]).args(codec);
            beside(&media.path, "_no-silence", extension)
        };
        let path = self.write(&mut command, target, length, self.part(0.15, 1.0))?;
        let note = format!(
            "{}: {} {}, {} → {}",
            output::name(&path),
            cuts.len(),
            tr("silences removed", "khoảng lặng đã cắt"),
            clock(media.duration),
            clock(length)
        );
        Ok(Report { files: vec![path], notes: vec![note], ..Report::default() })
    }

    fn vertical(&self, media: &Media) -> Result<Report> {
        let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
        let width: u32 = self.values.text("width").parse().unwrap_or(1080);
        let height = match self.values.text("ratio") {
            "4:5" => width * 5 / 4,
            "1:1" => width,
            _ => width * 16 / 9,
        } / 2 * 2;
        let square = "scale=trunc(iw*sar/2)*2:ih,setsar=1";
        let fit = format!("scale={width}:{height}:force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos");
        let input = format!("[0:{}]{square}", video.index);
        let graph = match self.values.text("mode") {
            "crop" => format!(
                "{input},scale={width}:{height}:force_original_aspect_ratio=increase:force_divisible_by=2:flags=lanczos,crop={width}:{height}:(iw-ow)*{0:.4}:(ih-oh)*{0:.4}[v]",
                self.values.number("position") / 100.0
            ),
            "black" => format!("{input},{fit},pad={width}:{height}:(ow-iw)/2:(oh-ih)/2[v]"),
            _ => {
                // Làm mờ trên bản nhỏ: nhanh hơn nhiều mà nhìn không khác.
                let (small_width, small_height) = (width / 8 * 2 / 2, height / 8 * 2 / 2);
                format!(
                    "{input},split[a][b];[a]scale={small_width}:{small_height}:force_original_aspect_ratio=increase,crop={small_width}:{small_height},gblur=sigma=8,eq=brightness=-0.08,scale={width}:{height}:flags=bicubic,setsar=1[back];[b]{fit}[front];[back][front]overlay=(W-w)/2:(H-h)/2[v]"
                )
            }
        };
        let mut command = self.command(media)?;
        command.args(["-filter_complex", &graph, "-map", "[v]", "-map", "0:a:0?"]).args(H264);
        command.args(["-c:a", "aac", "-b:a", "256k", "-movflags", "+faststart"]);
        let suffix = format!("_{}", self.values.text("ratio").replace(':', "x"));
        let path = self.write(&mut command, beside(&media.path, &suffix, "mp4"), media.duration, self.share)?;
        Ok(Report { files: vec![path], ..Report::default() })
    }

    fn loudness(&self, media: &Media) -> Result<Report> {
        let audio = media.audio().next().context(tr("There is no sound.", "File không có tiếng."))?;
        let (target, peak) = (self.values.number("target"), self.values.number("peak"));
        let measure = |path: &Path, stream: usize, share: (f64, f64)| -> Result<Loudness> {
            let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
            command.args(["-loglevel", "info", "-i"]).arg(path);
            command.args(["-map", &format!("0:{stream}"), "-af", &format!("loudnorm=I={target}:TP={peak}:LRA=11:print_format=json"), "-f", "null", "-"]);
            let mut lines = Vec::new();
            let mut inside = false;
            ffmpeg::run_reading(&mut command, media.duration, share, self.control, |line| {
                inside |= line.trim() == "{";
                if inside {
                    lines.push(line.to_owned());
                }
                inside &= line.trim() != "}";
            })?;
            Loudness::parse(&lines).context(tr("The sound could not be measured.", "Không đo được âm lượng."))
        };
        let before = measure(&media.path, audio.index, self.part(0.0, 0.35))?;
        if before.integrated < -69.0 {
            bail!(tr("The sound is silent.", "File không có âm thanh nào nghe được."));
        }
        // Chỉ chỉnh to nhỏ đều khi đỉnh cho phép; không thì loudnorm mới phải nén bớt độ động.
        let gain = target - before.integrated;
        let filter = if before.peak + gain <= peak {
            format!("volume={gain:.2}dB")
        } else {
            format!(
                "loudnorm=I={target}:TP={peak}:LRA={:.2}:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear=true,aresample={}",
                before.range.clamp(1.0, 50.0).max(11.0),
                before.integrated,
                before.peak,
                before.range,
                before.threshold,
                before.offset,
                audio.sample_rate.clamp(8000, 96000)
            )
        };
        let mut command = self.command(media)?;
        let target_path = if media.video().is_some() {
            let (extension, codec) = video_format(&media.path);
            command.args(["-map", "0:v?", "-map", &format!("0:{}", audio.index), "-map", "0:s?", "-c", "copy", "-af", &filter]).args(codec);
            if extension != "webm" && extension != "mkv" {
                command.args(["-c:s", "mov_text", "-movflags", "+faststart"]);
            }
            beside(&media.path, "_loudness", extension)
        } else {
            let (extension, codec) = audio_format(&media.path);
            command.args(["-map", &format!("0:{}", audio.index), "-af", &filter]).args(codec);
            keep_cover(&mut command, extension);
            beside(&media.path, "_loudness", extension)
        };
        let path = self.write(&mut command, target_path, media.duration, self.part(0.35, 0.75))?;
        let written = Media::open(&path)?;
        let after = measure(&path, written.audio().next().map_or(0, |a| a.index), self.part(0.75, 1.0))?;
        let note = format!("{}: {:.1} → {:.1} LUFS, {} {:.1} dBTP", output::name(&path), before.integrated, after.integrated, tr("peak", "đỉnh"), after.peak);
        Ok(Report { files: vec![path], notes: vec![note], ..Report::default() })
    }

    fn thumbnails(&self, media: &Media) -> Result<Report> {
        let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
        let count = self.values.number("count").max(1.0) as usize;
        let format = self.values.text("format");
        let folder = output::unused(output::parent(&media.path).join(format!("{}_thumbnails", output::stem(&media.path))));
        std::fs::create_dir_all(&folder)?;
        let step = media.duration / count as f64;
        let mut files = Vec::new();
        for index in 0..count {
            // Trong mỗi phần, `thumbnail` chọn khung tiêu biểu nhất, tránh được khung đen và khung nhoè lúc chuyển cảnh.
            let middle = step * (index as f64 + 0.5);
            let window = step.min(2.0);
            let from = (middle - window / 2.0).max(0.0);
            let path = folder.join(format!("{}-{:02}.{format}", output::stem(&media.path), index + 1));
            let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
            command.args(["-loglevel", "error"]);
            ffmpeg::decode_at(&mut command, media, from);
            let mut filter = format!("{},thumbnail={}", ffmpeg::TRIM, ((window * media.fps()) as u32).clamp(2, 240));
            match self.values.text("size") {
                "1280" => filter += ",scale=1280:720:force_original_aspect_ratio=increase:flags=lanczos,crop=1280:720",
                "1920" => filter += ",scale=1920:1080:force_original_aspect_ratio=increase:flags=lanczos,crop=1920:1080",
                _ => {}
            }
            command.args(["-t", &format!("{window:.3}"), "-map", &format!("0:{}", video.index), "-vf", &filter, "-frames:v", "1"]);
            if format == "jpg" {
                command.args(["-q:v", "2", "-pix_fmt", "yuvj420p"]);
            }
            let share = self.part(index as f64 / count as f64, (index + 1) as f64 / count as f64);
            ffmpeg::run(command.args(["-update", "1"]).arg(&path), 1.0, share, self.control)?;
            if !path.is_file() {
                // Video quá ngắn cho cả khoảng: lấy đúng khung ở giữa.
                images::snapshot(media, video.index, middle, &path, self.control)?;
            }
            files.push(path);
        }
        self.control.set_progress(self.share.1);
        let note = format!("{} {}", files.len(), tr("frames written", "khung hình đã lưu"));
        Ok(Report { files: vec![folder], notes: vec![note], ..Report::default() })
    }

    fn proxy(&self, media: &Media) -> Result<Report> {
        let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
        let height = self.values.number("height") as u32;
        let source = video.display_size().1;
        let scale = if height > 0 && height < source { format!("scale=-2:{height}:flags=bicubic") } else { "scale=trunc(iw/2)*2:trunc(ih/2)*2".into() };
        let mut command = self.command(media)?;
        // Phần mềm dựng nối lại file gốc theo số khung và số kênh tiếng, nên giữ nguyên cả hai.
        command.args(["-map", &format!("0:{}", video.index), "-map", "0:a?", "-map_metadata", "0", "-fps_mode", "passthrough"]);
        let extension = match self.values.text("codec") {
            "prores" => {
                command.args(["-vf", &scale, "-c:v", "prores_ks", "-profile:v", "0", "-vendor", "apl0", "-pix_fmt", "yuv422p10le", "-c:a", "pcm_s16le"]);
                "mov"
            }
            "dnxhr" => {
                command.args(["-vf", &scale, "-c:v", "dnxhd", "-profile:v", "dnxhr_lb", "-pix_fmt", "yuv422p", "-c:a", "pcm_s16le"]);
                "mov"
            }
            _ => {
                // Khung khoá dày để tua mượt khi dựng.
                command.args(["-vf", &scale, "-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-g", "12", "-bf", "0", "-pix_fmt", "yuv420p"]);
                command.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]);
                "mp4"
            }
        };
        let path = self.write(&mut command, beside(&media.path, "_proxy", extension), media.duration, self.share)?;
        let note = format!("{}: {} → {}", output::name(&path), readable_size(media.size), readable_size(size_of(&path)));
        Ok(Report { files: vec![path], notes: vec![note], ..Report::default() })
    }

    fn compress(&self, media: &Media) -> Result<Report> {
        let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
        let limit = self.values.number("size") * 1024.0 * 1024.0;
        let name = output::name(&media.path);
        if media.size as f64 <= limit && extension_of(&media.path) == "mp4" && video.codec == "h264" {
            return Ok(Report { notes: vec![format!("{name}: {} ({})", tr("already small enough", "đã đủ nhỏ"), readable_size(media.size))], ..Report::default() });
        }
        self.squeeze(media, limit, self.values.text("height"), 128.0, beside(&media.path, &format!("_{}MB", self.values.number("size")), "mp4"))
    }

    /// Nén hai lượt cho vừa `limit` byte. `best_sound`: tốc độ tiếng cao nhất, kbit/s.
    fn squeeze(&self, media: &Media, limit: f64, height_choice: &str, best_sound: f64, target: PathBuf) -> Result<Report> {
        let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
        let audio = media.audio().next();
        // Chừa 3% cho phần vỏ file.
        let total = limit * 8.0 * 0.97 / media.duration.max(0.1) / 1000.0;
        let sound = if audio.is_none() { 0.0 } else { (total * 0.15).clamp(32.0, best_sound).round() };
        let picture = total - sound;
        if picture < 60.0 {
            bail!(
                "{} {:.0} MB",
                tr("The video is too long for this size; it needs at least", "Video quá dài so với dung lượng này; cần ít nhất"),
                ((60.0 + 32.0f64.max(sound)) * 1000.0 * media.duration / 8.0 / 0.97 / 1048576.0).ceil()
            );
        }
        let (width, height) = video.display_size();
        let short = width.min(height).max(1);
        let long = width.max(height) as f64 / short as f64;
        let fps = media.fps().clamp(1.0, 30.0);
        // Dưới mức này H.264 bắt đầu vỡ khối; hạ cỡ hình thì đẹp hơn.
        let enough = |side: u32| picture * 1000.0 >= side as f64 * side as f64 * long * fps * 0.045;
        let side = match height_choice {
            "auto" => [1080, 720, 540, 480, 360].into_iter().find(|s| enough(*s)).unwrap_or(240),
            chosen => chosen.parse().unwrap_or(720),
        }
        .min(short);
        // Đã thừa chất lượng thì đừng phồng file lên hơn bản gốc.
        let source_rate = media.size as f64 * 8.0 / media.duration.max(0.1) / 1000.0;
        let picture = picture.min(side as f64 * side as f64 * long * fps * 0.2 / 1000.0).min(source_rate.max(100.0));
        let mut filter = if width >= height { format!("scale=-2:{}", side / 2 * 2) } else { format!("scale={}:-2", side / 2 * 2) };
        filter += ":flags=lanczos,setsar=1";
        if (video.sample_aspect - 1.0).abs() > 0.001 {
            // Điểm ảnh không vuông (DVD, máy quay cũ): kéo về vuông trước, không thì hình bị bóp.
            filter = format!("scale=trunc(iw*sar/2)*2:ih,setsar=1,{filter}");
        }
        if media.fps() > 31.0 {
            filter += ",fps=30";
        }
        let draft = Draft::new(target);
        let log = temporary_file("2pass");
        let _logs = [TemporaryFile(with_suffix(&log, "-0.log")), TemporaryFile(with_suffix(&log, "-0.log.mbtree"))];
        let mut rate = picture;
        // Bộ nén đôi khi vượt nhẹ với video rất ngắn; khi đó hạ xuống và ghi lại.
        for attempt in 0..3 {
            for pass in 1..=2 {
                let mut command = self.command(media)?;
                command.args(["-map", &format!("0:{}", video.index), "-vf", &filter, "-c:v", "libx264", "-preset", "medium", "-pix_fmt", "yuv420p"]);
                command.args(["-b:v", &format!("{rate:.0}k"), "-maxrate", &format!("{:.0}k", rate * 2.0), "-bufsize", &format!("{:.0}k", rate * 4.0)]);
                command.args(["-pass", &pass.to_string(), "-passlogfile"]).arg(&log);
                let share = if attempt == 0 { self.part((pass - 1) as f64 * 0.4, pass as f64 * 0.45) } else { self.part(0.9, 1.0) };
                if pass == 1 {
                    command.args(["-an", "-f", "null", "-"]);
                } else {
                    if let Some(audio) = audio {
                        command.args(["-map", &format!("0:{}", audio.index), "-c:a", "aac", "-b:a", &format!("{sound:.0}k"), "-ac", "2"]);
                    }
                    command.args(["-movflags", "+faststart"]).arg(&draft.temporary);
                }
                ffmpeg::run(&mut command, media.duration, share, self.control)?;
            }
            let size = size_of(&draft.temporary) as f64;
            if size <= limit {
                break;
            }
            if attempt == 2 {
                bail!("{} {}", tr("Cannot get below", "Không xuống được dưới"), readable_size(size as u64));
            }
            rate *= limit / size * 0.95;
        }
        let path = draft.keep()?;
        self.told(media, path)
    }

    /// Báo cáo cỡ file trước và sau.
    fn told(&self, media: &Media, path: PathBuf) -> Result<Report> {
        let written = Media::open(&path)?;
        let size = written.video().map(|v| v.display_size()).unwrap_or_default();
        let note = format!("{}: {} → {}, {}x{}", output::name(&path), readable_size(media.size), readable_size(size_of(&path)), size.0, size.1);
        Ok(Report { files: vec![path], notes: vec![note], ..Report::default() })
    }

    fn denoise(&self, media: &Media) -> Result<Report> {
        let audio = media.audio().next().context(tr("There is no sound.", "File không có tiếng."))?;
        let (reduction, floor) = match self.values.text("strength") {
            "light" => (8, -50),
            "strong" => (24, -35),
            _ => (15, -42),
        };
        // Bỏ tiếng ù dưới giọng nói trước, rồi để bộ lọc tự theo mức ồn thay đổi trong file.
        let filter = format!("highpass=f=70,afftdn=nr={reduction}:nf={floor}:tn=1:gs=8");
        let mut command = self.command(media)?;
        let target = if media.video().is_some() {
            let (extension, codec) = video_format(&media.path);
            command.args(["-map", "0:v?", "-map", &format!("0:{}", audio.index), "-c:v", "copy", "-af", &filter]).args(codec);
            beside(&media.path, "_denoised", extension)
        } else {
            let (extension, codec) = audio_format(&media.path);
            command.args(["-map", &format!("0:{}", audio.index), "-af", &filter]).args(codec);
            keep_cover(&mut command, extension);
            beside(&media.path, "_denoised", extension)
        };
        let path = self.write(&mut command, target, media.duration, self.share)?;
        Ok(Report { files: vec![path], ..Report::default() })
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

pub fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    if total >= 3600 { format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60) } else { format!("{}:{:02}", total / 60, total % 60) }
}

/// Biểu thức ffmpeg bằng 1 khi `t` nằm trong một khoảng. Chia đôi dần để hàng nghìn khoảng vẫn chạy nhanh.
fn inside(ranges: &[(f64, f64)]) -> String {
    match ranges {
        [] => "0".into(),
        [(from, to)] => format!("gte(t,{from:.5})*lt(t,{to:.5})"),
        _ => {
            let (left, right) = ranges.split_at(ranges.len() / 2);
            format!("if(lt(t,{:.5}),{},{})", right[0].0, inside(left), inside(right))
        }
    }
}

#[derive(Debug, PartialEq)]
struct Loudness {
    integrated: f64,
    peak: f64,
    range: f64,
    threshold: f64,
    offset: f64,
}

impl Loudness {
    fn parse(lines: &[String]) -> Option<Loudness> {
        let value = |key: &str| {
            let line = lines.iter().find(|l| l.contains(&format!("\"{key}\"")))?;
            let text = line.split(':').nth(1)?.trim().trim_matches([',', '"', ' ']);
            if text == "-inf" { Some(-99.0) } else { text.parse().ok() }
        };
        Some(Loudness {
            integrated: value("input_i")?,
            peak: value("input_tp")?,
            range: value("input_lra")?,
            threshold: value("input_thresh")?,
            offset: value("target_offset")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expressions_and_numbers() {
        assert_eq!(inside(&[(1.0, 2.0)]), "gte(t,1.00000)*lt(t,2.00000)");
        assert_eq!(inside(&[(0.0, 1.0), (3.0, 4.0)]), "if(lt(t,3.00000),gte(t,0.00000)*lt(t,1.00000),gte(t,3.00000)*lt(t,4.00000))");
        assert_eq!(clock(3725.4), "1:02:05");
        let lines: Vec<String> = ["{", "\t\"input_i\" : \"-23.40\",", "\"input_tp\" : \"-4.1\",", "\"input_lra\" : \"5.0\",", "\"input_thresh\" : \"-33.9\",", "\"target_offset\" : \"0.1\"", "}"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(Loudness::parse(&lines).unwrap().integrated, -23.4);
    }

    #[test]
    fn sound_leaves_the_video() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        let make = |arguments: &[&str], path: &Path| {
            let mut command = ffmpeg::command(&ffmpeg::ffmpeg().unwrap());
            command.args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=160x120:r=25:d=2", "-f", "lavfi", "-i", "sine=440:d=2", "-f", "lavfi", "-i", "sine=880:d=2"]);
            assert!(command.args(arguments).arg(path).status().unwrap().success());
        };
        let two = ["-map", "0", "-map", "1", "-map", "2", "-metadata:s:a:0", "language=vie", "-metadata:s:a:1", "language=eng", "-disposition:a:0", "0", "-disposition:a:1", "default"];
        make(&[&two[..], &["-c:v", "libx264", "-c:a", "aac"]].concat(), &at("phim hai tiếng.mkv"));
        make(&["-map", "0", "-map", "1", "-c:v", "libx264", "-c:a", "pcm_s16be"], &at("máy quay.mov"));
        make(&["-map", "0", "-c:v", "libx264"], &at("câm.mp4"));

        let extract = |file: &str, choices: &[(&str, &str)]| {
            let fields = fields("extract-audio");
            let mut values = Values::default();
            for field in &fields {
                values.set(&fields, field.key, &field.default).unwrap();
            }
            for (key, value) in choices {
                values.set(&fields, key, value).unwrap();
            }
            run("extract-audio", &[at(file)], &values, &Control::default()).unwrap()
        };
        let packets = |path: &Path, stream: &str, codec: &[&str]| {
            let mut command = ffmpeg::command(&ffmpeg::ffmpeg().unwrap());
            command.args(["-loglevel", "error", "-i"]).arg(path).args(["-map", stream]).args(codec).args(["-f", "md5", "-"]);
            String::from_utf8(command.stdout(std::process::Stdio::piped()).output().unwrap().stdout).unwrap()
        };

        for (format, codec) in [("mp3", "mp3"), ("m4a", "aac"), ("wav", "pcm_s16le"), ("flac", "flac")] {
            let report = extract("phim hai tiếng.mkv", &[("format", format)]);
            assert_eq!(report.files, [at(&format!("phim hai tiếng.{format}"))], "{:?}", report.errors);
            assert_eq!(report.notes.len(), 1);
            let written = Media::open(&report.files[0]).unwrap();
            assert_eq!((written.streams.len(), written.streams[0].codec.as_str()), (1, codec));
            assert!((written.duration - 2.0).abs() < 0.15, "{format}: {}", written.duration);
        }

        // Tiếng gốc: đúng track mặc định, từng gói y nguyên.
        let report = extract("phim hai tiếng.mkv", &[("format", "original")]);
        assert_eq!(report.files, [at("phim hai tiếng (2).m4a")], "{:?}", report.errors);
        let copy = ["-c", "copy"];
        assert_eq!(packets(&report.files[0], "0:a:0", &copy), packets(&at("phim hai tiếng.mkv"), "0:a:1", &copy));

        let report = extract("phim hai tiếng.mkv", &[("tracks", "all")]);
        assert_eq!(report.files, [at("phim hai tiếng_1-vie.mp3"), at("phim hai tiếng_2-eng.mp3")], "{:?}", report.errors);

        // MOV của máy quay: WAV không chứa được kiểu PCM này nên đổi kiểu, từng mẫu vẫn như cũ.
        let report = extract("máy quay.mov", &[("format", "original")]);
        assert_eq!(report.files, [at("máy quay.wav")], "{:?}", report.errors);
        let samples = ["-c:a", "pcm_s16le"];
        assert_eq!(packets(&report.files[0], "0:a:0", &samples), packets(&at("máy quay.mov"), "0:a:0", &samples));

        // Ảnh bìa không làm hỏng OGG, và vẫn còn trong MP3.
        make(&["-map", "1", "-map", "0", "-frames:v", "1", "-c:v", "mjpeg", "-disposition:v", "attached_pic"], &at("bìa.mp3"));
        make(&["-map", "1", "-map", "0", "-c:v", "libtheora", "-c:a", "libvorbis"], &at("có hình.ogg"));
        make(&["-map", "0", "-vf", "setsar=2", "-c:v", "libx264"], &at("dẹt.mkv"));
        let apply = |id: &str, file: &str| {
            let fields = fields(id);
            let mut values = Values::default();
            fields.iter().for_each(|f| values.set(&fields, f.key, &f.default).unwrap());
            let report = run(id, &[at(file)], &values, &Control::default()).unwrap();
            assert!(report.errors.is_empty(), "{:?}", report.errors);
            Media::open(&report.files[0]).unwrap()
        };
        assert_eq!(apply("denoise", "bìa.mp3").streams.len(), 2);
        let mut command = Command::new("x");
        keep_cover(&mut command, "ogg");
        assert_eq!(command.get_args().count(), 0);
        let flat = apply("compress-video", "dẹt.mkv").video().unwrap().display_size();
        assert!((flat.0 as f64 / flat.1 as f64 - 320.0 / 120.0).abs() < 0.05, "{flat:?}");

        let report = extract("câm.mp4", &[]);
        assert!(report.files.is_empty() && report.errors[0].contains("There is no sound."), "{:?}", report.errors);
    }
}
