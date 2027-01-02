//! Cửa sổ cắt không mã hoá lại: chọn đoạn, sửa track, xuất và ghép.

mod background;
mod dialogs;
mod document;
pub mod joiner;
mod panels;
mod preferences;
mod timeline;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use eframe::egui::{self, Align2, Color32, FontId, Key, Rect, Stroke, TextureOptions, pos2, vec2};
use fc_capture::{icons, output, tr};
use fc_cut::segments::Random;
use fc_cut::tracks::Source;
use fc_cut::{Kind, Media, Segment, formats, images, keyframes, segments, time};
use fc_engine::platform::{TemporaryFile, temporary_file};
use fc_model::paths::{extension_of, unique_path};

use super::editor::canvas::Icons;
use super::video::export::Info;
use super::video::player::Player;
use super::{ACCENT, FAILURE, SUCCESS, file_name, fonts, primary_button, show_in_folder};
use crate::launch::launch;
use background::{Outcome, Scan, Task, Thumbnails};
use dialogs::Dialog;
use document::{Document, media_of_project, project_path};
use panels::Ask;
use preferences::Preferences;
use timeline::{Grab, Timeline, View};

/// Hình xem trước không cần lớn hơn cỡ này; phần xuất luôn dùng luồng gốc.
const PREVIEW: (f64, f64) = (1280.0, 720.0);
const SPEEDS: [f64; 13] = [0.1, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 16.0];

pub fn run(files: Vec<PathBuf>) -> ExitCode {
    super::open_window("Ctrl-Alt-Kit", [1240.0, 820.0], move |context| Box::new(Cutter::new(context, files)))
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Segments,
    Tracks,
    Information,
}

struct Message {
    text: String,
    failed: bool,
    files: Vec<PathBuf>,
}

/// File đang mở và mọi thứ gắn với nó.
struct Opened {
    document: Document,
    player: Player,
    scan: Scan,
    thumbnails: Option<Thumbnails>,
    /// Khung hình đang nằm trong bộ nhớ đồ hoạ, để không nạp lại khi chưa đổi.
    texture: Option<(usize, egui::TextureHandle)>,
    listening: Option<usize>,
    subtitles: Vec<Segment>,
    subtitle_track: Option<usize>,
    /// Ảnh bìa vừa chụp, phải còn tới khi xuất xong.
    covers: Vec<TemporaryFile>,
    view: View,
    time: f64,
    /// Khoảng đang phát.
    range: Option<(f64, f64)>,
    queue: VecDeque<(f64, f64)>,
    repeat: Option<(f64, f64)>,
    grab: Option<Grab>,
}

/// Cỡ hình xem trước, giữ tỉ lệ, số chẵn.
fn preview_info(media: &Media) -> Info {
    let Some(video) = media.video() else {
        return Info { duration: media.duration, width: 1, height: 1, fps: 30.0, audio: true };
    };
    let (w, h) = video.display_size();
    let scale = (PREVIEW.0 / w as f64).min(PREVIEW.1 / h as f64).min(1.0);
    let even = |v: u32| ((v as f64 * scale / 2.0).round() as u32 * 2).max(2);
    Info { duration: media.duration, width: even(w), height: even(h), fps: media.fps(), audio: media.audio().next().is_some() }
}

impl Opened {
    fn new(media: Media, context: &egui::Context) -> Opened {
        let info = preview_info(&media);
        let listening = media.audio().next().map(|s| s.index);
        Opened {
            player: Player::new(media.clone(), info, context.clone()),
            scan: Scan::start(&media, listening, context),
            thumbnails: Thumbnails::start(&media, context),
            texture: None,
            listening,
            subtitles: Vec::new(),
            subtitle_track: None,
            covers: Vec::new(),
            view: View::whole(media.duration),
            time: 0.0,
            range: None,
            queue: VecDeque::new(),
            repeat: None,
            grab: None,
            document: Document::new(media),
        }
    }

    fn fps(&self) -> f64 {
        self.document.media().fps()
    }

    fn seek(&mut self, time: f64) {
        self.range = None;
        self.queue.clear();
        self.repeat = None;
        self.time = time.clamp(0.0, self.document.duration());
        self.player.seek(self.time);
        self.view.follow(self.time, self.document.duration());
    }

    fn play_next(&mut self, volume: f32, speed: f64) {
        self.range = self.queue.pop_front().or(self.repeat);
        if let Some((from, to)) = self.range {
            self.time = from;
            self.player.play(from, to, volume, speed);
        }
    }

    fn play(&mut self, ranges: impl IntoIterator<Item = (f64, f64)>, repeat: bool, volume: f32, speed: f64) {
        self.queue = ranges.into_iter().filter(|(a, b)| b - a > 0.02).collect();
        self.repeat = self.queue.front().copied().filter(|_| repeat);
        self.play_next(volume, speed);
    }

    /// Áp dụng âm lượng, tốc độ hay track tiếng mới vào đoạn đang phát.
    fn restart(&mut self, volume: f32, speed: f64) {
        if let Some((_, to)) = self.range.filter(|_| self.player.is_playing()) {
            self.range = Some((self.time, to));
            self.player.play(self.time, to, volume, speed);
        }
    }

    /// Theo dõi phần phát: cập nhật giờ, sang đoạn kế khi hết.
    fn advance(&mut self, volume: f32, speed: f64) {
        let Some((from, to)) = self.range else { return };
        if self.player.is_playing() {
            // Ngay sau khi nhảy đoạn, khung hình còn lại là của đoạn trước.
            if let Some((time, _)) = self.player.frame().filter(|(t, _)| (from - 0.05..=to + 0.05).contains(t)) {
                self.time = time;
                self.view.follow(time, self.document.duration());
            }
        } else if self.queue.is_empty() && self.repeat.is_none() {
            self.time = to;
            self.range = None;
        } else {
            self.play_next(volume, speed);
        }
    }
}

struct Cutter {
    /// Các file đang có trong danh sách và file đang mở.
    batch: Vec<PathBuf>,
    position: usize,
    opened: Option<Opened>,
    preferences: Preferences,
    speed: f64,
    muted: bool,
    tab: Tab,
    dialog: Option<Dialog>,
    task: Option<Task>,
    message: Option<Message>,
    /// Lệnh ffmpeg đã chạy.
    log: Vec<String>,
    focus_name: bool,
    fullscreen: bool,
    dirty_since: Option<Instant>,
    /// Không ghi được dự án cạnh video (ổ chỉ đọc): thôi thử lại.
    autosave_failed: bool,
    /// Người dùng đã chọn đóng dù các đoạn chưa được lưu.
    allow_close: bool,
    icons: Icons,
    fonts: fonts::Fonts,
}

fn is_media(path: &Path) -> bool {
    !formats::READABLE.contains(&extension_of(path).as_str())
}

fn media_dialog() -> rfd::FileDialog {
    let known = [
        "mp4", "mkv", "mov", "webm", "avi", "ts", "m2ts", "mts", "mpg", "mpeg", "vob", "wmv", "flv", "m4v", "3gp", "mp3", "m4a", "aac", "flac", "wav", "ogg", "opus", "wma", "ac3", "mka", "llc",
    ];
    rfd::FileDialog::new().add_filter(tr("Video and audio", "Video và âm thanh"), &known).add_filter(tr("All files", "Mọi file"), &["*"])
}

impl Cutter {
    fn new(context: &egui::Context, files: Vec<PathBuf>) -> Cutter {
        let mut cutter = Cutter {
            batch: Vec::new(),
            position: 0,
            opened: None,
            preferences: Preferences::load(),
            speed: 1.0,
            muted: false,
            tab: Tab::Segments,
            dialog: None,
            task: None,
            message: None,
            log: Vec::new(),
            focus_name: false,
            fullscreen: false,
            dirty_since: None,
            autosave_failed: false,
            allow_close: false,
            icons: Icons::default(),
            fonts: fonts::Fonts::install(context),
        };
        cutter.take_files(files, context);
        cutter
    }

    fn volume(&self) -> f32 {
        // Tai nghe âm lượng theo hàm mũ, nên bình phương để thanh trượt đều tay.
        if self.muted { 0.0 } else { self.preferences.volume.powi(2) }
    }

    fn tell(&mut self, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), failed: false, files: Vec::new() });
    }

    fn fail(&mut self, error: &anyhow::Error) {
        self.message = Some(Message { text: format!("{error:#}"), failed: true, files: Vec::new() });
    }

    fn check(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.fail(&error);
        }
    }

    // ---- Mở và lưu ----

    /// Nhận file được kéo vào, chọn trong hộp thoại hoặc truyền từ dòng lệnh.
    fn take_files(&mut self, files: Vec<PathBuf>, context: &egui::Context) {
        let (media, lists): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|p| is_media(p));
        if !media.is_empty() {
            self.batch = media;
            self.position = 0;
            self.open_current(context);
        }
        for list in lists {
            if self.opened.is_none() && extension_of(&list) == "llc" {
                match media_of_project(&list) {
                    Some(path) => {
                        self.batch = vec![path];
                        self.position = 0;
                        self.open_current(context);
                    }
                    None => self.check(Err(anyhow::anyhow!("{} {}", tr("The video of this project was not found:", "Không tìm thấy video của dự án này:"), list.display()))),
                }
            }
            if self.opened.is_some() {
                self.import(&list);
            } else if self.message.is_none() {
                self.tell(tr("Open a video first, then its list of segments.", "Hãy mở video trước rồi mới mở danh sách đoạn."));
            }
        }
    }

    fn open_current(&mut self, context: &egui::Context) {
        // Kết quả của việc đang chạy thuộc về file cũ.
        if let Some(task) = self.task.take() {
            task.stop();
        }
        // Không lưu được các đoạn của file cũ thì lời báo phải còn đó.
        self.message = None;
        self.save_project();
        self.opened = None;
        self.dirty_since = None;
        self.autosave_failed = false;
        self.preferences.export.container.clear();
        let Some(path) = self.batch.get(self.position).cloned() else { return };
        self.fonts.ensure(context, self.batch.iter().map(|p| p.to_string_lossy().into_owned()));
        let media = Media::open(&path).and_then(|media| {
            if media.duration <= 0.0 || (media.video().is_none() && media.audio().next().is_none()) {
                bail!("{} {}", tr("There is no video or sound to cut in", "Không có hình hay tiếng để cắt trong"), path.display());
            }
            Ok(media)
        });
        let media = match media {
            Ok(media) => media,
            Err(error) => return self.fail(&error),
        };
        context.send_viewport_cmd(egui::ViewportCommand::Title(format!("{} - Ctrl-Alt-Kit", file_name(&path))));
        let mut opened = Opened::new(media, context);
        let project = project_path(&path);
        if project.is_file() {
            if let Err(error) = opened.document.load_project(&project) {
                self.fail(&error.context(file_name(&project)));
                // Không ghi đè dự án mà mình không đọc được.
                self.autosave_failed = true;
            }
        }
        let names: Vec<String> = opened.document.segments.iter().map(|s| s.name.clone()).collect();
        self.fonts.ensure(context, names.into_iter());
        self.opened = Some(opened);
    }

    fn switch(&mut self, position: usize, context: &egui::Context) {
        if position < self.batch.len() && position != self.position {
            self.position = position;
            self.open_current(context);
        }
    }

    fn close_file(&mut self) {
        self.save_project();
        self.opened = None;
        self.message = None;
        if self.position < self.batch.len() {
            self.batch.remove(self.position);
        }
        self.position = self.position.min(self.batch.len().saturating_sub(1));
    }

    /// Lưu dự án cạnh video nếu có thay đổi.
    fn save_project(&mut self) {
        let Some(opened) = self.opened.as_mut().filter(|o| o.document.dirty) else { return };
        if !self.preferences.autosave || self.autosave_failed {
            return;
        }
        let path = project_path(&opened.document.media().path);
        // Đã xoá hết đoạn thì chỉ cập nhật dự án có sẵn, không tạo file mới.
        if opened.document.segments.is_empty() && !path.exists() {
            opened.document.dirty = false;
            return;
        }
        if let Err(error) = opened.document.save_project(&path) {
            self.autosave_failed = true;
            self.fail(&error.context(tr("The segments cannot be saved beside the video", "Không lưu được các đoạn cắt cạnh video")));
        }
    }

    fn autosave(&mut self, context: &egui::Context) {
        if !self.opened.as_ref().is_some_and(|o| o.document.dirty && o.grab.is_none()) {
            self.dirty_since = None;
            return;
        }
        let since = *self.dirty_since.get_or_insert_with(Instant::now);
        if since.elapsed() > Duration::from_secs(2) {
            self.save_project();
            self.dirty_since = None;
        } else {
            context.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn import(&mut self, path: &Path) {
        let Some(opened) = &mut self.opened else { return };
        match formats::import_file(path, opened.document.duration(), opened.document.media().fps()) {
            Ok(list) if list.is_empty() => self.tell(tr("There is no segment in this file.", "File này không có đoạn nào.")),
            Ok(list) => {
                let text = format!("{} {}", list.len(), tr("segments were read.", "đoạn đã được đọc vào."));
                opened.document.replace(list);
                self.tell(text);
            }
            Err(error) => self.fail(&error.context(file_name(path))),
        }
    }

    fn import_dialog(&mut self) {
        let dialog = rfd::FileDialog::new().add_filter(tr("Segment lists", "Danh sách đoạn"), &formats::READABLE);
        if let Some(path) = dialog.pick_file() {
            self.import(&path);
        }
    }

    fn export_list(&mut self, format: formats::Format) {
        let Some(opened) = &self.opened else { return };
        let media = &opened.document.media().path;
        let stem = media.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let mut dialog = rfd::FileDialog::new().add_filter(format.name(), &[format.extension()]).set_file_name(format!("{stem}.{}", format.extension()));
        if let Some(folder) = media.parent() {
            dialog = dialog.set_directory(folder);
        }
        if let Some(path) = dialog.save_file() {
            match std::fs::write(&path, formats::export(format, &opened.document.segments, media)) {
                Ok(()) => {
                    self.message = Some(Message { text: format!("{} {}", tr("Saved:", "Đã lưu:"), file_name(&path)), failed: false, files: vec![path] });
                    // Khi app không tự lưu thì đây là bản lưu duy nhất, và khi đóng không cần hỏi nữa.
                    if let Some(opened) = self.opened.as_mut().filter(|_| !self.preferences.autosave || self.autosave_failed) {
                        opened.document.dirty = false;
                    }
                }
                Err(error) => self.fail(&error.into()),
            }
        }
    }

    /// Có đoạn cắt sẽ mất nếu đóng lúc này, vì app không được hoặc không thể tự lưu chúng.
    fn would_lose(&mut self) -> bool {
        self.save_project();
        self.opened.as_ref().is_some_and(|o| o.document.dirty && !o.document.segments.is_empty())
    }

    // ---- Phát ----

    fn toggle(&mut self) {
        let (volume, speed) = (self.volume(), self.speed);
        let Some(opened) = &mut self.opened else { return };
        if opened.player.is_playing() {
            opened.seek(opened.time);
        } else {
            let duration = opened.document.duration();
            let from = if opened.time >= duration - 0.1 { 0.0 } else { opened.time };
            opened.play([(from, duration)], false, volume, speed);
        }
    }

    fn play_segment(&mut self, index: usize, repeat: bool) {
        let (volume, speed) = (self.volume(), self.speed);
        let Some(opened) = &mut self.opened else { return };
        if let Some(range) = opened.document.segments.get(index).and_then(Segment::range) {
            opened.document.current = index;
            opened.play([range], repeat, volume, speed);
        }
    }

    /// Phát lần lượt các đoạn sẽ xuất, để nghe thử file ghép.
    fn play_result(&mut self) {
        let (volume, speed) = (self.volume(), self.speed);
        let Some(opened) = &mut self.opened else { return };
        let ranges: Vec<_> = opened.document.segments.iter().filter(|s| s.selected).filter_map(Segment::range).collect();
        opened.play(ranges, false, volume, speed);
    }

    fn change_speed(&mut self, steps: i32) {
        let now = SPEEDS.iter().position(|s| *s >= self.speed - 1e-6).unwrap_or(4) as i32;
        self.speed = SPEEDS[(now + steps).clamp(0, SPEEDS.len() as i32 - 1) as usize];
        self.restart();
    }

    fn restart(&mut self) {
        let (volume, speed) = (self.volume(), self.speed);
        if let Some(opened) = &mut self.opened {
            opened.restart(volume, speed);
        }
    }

    fn step(&mut self, by: f64) {
        if let Some(opened) = &mut self.opened {
            opened.seek(opened.time + by);
        }
    }

    fn step_keyframe(&mut self, forward: bool) {
        let Some(opened) = &mut self.opened else { return };
        // Lệch nửa khung hình để đang đứng đúng keyframe thì vẫn đi tiếp.
        let half = 0.5 / opened.fps();
        let keys = &opened.document.keyframes;
        let target = if forward { keyframes::after(keys, opened.time + half) } else { keyframes::before(keys, opened.time - half) };
        if let Some(target) = target {
            opened.seek(target);
        }
    }

    fn select_segment(&mut self, index: usize) {
        if let Some(opened) = &mut self.opened {
            if let Some(start) = opened.document.jump_to(index) {
                opened.seek(start);
            }
        }
    }

    // ---- Việc chạy nền ----

    fn start_task(&mut self, context: &egui::Context, title: &str, work: impl FnOnce(&fc_cut::Control) -> Result<Outcome> + Send + 'static) {
        if self.task.is_none() {
            if let Some(opened) = &mut self.opened {
                opened.seek(opened.time);
            }
            self.message = None;
            self.task = Some(Task::start(title, context, work));
        }
    }

    /// Thư mục để ghi ảnh và track tách riêng.
    fn output_folder(&self) -> PathBuf {
        let chosen = &self.preferences.export.folder;
        if !chosen.as_os_str().is_empty() {
            return chosen.clone();
        }
        self.opened.as_ref().and_then(|o| o.document.media().path.parent()).unwrap_or(Path::new(".")).to_owned()
    }

    fn snapshot(&mut self, context: &egui::Context, clipboard: bool) {
        let folder = self.output_folder();
        let extension = self.preferences.picture.clone();
        let Some(opened) = &self.opened else { return };
        let media = opened.document.media().clone();
        let Some(video) = media.video().map(|v| v.index) else { return };
        let at = opened.time;
        self.start_task(context, tr("Saving the picture...", "Đang lưu ảnh..."), move |control| {
            if clipboard {
                let file = TemporaryFile(temporary_file("frame.png"));
                images::snapshot(&media, video, at, &file.0, control)?;
                output::copy_image(&output::open(&file.0)?)?;
                return Ok(Outcome::Copied);
            }
            std::fs::create_dir_all(&folder)?;
            let stem = media.path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
            let wanted = folder.join(format!("{stem}-{}.{extension}", time::file_clock(at)));
            let path = PathBuf::from(unique_path(&wanted.to_string_lossy(), |p| Path::new(p).exists()));
            images::snapshot(&media, video, at, &path, control)?;
            Ok(Outcome::Files(fc_cut::export::Report { files: vec![path], notices: Vec::new() }))
        });
    }

    fn cover_from_frame(&mut self, context: &egui::Context) {
        let Some(opened) = &self.opened else { return };
        let media = opened.document.media().clone();
        let Some(video) = media.video().map(|v| v.index) else { return };
        let at = opened.time;
        self.start_task(context, tr("Taking the cover...", "Đang lấy ảnh bìa..."), move |control| {
            let file = TemporaryFile(temporary_file("cover.jpg"));
            images::snapshot(&media, video, at, &file.0, control)?;
            Ok(Outcome::Cover(file))
        });
    }

    fn split_tracks(&mut self, context: &egui::Context) {
        let folder = self.output_folder();
        let Some(opened) = &self.opened else { return };
        let (media, tracks) = (opened.document.media().clone(), opened.document.tracks.clone());
        self.start_task(context, tr("Saving every track...", "Đang tách các track..."), move |control| {
            std::fs::create_dir_all(&folder)?;
            let files = images::split_tracks(&media, &tracks, &folder, control)?;
            Ok(Outcome::Files(fc_cut::export::Report { files, notices: Vec::new() }))
        });
    }

    fn start_export(&mut self, context: &egui::Context) {
        let Some(opened) = &self.opened else { return };
        let (project, options) = (opened.document.project(), self.preferences.export.clone());
        self.save_preferences();
        self.start_task(context, tr("Exporting...", "Đang xuất..."), move |control| fc_cut::export::export(&project, &options, control).map(Outcome::Files));
    }

    fn show_subtitles(&mut self, context: &egui::Context, track: Option<usize>) {
        let Some(opened) = &mut self.opened else { return };
        opened.subtitles.clear();
        opened.subtitle_track = track;
        let Some(track) = track else { return };
        let media = opened.document.media().clone();
        self.start_task(context, tr("Reading the subtitles...", "Đang đọc phụ đề..."), move |control| formats::subtitles_of(&media, track, control).map(Outcome::Subtitles));
    }

    fn add_tracks(&mut self, path: &Path) {
        let Some(opened) = &mut self.opened else { return };
        match Media::open(path) {
            Ok(media) => {
                let picture = Source::new(media.clone()).is_picture();
                let first = opened.document.tracks.len();
                opened.document.add_source(media);
                if picture {
                    for track in &mut opened.document.tracks[first..] {
                        track.dispositions = vec!["attached pic".into()];
                    }
                }
            }
            Err(error) => self.fail(&error),
        }
    }

    fn save_preferences(&mut self) {
        if let Err(error) = self.preferences.save() {
            self.fail(&error.into());
        }
    }

    fn finish_task(&mut self, context: &egui::Context) {
        let Some(result) = self.task.as_mut().and_then(Task::finished) else { return };
        let Some(task) = self.task.take() else { return };
        self.log.extend(task.control.commands());
        let excess = self.log.len().saturating_sub(300);
        self.log.drain(..excess);
        if task.control.is_canceled() {
            return self.tell(tr("Canceled.", "Đã huỷ."));
        }
        match result {
            Err(error) => self.fail(&error),
            Ok(Outcome::Segments(list)) => {
                if list.is_empty() {
                    return self.tell(tr("Nothing was found.", "Không tìm thấy chỗ nào."));
                }
                self.tell(format!("{} {}", list.len(), tr("segments. Press Ctrl+Z to go back.", "đoạn. Bấm Ctrl+Z để trở lại.")));
                if let Some(opened) = &mut self.opened {
                    opened.document.replace(list);
                }
            }
            Ok(Outcome::Files(report)) => {
                let names = match report.files.as_slice() {
                    [one] => file_name(one),
                    many => format!("{} {}", many.len(), tr("files", "file")),
                };
                let seconds = task.started.elapsed().as_secs_f64();
                let mut text = format!("{} {names} ({seconds:.1} s)", tr("Saved:", "Đã lưu:"));
                for notice in report.notices {
                    text += &format!("\n{notice}");
                }
                self.message = Some(Message { text, failed: false, files: report.files });
            }
            Ok(Outcome::Open(path)) => self.take_files(vec![path], context),
            Ok(Outcome::Cover(file)) => {
                self.add_tracks(&file.0);
                self.tab = Tab::Tracks;
                if let Some(opened) = &mut self.opened {
                    opened.covers.push(file);
                }
            }
            Ok(Outcome::Subtitles(list)) => {
                if let Some(opened) = &mut self.opened {
                    opened.subtitles = list;
                }
            }
            Ok(Outcome::Copied) => self.tell(tr("The picture is in the clipboard.", "Ảnh đã nằm trong clipboard.")),
        }
    }

    // ---- Phím tắt ----

    fn keys(&mut self, context: &egui::Context) {
        if context.wants_keyboard_input() || self.dialog.is_some() || self.task.is_some() {
            return;
        }
        let pressed: Vec<(Key, egui::Modifiers)> = context.input(|i| {
            i.events.iter().filter_map(|e| if let egui::Event::Key { key, pressed: true, modifiers, .. } = e { Some((*key, *modifiers)) } else { None }).collect()
        });
        for (key, modifiers) in pressed {
            self.key(context, key, (modifiers.command, modifiers.shift, modifiers.alt));
        }
    }

    fn key(&mut self, context: &egui::Context, key: Key, held: (bool, bool, bool)) {
        const PLAIN: (bool, bool, bool) = (false, false, false);
        const CTRL: (bool, bool, bool) = (true, false, false);
        const SHIFT: (bool, bool, bool) = (false, true, false);
        const ALT: (bool, bool, bool) = (false, false, true);
        match (key, held) {
            (Key::O, CTRL) => return self.open_dialog(context),
            (Key::ArrowUp, SHIFT) => return self.switch(self.position.wrapping_sub(1), context),
            (Key::ArrowDown, SHIFT) => return self.switch(self.position + 1, context),
            (Key::F, PLAIN) => return self.toggle_fullscreen(context),
            (Key::Escape, PLAIN) if self.fullscreen => return self.toggle_fullscreen(context),
            (Key::Questionmark, _) | (Key::Slash, SHIFT) | (Key::F1, PLAIN) => self.dialog = Some(Dialog::Shortcuts),
            _ => {}
        }
        let Some(opened) = &mut self.opened else { return };
        let (duration, now, fps) = (opened.document.duration(), opened.time, opened.fps());
        let current = opened.document.current;
        let last = opened.document.segments.len().saturating_sub(1);
        match (key, held) {
            (Key::Space, PLAIN) | (Key::K, PLAIN) => self.toggle(),
            (Key::J, PLAIN) => self.change_speed(-1),
            (Key::L, PLAIN) => self.change_speed(1),
            (Key::J, SHIFT) => self.change_speed(-3),
            (Key::L, SHIFT) => self.change_speed(3),
            (Key::Comma, PLAIN) => self.step(-1.0 / fps),
            (Key::Period, PLAIN) => self.step(1.0 / fps),
            (Key::ArrowLeft, PLAIN) => self.step(-1.0),
            (Key::ArrowRight, PLAIN) => self.step(1.0),
            (Key::ArrowLeft, CTRL) => self.step(-duration / 100.0),
            (Key::ArrowRight, CTRL) => self.step(duration / 100.0),
            (Key::ArrowLeft, ALT) => self.step_keyframe(false),
            (Key::ArrowRight, ALT) => self.step_keyframe(true),
            (Key::ArrowLeft, SHIFT) => {
                if let Some(start) = opened.document.segment().map(|s| s.start) {
                    opened.seek(start);
                }
            }
            (Key::ArrowRight, SHIFT) => {
                if let Some(end) = opened.document.segment().and_then(|s| s.end) {
                    opened.seek(end);
                }
            }
            (Key::Home, _) => opened.seek(0.0),
            (Key::End, _) => opened.seek(duration),
            (Key::ArrowUp, PLAIN) => self.select_segment(current.saturating_sub(1)),
            (Key::ArrowDown, PLAIN) => self.select_segment(current + 1),
            (Key::PageUp, PLAIN) => self.select_segment(0),
            (Key::PageDown, PLAIN) => self.select_segment(last),
            (Key::ArrowUp, CTRL) => opened.view.zoom(1.5, now, duration),
            (Key::ArrowDown, CTRL) => opened.view.zoom(1.0 / 1.5, now, duration),
            (Key::Z, PLAIN) => {
                if opened.view.is_whole(duration) {
                    opened.view.zoom((duration / 20.0).max(4.0), now, duration);
                } else {
                    opened.view = View::whole(duration);
                }
            }
            (Key::I, PLAIN) => opened.document.set_start(now),
            (Key::O, PLAIN) => {
                if !opened.document.set_end(now) {
                    self.tell(tr("The end must come after the start.", "Điểm cuối phải nằm sau điểm đầu."));
                }
            }
            (Key::Plus | Key::Equals, _) => opened.document.add(now),
            (Key::B, PLAIN) => {
                opened.document.split(now);
            }
            (Key::Backspace | Key::Delete, PLAIN) => opened.document.remove(current),
            (Key::Z, CTRL) => opened.document.undo(),
            (Key::Z, (true, true, false)) | (Key::Y, CTRL) => opened.document.redo(),
            (Key::Enter, PLAIN) => {
                self.tab = Tab::Segments;
                self.focus_name = !opened.document.segments.is_empty();
            }
            (Key::P, PLAIN) => self.play_segment(current, true),
            (Key::P, SHIFT) => self.play_result(),
            (Key::T, PLAIN) => self.tab = if self.tab == Tab::Tracks { Tab::Segments } else { Tab::Tracks },
            (Key::R, PLAIN) => self.rotate(),
            (Key::C, PLAIN) => self.snapshot(context, false),
            (Key::C, SHIFT) => self.snapshot(context, true),
            (Key::G, PLAIN) => self.dialog = Some(Dialog::GoTo(time::clock(now))),
            (Key::E, PLAIN) => self.dialog = Some(Dialog::Export),
            (Key::D, PLAIN) => self.dialog = Some(Dialog::Recycle { project: true }),
            (Key::M, PLAIN) => {
                self.muted = !self.muted;
                self.restart();
            }
            _ => {}
        }
    }

    fn toggle_fullscreen(&mut self, context: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        context.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
    }

    fn rotate(&mut self) {
        let Some(opened) = &mut self.opened else { return };
        if let Some(track) = opened.document.tracks.iter_mut().find(|t| t.source == 0 && t.stream.kind == Kind::Video && !t.is_cover()) {
            let now = (-track.output_rotation()).round() as i32;
            track.rotation = Some((now + 90).rem_euclid(360));
        }
    }

    fn open_dialog(&mut self, context: &egui::Context) {
        if let Some(files) = media_dialog().pick_files() {
            self.take_files(files, context);
        }
    }

    // ---- Giao diện ----

    fn menu(&mut self, ui: &mut egui::Ui) {
        let context = ui.ctx().clone();
        let ready = self.opened.is_some();
        // `None` là vạch ngăn; nút mờ khi chưa mở file.
        fn item(ui: &mut egui::Ui, enabled: bool, text: &str, keys: &'static str) -> bool {
            let clicked = ui.add_enabled(enabled, egui::Button::new(text).shortcut_text(fc_model::lang::shortcut(keys))).clicked();
            if clicked {
                ui.close_menu();
            }
            clicked
        }
        egui::menu::bar(ui, |ui| {
            ui.menu_button(tr("File", "File"), |ui| {
                ui.set_min_width(300.0);
                if item(ui, true, tr("Open...", "Mở..."), "Ctrl+O") {
                    self.open_dialog(&context);
                }
                if item(ui, true, tr("Open a stream from the web...", "Mở luồng phát từ mạng..."), "") {
                    self.dialog = Some(Dialog::Download(String::new()));
                }
                if item(ui, true, tr("Merge files...", "Ghép nhiều file..."), "") {
                    let mut arguments = vec![PathBuf::from("--merge")];
                    arguments.extend(self.batch.iter().filter(|_| self.batch.len() > 1).cloned());
                    let result = launch(&arguments);
                    self.check(result);
                }
                ui.separator();
                if item(ui, ready, tr("Read segments from a file...", "Đọc danh sách đoạn từ file..."), "") {
                    self.import_dialog();
                }
                ui.add_enabled_ui(ready, |ui| {
                    ui.menu_button(tr("Save the segments as", "Lưu danh sách đoạn thành"), |ui| {
                        for format in formats::Format::ALL {
                            if item(ui, true, format.name(), "") {
                                self.export_list(format);
                            }
                        }
                    });
                });
                if ui.checkbox(&mut self.preferences.autosave, tr("Keep the segments beside the video (.llc)", "Tự lưu các đoạn cạnh video (.llc)")).changed() {
                    self.save_preferences();
                }
                ui.separator();
                if item(ui, ready, tr("Export...", "Xuất..."), "E") {
                    self.dialog = Some(Dialog::Export);
                }
                if item(ui, ready, tr("Move the original to the Recycle Bin...", "Bỏ file gốc vào Thùng rác..."), "D") {
                    self.dialog = Some(Dialog::Recycle { project: true });
                }
                if item(ui, ready, tr("Close this file", "Đóng file này"), "") {
                    self.close_file();
                    self.open_current(&context);
                }
            });
            ui.menu_button(tr("Segments", "Đoạn cắt"), |ui| {
                ui.set_min_width(330.0);
                self.segment_menu(ui, &context, item);
            });
            ui.menu_button(tr("Tools", "Công cụ"), |ui| {
                ui.set_min_width(330.0);
                let video = self.opened.as_ref().is_some_and(|o| o.document.has_video());
                if item(ui, video, tr("Save this frame as a picture", "Lưu khung hình này thành ảnh"), "C") {
                    self.snapshot(&context, false);
                }
                if item(ui, video, tr("Copy this frame", "Chép khung hình này"), "Shift+C") {
                    self.snapshot(&context, true);
                }
                if item(ui, video, tr("Save many frames as pictures...", "Xuất nhiều khung hình thành ảnh..."), "") {
                    self.dialog = Some(Dialog::Frames(Default::default()));
                }
                ui.horizontal(|ui| {
                    ui.label(tr("Picture type", "Loại ảnh"));
                    let before = self.preferences.picture.clone();
                    ui.selectable_value(&mut self.preferences.picture, "jpg".into(), "JPG");
                    ui.selectable_value(&mut self.preferences.picture, "png".into(), "PNG");
                    if self.preferences.picture != before {
                        self.save_preferences();
                    }
                });
                ui.separator();
                if item(ui, ready, tr("Save every ticked track as its own file", "Tách từng track đang chọn thành file riêng"), "") {
                    self.split_tracks(&context);
                }
                if item(ui, video, tr("Rotate 90° (no re-encoding)", "Xoay 90° (không mã hoá lại)"), "R") {
                    self.rotate();
                }
                ui.separator();
                if item(ui, true, tr("FFmpeg commands that were run", "Các lệnh FFmpeg đã chạy"), "") {
                    self.dialog = Some(Dialog::Log);
                }
            });
            ui.menu_button(tr("View", "Xem"), |ui| {
                ui.set_min_width(260.0);
                let mut changed = ui.checkbox(&mut self.preferences.thumbnails, tr("Pictures on the timeline", "Ảnh thu nhỏ trên thanh thời gian")).changed();
                changed |= ui.checkbox(&mut self.preferences.waveform, tr("Sound wave", "Dạng sóng âm thanh")).changed();
                if changed {
                    self.save_preferences();
                }
                let text = ["subrip", "ass", "ssa", "webvtt", "mov_text", "text"];
                let tracks: Vec<(usize, String)> = self.opened.iter().flat_map(|o| &o.document.media().streams).filter(|s| s.kind == Kind::Subtitle && text.contains(&s.codec.as_str())).map(|s| (s.index, format!("#{} {} {}", s.index + 1, s.codec, s.language))).collect();
                let shown = self.opened.as_ref().and_then(|o| o.subtitle_track);
                ui.add_enabled_ui(!tracks.is_empty(), |ui| {
                    ui.menu_button(tr("Show subtitles", "Hiện phụ đề"), |ui| {
                        if ui.radio(shown.is_none(), tr("None", "Không")).clicked() {
                            self.show_subtitles(&context, None);
                            ui.close_menu();
                        }
                        for (index, name) in &tracks {
                            if ui.radio(shown == Some(*index), name).clicked() {
                                self.show_subtitles(&context, Some(*index));
                                ui.close_menu();
                            }
                        }
                    });
                });
                ui.separator();
                if item(ui, true, tr("Full screen", "Toàn màn hình"), "F") {
                    self.toggle_fullscreen(&context);
                }
            });
            if ui.button(tr("Shortcuts", "Phím tắt")).clicked() {
                self.dialog = Some(Dialog::Shortcuts);
            }
        });
    }

    fn segment_menu(&mut self, ui: &mut egui::Ui, context: &egui::Context, item: fn(&mut egui::Ui, bool, &str, &'static str) -> bool) {
        let Some(opened) = &mut self.opened else {
            ui.weak(tr("Open a video first.", "Hãy mở video trước."));
            return;
        };
        let now = opened.time;
        let document = &mut opened.document;
        let duration = document.duration();
        let any = !document.segments.is_empty();
        let video = document.has_video();
        if item(ui, true, tr("Add a segment from here", "Thêm đoạn từ đây"), "+") {
            document.add(now);
        }
        if item(ui, true, tr("Add a marker here", "Thêm mốc đánh dấu ở đây"), "") {
            document.add_marker(now);
        }
        ui.separator();
        ui.add_enabled_ui(any, |ui| {
            ui.menu_button(tr("Select", "Chọn đoạn để xuất"), |ui| {
                let mut choose = |ui: &mut egui::Ui, text: &str, rule: &dyn Fn(bool) -> bool| {
                    if item(ui, true, text, "") {
                        document.checkpoint();
                        document.segments.iter_mut().for_each(|s| s.selected = rule(s.selected));
                    }
                };
                choose(ui, tr("All", "Tất cả"), &|_| true);
                choose(ui, tr("None", "Không đoạn nào"), &|_| false);
                choose(ui, tr("The others", "Đảo lại"), &|s| !s);
                if item(ui, true, tr("By name or length...", "Theo tên hoặc độ dài..."), "") {
                    self.dialog = Some(Dialog::Filter(Default::default()));
                }
            });
            ui.menu_button(tr("Change", "Sửa danh sách"), |ui| {
                ui.set_min_width(300.0);
                if item(ui, true, tr("Keep the gaps instead (invert)", "Đảo phần giữ và phần bỏ"), "") {
                    document.replace(segments::invert(&document.segments, duration));
                }
                if item(ui, true, tr("Fill the gaps", "Thêm đoạn vào chỗ trống"), "") {
                    document.replace(segments::fill_gaps(&document.segments, duration));
                }
                if item(ui, true, tr("Join overlapping segments", "Gộp các đoạn chồng nhau"), "") {
                    document.replace(segments::combine_overlapping(&document.segments));
                }
                if item(ui, true, tr("Join the selected segments", "Gộp các đoạn đang chọn"), "") {
                    document.replace(segments::combine_selected(&document.segments));
                }
                ui.separator();
                if item(ui, true, tr("Sort by time", "Xếp theo thời gian"), "") {
                    let mut list = document.segments.clone();
                    segments::sort(&mut list);
                    document.replace(list);
                }
                if item(ui, true, tr("Shuffle the order", "Xáo trộn thứ tự"), "") {
                    let mut list = document.segments.clone();
                    segments::shuffle(&mut list, &mut Random::from_clock());
                    document.replace(list);
                }
                ui.separator();
                if item(ui, document.keyframes_ready && video, tr("Move the ends to the nearest keyframe", "Đưa hai đầu về keyframe gần nhất"), "") {
                    document.align_to_keyframes();
                }
                if item(ui, true, tr("Shift the times...", "Dời giờ..."), "") {
                    self.dialog = Some(Dialog::Shift { start: 0.0, end: 0.0 });
                }
            });
        });
        let listening = opened.listening.is_some();
        let mut read_subtitles = None;
        ui.menu_button(tr("Make segments from", "Tạo đoạn từ"), |ui| {
            ui.set_min_width(300.0);
            if item(ui, true, tr("Equal parts...", "Các phần bằng nhau..."), "") {
                self.dialog = Some(Dialog::Divide(Default::default()));
            }
            if item(ui, true, tr("Random parts...", "Các phần ngẫu nhiên..."), "") {
                self.dialog = Some(Dialog::Random(Default::default()));
            }
            ui.separator();
            for (index, enabled, text) in [
                (0, video, tr("Black pictures...", "Chỗ hình đen...")),
                (1, listening, tr("Silence...", "Chỗ im lặng...")),
                (2, video, tr("Scene changes...", "Chỗ đổi cảnh...")),
            ] {
                if item(ui, enabled, text, "") {
                    self.dialog = Some(Dialog::Detect(dialogs::Detect::new(index)));
                }
            }
            ui.separator();
            if item(ui, document.keyframes_ready && video, tr("Keyframes", "Các keyframe"), "") {
                let list = segments::between_times(&document.keyframes, duration);
                document.replace(list);
            }
            if item(ui, !document.media().chapters.is_empty(), tr("Chapters of the file", "Các chương có trong file"), "") {
                let list = document.media().chapters.iter().map(|c| Segment::new(c.start, c.end).named(c.title.clone())).collect();
                document.replace(list);
            }
            let text = ["subrip", "ass", "ssa", "webvtt", "mov_text", "text"];
            let track = document.media().streams.iter().find(|s| s.kind == Kind::Subtitle && text.contains(&s.codec.as_str())).map(|s| s.index);
            if item(ui, track.is_some(), tr("Lines of the subtitles", "Từng câu phụ đề"), "") {
                read_subtitles = track.map(|t| (document.media().clone(), t));
            }
        });
        ui.separator();
        if item(ui, any, tr("Remove all segments", "Bỏ mọi đoạn"), "") {
            document.replace(Vec::new());
        }
        if let Some((media, track)) = read_subtitles {
            self.start_task(context, tr("Reading the subtitles...", "Đang đọc phụ đề..."), move |control| formats::subtitles_of(&media, track, control).map(Outcome::Segments));
        }
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        let Some(opened) = &mut self.opened else { return };
        let area = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(area, egui::Sense::click());
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, Color32::BLACK);
        if opened.document.has_video() {
            if let Some((_, frame)) = opened.player.frame() {
                let key = Arc::as_ptr(&frame) as usize;
                if opened.texture.as_ref().is_none_or(|(k, _)| *k != key) {
                    let size = [frame.width() as usize, frame.height() as usize];
                    let picture = egui::ColorImage::from_rgba_unmultiplied(size, frame.as_raw());
                    match &mut opened.texture {
                        Some((k, texture)) => {
                            *k = key;
                            texture.set(picture, TextureOptions::LINEAR);
                        }
                        none => *none = Some((key, ui.ctx().load_texture("preview", picture, TextureOptions::LINEAR))),
                    }
                }
                if let Some((_, texture)) = &opened.texture {
                    // Phần xoay thêm so với cách ffmpeg đã xoay sẵn.
                    let track = opened.document.tracks.iter().find(|t| t.source == 0 && t.stream.kind == Kind::Video && !t.is_cover());
                    let turn = track.map_or(0.0, |t| t.stream.rotation - t.output_rotation());
                    let quarter = (turn / 90.0).round().rem_euclid(4.0);
                    let size = texture.size_vec2();
                    let shown = if quarter % 2.0 == 1.0 { vec2(size.y, size.x) } else { size };
                    let scale = (area.width() / shown.x).min(area.height() / shown.y);
                    let place = Rect::from_center_size(area.center(), size * scale);
                    let angle = quarter as f32 * std::f32::consts::FRAC_PI_2;
                    egui::Image::new((texture.id(), place.size())).rotate(angle, vec2(0.5, 0.5)).paint_at(ui, place);
                    // Phần sẽ bị cắt bỏ khi xuất.
                    let crop = opened.document.changes.crop;
                    if let Some(video) = opened.document.media().video().filter(|_| crop != [0; 4] && quarter == 0.0) {
                        let unit = vec2(place.width() / video.width.max(1) as f32, place.height() / video.height.max(1) as f32);
                        let kept = Rect::from_min_max(place.min + vec2(crop[0] as f32 * unit.x, crop[1] as f32 * unit.y), place.max - vec2(crop[2] as f32 * unit.x, crop[3] as f32 * unit.y));
                        painter.rect_stroke(kept, 0.0, Stroke::new(2.0, FAILURE), egui::StrokeKind::Outside);
                    }
                }
            }
        } else {
            painter.text(area.center(), Align2::CENTER_CENTER, file_name(&opened.document.media().path), FontId::proportional(22.0), Color32::from_gray(190));
        }
        let now = opened.time;
        let line = opened.subtitles.iter().find(|s| s.contains(now)).map(|s| s.name.clone());
        if let Some(line) = line {
            let galley = painter.layout(line, FontId::proportional(22.0), Color32::WHITE, area.width() * 0.9);
            let place = Rect::from_center_size(pos2(area.center().x, area.bottom() - 16.0 - galley.size().y / 2.0), galley.size());
            painter.rect_filled(place.expand(6.0), 4.0, Color32::from_black_alpha(170));
            painter.galley(place.min, galley, Color32::WHITE);
        }
        if response.clicked() {
            self.toggle();
        }
        if response.double_clicked() {
            self.toggle_fullscreen(ui.ctx());
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        let context = ui.ctx().clone();
        let show_thumbnails = self.preferences.thumbnails;
        let show_wave = self.preferences.waveform;
        let Some(opened) = &mut self.opened else { return };
        ui.add_space(4.0);
        let fps = opened.document.has_video().then(|| opened.fps());
        let answer = Timeline {
            document: &mut opened.document,
            view: &mut opened.view,
            grab: &mut opened.grab,
            scan: &opened.scan,
            thumbnails: opened.thumbnails.as_mut().filter(|_| show_thumbnails),
            waveform: show_wave && opened.listening.is_some(),
            time: opened.time,
            fps,
        }
        .show(ui);
        if let Some(index) = answer.select {
            opened.document.current = index;
        }
        if let Some(time) = answer.seek {
            // Đang kéo thì không cuộn, để chỗ dưới con chuột đứng yên.
            let view = opened.view;
            opened.seek(time);
            opened.view = view;
        }
        ui.add_space(2.0);

        let (playing, time, duration, video) = (opened.player.is_playing(), opened.time, opened.document.duration(), opened.document.has_video());
        let (has_segment, can_undo, can_redo) = (opened.document.segment().is_some(), opened.document.can_undo(), opened.document.can_redo());
        let current = opened.document.current;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().button_padding = vec2(4.0, 4.0);
            if self.icons.button(ui, if playing { icons::PAUSE } else { icons::PLAY }, false, tr("Play or pause (Space)", "Phát hoặc dừng (Phím cách)")).clicked() {
                self.toggle();
            }
            if ui.add_enabled_ui(has_segment, |ui| self.icons.button(ui, icons::PLAY_SEGMENT, false, tr("Repeat this segment (P)", "Phát lặp lại đoạn này (P)"))).inner.clicked() {
                self.play_segment(current, true);
            }
            if video {
                if self.icons.button(ui, icons::KEY_BACK, false, tr("Previous keyframe (Alt+Left)", "Keyframe trước (Alt+Trái)")).clicked() {
                    self.step_keyframe(false);
                }
                if self.icons.button(ui, icons::FRAME_BACK, false, tr("Previous frame (,)", "Khung hình trước (,)")).clicked() {
                    self.key(&context, Key::Comma, (false, false, false));
                }
                if self.icons.button(ui, icons::FRAME_NEXT, false, tr("Next frame (.)", "Khung hình sau (.)")).clicked() {
                    self.key(&context, Key::Period, (false, false, false));
                }
                if self.icons.button(ui, icons::KEY_NEXT, false, tr("Next keyframe (Alt+Right)", "Keyframe sau (Alt+Phải)")).clicked() {
                    self.step_keyframe(true);
                }
            }
            let clock = egui::RichText::new(format!("{} / {}", time::clock(time), time::clock(duration))).monospace();
            if ui.add(egui::Button::new(clock).frame(false)).on_hover_text(tr("Go to a time (G)", "Tới giờ khác (G)")).clicked() {
                self.dialog = Some(Dialog::GoTo(time::clock(time)));
            }
            ui.separator();
            for (icon, key, enabled, tip) in [
                (icons::SET_START, Key::I, true, tr("Start the segment here (I)", "Bắt đầu đoạn ở đây (I)")),
                (icons::SET_END, Key::O, true, tr("End the segment here (O)", "Kết thúc đoạn ở đây (O)")),
                (icons::PLUS, Key::Plus, true, tr("New segment from here (+)", "Thêm đoạn từ đây (+)")),
                (icons::SPLIT, Key::B, true, tr("Split here (B)", "Tách ở đây (B)")),
                (icons::TRASH, Key::Backspace, has_segment, tr("Remove this segment (Backspace)", "Bỏ đoạn này (Backspace)")),
            ] {
                if ui.add_enabled_ui(enabled, |ui| self.icons.button(ui, icon, false, tip)).inner.clicked() {
                    self.key(&context, key, (false, false, false));
                }
            }
            for (icon, enabled, redo, tip) in [(icons::UNDO, can_undo, false, tr("Undo (Ctrl+Z)", "Hoàn tác (Ctrl+Z)")), (icons::REDO, can_redo, true, tr("Redo (Ctrl+Shift+Z)", "Làm lại (Ctrl+Shift+Z)"))] {
                if ui.add_enabled_ui(enabled, |ui| self.icons.button(ui, icon, false, tip)).inner.clicked() {
                    self.key(&context, Key::Z, (true, redo, false));
                }
            }
            if video {
                ui.separator();
                if self.icons.button(ui, icons::CAMERA, false, tr("Save this frame as a picture (C)", "Lưu khung hình này thành ảnh (C)")).clicked() {
                    self.snapshot(&context, false);
                }
                if self.icons.button(ui, icons::ROTATE, false, tr("Rotate 90° (R)", "Xoay 90° (R)")).clicked() {
                    self.rotate();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = 110.0;
            let mut volume = if self.muted { 0.0 } else { self.preferences.volume };
            let slider = ui.add(egui::Slider::new(&mut volume, 0.0..=1.0).show_value(false)).on_hover_text(tr("Volume (M: mute)", "Âm lượng (M: tắt tiếng)"));
            if slider.changed() {
                self.preferences.volume = volume;
                self.muted = false;
            }
            if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                self.restart();
                self.save_preferences();
            }
            ui.label(tr("Volume", "Âm lượng"));
            ui.separator();
            let mut speed = self.speed;
            egui::ComboBox::from_id_salt("speed").width(64.0).selected_text(format!("{speed}×")).show_ui(ui, |ui| {
                for value in SPEEDS {
                    ui.selectable_value(&mut speed, value, format!("{value}×"));
                }
            });
            if speed != self.speed {
                self.speed = speed;
                self.restart();
            }
            ui.label(tr("Speed", "Tốc độ"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary_button(tr("Export...", "Xuất...")).min_size(vec2(110.0, 28.0))).on_hover_text("E").clicked() {
                    self.dialog = Some(Dialog::Export);
                }
            });
        });
        ui.add_space(4.0);
    }

    fn message_bar(&mut self, ui: &mut egui::Ui) {
        let Some(message) = &self.message else { return };
        let mut close = false;
        ui.horizontal(|ui| {
            let color = if message.failed { FAILURE } else if message.files.is_empty() { ui.visuals().text_color() } else { SUCCESS };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.button("×").clicked();
                if let Some(file) = message.files.first() {
                    if ui.button(tr("Show in folder", "Mở thư mục")).clicked() {
                        show_in_folder(file);
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&message.text).color(color)).wrap());
                });
            });
        });
        if close {
            self.message = None;
        }
    }

    fn side(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (tab, name) in [(Tab::Segments, tr("Segments", "Đoạn cắt")), (Tab::Tracks, tr("Tracks", "Track")), (Tab::Information, tr("Information", "Thông tin"))] {
                ui.selectable_value(&mut self.tab, tab, name);
            }
        });
        ui.separator();
        let Some(opened) = &mut self.opened else { return };
        let time = opened.time;
        let ask = match self.tab {
            Tab::Segments => panels::segments(ui, &mut opened.document, &mut self.focus_name, time),
            Tab::Tracks => panels::tracks(ui, &mut opened.document, opened.listening),
            Tab::Information => panels::information(ui, &mut opened.document),
        };
        match ask {
            Some(Ask::Seek(time)) => opened.seek(time),
            Some(Ask::PlaySegment(index)) => self.play_segment(index, false),
            Some(Ask::Listen(track)) => {
                opened.listening = Some(track);
                opened.player.set_audio(Some(track));
                let media = opened.document.media().clone();
                opened.scan.listen(&media, track, ui.ctx());
                self.restart();
            }
            Some(Ask::AddTracks(path)) => self.add_tracks(&path),
            Some(Ask::CoverFromFrame) => self.cover_from_frame(ui.ctx()),
            Some(Ask::Shift) => self.dialog = Some(Dialog::Shift { start: 0.0, end: 0.0 }),
            Some(Ask::Filter) => self.dialog = Some(Dialog::Filter(Default::default())),
            None => {}
        }
    }

    fn batch_list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.strong(format!("{} {}", self.batch.len(), tr("files", "file")));
        ui.separator();
        let mut chosen = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (index, file) in self.batch.iter().enumerate() {
                if ui.add(egui::SelectableLabel::new(index == self.position, file_name(file))).on_hover_text(file.display().to_string()).clicked() {
                    chosen = Some(index);
                }
            }
        });
        if let Some(index) = chosen {
            self.switch(index, ui.ctx());
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        let context = ui.ctx().clone();
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 70.0).max(10.0));
            ui.label(egui::RichText::new(tr("Drop a video or audio file here", "Kéo thả video hoặc file âm thanh vào đây")).size(20.0));
            ui.add_space(6.0);
            ui.weak(tr("Cut and merge without re-encoding: fast, and the quality stays the same.", "Cắt và ghép không mã hoá lại: rất nhanh, giữ nguyên chất lượng."));
            ui.add_space(10.0);
            if ui.add(primary_button(tr("Open...", "Mở file..."))).clicked() {
                self.open_dialog(&context);
            }
        });
    }

    fn progress(&mut self, context: &egui::Context) {
        let Some(task) = &self.task else { return };
        // Việc rất nhanh thì không cần hiện gì.
        if task.started.elapsed() < Duration::from_millis(250) {
            context.request_repaint_after(Duration::from_millis(50));
            return;
        }
        egui::Modal::new("progress".into()).show(context, |ui| {
            ui.set_width(360.0);
            ui.strong(&task.title);
            if task.endless {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("{} s", task.started.elapsed().as_secs()));
                });
            } else {
                ui.add(egui::ProgressBar::new(task.control.progress()).show_percentage());
            }
            if ui.button(tr("Cancel", "Huỷ")).clicked() {
                task.control.cancel();
            }
        });
        context.request_repaint_after(Duration::from_millis(100));
    }
}

impl eframe::App for Cutter {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        let dropped: Vec<PathBuf> = context.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.as_deref().map(crate::launch::composed)).collect());
        if !dropped.is_empty() && self.task.is_none() {
            self.take_files(dropped, context);
        }
        self.finish_task(context);
        let (volume, speed) = (self.volume(), self.speed);
        if let Some(opened) = &mut self.opened {
            opened.advance(volume, speed);
            opened.scan.collect(&mut opened.document.keyframes, &mut opened.document.keyframes_ready);
        }
        self.keys(context);
        self.autosave(context);

        if !self.fullscreen {
            egui::TopBottomPanel::top("menu").show(context, |ui| self.menu(ui));
            if self.batch.len() > 1 {
                egui::SidePanel::left("batch").default_width(190.0).show(context, |ui| self.batch_list(ui));
            }
        }
        if self.message.is_some() {
            egui::TopBottomPanel::bottom("message").show(context, |ui| self.message_bar(ui));
        }
        if self.opened.is_some() {
            if !self.fullscreen {
                egui::SidePanel::right("side").default_width(330.0).min_width(280.0).max_width(560.0).show(context, |ui| self.side(ui));
            }
            egui::TopBottomPanel::bottom("controls").show(context, |ui| self.controls(ui));
            egui::CentralPanel::default().frame(egui::Frame::new()).show(context, |ui| self.preview(ui));
        } else {
            egui::CentralPanel::default().show(context, |ui| self.welcome(ui));
        }
        if context.input(|i| i.viewport().close_requested()) && !self.allow_close && self.would_lose() {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Some(Dialog::Leave);
        }
        self.show_dialog(context);
        self.progress(context);
        if context.input(|i| !i.raw.hovered_files.is_empty()) {
            let painter = context.layer_painter(egui::LayerId::new(egui::Order::Foreground, "drop".into()));
            painter.rect_stroke(context.screen_rect().shrink(4.0), 6.0, Stroke::new(3.0, ACCENT), egui::StrokeKind::Inside);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(task) = self.task.take() {
            task.stop();
        }
        self.save_project();
    }
}
