//! Đọc thông tin file từ phần in ra của `ffmpeg -i`, vì bộ cài không kèm ffprobe.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use fc_capture::tr;

use crate::run::{self, Control};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
    Subtitle,
    Data,
    Attachment,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub index: usize,
    pub kind: Kind,
    pub codec: String,
    /// Phần mô tả còn lại mà ffmpeg in ra.
    pub details: String,
    pub language: String,
    pub dispositions: Vec<String>,
    pub tags: Vec<(String, String)>,
    pub width: u32,
    pub height: u32,
    /// Tỉ lệ bề ngang của một điểm ảnh so với bề dọc.
    pub sample_aspect: f64,
    /// Góc xoay ghi trong file, ngược chiều kim đồng hồ.
    pub rotation: f64,
    pub fps: f64,
    pub pixel_format: String,
    pub interlaced: bool,
    pub sample_rate: u32,
    /// Số vạch mỗi giây của đồng hồ trong file.
    pub time_scale: u32,
}

impl Stream {
    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    }

    /// Ảnh bìa, không phải hình chuyển động.
    pub fn is_cover(&self) -> bool {
        self.kind == Kind::Video && self.dispositions.iter().any(|d| d == "attached pic" || d == "still image")
    }

    /// Kích thước khi hiện ra: đã tính điểm ảnh không vuông và góc xoay.
    pub fn display_size(&self) -> (u32, u32) {
        let width = (self.width as f64 * self.sample_aspect).round().max(1.0) as u32;
        let turns = (self.rotation / 90.0).round().rem_euclid(4.0) as u32;
        if turns % 2 == 1 { (self.height, width) } else { (width, self.height) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Media {
    pub path: PathBuf,
    pub formats: Vec<String>,
    pub duration: f64,
    /// Thời điểm đầu tiên ghi trong file; mọi mốc giờ của chương trình đã trừ đi số này.
    pub start: f64,
    pub size: u64,
    pub tags: Vec<(String, String)>,
    pub streams: Vec<Stream>,
    pub chapters: Vec<Chapter>,
}

impl Media {
    pub fn open(path: &Path) -> Result<Media> {
        let ffmpeg = run::ffmpeg()?;
        let mut command = run::command(&ffmpeg);
        command.arg("-i").arg(path);
        fc_engine::ffmpeg::check_inputs(&command)?;
        let output = command.output()?;
        let log = String::from_utf8_lossy(&output.stderr);
        let mut media = parse(&log);
        if media.streams.is_empty() {
            let reason = log.lines().rev().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("At least one")).unwrap_or_default();
            bail!("{} {}\n{reason}", tr("Cannot open", "Không mở được"), path.display());
        }
        // ffmpeg có thể được chạy trong một thư mục khác.
        media.path = if path.is_absolute() { path.to_owned() } else { std::path::absolute(path)? };
        media.size = std::fs::metadata(path).map_or(0, |m| m.len());
        if media.duration <= 0.0 {
            media.duration = measure(&ffmpeg, path)?;
        }
        Ok(media)
    }

    /// Luồng hình chính, không tính ảnh bìa.
    pub fn video(&self) -> Option<&Stream> {
        self.streams.iter().find(|s| s.kind == Kind::Video && !s.is_cover())
    }

    pub fn audio(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.kind == Kind::Audio)
    }

    pub fn is_format(&self, name: &str) -> bool {
        self.formats.iter().any(|f| f == name)
    }

    pub fn fps(&self) -> f64 {
        self.video().map_or(25.0, |v| v.fps)
    }
}

/// File không ghi độ dài: đọc hết một lượt để đo.
fn measure(ffmpeg: &Path, path: &Path) -> Result<f64> {
    let mut command = run::command(ffmpeg);
    command.args(["-loglevel", "error", "-i"]).arg(path).args(["-map", "0:v?", "-map", "0:a?", "-c", "copy", "-progress", "pipe:1", "-f", "null", "-"]);
    let output = command.stdout(std::process::Stdio::piped()).output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let time = text.lines().rev().find_map(|l| l.strip_prefix("out_time_us=")?.trim().parse::<f64>().ok());
    Ok(time.map_or(0.0, |t| t / 1e6).max(0.0))
}

/// Tách theo dấu phẩy, bỏ qua dấu phẩy nằm trong ngoặc.
fn split_top(text: &str) -> Vec<&str> {
    let (mut depth, mut from, mut parts) = (0, 0, Vec::new());
    for (at, c) in text.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth <= 0 => {
                parts.push(text[from..at].trim());
                from = at + 1;
            }
            _ => {}
        }
    }
    parts.push(text[from..].trim());
    parts
}

/// Các cụm trong ngoặc tròn đứng cuối chuỗi, như `(default) (forced)`.
fn trailing_groups(mut text: &str) -> Vec<String> {
    let mut groups = Vec::new();
    while let Some(rest) = text.trim_end().strip_suffix(')') {
        let Some(open) = rest.rfind('(') else { break };
        groups.push(rest[open + 1..].to_owned());
        text = &rest[..open];
    }
    groups.reverse();
    groups
}

const DISPOSITIONS: [&str; 17] = [
    "default", "dub", "original", "comment", "lyrics", "karaoke", "forced", "hearing impaired", "visual impaired", "clean effects", "attached pic",
    "timed thumbnails", "captions", "descriptions", "metadata", "still image", "non-diegetic",
];

fn parse_stream(line: &str) -> Option<Stream> {
    // Stream #0:1[0x2](vie): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, mono, fltp, 69 kb/s (default)
    let rest = line.strip_prefix("Stream #")?;
    let digits = |t: &str| t.chars().take_while(char::is_ascii_digit).collect::<String>();
    let rest = rest.split_once(':')?.1;
    let index = digits(rest);
    let (head, body) = rest.split_once(": ")?;
    let language = head.rsplit_once('(').map_or(String::new(), |(_, l)| l.trim_end_matches(')').to_owned());
    let (kind, details) = body.split_once(": ").unwrap_or((body.trim_end_matches(':'), ""));
    let kind = match kind {
        "Video" => Kind::Video,
        "Audio" => Kind::Audio,
        "Subtitle" => Kind::Subtitle,
        "Attachment" => Kind::Attachment,
        _ => Kind::Data,
    };
    let parts = split_top(details);
    let mut stream = Stream {
        index: index.parse().ok()?,
        kind,
        codec: details.split([' ', ',']).next().unwrap_or_default().to_owned(),
        details: details.to_owned(),
        language: if language == "und" { String::new() } else { language },
        dispositions: trailing_groups(details).into_iter().filter(|g| DISPOSITIONS.contains(&g.as_str())).collect(),
        tags: Vec::new(),
        width: 0,
        height: 0,
        sample_aspect: 1.0,
        rotation: 0.0,
        fps: 25.0,
        pixel_format: String::new(),
        interlaced: false,
        sample_rate: parts.iter().find_map(|p| p.strip_suffix(" Hz")?.parse().ok()).unwrap_or(0),
        time_scale: 0,
    };
    if kind == Kind::Video {
        for part in &parts {
            let size = part.split(' ').next().and_then(|p| p.split_once('x'));
            if let Some((w, h)) = size.and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))) {
                (stream.width, stream.height) = (w, h);
                break;
            }
        }
        if let Some(format) = parts.get(1) {
            stream.pixel_format = format.split('(').next().unwrap_or_default().to_owned();
            stream.interlaced = format.contains("top") || format.contains("bottom");
        }
        // Khi file ghi tỉ lệ khác với luồng hình, ffmpeg in thêm một lần nữa ở sau; trình phát theo số đó.
        if let Some((a, b)) = details.rsplit_once("SAR ").and_then(|(_, r)| r.split([' ', ']', ',']).next()?.split_once(':')) {
            if let (Ok(a), Ok(b)) = (a.parse::<f64>(), b.parse::<f64>()) {
                if a > 0.0 && b > 0.0 {
                    stream.sample_aspect = a / b;
                }
            }
        }
        let rate = |suffix: &str| {
            parts.iter().find_map(|p| {
                let text = p.split(" (").next()?.strip_suffix(suffix)?;
                text.strip_suffix('k').map_or_else(|| text.parse::<f64>().ok(), |t| t.parse::<f64>().ok().map(|v| v * 1000.0))
            })
        };
        stream.time_scale = rate(" tbn").map_or(0, |t| t.round() as u32);
        stream.fps = rate(" fps").or(rate(" tbr")).filter(|f| (0.1..=1000.0).contains(f)).unwrap_or(25.0);
    }
    Some(stream)
}

pub fn parse(log: &str) -> Media {
    enum At {
        Media,
        Stream,
        Chapter,
        Other,
    }
    let mut media = Media::default();
    let mut at = At::Media;
    for line in log.lines().skip_while(|l| !l.starts_with("Input #")) {
        let text = line.trim();
        if let Some(rest) = line.strip_prefix("Input #") {
            // Input #0, mov,mp4,m4a, from 'a.mp4':
            let names = rest.split_once(", ").map_or("", |(_, r)| r.split(", from ").next().unwrap_or_default());
            media.formats = names.split(',').map(str::to_owned).collect();
        } else if let Some(rest) = text.strip_prefix("Duration: ") {
            media.duration = rest.split(',').next().and_then(crate::time::parse).unwrap_or(0.0);
            media.start = rest.split("start: ").nth(1).and_then(|s| s.split(',').next()?.trim().parse().ok()).unwrap_or(0.0);
            at = At::Other;
        } else if text.starts_with("Stream #") {
            // Luồng nằm trong nhiều chương trình được in nhiều lần.
            let stream = parse_stream(text).filter(|s| !media.streams.iter().any(|o| o.index == s.index));
            at = if stream.is_some() { At::Stream } else { At::Other };
            media.streams.extend(stream);
        } else if let Some(rest) = text.strip_prefix("Chapter #") {
            let number = |key: &str| rest.split(key).nth(1).and_then(|t| t.split(',').next()?.trim().parse::<f64>().ok());
            if let (Some(start), Some(end)) = (number("start "), number("end ")) {
                media.chapters.push(Chapter { start: (start - media.start).max(0.0), end: (end - media.start).max(0.0), title: String::new() });
                at = At::Chapter;
            }
        // ffmpeg 7.1 trở về trước ghi "displaymatrix", bản mới ghi "Display Matrix".
        } else if let Some(rest) = text.strip_prefix("displaymatrix: rotation of ").or_else(|| text.strip_prefix("Display Matrix: rotation of ")) {
            if let (Some(stream), Some(angle)) = (media.streams.last_mut(), rest.split(' ').next().and_then(|a| a.parse::<f64>().ok())) {
                stream.rotation = angle;
            }
        } else if text.starts_with("Program ") || text.starts_with("Stream group #") {
            at = At::Other;
        } else if text != "Metadata:" && line.starts_with("  ") {
            let Some((key, value)) = text.split_once(':') else { continue };
            let (key, value) = (key.trim_end(), value.strip_prefix(' ').unwrap_or(value));
            let tags = match at {
                At::Media => &mut media.tags,
                At::Stream => match media.streams.last_mut() {
                    Some(stream) => &mut stream.tags,
                    None => continue,
                },
                At::Chapter => {
                    if let (Some(chapter), "title") = (media.chapters.last_mut(), key) {
                        chapter.title = value.to_owned();
                    }
                    continue;
                }
                At::Other => continue,
            };
            match (key, tags.last_mut()) {
                // Giá trị nhiều dòng được in tiếp với tên thẻ để trống.
                ("", Some((_, last))) => {
                    last.push('\n');
                    last.push_str(value);
                }
                ("", None) => {}
                _ => tags.push((key.to_owned(), value.to_owned())),
            }
        }
        if text == "Side data:" {
            at = At::Other;
        }
    }
    // ffmpeg mới in các luồng thuộc một nhóm trước, nên thứ tự có thể là 0, 2, 1.
    media.streams.sort_by_key(|s| s.index);
    // Thẻ do bộ ghi file tự đặt; sửa hay hiện ra đều vô nghĩa.
    media.tags.retain(|(k, _)| !["major_brand", "minor_version", "compatible_brands"].contains(&k.as_str()));
    media
}

/// Mở file và đo lại độ dài; dùng để kiểm tra kết quả.
pub fn duration_of(path: &Path) -> Result<f64> {
    Ok(Media::open(path)?.duration)
}

impl Media {
    /// Tìm keyframe của luồng hình chính.
    pub fn scan_keyframes(&self, control: &Control, found: impl FnMut(&[f64])) -> Result<()> {
        match self.video() {
            Some(video) => crate::keyframes::scan(self, video.index, control, found),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "ffmpeg version 7.1
Input #0, matroska,webm, from 'b.mkv':
  Metadata:
    title           : Phim thử
    comment         : dòng 1
                    : Stream #9:9: giả
    ARTIST          : A=B
  Duration: 00:00:20.02, start: -0.023000, bitrate: 634 kb/s
  Chapters:
    Chapter #0:0: start 0.000000, end 10.000000
      Metadata:
        title           : Mở đầu: một
  Program 1 
    Metadata:
      service_name    : Service01
  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709/unknown, top first), 720x576 [SAR 64:45 DAR 16:9], 749 kb/s, 29.97 fps, 30k tbr, 15360 tbn (default)
      Metadata:
        handler_name    : VideoHandler
      Side data:
        displaymatrix: rotation of -90.00 degrees
  Stream #0:1(vie): Audio: aac (LC), 44100 Hz, mono, fltp (comment) (visual impaired)
      Metadata:
        title           : Tiếng Việt
  Stream #0:2: Attachment: ttf
      Metadata:
        filename        : a.ttf
  Stream #0:3[0x4]: Video: png, rgba(pc), 300x200 [SAR 1:1 DAR 3:2], 90k tbr, 90k tbn (attached pic)
At least one output file must be specified
";

    #[test]
    fn reads_everything() {
        let media = parse(LOG);
        assert_eq!(media.formats, ["matroska", "webm"]);
        assert_eq!((media.duration, media.start), (20.02, -0.023));
        assert_eq!(media.tags[1], ("comment".into(), "dòng 1\nStream #9:9: giả".into()));
        assert_eq!(media.tags.len(), 3);
        assert_eq!(media.chapters, [Chapter { start: 0.023, end: 10.023, title: "Mở đầu: một".into() }]);
        assert_eq!(media.streams.len(), 4);
        let video = media.video().unwrap();
        assert_eq!((video.width, video.height, video.fps, video.rotation, video.interlaced), (720, 576, 29.97, -90.0, true));
        assert_eq!((video.codec.as_str(), video.pixel_format.as_str(), video.language.as_str()), ("h264", "yuv420p", ""));
        assert_eq!(video.display_size(), (576, 1024));
        assert_eq!(video.dispositions, ["default"]);
        assert_eq!(video.tag("HANDLER_NAME"), Some("VideoHandler"));
        let audio = &media.streams[1];
        assert_eq!((audio.language.as_str(), audio.sample_rate, audio.dispositions.len()), ("vie", 44100, 2));
        assert_eq!((media.streams[2].kind, media.streams[2].codec.as_str()), (Kind::Attachment, "ttf"));
        assert!(media.streams[3].is_cover());
    }

    /// Cách in của ffmpeg 9 với file MP4 có mã thời gian.
    #[test]
    fn grouped_streams_keep_their_order() {
        let media = parse(
            "Input #0, mov,mp4, from 'x.mp4':
  Duration: 00:00:12.00, start: 0.000000, bitrate: 377 kb/s
  Stream group #0:0[0x3]: Track Reference:
    Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 320x240 [SAR 1:1 DAR 4:3], 301 kb/s, 30 fps, 30 tbr, 15360 tbn (default)
      Metadata:
        timecode        : 01:00:00:00
      Side data:
        Display Matrix: rotation of -90.00 degrees
    Stream #0:2[0x3](eng): Data: none (tmcd / 0x64636D74), 0 kb/s
      Metadata:
        timecode        : 01:00:00:00
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, mono, fltp, 68 kb/s (default)
    Metadata:
      handler_name    : SoundHandler
",
        );
        assert_eq!(media.streams.iter().map(|s| (s.index, s.kind)).collect::<Vec<_>>(), [(0, Kind::Video), (1, Kind::Audio), (2, Kind::Data)]);
        assert_eq!(media.streams[0].display_size(), (240, 320));
        assert_eq!(media.streams[1].tag("handler_name"), Some("SoundHandler"));
    }

    #[test]
    fn garbage_is_empty() {
        assert!(parse("abc\nInput #\nDuration: x\nStream #0: y\n").streams.is_empty());
    }
}
