//! Dự án cắt video và cách biến nó thành lệnh ffmpeg.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anyhow::{Context, Result, bail};
use fc_capture::annotate::{self, Kind, Object};
use fc_capture::{effects, output, record, tr};
use fc_cut::Media;
use fc_engine::platform::{KillOnClose, TemporaryFile, temporary_file};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Info {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub audio: bool,
}

impl Info {
    /// Kích thước là của hình khi đã xoay và đã tính điểm ảnh không vuông. `None` nếu file không có hình.
    pub fn of(media: &Media) -> Option<Info> {
        let video = media.video().filter(|v| v.width > 0 && media.duration > 0.0)?;
        let (width, height) = video.display_size();
        let fps = if (1.0..=240.0).contains(&video.fps) { video.fps } else { 30.0 };
        Some(Info { duration: media.duration, width, height, fps, audio: media.audio().next().is_some() })
    }
}

#[derive(Clone, Debug)]
pub struct Note {
    pub object: Object,
    pub from: f64,
    pub to: f64,
}

/// Phóng to vào một vùng trong khoảng thời gian đã chọn.
#[derive(Clone, Debug)]
pub struct Zoom {
    pub area: [f32; 4],
    pub from: f64,
    pub to: f64,
}

#[derive(Clone, Debug)]
pub struct Title {
    pub text: String,
    pub seconds: f64,
    pub color: annotate::Color,
    pub background: annotate::Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Mp4,
    Webm,
    Gif,
    Mp3,
    M4a,
}

impl Format {
    pub const ALL: [Format; 5] = [Format::Mp4, Format::Webm, Format::Gif, Format::Mp3, Format::M4a];

    pub fn extension(self) -> &'static str {
        match self {
            Format::Mp4 => "mp4",
            Format::Webm => "webm",
            Format::Gif => "gif",
            Format::Mp3 => "mp3",
            Format::M4a => "m4a",
        }
    }

    pub fn has_video(self) -> bool {
        !matches!(self, Format::Mp3 | Format::M4a)
    }
}

#[derive(Clone, Debug)]
pub struct Project {
    pub path: PathBuf,
    pub info: Info,
    pub start: f64,
    pub end: f64,
    /// Các đoạn bị bỏ, theo giờ của video gốc.
    pub cuts: Vec<(f64, f64)>,
    pub notes: Vec<Note>,
    pub zooms: Vec<Zoom>,
    pub title: Option<Title>,
    pub volume: f32,
    pub speed: f32,
    pub format: Format,
    /// 1 thấp, 2 vừa, 3 cao.
    pub quality: u32,
    /// Bề ngang tối đa; 0 là giữ nguyên.
    pub max_width: u32,
}

impl Project {
    pub fn new(path: PathBuf, info: Info) -> Project {
        Project {
            path,
            info,
            start: 0.0,
            end: info.duration,
            cuts: Vec::new(),
            notes: Vec::new(),
            zooms: Vec::new(),
            title: None,
            volume: 1.0,
            speed: 1.0,
            format: Format::Mp4,
            quality: 2,
            max_width: 0,
        }
    }

    /// Các đoạn được giữ lại, đã gộp những đoạn cắt chồng nhau.
    pub fn kept(&self) -> Vec<(f64, f64)> {
        let mut cuts = self.cuts.clone();
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut kept = Vec::new();
        let mut from = self.start;
        for (a, b) in cuts {
            if a > from {
                kept.push((from, a.min(self.end)));
            }
            from = from.max(b);
        }
        if from < self.end {
            kept.push((from, self.end));
        }
        kept.retain(|(a, b)| b - a > 0.02);
        kept
    }

    pub fn length(&self) -> f64 {
        let title = self.title.as_ref().filter(|t| self.format.has_video() && !t.text.trim().is_empty()).map_or(0.0, |t| t.seconds);
        self.kept().iter().map(|(a, b)| b - a).sum::<f64>() / self.speed as f64 + title
    }

    fn fps(&self) -> f64 {
        if self.format == Format::Gif { self.info.fps.min(12.0) } else { self.info.fps.min(60.0) }
    }

    /// Đồ thị bộ lọc và các ảnh PNG cần nạp thêm (kèm số giây nếu là trang tiêu đề).
    fn graph(&self) -> (String, Vec<(image::RgbaImage, Option<f64>)>) {
        let (w, h) = (self.info.width / 2 * 2, self.info.height / 2 * 2);
        let fps = self.fps();
        let mut graph = String::new();
        let mut pictures = Vec::new();
        let kept = self.kept();
        let select = kept.iter().map(|(a, b)| format!("between(t,{a:.4},{:.4})", b - 0.0005)).collect::<Vec<_>>().join("+");
        let speed = self.speed.clamp(0.25, 4.0);
        let title = self.title.as_ref().filter(|t| !t.text.trim().is_empty() && t.seconds > 0.0);

        if self.format.has_video() {
            graph += &format!("[0:v]fps={fps},scale={w}:{h},setsar=1,format=yuv420p[v0]");
            let mut label = 0;
            let mut next = |graph: &mut String, body: &dyn Fn(&str, &str) -> String| {
                let text = body(&format!("v{label}"), &format!("v{}", label + 1));
                *graph += &text;
                label += 1;
            };
            for note in &self.notes {
                let enable = format!("enable='between(t,{:.4},{:.4})'", note.from, note.to);
                let [l, t, r, b] = note.object.frame();
                let (x, y) = (l.max(0.0) as u32 / 2 * 2, t.max(0.0) as u32 / 2 * 2);
                let (nw, nh) = ((r as u32).min(w).saturating_sub(x) / 2 * 2, (b as u32).min(h).saturating_sub(y) / 2 * 2);
                match note.object.kind {
                    Kind::Blur | Kind::Pixelate if nw < 4 || nh < 4 => {}
                    Kind::Blur | Kind::Pixelate => {
                        let strength = note.object.style.strength.max(2.0);
                        let filter = if note.object.kind == Kind::Blur {
                            format!("gblur=sigma={strength:.1}")
                        } else {
                            let small = |v: u32| ((v as f32 / strength).round() as u32).max(1);
                            format!("scale={}:{}:flags=area,scale={nw}:{nh}:flags=neighbor", small(nw), small(nh))
                        };
                        next(&mut graph, &|a, b| format!(";[{a}]split[{a}x][{a}y];[{a}y]crop={nw}:{nh}:{x}:{y},{filter}[{a}z];[{a}x][{a}z]overlay={x}:{y}:{enable}[{b}]"));
                    }
                    _ => {
                        pictures.push((annotate::layer(w, h, std::slice::from_ref(&note.object)), None));
                        let input = pictures.len();
                        next(&mut graph, &|a, b| format!(";[{a}][{input}:v]overlay=0:0:{enable}[{b}]"));
                    }
                }
            }
            if !self.zooms.is_empty() {
                // `x` là một phần cố định của khoảng trống, nên khung luôn nằm trong hình và chuyển động đều.
                let (mut zoom, mut fx, mut fy) = ("1".to_owned(), "0".to_owned(), "0".to_owned());
                for item in &self.zooms {
                    let [l, t, r, b] = item.area;
                    let factor = (w as f32 / (r - l).max(8.0)).min(h as f32 / (b - t).max(8.0)).clamp(1.01, 8.0);
                    let place = |center: f32, size: f32| {
                        let free = size - size / factor;
                        ((center - size / factor / 2.0) / free).clamp(0.0, 1.0)
                    };
                    let (from, to) = (item.from, item.to);
                    zoom += &format!("+{:.4}*clip(min((it-{from:.4})/0.5,({to:.4}-it)/0.5),0,1)", factor - 1.0);
                    fx += &format!("+{:.4}*between(it,{from:.4},{to:.4})", place((l + r) / 2.0, w as f32));
                    fy += &format!("+{:.4}*between(it,{from:.4},{to:.4})", place((t + b) / 2.0, h as f32));
                }
                next(&mut graph, &|a, b| {
                    format!(";[{a}]zoompan=z='{zoom}':x='(iw-iw/zoom)*({fx})':y='(ih-ih/zoom)*({fy})':d=1:s={w}x{h}:fps={fps}[{b}]")
                });
            }
            next(&mut graph, &|a, b| format!(";[{a}]select='{select}',setpts=N/({fps}*{speed})/TB,fps={fps}[{b}]"));
            if let Some(title) = title {
                pictures.push((effects::title_card(w, h, &title.text, title.color, title.background), Some(title.seconds)));
                let input = pictures.len();
                next(&mut graph, &|a, b| format!(";[{input}:v]fps={fps},scale={w}:{h},setsar=1,format=yuv420p[title];[title][{a}]concat=n=2:v=1:a=0[{b}]"));
            }
            let limit = if self.max_width == 0 && self.format == Format::Gif { 800 } else { self.max_width };
            if limit > 0 && limit < w {
                next(&mut graph, &|a, b| format!(";[{a}]scale={}:-2:flags=lanczos[{b}]", limit / 2 * 2));
            }
            graph += &if self.format == Format::Gif {
                format!(";[v{label}]split[ga][gb];[ga]palettegen=stats_mode=diff[gp];[gb][gp]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle[vout]")
            } else {
                format!(";[v{label}]null[vout]")
            };
        }
        if self.has_audio() {
            if !graph.is_empty() {
                graph.push(';');
            }
            // Chia gói âm thanh thật nhỏ để điểm cắt chính xác.
            graph += &format!("[0:a]aresample=48000:async=1,aformat=channel_layouts=stereo,asetnsamples=n=240:p=0,aselect='{select}',asetpts=N/SR/TB,volume={:.3}", self.volume);
            graph += &super::player::tempo(speed as f64);
            if let (Some(title), true) = (title, self.format.has_video()) {
                graph += &format!(",adelay=delays={}:all=1", (title.seconds * 1000.0).round() as u32);
            }
            graph += "[aout]";
        }
        (graph, pictures)
    }

    pub fn has_audio(&self) -> bool {
        self.info.audio && self.volume > 0.0 && self.format != Format::Gif
    }

    pub fn export(&self, output: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<()> {
        let ffmpeg = fc_engine::ffmpeg::locate().context("ffmpeg.exe was not found")?;
        if self.kept().is_empty() {
            bail!(tr("Nothing is left after the cuts.", "Không còn đoạn nào sau khi cắt."));
        }
        if !self.format.has_video() && !self.has_audio() {
            bail!(tr("This video has no sound.", "Video này không có tiếng."));
        }
        // Cùng một file viết hoa thường khác nhau, hay qua một liên kết thư mục, thì vẫn là file gốc.
        if output.exists() && fc_files::transfer::same_place(output, &self.path) {
            bail!(tr("Choose another file name: the original is still in use.", "Hãy chọn tên khác, vì file gốc đang được dùng."));
        }
        let (graph, pictures) = self.graph();
        let mut command = record::ffmpeg_command(&ffmpeg);
        command.args(["-loglevel", "error", "-progress", "pipe:1"]).arg("-i").arg(&self.path);
        let mut files = Vec::new();
        for (picture, seconds) in pictures {
            let file = TemporaryFile(temporary_file(".png"));
            std::fs::write(&file.0, output::png_bytes(&picture)?)?;
            if let Some(seconds) = seconds {
                command.args(["-loop", "1", "-framerate", &format!("{}", self.fps()), "-t", &format!("{seconds:.3}")]);
            }
            command.arg("-i").arg(&file.0);
            files.push(file);
        }
        command.args(["-filter_complex", &graph]);
        if self.format.has_video() {
            command.args(["-map", "[vout]"]);
        }
        if self.has_audio() {
            command.args(["-map", "[aout]"]);
        }
        match self.format {
            Format::Mp4 => {
                let encoder = record::pick_encoder(&ffmpeg, true);
                command.args(["-c:v", encoder]).args(record::quality_arguments(encoder, self.quality)).args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]);
            }
            Format::Webm => {
                let crf = ["40", "33", "27"][(self.quality.clamp(1, 3) - 1) as usize];
                command.args(["-c:v", "libvpx-vp9", "-crf", crf, "-b:v", "0", "-row-mt", "1", "-deadline", "good", "-cpu-used", "5", "-c:a", "libopus", "-b:a", "128k"]);
            }
            Format::Gif => {}
            Format::Mp3 => drop(command.args(["-c:a", "libmp3lame", "-b:a", "192k"])),
            Format::M4a => drop(command.args(["-c:a", "aac", "-b:a", "192k"])),
        }
        // Ghi ra file tạm cạnh đó: xuất dở dang không làm hỏng file cũ.
        let partial = output.with_file_name(format!(".fc-{}.{}", std::process::id(), self.format.extension()));
        let mut child = command.arg(&partial).stdout(Stdio::piped()).spawn().context("cannot start ffmpeg")?;
        let _job = KillOnClose::attach(&child);
        let mut errors = child.stderr.take().context("no error pipe")?;
        let log = std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = std::io::Read::read_to_end(&mut errors, &mut text);
            String::from_utf8_lossy(&text).into_owned()
        });
        let length = self.length().max(0.1);
        for line in BufReader::new(child.stdout.take().context("no output pipe")?).lines().map_while(Result::ok) {
            if let Some(time) = line.strip_prefix("out_time_us=").and_then(|t| t.trim().parse::<f64>().ok()) {
                progress.store((time / 1e6 / length * 1000.0).clamp(0.0, 1000.0) as u32, Ordering::Relaxed);
            }
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
            }
        }
        let status = child.wait()?;
        let log = log.join().unwrap_or_default();
        let result = if cancel.load(Ordering::Relaxed) {
            Err(anyhow::anyhow!(tr("Canceled.", "Đã huỷ.")))
        } else if !status.success() {
            Err(anyhow::anyhow!("ffmpeg: {}", log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed")))
        } else {
            std::fs::rename(&partial, output).with_context(|| format!("cannot write {}", output.display()))
        };
        if result.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        result
    }
}

/// Chạy `export` ở luồng nền.
pub struct Export {
    pub progress: Arc<AtomicU32>,
    pub cancel: Arc<AtomicBool>,
    pub output: PathBuf,
    thread: Option<std::thread::JoinHandle<Result<()>>>,
}

impl Export {
    pub fn start(project: Project, output: PathBuf) -> Export {
        let (progress, cancel) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let (p, c, path) = (Arc::clone(&progress), Arc::clone(&cancel), output.clone());
        Export { progress, cancel, output, thread: Some(std::thread::spawn(move || project.export(&path, &p, &c))) }
    }

    /// Huỷ và chờ ffmpeg dừng, để không bỏ lại file dở dang.
    pub fn stop(mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    pub fn finished(&mut self) -> Option<Result<()>> {
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        Some(self.thread.take()?.join().unwrap_or_else(|_| Err(anyhow::anyhow!("the export stopped"))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fc_capture::annotate::Style;

    #[test]
    fn reads_ffmpeg_output() {
        let log = "Input #0, mov, from 'a':\n  Duration: 01:02:03.50, start: 0.0, bitrate: 1 kb/s\n  Stream #0:0[0x1](und): Audio: aac (LC), 48000 Hz\n  Stream #0:1(und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1920x1080 [SAR 1:1 DAR 16:9], 4309 kb/s, 29.97 fps, 30 tbr\n";
        let info = Info::of(&fc_cut::media::parse(log)).unwrap();
        assert_eq!(info, Info { duration: 3723.5, width: 1920, height: 1080, fps: 29.97, audio: true });
        for name in ["displaymatrix", "Display Matrix"] {
            let turned = Info::of(&fc_cut::media::parse(&format!("{log}      Side data:\n        {name}: rotation of -90.00 degrees\n"))).unwrap();
            assert_eq!((turned.width, turned.height), (1080, 1920));
        }
        let wide = Info::of(&fc_cut::media::parse(&log.replace("1920x1080 [SAR 1:1", "1440x1080 [SAR 4:3"))).unwrap();
        assert_eq!((wide.width, wide.height), (1920, 1080));
        assert!(Info::of(&fc_cut::media::parse("Input #0, mp3, from 'a':\n  Duration: 00:00:01.00, start\n  Stream #0:0: Audio: mp3")).is_none());
    }

    fn project(path: PathBuf) -> Project {
        Project::new(path, Info { duration: 10.0, width: 320, height: 240, fps: 30.0, audio: true })
    }

    #[test]
    fn overlapping_cuts_are_merged() {
        let mut project = project(PathBuf::new());
        (project.start, project.end) = (1.0, 9.0);
        project.cuts = vec![(5.0, 7.0), (0.0, 2.0), (6.0, 8.0), (8.5, 20.0)];
        assert_eq!(project.kept(), [(2.0, 5.0), (8.0, 8.5)]);
        project.cuts = vec![(0.0, 10.0)];
        assert!(project.kept().is_empty());
    }

    /// Xuất thật bằng ffmpeg với mọi tính năng cùng lúc, rồi đo lại độ dài.
    #[test]
    fn exports_every_format() {
        let Some(ffmpeg) = fc_engine::ffmpeg::locate() else { return };
        let folder = std::env::temp_dir().join(format!("fc-export-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let input = folder.join("nguồn.mp4");
        let made = record::ffmpeg_command(&ffmpeg)
            .args(["-f", "lavfi", "-i", "testsrc=s=320x240:r=30:d=10", "-f", "lavfi", "-i", "sine=d=10", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&input)
            .output()
            .unwrap();
        assert!(made.status.success());
        let info = Info::of(&Media::open(&input).unwrap()).unwrap();
        assert_eq!((info.width, info.height, info.audio), (320, 240, true));

        let mut project = Project::new(input, info);
        (project.start, project.end) = (1.0, 9.0);
        project.cuts = vec![(3.0, 5.0)];
        project.speed = 2.0;
        // File gốc không bao giờ bị ghi đè, dù tên được viết kiểu khác.
        std::fs::create_dir(folder.join("x")).unwrap();
        let itself = folder.join("x").join("..").join("nguồn.mp4");
        assert!(project.export(&itself, &AtomicU32::new(0), &AtomicBool::new(false)).is_err() && Media::open(&itself).is_ok());
        let object = |kind| {
            let mut object = Object::new(kind, [30.0, 30.0], Style::default());
            object.b = [130.0, 110.0];
            object
        };
        project.notes = [Kind::Rectangle, Kind::Blur, Kind::Pixelate].map(|k| Note { object: object(k), from: 1.0, to: 4.0 }).to_vec();
        project.zooms = vec![Zoom { area: [40.0, 40.0, 200.0, 160.0], from: 5.0, to: 8.0 }];
        project.title = Some(Title { text: "Tiêu đề: 'a', [b]; 100%".into(), seconds: 1.0, color: [255; 4], background: [20, 20, 60, 255] });
        std::thread::scope(|scope| {
            for format in Format::ALL {
                let (mut project, folder, ffmpeg) = (project.clone(), &folder, &ffmpeg);
                scope.spawn(move || {
                    project.format = format;
                    let output = folder.join(format!("ra.{}", format.extension()));
                    project.export(&output, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap_or_else(|e| panic!("{format:?}: {e:#}"));
                    let log = record::ffmpeg_command(ffmpeg).arg("-i").arg(&output).args(["-f", "null", "-"]).output().unwrap();
                    let log = String::from_utf8_lossy(&log.stderr).into_owned();
                    let duration = log.lines().find_map(|l| l.trim().strip_prefix("Duration: 00:00:")?.split(',').next()?.parse::<f64>().ok()).unwrap();
                    assert!((duration - project.length()).abs() < 0.15, "{format:?} {duration} {}", project.length());
                });
            }
        });
        assert_eq!(project.length(), 4.0);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
