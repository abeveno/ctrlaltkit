//! Quay màn hình: lấy khung hình, thu âm, nén bằng ffmpeg và ghép lại khi dừng.

pub mod audio;
mod bar;
pub mod frames;
mod keys;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, HANDLE, POINT};
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::core::w;

pub use bar::{run, stop_running};

use crate::config::{Config, RecordArea, Recorder};
use crate::output;
use crate::screen::{self, Rect};
use crate::tr;
use audio::Source;
use frames::{Compositor, Effects, Grabber, Webcam};

/// Đồng hồ của video, đứng yên khi tạm dừng.
pub struct Clock(Mutex<(Option<Instant>, Duration)>);

impl Clock {
    fn new() -> Clock {
        Clock(Mutex::new((None, Duration::ZERO)))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, (Option<Instant>, Duration)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn position(&self) -> f64 {
        let (since, before) = *self.state();
        (before + since.map(|s| s.elapsed()).unwrap_or_default()).as_secs_f64()
    }

    pub fn is_paused(&self) -> bool {
        self.state().0.is_none()
    }

    pub fn set_paused(&self, paused: bool) {
        let mut state = self.state();
        match (paused, state.0) {
            (true, Some(since)) => {
                state.1 += since.elapsed();
                state.0 = None;
            }
            (false, None) => state.0 = Some(Instant::now()),
            _ => {}
        }
    }
}

const MUTEX: windows::core::PCWSTR = w!("Local\\FileConverterRecording");

/// Giữ trong suốt lần quay để tiến trình khác biết.
struct Marker(HANDLE);

impl Marker {
    fn new() -> Option<Marker> {
        unsafe { CreateMutexW(None, false, MUTEX) }.ok().map(Marker)
    }
}

impl Drop for Marker {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn is_recording() -> bool {
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, MUTEX) {
            Ok(handle) => {
                let _ = CloseHandle(handle);
                true
            }
            Err(_) => false,
        }
    }
}

/// Chạy ffmpeg không hiện cửa sổ dòng lệnh.
pub fn ffmpeg_command(ffmpeg: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner", "-nostdin", "-y"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    command.creation_flags(0x0800_0000);
    command
}

fn run_ffmpeg(command: &mut Command) -> Result<()> {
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
        ["h264_nvenc", "h264_qsv", "h264_amf"]
            .into_iter()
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
        "h264_amf" => format!("-quality balanced -rc cqp -qp_i {level} -qp_p {level}"),
        _ => format!("-preset veryfast -crf {level}"),
    };
    text.split(' ').map(str::to_owned).collect()
}

/// Mọi thứ cần để ghép lại file, kể cả sau khi ứng dụng bị tắt ngang.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Info {
    output: PathBuf,
    video: bool,
    speaker_volume: f32,
    microphone_volume: f32,
}

const VIDEO: &str = "video.mkv";
const SPEAKERS: &str = "speakers.pcm";
const MICROPHONE: &str = "microphone.pcm";
const CLICKS: &str = "clicks.pcm";

fn sessions_folder() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Recordings"))
}

/// Các lần quay chưa ghép xong do ứng dụng hoặc máy bị tắt ngang.
pub fn unfinished() -> Vec<PathBuf> {
    if is_recording() {
        return Vec::new();
    }
    let Some(entries) = sessions_folder().and_then(|f| std::fs::read_dir(f).ok()) else { return Vec::new() };
    entries.flatten().map(|e| e.path()).filter(|p| p.join("info.json").exists()).collect()
}

/// Ghép lần quay dở thành file hoàn chỉnh.
pub fn recover(session: &Path) -> Result<PathBuf> {
    let info: Info = serde_json::from_slice(&std::fs::read(session.join("info.json"))?)?;
    let ffmpeg = fc_engine::ffmpeg::locate().context("ffmpeg.exe was not found")?;
    assemble(&ffmpeg, session, &info, None)
}

pub fn discard(session: &Path) {
    for name in [VIDEO, SPEAKERS, MICROPHONE, CLICKS, "info.json"] {
        let _ = std::fs::remove_file(session.join(name));
    }
    let _ = std::fs::remove_dir(session);
}

fn assemble(ffmpeg: &Path, session: &Path, info: &Info, length: Option<f64>) -> Result<PathBuf> {
    let mut command = ffmpeg_command(ffmpeg);
    if info.video {
        command.arg("-i").arg(session.join(VIDEO));
    }
    let mut filter = String::new();
    let mut labels = String::new();
    let mut count = 0;
    for (name, volume) in [(SPEAKERS, info.speaker_volume), (MICROPHONE, info.microphone_volume), (CLICKS, 1.0)] {
        let path = session.join(name);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() >= audio::FRAME as u64) {
            command.args(["-f", "s16le", "-ar", "48000", "-ac", "2", "-i"]).arg(path);
            filter += &format!("[{}:a]volume={volume}[a{count}];", count + info.video as usize);
            labels += &format!("[a{count}]");
            count += 1;
        }
    }
    if count == 0 && !info.video {
        bail!(tr("Nothing was recorded.", "Không ghi được gì."));
    }
    if count > 0 {
        filter += &format!("{labels}amix=inputs={count}:normalize=0:duration=longest,alimiter=limit=0.97:level=0[out]");
        command.args(["-filter_complex", &filter, "-map", "[out]"]);
    }
    if info.video {
        command.args(["-map", "0:v", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]);
    } else {
        command.args(["-c:a", "libmp3lame", "-b:a", "192k"]);
    }
    if let Some(length) = length {
        command.args(["-t", &format!("{length:.3}")]);
    }
    let folder = info.output.parent().context("no output folder")?;
    std::fs::create_dir_all(folder).with_context(|| format!("cannot create {}", folder.display()))?;
    let output = PathBuf::from(fc_model::paths::unique_path(&info.output.to_string_lossy(), |p| Path::new(p).exists()));
    if let Err(error) = run_ffmpeg(command.arg(&output)) {
        let _ = std::fs::remove_file(&output);
        return Err(error.context(format!("{} {}", tr("The recording is kept in", "Bản quay còn được giữ ở"), session.display())));
    }
    discard(session);
    Ok(output)
}

/// Một lần quay đang chạy.
pub struct Session {
    folder: PathBuf,
    ffmpeg: PathBuf,
    info: Info,
    pub clock: Arc<Clock>,
    stop: Arc<AtomicBool>,
    pub zoom: Arc<AtomicBool>,
    /// Vùng đang quay, thay đổi khi chạy theo chuột.
    pub area: Arc<Mutex<Rect>>,
    pub speaker_level: Arc<AtomicU32>,
    pub microphone_level: Arc<AtomicU32>,
    video: Option<JoinHandle<Result<Video>>>,
    sounds: Vec<JoinHandle<Result<()>>>,
    pub warnings: Vec<String>,
    _marker: Option<Marker>,
}

struct Video {
    frames: u64,
    clicks: Vec<f64>,
}

impl Session {
    /// `area` là `None` khi chỉ ghi âm.
    pub fn start(config: &Config, area: Option<Rect>, title: &str) -> Result<Session> {
        let recorder = &config.recorder;
        let ffmpeg = fc_engine::ffmpeg::locate().context("ffmpeg.exe was not found")?;
        let marker = Marker::new();
        let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let folder = sessions_folder().context("LOCALAPPDATA is not defined")?.join(started.to_string());
        std::fs::create_dir_all(&folder)?;

        // Kích thước chẵn, bắt buộc với yuv420p.
        let area = area.map(|r| Rect::new(r.left, r.top, r.width() / 2 * 2, r.height() / 2 * 2));
        if area.is_some_and(|r| r.width() < 16 || r.height() < 16) {
            bail!(tr("The area is too small to record.", "Vùng quay quá nhỏ."));
        }
        let extension = if area.is_some() { "mp4" } else { "mp3" };
        let output = output::automatic_path(&config.video_folder(), "(f) (d:yyyy-MM-dd HH.mm.ss)", if title.is_empty() { "Recording" } else { title }, extension);
        let info = Info { output, video: area.is_some(), speaker_volume: recorder.speaker_volume, microphone_volume: recorder.microphone_volume };
        std::fs::write(folder.join("info.json"), serde_json::to_vec(&info)?)?;

        let clock = Arc::new(Clock::new());
        let stop = Arc::new(AtomicBool::new(false));
        let zoom = Arc::new(AtomicBool::new(false));
        let mut warnings = Vec::new();
        let shared_area = Arc::new(Mutex::new(area.unwrap_or_default()));
        let (speaker_level, microphone_level) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));

        let video = match area {
            None => None,
            Some(area) => {
                let scale = screen::monitor_at(POINT { x: area.left, y: area.top }).scale;
                let webcam = if recorder.webcam && !recorder.webcam_name.is_empty() {
                    let width = (area.width() * recorder.webcam_size as i32 / 100).max(64);
                    Webcam::open(&ffmpeg, &recorder.webcam_name, width, recorder.webcam_corner).map_err(|e| warnings.push(format!("{e:#}"))).ok()
                } else {
                    None
                };
                let effects = Effects { cursor: recorder.cursor, highlight_cursor: recorder.highlight_cursor, highlight_clicks: recorder.highlight_clicks };
                let keys = keys::Keys::new(recorder.keys, vec![recorder.stop_key, recorder.pause_key, recorder.zoom_key]);
                let mut encoder = Encoder::start(&ffmpeg, recorder, area, &folder.join(VIDEO))?;
                let (clock, stop, zoom, shared) = (Arc::clone(&clock), Arc::clone(&stop), Arc::clone(&zoom), Arc::clone(&shared_area));
                let (fps, follow) = (recorder.fps.clamp(1, 60), recorder.area == RecordArea::FollowMouse);
                Some(std::thread::Builder::new().name("video".into()).spawn(move || {
                    let compositor = Compositor::new(effects, webcam, keys, scale);
                    let result = capture_frames(&mut encoder, compositor, fps, follow, &shared, &clock, &stop, &zoom);
                    let finished = encoder.finish();
                    let video = result?;
                    finished.map(|_| video)
                })?)
            }
        };

        let mut sounds = Vec::new();
        let mut sources = Vec::new();
        if recorder.speakers {
            sources.push((Source::Speakers, SPEAKERS, &speaker_level));
        }
        if recorder.microphone {
            sources.push((Source::Microphone(recorder.microphone_id.clone()), MICROPHONE, &microphone_level));
        }
        for (source, name, level) in sources {
            let (path, clock, level, stop) = (folder.join(name), Arc::clone(&clock), Arc::clone(level), Arc::clone(&stop));
            sounds.push(std::thread::Builder::new().name(name.into()).spawn(move || audio::record(source, path, clock, level, stop))?);
        }
        clock.set_paused(false);
        Ok(Session {
            folder, ffmpeg, info, clock, stop, zoom, area: shared_area, speaker_level, microphone_level, video, sounds, warnings, _marker: marker,
        })
    }

    /// Phần quay hình đã dừng vì lỗi, chẳng hạn hết ổ đĩa.
    pub fn failed(&self) -> bool {
        self.video.as_ref().is_some_and(|v| v.is_finished()) || (self.video.is_none() && self.sounds.iter().all(|s| s.is_finished()))
    }

    /// Dừng mọi luồng. Trả về độ dài và các lỗi gặp phải.
    fn halt(&mut self) -> (f64, Vec<String>) {
        let mut length = self.clock.position();
        self.clock.set_paused(true);
        self.stop.store(true, Ordering::SeqCst);
        let mut errors = std::mem::take(&mut self.warnings);
        for sound in self.sounds.drain(..) {
            match sound.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => errors.push(format!("{} {error:#}", tr("Sound:", "Âm thanh:"))),
                Err(_) => errors.push("audio thread stopped".into()),
            }
        }
        if let Some(video) = self.video.take() {
            match video.join() {
                Ok(Ok(video)) => {
                    if !video.clicks.is_empty() {
                        let _ = audio::write_clicks(&self.folder.join(CLICKS), &video.clicks, length);
                    }
                    if video.frames == 0 {
                        length = 0.0;
                    }
                }
                Ok(Err(error)) => errors.push(format!("{error:#}")),
                Err(_) => errors.push("video thread stopped".into()),
            }
        }
        (length, errors)
    }

    /// Dừng và ghép thành file. Trả về cả các cảnh báo.
    pub fn finish(mut self, click_sound: bool) -> Result<(PathBuf, Vec<String>)> {
        let (length, errors) = self.halt();
        if !click_sound {
            let _ = std::fs::remove_file(self.folder.join(CLICKS));
        }
        assemble(&self.ffmpeg, &self.folder, &self.info, Some(length)).map(|path| (path, errors.clone())).map_err(|error| {
            if errors.is_empty() { error } else { error.context(errors.join("\n")) }
        })
    }

    /// Dừng và bỏ bản quay.
    pub fn cancel(mut self) {
        self.halt();
        discard(&self.folder);
    }
}

struct Encoder {
    child: Child,
    sender: Option<mpsc::SyncSender<(Vec<u8>, u64)>>,
    recycled: mpsc::Receiver<Vec<u8>>,
    writer: Option<JoinHandle<std::io::Result<()>>>,
    log: Option<JoinHandle<String>>,
}

impl Encoder {
    fn start(ffmpeg: &Path, recorder: &Recorder, area: Rect, path: &Path) -> Result<Encoder> {
        let fps = recorder.fps.clamp(1, 60).to_string();
        let encoder = pick_encoder(ffmpeg, recorder.hardware);
        let mut command = ffmpeg_command(ffmpeg);
        command
            .args(["-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "bgr0", "-s", &format!("{}x{}", area.width(), area.height()), "-r", &fps, "-i", "-"])
            .args(["-vf", "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p", "-c:v", encoder])
            .args(quality_arguments(encoder, recorder.quality))
            .args(["-g", &(recorder.fps.clamp(1, 60) * 2).to_string(), "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"])
            // Ghi đều ra đĩa để còn cứu được nếu mất điện.
            .args(["-flush_packets", "1", "-cluster_time_limit", "1000"])
            .arg(path)
            .stdin(Stdio::piped());
        // Không gắn vào job tự huỷ: nếu ứng dụng bị tắt ngang, ffmpeg thấy hết dữ liệu và tự đóng file cho trọn vẹn.
        let mut child = command.spawn().context("cannot start ffmpeg")?;
        let mut stdin = child.stdin.take().context("no input pipe")?;
        let mut stderr = child.stderr.take().context("no error pipe")?;
        let (sender, receiver) = mpsc::sync_channel::<(Vec<u8>, u64)>(3);
        let (give_back, recycled) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            for (frame, repeat) in receiver {
                for _ in 0..repeat {
                    stdin.write_all(&frame)?;
                }
                let _ = give_back.send(frame);
            }
            Ok(())
        });
        let log = std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = stderr.read_to_end(&mut text);
            String::from_utf8_lossy(&text).trim().to_owned()
        });
        Ok(Encoder { child, sender: Some(sender), recycled, writer: Some(writer), log: Some(log) })
    }

    fn buffer(&self, size: usize) -> Vec<u8> {
        self.recycled.try_recv().unwrap_or_else(|_| vec![0; size])
    }

    fn send(&self, frame: Vec<u8>, repeat: u64) -> Result<()> {
        self.sender.as_ref().context("already finished")?.send((frame, repeat)).map_err(|_| anyhow::anyhow!("the video encoder stopped"))
    }

    fn finish(&mut self) -> Result<()> {
        self.sender = None;
        let written = self.writer.take().map(|w| w.join());
        let status = self.child.wait()?;
        let log = self.log.take().and_then(|l| l.join().ok()).unwrap_or_default();
        if !status.success() || !matches!(written, Some(Ok(Ok(())))) {
            bail!("ffmpeg: {}", log.lines().last().unwrap_or("the video encoder stopped"));
        }
        Ok(())
    }
}

/// Dời khung theo con trỏ, chỉ khi con trỏ ra gần mép khung.
fn follow_mouse(area: Rect, mouse: POINT, bounds: &Rect) -> Rect {
    let (mx, my) = (area.width() / 5, area.height() / 5);
    let push = |mouse: i32, low: i32, high: i32| if mouse < low { mouse - low } else { (mouse - high).max(0) };
    let dx = push(mouse.x, area.left + mx, area.right - mx);
    let dy = push(mouse.y, area.top + my, area.bottom - my);
    // Đi một phần quãng đường mỗi khung hình cho mượt, luôn ít nhất một điểm ảnh.
    let ease = |d: i32| if d == 0 { 0 } else { (d as f32 * 0.2) as i32 + d.signum() };
    area.offset(ease(dx), ease(dy)).keep_inside(bounds)
}

#[allow(clippy::too_many_arguments)]
fn capture_frames(
    encoder: &mut Encoder,
    mut compositor: Compositor,
    fps: u32,
    follow: bool,
    shared: &Mutex<Rect>,
    clock: &Clock,
    stop: &AtomicBool,
    zoom: &AtomicBool,
) -> Result<Video> {
    let mut area = *shared.lock().unwrap_or_else(|e| e.into_inner());
    let size = (area.width() * area.height() * 4) as usize;
    let mut grabber = Grabber::open(area)?;
    let mut video = Video { frames: 0, clicks: Vec::new() };
    let fps = fps as f64;

    while !stop.load(Ordering::Relaxed) {
        let position = clock.position();
        let due = video.frames as f64 / fps;
        if clock.is_paused() || position < due {
            let wait = if clock.is_paused() { 0.02 } else { (due - position).min(0.02) };
            std::thread::sleep(Duration::from_secs_f64(wait.max(0.0005)));
            continue;
        }
        if follow {
            let mouse = screen::cursor_position();
            area = follow_mouse(area, mouse, &screen::monitor_at(mouse).rect);
            *shared.lock().unwrap_or_else(|e| e.into_inner()) = area;
        }
        let mut frame = encoder.buffer(size);
        grabber.read(area, &mut frame)?;
        if compositor.compose(&mut frame, area, position, zoom.load(Ordering::Relaxed)) {
            video.clicks.push(position);
        }
        // Máy không theo kịp thì lặp khung hình, để độ dài video luôn đúng với âm thanh.
        let wanted = (clock.position() * fps) as u64 + 1;
        let repeat = wanted.saturating_sub(video.frames).max(1);
        encoder.send(frame, repeat)?;
        video.frames += repeat;
    }
    Ok(video)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_time_is_not_counted() {
        let clock = Clock::new();
        assert!(clock.is_paused());
        clock.set_paused(false);
        std::thread::sleep(Duration::from_millis(60));
        clock.set_paused(true);
        let position = clock.position();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(clock.position(), position);
        assert!((0.05..0.12).contains(&position), "{position}");
    }

    #[test]
    fn following_stays_on_the_monitor() {
        let bounds = Rect::new(0, 0, 1920, 1080);
        let mut area = Rect::new(100, 100, 640, 480);
        assert_eq!(follow_mouse(area, POINT { x: 420, y: 340 }, &bounds), area);
        for _ in 0..200 {
            area = follow_mouse(area, POINT { x: 1919, y: 1079 }, &bounds);
        }
        assert_eq!(area, Rect::new(1280, 600, 640, 480));
    }
}
