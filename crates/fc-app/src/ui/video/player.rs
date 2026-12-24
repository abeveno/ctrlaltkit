//! Phát video để xem trước: ffmpeg giải mã, âm thanh qua waveOut.

use std::io::Read;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use fc_cut::{Media, run};
use fc_engine::platform::KillOnClose;
use image::RgbaImage;
use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE, waveOutClose, waveOutOpen, waveOutPrepareHeader,
    waveOutReset, waveOutUnprepareHeader, waveOutWrite,
};

use super::export::Info;

struct Shared {
    frame: Mutex<Option<(f64, Arc<RgbaImage>)>>,
    /// Số thứ tự lệnh mới nhất; luồng của lệnh cũ tự dừng.
    generation: AtomicU64,
    playing: AtomicBool,
}

impl Shared {
    fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    fn put(&self, generation: u64, time: f64, image: RgbaImage) {
        let mut frame = self.frame.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_current(generation) {
            *frame = Some((time, Arc::new(image)));
        }
    }
}

/// File đang phát và cách phát nó.
#[derive(Clone)]
struct Feed {
    media: Media,
    /// Cỡ hình cần lấy, có thể nhỏ hơn hình gốc.
    info: Info,
    video: Option<usize>,
    audio: Option<usize>,
}

pub struct Player {
    feed: Arc<Feed>,
    shared: Arc<Shared>,
    context: egui::Context,
    seeking: Arc<Mutex<Option<f64>>>,
    busy: Arc<AtomicBool>,
}

/// Luồng ffmpeg xuất dữ liệu thô ra ống; bị tắt khi giá trị này mất đi.
struct Pipe {
    child: Child,
    _job: Option<KillOnClose>,
}

impl Pipe {
    fn open(media: &Media, from: f64, arguments: &[&str]) -> Option<(Pipe, std::process::ChildStdout)> {
        let mut command = run::command(&run::ffmpeg().ok()?);
        command.args(["-loglevel", "error"]);
        run::decode_at(&mut command, media, from);
        let mut child = command.args(arguments).arg("-").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let job = KillOnClose::attach(&child);
        let stdout = child.stdout.take()?;
        Some((Pipe { child, _job: job }, stdout))
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn single_frame(feed: &Feed, time: f64) -> Option<RgbaImage> {
    let Some(video) = feed.video else { return Some(RgbaImage::new(1, 1)) };
    let info = feed.info;
    // Khung cuối nằm trước điểm kết thúc một chút.
    let time = time.min(info.duration - 1.0 / info.fps - 0.01).max(0.0);
    let filter = format!("{},scale={}:{},setsar=1", run::TRIM, info.width, info.height);
    let (_pipe, mut stdout) = Pipe::open(&feed.media, time, &["-map", &format!("0:{video}"), "-frames:v", "1", "-vf", &filter, "-f", "rawvideo", "-pix_fmt", "rgba"])?;
    let mut data = vec![0; (info.width * info.height * 4) as usize];
    stdout.read_exact(&mut data).ok()?;
    RgbaImage::from_raw(info.width, info.height, data)
}

impl Player {
    /// `info` cho biết cỡ hình cần lấy. File không có hình thì mỗi "khung hình" chỉ là một điểm ảnh trống.
    pub fn new(media: Media, info: Info, context: egui::Context) -> Player {
        let shared = Arc::new(Shared { frame: Mutex::new(None), generation: AtomicU64::new(0), playing: AtomicBool::new(false) });
        let video = media.video().map(|s| s.index);
        let audio = media.audio().next().map(|s| s.index);
        let player = Player { feed: Arc::new(Feed { media, info, video, audio }), shared, context, seeking: Arc::default(), busy: Arc::default() };
        player.seek(0.0);
        player
    }

    /// Chọn track tiếng để nghe, có hiệu lực từ lần phát sau.
    pub fn set_audio(&mut self, audio: Option<usize>) {
        Arc::make_mut(&mut self.feed).audio = audio;
    }

    pub fn frame(&self) -> Option<(f64, Arc<RgbaImage>)> {
        self.shared.frame.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        self.shared.playing.store(false, Ordering::SeqCst);
    }

    /// Hiện khung hình ở `time`. Kéo thanh thời gian nhanh thì chỉ khung mới nhất được giải mã.
    pub fn seek(&self, time: f64) {
        self.stop();
        *self.seeking.lock().unwrap_or_else(|e| e.into_inner()) = Some(time);
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let feed = Arc::clone(&self.feed);
        let (shared, seeking, busy, context) = (Arc::clone(&self.shared), Arc::clone(&self.seeking), Arc::clone(&self.busy), self.context.clone());
        std::thread::spawn(move || {
            loop {
                let wanted = {
                    let mut wanted = seeking.lock().unwrap_or_else(|e| e.into_inner());
                    if wanted.is_none() {
                        busy.store(false, Ordering::SeqCst);
                    }
                    wanted.take()
                };
                let Some(time) = wanted else { return };
                let generation = shared.generation.load(Ordering::SeqCst);
                if let Some(image) = single_frame(&feed, time) {
                    shared.put(generation, time, image);
                    context.request_repaint();
                }
            }
        });
    }

    /// Phát từ `from` tới `to`, nhanh gấp `speed` lần.
    pub fn play(&self, from: f64, to: f64, volume: f32, speed: f64) {
        self.stop();
        let generation = self.shared.generation.load(Ordering::SeqCst);
        self.shared.playing.store(true, Ordering::SeqCst);
        let ready = Arc::new(AtomicBool::new(false));
        let (feed, shared, context) = (Arc::clone(&self.feed), Arc::clone(&self.shared), self.context.clone());
        if feed.audio.is_some() && volume > 0.0 {
            let (feed, shared, ready) = (Arc::clone(&feed), Arc::clone(&shared), Arc::clone(&ready));
            std::thread::spawn(move || play_sound(&feed, from, to, volume, speed, &|| shared.is_current(generation), &ready));
        }
        std::thread::spawn(move || {
            let length = (to - from).max(0.0) / speed;
            match feed.video {
                Some(video) => play_pictures(&feed, video, from, length, speed, &shared, generation, &ready, &context),
                None => {
                    ready.store(true, Ordering::SeqCst);
                    let start = Instant::now();
                    while shared.is_current(generation) && start.elapsed().as_secs_f64() < length {
                        shared.put(generation, from + start.elapsed().as_secs_f64() * speed, RgbaImage::new(1, 1));
                        context.request_repaint();
                        std::thread::sleep(Duration::from_millis(25));
                    }
                }
            }
            if shared.is_current(generation) {
                shared.playing.store(false, Ordering::SeqCst);
                context.request_repaint();
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn play_pictures(feed: &Feed, video: usize, from: f64, length: f64, speed: f64, shared: &Shared, generation: u64, ready: &AtomicBool, context: &egui::Context) {
    let info = feed.info;
    let fps = info.fps.min(30.0);
    let filter = format!("{},setpts=PTS/{speed},fps={fps},scale={}:{},setsar=1", run::TRIM, info.width, info.height);
    let arguments = ["-map", &format!("0:{video}"), "-t", &format!("{length:.4}"), "-vf", &filter, "-f", "rawvideo", "-pix_fmt", "rgba"];
    let Some((_pipe, mut stdout)) = Pipe::open(&feed.media, from, &arguments) else { return };
    let mut start = None;
    for index in 0.. {
        let mut data = vec![0; (info.width * info.height * 4) as usize];
        if !shared.is_current(generation) || stdout.read_exact(&mut data).is_err() {
            break;
        }
        ready.store(true, Ordering::SeqCst);
        let start = *start.get_or_insert_with(Instant::now);
        let due = Duration::from_secs_f64(index as f64 / fps);
        let late = start.elapsed().saturating_sub(due);
        // Máy không kịp thì bỏ khung hình, để hình luôn khớp tiếng.
        if late > Duration::from_millis(80) {
            continue;
        }
        std::thread::sleep(due.saturating_sub(start.elapsed()));
        if let Some(image) = RgbaImage::from_raw(info.width, info.height, data) {
            shared.put(generation, from + index as f64 / fps * speed, image);
            context.request_repaint();
        }
    }
}

/// Đổi tốc độ mà giữ cao độ; mỗi bộ lọc của ffmpeg chỉ đổi được từ một nửa tới gấp đôi.
pub fn tempo(mut speed: f64) -> String {
    let mut filter = String::new();
    while speed > 2.0 {
        filter += ",atempo=2";
        speed /= 2.0;
    }
    while speed < 0.5 {
        filter += ",atempo=0.5";
        speed /= 0.5;
    }
    if (speed - 1.0).abs() > 1e-4 { filter + &format!(",atempo={speed:.4}") } else { filter }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Loa đổi cờ này từ luồng khác, nên phải đọc lại từ bộ nhớ mỗi lần.
fn is_done(header: &WAVEHDR) -> bool {
    unsafe { std::ptr::read_volatile(header) }.dwFlags & WHDR_DONE != 0
}

fn play_sound(feed: &Feed, from: f64, to: f64, volume: f32, speed: f64, current: &dyn Fn() -> bool, ready: &AtomicBool) {
    let Some(audio) = feed.audio else { return };
    let length = format!("{:.4}", (to - from).max(0.0) / speed);
    let filter = format!("a{},volume={volume:.3}{}", run::TRIM, tempo(speed));
    let arguments = ["-map", &format!("0:{audio}"), "-t", &length, "-af", &filter, "-f", "s16le", "-ar", "48000", "-ac", "2"];
    let Some((_pipe, mut stdout)) = Pipe::open(&feed.media, from, &arguments) else { return };
    const BLOCK: usize = 48_000 * 4 / 20;
    let format = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: 48_000, nAvgBytesPerSec: 192_000, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
    unsafe {
        let mut device = HWAVEOUT::default();
        if waveOutOpen(Some(&mut device), WAVE_MAPPER, &format, None, None, CALLBACK_NULL) != 0 {
            return;
        }
        // Bộ đệm và phần đầu của nó phải nằm yên một chỗ cho tới khi loa phát xong.
        let mut blocks: Vec<(Box<WAVEHDR>, Vec<u8>)> = (0..6).map(|_| (Box::default(), vec![0u8; BLOCK])).collect();
        for (header, data) in &mut blocks {
            **header = WAVEHDR { lpData: windows::core::PSTR(data.as_mut_ptr()), dwBufferLength: BLOCK as u32, ..Default::default() };
            waveOutPrepareHeader(device, &mut **header, size_of::<WAVEHDR>() as u32);
            header.dwFlags |= WHDR_DONE;
        }
        'playing: loop {
            for (header, data) in &mut blocks {
                while !is_done(header) || !ready.load(Ordering::SeqCst) {
                    if !current() {
                        break 'playing;
                    }
                    std::thread::sleep(Duration::from_millis(4));
                }
                let mut filled = 0;
                while filled < BLOCK {
                    match stdout.read(&mut data[filled..]) {
                        Ok(count) if count > 0 => filled += count,
                        _ => break,
                    }
                }
                if filled == 0 || !current() {
                    break 'playing;
                }
                header.dwBufferLength = filled as u32;
                header.dwFlags &= !WHDR_DONE;
                waveOutWrite(device, &mut **header, size_of::<WAVEHDR>() as u32);
            }
        }
        while current() && blocks.iter().any(|(h, _)| !is_done(h)) {
            std::thread::sleep(Duration::from_millis(5));
        }
        waveOutReset(device);
        for (header, _) in &mut blocks {
            waveOutUnprepareHeader(device, &mut **header, size_of::<WAVEHDR>() as u32);
        }
        waveOutClose(device);
    }
}
