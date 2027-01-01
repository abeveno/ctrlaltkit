//! Luồng mở file cho trình xem. Tài liệu đang mở nằm hẳn ở luồng này vì nhiều thư viện đọc không cho chuyển luồng.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use eframe::egui;
use fc_cut::Media;
use fc_engine::platform::ComGuard;
use fc_view::{Content, Kind, Options, Pages};
use image::RgbaImage;

/// Cách đọc file mà người xem chọn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Auto,
    Text,
    Bytes,
}

pub type Frames = Arc<Vec<(Arc<RgbaImage>, Duration)>>;

/// Nội dung đã mở, gửi được sang luồng giao diện.
#[derive(Clone)]
pub enum Ready {
    Picture(Frames),
    Pages { names: Vec<Option<String>>, vector: bool },
    /// `None`: bản nhạc MIDI, ffmpeg không đọc được.
    Media(Option<Box<Media>>),
    Text(Arc<fc_view::Text>),
    Table(Arc<Vec<fc_tools::table::Sheet>>),
    Book(Arc<fc_book::Book>),
    Archive(Arc<fc_tools::archive::Listing>),
    Folder,
    Bytes,
}

#[derive(Clone)]
pub struct Loaded {
    pub ready: Ready,
    pub note: Option<String>,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub exif: Option<Arc<Vec<u8>>>,
}

pub enum Answer {
    Opened(Result<Box<Loaded>>),
    Page { index: usize, scale: f32, image: Result<Arc<RgbaImage>> },
    /// Ảnh đã thu về đúng cỡ hiện trên màn hình.
    Small { source: Arc<RgbaImage>, image: Arc<RgbaImage> },
}

struct Request {
    path: PathBuf,
    mode: Mode,
    password: String,
    /// File có lẽ sẽ xem tiếp theo; đọc sẵn khi rảnh.
    next: Option<PathBuf>,
}

#[derive(Default)]
struct Wanted {
    open: Option<Request>,
    page: Option<(usize, f32)>,
    small: Option<(Arc<RgbaImage>, [u32; 2])>,
    quit: bool,
}

#[derive(Default)]
struct Shared {
    wanted: Mutex<Wanted>,
    changed: Condvar,
    /// Tăng mỗi lần đổi file; việc đang làm cho file cũ tự dừng.
    generation: AtomicU64,
}

impl Shared {
    fn change(&self, edit: impl FnOnce(&mut Wanted)) {
        edit(&mut self.wanted.lock().unwrap_or_else(|e| e.into_inner()));
        self.changed.notify_one();
    }
}

pub struct Loader {
    shared: Arc<Shared>,
    answers: Receiver<(u64, Answer)>,
}

impl Loader {
    pub fn new(context: &egui::Context) -> Loader {
        let shared = Arc::new(Shared::default());
        let (sender, answers) = channel();
        let (worker, context) = (Arc::clone(&shared), context.clone());
        std::thread::spawn(move || Worker { shared: worker, sender, context, pages: None, kept: VecDeque::new() }.run());
        Loader { shared, answers }
    }

    pub fn open(&self, path: &Path, mode: Mode, password: &str, next: Option<PathBuf>) {
        let request = Request { path: path.to_owned(), mode, password: password.to_owned(), next };
        self.shared.change(|w| {
            // Trong lúc giữ khoá, để việc của file cũ không bao giờ mang số của file mới.
            self.shared.generation.fetch_add(1, Ordering::SeqCst);
            *w = Wanted { open: Some(request), quit: w.quit, ..Default::default() };
        });
    }

    pub fn page(&self, index: usize, scale: f32) {
        self.shared.change(|w| w.page = Some((index, scale)));
    }

    pub fn small(&self, source: &Arc<RgbaImage>, size: [u32; 2]) {
        self.shared.change(|w| w.small = Some((Arc::clone(source), size)));
    }

    /// Câu trả lời mới, bỏ qua những gì thuộc về file đã rời đi.
    pub fn answer(&self) -> Option<Answer> {
        let current = self.shared.generation.load(Ordering::SeqCst);
        self.answers.try_iter().find(|(generation, _)| *generation == current).map(|(_, answer)| answer)
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        self.shared.change(|w| w.quit = true);
    }
}

/// Ảnh vừa xem và ảnh đọc sẵn, để lật qua lại không phải chờ.
struct Kept {
    path: PathBuf,
    loaded: Loaded,
}

const KEPT: usize = 3;
const KEPT_BYTES: usize = 600 << 20;

struct Worker {
    shared: Arc<Shared>,
    sender: Sender<(u64, Answer)>,
    context: egui::Context,
    pages: Option<Box<dyn Pages>>,
    kept: VecDeque<Kept>,
}

fn weight(ready: &Ready) -> usize {
    if let Ready::Picture(frames) = ready { frames.iter().map(|(i, _)| i.as_raw().len()).sum() } else { usize::MAX }
}

impl Worker {
    fn run(mut self) {
        let _com = ComGuard::multithreaded();
        loop {
            let (generation, wanted) = {
                let mut wanted = self.shared.wanted.lock().unwrap_or_else(|e| e.into_inner());
                while !wanted.quit && wanted.open.is_none() && wanted.page.is_none() && wanted.small.is_none() {
                    wanted = self.shared.changed.wait(wanted).unwrap_or_else(|e| e.into_inner());
                }
                if wanted.quit {
                    return;
                }
                (self.shared.generation.load(Ordering::SeqCst), std::mem::take(&mut *wanted))
            };
            if let Some(request) = wanted.open {
                self.pages = None;
                let loaded = self.open(&request, generation);
                let good = loaded.is_ok();
                self.send(generation, Answer::Opened(loaded.map(Box::new)));
                if let Some(next) = request.next.filter(|_| good) {
                    self.read_ahead(&next, generation);
                }
            }
            if let (Some((index, scale)), Some(pages)) = (wanted.page, &mut self.pages) {
                let image = fc_view::render(pages.as_mut(), index, scale).map(Arc::new);
                self.send(generation, Answer::Page { index, scale, image });
            }
            if let Some((source, [width, height])) = wanted.small {
                let image = Arc::new(fc_capture::effects::resize(&source, width, height));
                self.send(generation, Answer::Small { source, image });
            }
        }
    }

    fn send(&self, generation: u64, answer: Answer) {
        let _ = self.sender.send((generation, answer));
        self.context.request_repaint();
    }

    fn open(&mut self, request: &Request, generation: u64) -> Result<Loaded> {
        let metadata = std::fs::metadata(&request.path)?;
        let (size, modified) = (metadata.len(), metadata.modified().ok());
        if request.mode == Mode::Auto {
            if let Some(kept) = self.kept.iter().find(|k| k.path == request.path && k.loaded.size == size && k.loaded.modified == modified) {
                return Ok(kept.loaded.clone());
            }
        }
        let shared = Arc::clone(&self.shared);
        let canceled = move || shared.generation.load(Ordering::SeqCst) != generation;
        let ffmpeg = fc_cut::run::ffmpeg().ok();
        let options = Options { ffmpeg: ffmpeg.as_deref(), canceled: &canceled };
        let opened = match request.mode {
            Mode::Auto if !request.password.is_empty() => Content::Archive(fc_tools::archive::list(&request.path, &request.password)?).into(),
            Mode::Auto => fc_view::open(&request.path, &options)?,
            Mode::Text => fc_view::open_text(&request.path)?,
            Mode::Bytes => Content::Bytes.into(),
        };
        let mut exif = None;
        let ready = match opened.content {
            Content::Picture(picture) => {
                exif = picture.exif;
                Ready::Picture(Arc::new(picture.frames.into_iter().map(|f| (Arc::new(f.image), f.delay)).collect()))
            }
            Content::Pages(pages) => {
                let ready = Ready::Pages { names: (0..pages.count()).map(|i| pages.name(i)).collect(), vector: pages.is_vector() };
                self.pages = Some(pages);
                ready
            }
            Content::Media => match Media::open(&request.path) {
                Ok(media) => Ready::Media(Some(Box::new(media))),
                Err(_) if super::media::is_midi(&request.path) => Ready::Media(None),
                Err(error) => return Err(error),
            },
            Content::Text(text) => Ready::Text(Arc::new(text)),
            Content::Table(sheets) => Ready::Table(Arc::new(sheets)),
            Content::Book(book) => Ready::Book(Arc::new(*book)),
            Content::Archive(listing) => Ready::Archive(Arc::new(listing)),
            Content::Folder => Ready::Folder,
            Content::Bytes => Ready::Bytes,
        };
        let loaded = Loaded { ready, note: opened.note, size, modified, exif: exif.map(Arc::new) };
        if request.mode == Mode::Auto {
            self.keep(&request.path, &loaded);
        }
        Ok(loaded)
    }

    fn keep(&mut self, path: &Path, loaded: &Loaded) {
        if weight(&loaded.ready) > KEPT_BYTES {
            return;
        }
        self.kept.retain(|k| k.path != path);
        self.kept.push_back(Kept { path: path.to_owned(), loaded: loaded.clone() });
        while self.kept.len() > KEPT || self.kept.iter().map(|k| weight(&k.loaded.ready)).sum::<usize>() > KEPT_BYTES {
            self.kept.pop_front();
        }
    }

    /// Chỉ đọc sẵn ảnh, và chỉ khi không có việc gì đang chờ.
    fn read_ahead(&mut self, next: &Path, generation: u64) {
        let idle = self.shared.wanted.lock().map(|w| w.open.is_none() && w.page.is_none()).unwrap_or(false);
        if !idle || fc_view::kind::by_name(next) != Some(Kind::Picture) || self.kept.iter().any(|k| k.path == next) {
            return;
        }
        let pages = self.pages.take();
        let request = Request { path: next.to_owned(), mode: Mode::Auto, password: String::new(), next: None };
        let _ = self.open(&request, generation);
        self.pages = pages;
    }
}
