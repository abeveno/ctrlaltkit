//! Việc chạy nền của cửa sổ cắt: đọc keyframe, dạng sóng, ảnh thu nhỏ, và các việc có thanh tiến độ.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use anyhow::Result;
use eframe::egui;
use fc_cut::export::Report;
use fc_cut::{Control, Media, Segment, run};
use image::RgbaImage;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Kết quả của một việc.
pub enum Outcome {
    /// Danh sách đoạn mới, thay hay thêm là tuỳ việc.
    Segments(Vec<Segment>),
    Files(Report),
    /// Mở file này để cắt tiếp.
    Open(PathBuf),
    /// File ảnh vừa chụp, để thêm làm ảnh bìa.
    Cover(fc_engine::platform::TemporaryFile),
    /// Phụ đề để hiện lên hình.
    Subtitles(Vec<Segment>),
    /// Ảnh đã nằm trong clipboard.
    Copied,
}

/// Một việc có thanh tiến độ; mỗi lúc chỉ chạy một việc.
pub struct Task {
    pub title: String,
    pub control: Arc<Control>,
    /// Không biết trước bao lâu, như khi tải từ mạng.
    pub endless: bool,
    pub started: std::time::Instant,
    thread: Option<std::thread::JoinHandle<Result<Outcome>>>,
}

impl Task {
    pub fn start(title: &str, context: &egui::Context, work: impl FnOnce(&Control) -> Result<Outcome> + Send + 'static) -> Task {
        let control = Arc::new(Control::default());
        let (shared, context) = (Arc::clone(&control), context.clone());
        let thread = std::thread::spawn(move || {
            let result = work(&shared);
            context.request_repaint();
            result
        });
        Task { title: title.to_owned(), control, endless: false, started: std::time::Instant::now(), thread: Some(thread) }
    }

    pub fn finished(&mut self) -> Option<Result<Outcome>> {
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        Some(self.thread.take()?.join().unwrap_or_else(|_| Err(anyhow::anyhow!("the task stopped"))))
    }

    /// Huỷ và chờ ffmpeg dọn file dở dang.
    pub fn stop(mut self) {
        self.control.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Đỉnh âm thanh, `RATE` giá trị mỗi giây.
pub const RATE: usize = 100;

#[derive(Default)]
struct Found {
    keyframes: Vec<f64>,
    keyframes_done: bool,
    peaks: Vec<u8>,
}

/// Đọc keyframe và dạng sóng của file đang mở; dừng khi giá trị này mất đi.
pub struct Scan {
    control: Arc<Control>,
    /// Dạng sóng dừng riêng được, để đổi sang track tiếng khác.
    wave: Arc<Control>,
    found: Arc<Mutex<Found>>,
}

impl Scan {
    pub fn start(media: &Media, audio: Option<usize>, context: &egui::Context) -> Scan {
        let mut scan = Scan { control: Arc::default(), wave: Arc::default(), found: Arc::default() };
        let (control, found, copy, waker) = (Arc::clone(&scan.control), Arc::clone(&scan.found), media.clone(), context.clone());
        std::thread::spawn(move || {
            let result = copy.scan_keyframes(&control, |times| {
                lock(&found).keyframes.extend_from_slice(times);
                waker.request_repaint();
            });
            let mut found = lock(&found);
            found.keyframes.sort_by(f64::total_cmp);
            found.keyframes_done = result.is_ok();
            waker.request_repaint();
        });
        if let Some(audio) = audio {
            scan.listen(media, audio, context);
        }
        scan
    }

    /// Vẽ lại dạng sóng theo track tiếng này.
    pub fn listen(&mut self, media: &Media, audio: usize, context: &egui::Context) {
        self.wave.cancel();
        self.wave = Arc::default();
        lock(&self.found).peaks.clear();
        let (control, found, media, context) = (Arc::clone(&self.wave), Arc::clone(&self.found), media.clone(), context.clone());
        std::thread::spawn(move || {
            const SAMPLES: usize = 8000;
            let Ok(ffmpeg) = run::ffmpeg() else { return };
            let mut command = run::command(&ffmpeg);
            command.args(["-loglevel", "error"]);
            run::open_at(&mut command, &media, 0.0, 0.0);
            let filter = format!("aresample={SAMPLES}:async=1:first_pts=0");
            command.args(["-map", &format!("0:{audio}"), "-af", &filter, "-ac", "1", "-f", "s16le"]);
            let (mut rest, mut peak, mut count) = (Vec::new(), 0u16, 0);
            let mut last = std::time::Instant::now();
            let _ = run::pipe(&mut command, 1 << 16, |bytes| {
                rest.extend_from_slice(bytes);
                let whole = rest.len() / 2 * 2;
                let mut peaks = Vec::new();
                for sample in rest[..whole].chunks_exact(2) {
                    peak = peak.max(i16::from_le_bytes([sample[0], sample[1]]).unsigned_abs());
                    count += 1;
                    if count == SAMPLES / RATE {
                        peaks.push((peak >> 7).min(255) as u8);
                        (peak, count) = (0, 0);
                    }
                }
                rest.drain(..whole);
                let mut found = lock(&found);
                if control.is_canceled() {
                    return false;
                }
                found.peaks.extend(peaks);
                drop(found);
                if last.elapsed().as_millis() > 200 {
                    context.request_repaint();
                    last = std::time::Instant::now();
                }
                true
            });
            context.request_repaint();
        });
    }

    /// Chép keyframe mới tìm được sang tài liệu.
    pub fn collect(&self, keyframes: &mut Vec<f64>, done: &mut bool) {
        let found = lock(&self.found);
        if found.keyframes.len() != keyframes.len() || found.keyframes_done != *done {
            keyframes.clone_from(&found.keyframes);
            *done = found.keyframes_done;
        }
    }

    /// Đỉnh lớn nhất (0 tới 1) của từng cột trong khoảng `from..to`; `None` khi chưa có gì.
    pub fn columns(&self, from: f64, to: f64, count: usize) -> Option<Vec<f32>> {
        let found = lock(&self.found);
        if found.peaks.is_empty() || count == 0 {
            return None;
        }
        let step = (to - from) * RATE as f64 / count as f64;
        let start = from * RATE as f64;
        Some(
            (0..count)
                .map(|i| {
                    let a = (start + i as f64 * step).max(0.0) as usize;
                    let b = ((start + (i + 1) as f64 * step).ceil() as usize).max(a + 1);
                    let peaks = found.peaks.get(a..b.min(found.peaks.len())).unwrap_or_default();
                    peaks.iter().copied().max().unwrap_or(0) as f32 / 255.0
                })
                .collect(),
        )
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.control.cancel();
        self.wave.cancel();
    }
}

struct Queue {
    /// Thời điểm cần ảnh, tính bằng mili giây; cái cần nhất ở cuối.
    wanted: Mutex<Vec<i64>>,
    ready: Mutex<Vec<(i64, RgbaImage)>>,
    changed: Condvar,
    stop: AtomicBool,
}

/// Ảnh thu nhỏ trên thanh thời gian, lấy từ keyframe gần nhất cho nhanh.
pub struct Thumbnails {
    queue: Arc<Queue>,
    known: HashMap<i64, egui::TextureHandle>,
    asked: HashSet<i64>,
    pub size: egui::Vec2,
}

impl Thumbnails {
    pub const HEIGHT: f32 = 48.0;

    pub fn start(media: &Media, context: &egui::Context) -> Option<Thumbnails> {
        let (w, h) = media.video()?.display_size();
        let height = Self::HEIGHT as u32;
        let width = ((w as f32 / h.max(1) as f32 * Self::HEIGHT) as u32).clamp(16, 200) / 2 * 2;
        let video = media.video()?.index;
        let queue = Arc::new(Queue { wanted: Mutex::default(), ready: Mutex::default(), changed: Condvar::new(), stop: AtomicBool::new(false) });
        // Hai luồng là đủ kịp mà không giành máy với phần phát hình.
        for _ in 0..2 {
            let (queue, media, context) = (Arc::clone(&queue), media.clone(), context.clone());
            std::thread::spawn(move || {
                loop {
                    let mut wanted = lock(&queue.wanted);
                    while wanted.is_empty() && !queue.stop.load(Ordering::SeqCst) {
                        wanted = queue.changed.wait(wanted).unwrap_or_else(|e| e.into_inner());
                    }
                    if queue.stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let Some(ms) = wanted.pop() else { continue };
                    drop(wanted);
                    let Ok(ffmpeg) = run::ffmpeg() else { return };
                    let mut command = run::command(&ffmpeg);
                    command.args(["-loglevel", "error", "-skip_frame", "nokey"]);
                    let time = ms as f64 / 1000.0;
                    run::open_at(&mut command, &media, time, time);
                    let filter = format!("scale={width}:{height}:flags=fast_bilinear,setsar=1");
                    command.args(["-map", &format!("0:{video}"), "-frames:v", "1", "-vf", &filter, "-f", "rawvideo", "-pix_fmt", "rgba"]);
                    let mut data = Vec::new();
                    let _ = run::pipe(&mut command, 1 << 15, |bytes| {
                        data.extend_from_slice(bytes);
                        true
                    });
                    if let Some(image) = RgbaImage::from_raw(width, height, data) {
                        lock(&queue.ready).push((ms, image));
                        context.request_repaint();
                    }
                }
            });
        }
        Some(Thumbnails { queue, known: HashMap::new(), asked: HashSet::new(), size: egui::vec2(width as f32, height as f32) })
    }

    /// Ảnh cho các thời điểm đang thấy; ảnh chưa có sẽ được lấy dần.
    pub fn show(&mut self, context: &egui::Context, times: &[i64]) -> Vec<Option<egui::TextureId>> {
        for (ms, image) in lock(&self.queue.ready).drain(..) {
            let size = [image.width() as usize, image.height() as usize];
            let picture = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
            self.known.insert(ms, context.load_texture("thumbnail", picture, egui::TextureOptions::LINEAR));
        }
        if self.known.len() > 600 {
            self.known.retain(|ms, _| times.contains(ms));
            self.asked.retain(|ms| times.contains(ms));
        }
        let missing: Vec<i64> = times.iter().rev().copied().filter(|t| !self.asked.contains(t)).collect();
        if !missing.is_empty() {
            let mut wanted = lock(&self.queue.wanted);
            // Chỗ đã cuộn qua không cần nữa.
            wanted.retain(|ms| times.contains(ms) || !self.asked.remove(ms));
            self.asked.extend(&missing);
            wanted.extend(missing);
            self.queue.changed.notify_all();
        }
        times.iter().map(|t| self.known.get(t).map(|t| t.id())).collect()
    }
}

impl Drop for Thumbnails {
    fn drop(&mut self) {
        self.queue.stop.store(true, Ordering::SeqCst);
        self.queue.changed.notify_all();
    }
}
