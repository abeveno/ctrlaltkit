//! Khung xem một file, dùng trong cửa sổ trình xem và khung xem nhanh của trình quản lý file.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui::{self, Key, RichText, Sense, vec2};
use fc_capture::{effects, tr};
use fc_tools::archive::{self, Listing};
use fc_tools::output::readable_size;
use image::RgbaImage;

use super::Preferences;
use super::book::BookView;
use super::bytes::BytesView;
use super::canvas::{Canvas, Outcome};
use super::loader::{Answer, Frames, Loaded, Loader, Mode, Ready};
use super::media::MediaView;
use super::table::TableView;
use super::text::TextView;
use crate::ui::editor::canvas::Icons;
use crate::ui::tools::{finished, work};
use crate::ui::{FAILURE, file_name, fonts};

/// Trang được vẽ lại khi lệch quá mức này so với mức thu phóng.
const DRIFT: f32 = 0.02;

pub enum Body {
    Empty,
    Failed(String),
    Picture(Animation),
    Pages(Paper),
    Media(Box<MediaView>),
    Text(Box<TextView>),
    Table(Box<TableView>),
    Book(Box<BookView>),
    Archive(Box<ArchiveView>),
    Folder,
    Bytes(Box<BytesView>),
}

pub struct Animation {
    pub frames: Frames,
    pub index: usize,
    pub playing: bool,
    since: Instant,
    /// Ảnh đã chỉnh màu hoặc cắt, chưa lưu.
    pub edited: Option<Arc<RgbaImage>>,
}

pub struct Paper {
    pub names: Vec<Option<String>>,
    pub index: usize,
    vector: bool,
    /// Trang đang hiện: ảnh, mức thu phóng lúc vẽ, và cỡ ở mức 100%.
    shown: Option<(usize, Arc<RgbaImage>, f32, egui::Vec2)>,
    asked: Option<(usize, f32)>,
    settled: (f32, Instant),
    error: Option<String>,
    /// Vừa lật ngược: trang mới hiện từ cuối.
    backwards: bool,
}

/// Điều khung xem nhờ cửa sổ làm.
pub enum Event {
    /// Sang file trước hoặc sau.
    Step(i32),
    DoubleClick,
    Open(PathBuf),
}

pub struct View {
    loader: Loader,
    pub path: Option<PathBuf>,
    pub mode: Mode,
    pub canvas: Canvas,
    pub body: Body,
    pub loaded: Option<Loaded>,
    pending: Option<Instant>,
    /// Điểm ảnh đang chỉ vào và màu của nó.
    pub pointer: Option<(u32, u32, [u8; 4])>,
    password: String,
}

impl Paper {
    fn new(names: Vec<Option<String>>, vector: bool) -> Paper {
        Paper { names, vector, index: 0, shown: None, asked: None, settled: (0.0, Instant::now()), error: None, backwards: false }
    }

    pub fn turn(&mut self, by: isize) -> bool {
        let next = self.index.checked_add_signed(by).filter(|n| *n < self.names.len());
        next.is_some_and(|n| {
            self.go(n);
            self.backwards = by < 0;
            true
        })
    }

    pub fn go(&mut self, index: usize) {
        self.index = index.min(self.names.len().saturating_sub(1));
        self.error = None;
        self.backwards = false;
    }

    /// Xin trang đang cần, ở mức thu phóng đang dùng.
    fn ask(&mut self, context: &egui::Context, loader: &Loader, zoom: f32) {
        let fresh = self.shown.as_ref().is_none_or(|(index, ..)| *index != self.index);
        let units = self.shown.as_ref().map_or(1800.0, |(_, _, _, units)| units.x.max(units.y));
        // Mức quá nhỏ hoặc quá lớn thì phóng từ ảnh đã có.
        let scale = if self.vector && zoom > 0.0 { zoom.clamp(0.15, (10_000.0 / units).max(0.2)) } else { 1.0 };
        if fresh {
            let scale = if self.shown.is_none() { 1.0 } else { scale };
            if self.asked.is_none_or(|(index, _)| index != self.index) {
                self.asked = Some((self.index, scale));
                loader.page(self.index, scale);
            }
            return;
        }
        let drawn = self.shown.as_ref().map_or(1.0, |(_, _, scale, _)| *scale);
        if (scale / drawn - 1.0).abs() <= DRIFT || self.asked == Some((self.index, scale)) {
            return;
        }
        if self.settled.0 != scale {
            self.settled = (scale, Instant::now());
        }
        const QUIET: Duration = Duration::from_millis(80);
        if self.settled.1.elapsed() < QUIET {
            context.request_repaint_after(QUIET);
            return;
        }
        self.asked = Some((self.index, scale));
        loader.page(self.index, scale);
    }
}

impl View {
    pub fn new(context: &egui::Context) -> View {
        View { loader: Loader::new(context), path: None, mode: Mode::Auto, canvas: Canvas::default(), body: Body::Empty, loaded: None, pending: None, pointer: None, password: String::new() }
    }

    /// Nội dung cũ vẫn hiện cho tới khi file mới sẵn sàng, để không bị nháy.
    pub fn open(&mut self, path: &Path, mode: Mode, next: Option<PathBuf>) {
        if self.path.as_deref() != Some(path) {
            self.password.clear();
        }
        if let Body::Media(media) = &mut self.body {
            media.stop();
        }
        self.loader.open(path, mode, &self.password, next);
        self.path = Some(path.to_owned());
        self.mode = mode;
        self.pending = Some(Instant::now());
    }

    pub fn close(&mut self) {
        (self.body, self.path, self.loaded, self.pending) = (Body::Empty, None, None, None);
    }

    fn receive(&mut self, context: &egui::Context, fonts: &mut fonts::Fonts, preferences: &Preferences) {
        while let Some(answer) = self.loader.answer() {
            match answer {
                Answer::Opened(loaded) => {
                    self.pending = None;
                    self.canvas.reset();
                    self.pointer = None;
                    self.set(context, fonts, loaded, preferences);
                }
                Answer::Page { index, scale, image } => {
                    let Body::Pages(paper) = &mut self.body else { continue };
                    match image {
                        Ok(image) if index == paper.index => {
                            let fresh = paper.shown.as_ref().is_none_or(|(i, ..)| *i != index);
                            let units = match &paper.shown {
                                Some((_, _, _, units)) if !fresh => *units,
                                _ => vec2(image.width() as f32, image.height() as f32) / scale,
                            };
                            paper.shown = Some((index, image, scale, units));
                            if fresh {
                                self.canvas.go_to_edge(paper.backwards);
                                self.canvas.selection = None;
                            }
                        }
                        Ok(_) => {}
                        Err(error) => paper.error = Some(format!("{error:#}")),
                    }
                }
                Answer::Small { source, image } => self.canvas.set_small(context, &source, &image),
            }
        }
    }

    fn set(&mut self, context: &egui::Context, fonts: &mut fonts::Fonts, loaded: Result<Box<Loaded>>, preferences: &Preferences) {
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                self.loaded = None;
                self.body = Body::Failed(format!("{error:#}"));
                return;
            }
        };
        let path = self.path.clone().unwrap_or_default();
        self.body = match &loaded.ready {
            Ready::Picture(frames) => Body::Picture(Animation { frames: Arc::clone(frames), index: 0, playing: frames.len() > 1, since: Instant::now(), edited: None }),
            Ready::Pages { names, vector } => Body::Pages(Paper::new(names.clone(), *vector)),
            Ready::Media(media) => {
                let view = match media {
                    Some(media) => Ok(MediaView::new((**media).clone(), context)),
                    None => MediaView::midi(&path),
                };
                match view {
                    Ok(mut media) => {
                        if preferences.autoplay {
                            media.play(preferences.volume);
                        }
                        Body::Media(Box::new(media))
                    }
                    Err(error) => Body::Failed(format!("{error:#}")),
                }
            }
            Ready::Text(text) => {
                let view = TextView::new(Arc::clone(text));
                fonts.ensure(context, std::iter::once(view.sample()));
                Body::Text(Box::new(view))
            }
            Ready::Table(sheets) => {
                let view = TableView::new(Arc::clone(sheets));
                fonts.ensure(context, std::iter::once(view.sample()));
                Body::Table(Box::new(view))
            }
            Ready::Book(book) => {
                let view = BookView::new(Arc::clone(book));
                fonts.ensure(context, std::iter::once(view.sample()));
                Body::Book(Box::new(view))
            }
            Ready::Archive(listing) => {
                fonts.ensure(context, listing.items.iter().take(5000).flat_map(|i| i.path.iter().cloned()));
                Body::Archive(Box::new(ArchiveView::new(&path, Arc::clone(listing), &self.password)))
            }
            Ready::Folder => Body::Folder,
            Ready::Bytes => Body::Bytes(Box::new(BytesView::new(&path, loaded.size))),
        };
        self.loaded = Some(*loaded);
    }

    /// Ảnh đang hiện, trước khi xoay lật.
    pub fn shown(&self) -> Option<Arc<RgbaImage>> {
        match &self.body {
            Body::Picture(picture) => Some(picture.edited.clone().unwrap_or_else(|| Arc::clone(&picture.frames[picture.index].0))),
            Body::Pages(paper) => paper.shown.as_ref().map(|(_, image, ..)| Arc::clone(image)),
            Body::Media(media) => media.picture(),
            _ => None,
        }
    }

    /// Ảnh đúng như đang thấy: đã xoay lật và chỉ lấy vùng chọn.
    pub fn picture(&self, whole: bool) -> Option<RgbaImage> {
        let image = self.canvas.turn.apply(&*self.shown()?);
        let Some(selection) = self.canvas.selection.filter(|_| !whole) else { return Some(image) };
        // Trang vector có thể được vẽ ở mức khác 100%, nên vùng chọn phải đổi theo.
        let scale = match &self.body {
            Body::Pages(paper) => paper.shown.as_ref().map_or(1.0, |(_, image, _, units)| image.width() as f32 / units.x),
            Body::Media(_) => self.media_scale(),
            _ => 1.0,
        };
        let part = |v: f32| (v * scale).round().max(0.0) as u32;
        let (x, y) = (part(selection.left()).min(image.width() - 1), part(selection.top()).min(image.height() - 1));
        let (w, h) = (part(selection.width()).clamp(1, image.width() - x), part(selection.height()).clamp(1, image.height() - y));
        Some(effects::crop(&image, x, y, w, h))
    }

    fn media_scale(&self) -> f32 {
        let units = match &self.body {
            Body::Media(media) => media.units().x,
            _ => 0.0,
        };
        self.shown().filter(|_| units > 0.0).map_or(1.0, |i| i.width() as f32 / units)
    }

    pub fn is_editable(&self) -> bool {
        matches!(&self.body, Body::Picture(p) if p.frames.len() == 1)
    }

    pub fn is_changed(&self) -> bool {
        !self.canvas.turn.is_none() || matches!(&self.body, Body::Picture(p) if p.edited.is_some())
    }

    /// Chỉnh ảnh đứng yên; file gốc chỉ đổi khi người dùng lưu.
    pub fn edit(&mut self, change: impl FnOnce(&RgbaImage) -> RgbaImage) {
        if !self.is_editable() {
            return;
        }
        if let (Some(image), Body::Picture(picture)) = (self.shown(), &mut self.body) {
            picture.edited = Some(Arc::new(change(&image)));
        }
    }

    pub fn crop(&mut self) {
        if let (true, Some(image)) = (self.is_editable() && self.canvas.selection.is_some(), self.picture(false)) {
            if let Body::Picture(picture) = &mut self.body {
                picture.edited = Some(Arc::new(image));
            }
            self.canvas.reset();
        }
    }

    pub fn undo(&mut self) {
        if let Body::Picture(picture) = &mut self.body {
            picture.edited = None;
        }
        self.canvas.reset();
    }

    pub fn summary(&self) -> String {
        let size = |i: &RgbaImage| format!("{} × {}", i.width(), i.height());
        match &self.body {
            Body::Picture(p) if p.frames.len() > 1 => format!("{}  ·  {} {}/{}", size(&p.frames[0].0), tr("frame", "khung"), p.index + 1, p.frames.len()),
            Body::Picture(_) => self.shown().map(|i| size(&i)).unwrap_or_default(),
            Body::Pages(p) => {
                let units = p.shown.as_ref().map(|(_, _, _, u)| format!("{} × {}  ·  ", u.x.round(), u.y.round())).unwrap_or_default();
                let name = p.names.get(p.index).cloned().flatten().map(|n| format!("  ·  {n}")).unwrap_or_default();
                format!("{units}{} {}/{}{name}", tr("page", "trang"), p.index + 1, p.names.len())
            }
            Body::Media(m) => m.summary(),
            Body::Text(t) => t.summary(),
            Body::Table(t) => t.summary(),
            Body::Book(b) => b.summary(),
            Body::Archive(a) => a.summary(),
            _ => String::new(),
        }
    }

    pub fn note(&self) -> Option<&str> {
        let truncated = matches!(&self.body, Body::Text(t) if t.is_truncated());
        let truncated = truncated.then(|| tr("This file is very long; only the first part is shown.", "File này rất dài, chỉ hiện phần đầu."));
        self.loaded.as_ref()?.note.as_deref().or(truncated)
    }

    /// Nội dung dùng phím mũi tên để cuộn chứ không để sang file khác.
    pub fn scrolls(&self) -> bool {
        matches!(self.body, Body::Text(_) | Body::Table(_) | Body::Book(_) | Body::Bytes(_) | Body::Archive(_))
    }

    pub fn start_search(&mut self) {
        match &mut self.body {
            Body::Text(view) => view.search.start(),
            Body::Bytes(view) => view.search.start(),
            _ => {}
        }
    }

    /// Chép nội dung đang xem. Chữ bôi đen và ô bảng tự chép khi có phím Ctrl+C, nên `menu` mới cần tới.
    pub fn copy(&self, context: &egui::Context, menu: bool) -> Result<bool> {
        if let Some(image) = self.picture(false) {
            fc_capture::output::copy_image(&image)?;
            return Ok(true);
        }
        match &self.body {
            Body::Text(view) if menu => view.copy(context),
            Body::Table(view) if menu => context.copy_text(view.copied()),
            Body::Book(view) if menu => context.copy_text(view.text()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// `keys`: khung này có đang nhận phím không.
    pub fn show(&mut self, ui: &mut egui::Ui, icons: &mut Icons, fonts: &mut fonts::Fonts, preferences: &mut Preferences, keys: bool) -> Option<Event> {
        self.receive(ui.ctx(), fonts, preferences);
        let mut event = None;
        let mut outcome = None;
        match &mut self.body {
            Body::Empty => {
                ui.allocate_space(ui.available_size());
            }
            Body::Failed(error) => message(ui, self.path.as_deref(), error),
            Body::Picture(picture) => {
                let count = picture.frames.len();
                if picture.playing && count > 1 {
                    let delay = picture.frames[picture.index].1.max(Duration::from_millis(20));
                    if picture.since.elapsed() >= delay {
                        picture.index = (picture.index + 1) % count;
                        picture.since = Instant::now();
                    }
                    ui.ctx().request_repaint_after(picture.frames[picture.index].1.saturating_sub(picture.since.elapsed()));
                }
                let image = picture.edited.as_ref().unwrap_or(&picture.frames[picture.index].0);
                let still = !picture.playing || count == 1;
                outcome = Some((self.canvas.show(ui, image, vec2(image.width() as f32, image.height() as f32), still), Some(Arc::clone(image))));
            }
            Body::Pages(paper) => {
                if let Some(error) = &paper.error {
                    message(ui, self.path.as_deref(), error);
                } else if let Some((_, image, _, units)) = &paper.shown {
                    let (image, units) = (Arc::clone(image), *units);
                    outcome = Some((self.canvas.show(ui, &image, units, !paper.vector), None));
                } else {
                    ui.allocate_space(ui.available_size());
                }
                let zoom = outcome.as_ref().map_or(0.0, |(o, _): &(Outcome, _)| o.scale);
                if paper.error.is_none() && !paper.names.is_empty() {
                    paper.ask(ui.ctx(), &self.loader, zoom);
                }
            }
            Body::Media(media) => outcome = Some((media.show(ui, &mut self.canvas, icons, &mut preferences.volume), None)),
            Body::Text(view) => view.show(ui, preferences.wrap, preferences.text_size, keys),
            Body::Table(view) => view.show(ui, keys),
            Body::Book(view) => view.show(ui, preferences.text_size + 2.0, keys),
            Body::Bytes(view) => view.show(ui, preferences.text_size, keys),
            Body::Folder => message(ui, self.path.as_deref(), tr("This is a folder.", "Đây là một thư mục.")),
            Body::Archive(view) => match view.show(ui) {
                Some(Inside::Open(path)) => event = Some(Event::Open(path)),
                Some(Inside::Password(password)) => {
                    self.password = password;
                    if let Some(path) = self.path.clone() {
                        self.open(&path, Mode::Auto, None);
                    }
                }
                None => {}
            },
        }
        if let Some((outcome, image)) = outcome {
            self.pointer = None;
            if let (Some(size), Some(shown)) = (outcome.small, image.clone().or_else(|| self.shown())) {
                self.loader.small(&shown, size);
            }
            if let (Some((x, y)), Some(image)) = (outcome.pointer, image.filter(|_| self.canvas.turn.is_none())) {
                self.pointer = image.get_pixel_checked(x, y).map(|p| (x, y, p.0));
            }
            if outcome.double_clicked {
                event = Some(Event::DoubleClick);
            } else if outcome.step != 0 {
                let turned = if let Body::Pages(paper) = &mut self.body { paper.names.len() > 1 && (paper.turn(outcome.step as isize) || true) } else { false };
                if !turned {
                    event = Some(Event::Step(outcome.step));
                }
            }
        }
        if self.pending.is_some_and(|since| since.elapsed() > Duration::from_millis(250)) {
            let place = egui::Rect::from_min_size(ui.min_rect().right_top() + vec2(-44.0, 12.0), vec2(28.0, 28.0));
            ui.put(place, egui::Spinner::new());
        } else if self.pending.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        event
    }
}

fn message(ui: &mut egui::Ui, path: Option<&Path>, text: &str) {
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    let middle = egui::Rect::from_center_size(area.center(), vec2((area.width() - 60.0).clamp(100.0, 640.0), 160.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(middle), |ui| {
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(path.map(file_name).unwrap_or_default()).size(18.0).strong());
            ui.add_space(6.0);
            ui.colored_label(FAILURE, text);
            ui.add_space(6.0);
            ui.weak(tr("You can still look at it as text or as bytes, in the View menu.", "Vẫn xem được dưới dạng chữ hoặc từng byte, trong menu Xem."));
        });
    });
}

pub enum Inside {
    Open(PathBuf),
    Password(String),
}

/// Danh sách trong file nén. Mở một file thì giải nén riêng nó ra thư mục tạm.
pub struct ArchiveView {
    path: PathBuf,
    listing: Arc<Listing>,
    password: String,
    filter: String,
    selected: Option<usize>,
    opening: Option<JoinHandle<Result<PathBuf>>>,
    error: Option<String>,
}

/// Trên Windows và macOS thư mục tạm là của riêng từng người. Trên Linux `/tmp` là của chung, nên để trong thư mục riêng.
fn inside_root() -> PathBuf {
    let own = if cfg!(any(windows, target_os = "macos")) {
        None
    } else {
        let folder = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
        folder("XDG_CACHE_HOME").or_else(|| folder("HOME").map(|h| h.join(".cache"))).or_else(|| folder("XDG_RUNTIME_DIR"))
    };
    own.unwrap_or_else(std::env::temp_dir).join("CtrlAltKit-view")
}

/// Dọn những gì các lần trước lấy ra từ file nén hay máy chủ. Chỉ xoá thư mục đã cũ, vì cửa sổ khác có thể còn đang đọc.
pub fn clean_inside() {
    std::thread::spawn(|| clean(&inside_root(), Duration::from_secs(24 * 3600)));
}

fn clean(root: &Path, old: Duration) {
    let is_recent = |path: &Path| path.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e <= old));
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        // Lưu đè lên một file không làm đổi giờ của thư mục, nên phải xem cả file bên trong.
        let in_use = is_recent(&path) || std::fs::read_dir(&path).into_iter().flatten().flatten().any(|e| is_recent(&e.path()));
        if in_use {
            continue;
        }
        if path.is_dir() {
            if let Some(mark) = keep_inside(&path) {
                let _ = std::fs::remove_dir_all(&path);
                drop(mark);
                let _ = std::fs::remove_file(path.with_extension(KEPT));
            }
        } else if !path.with_extension("").exists() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

const KEPT: &str = "kept";

/// Giữ một thư mục tạm khỏi bị dọn cho tới khi bỏ ra hay chương trình kết thúc. `None`: nơi khác đang giữ.
pub fn keep_inside(folder: &Path) -> Option<std::fs::File> {
    let mark = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(folder.with_extension(KEPT)).ok()?;
    mark.try_lock().ok()?;
    Some(mark)
}

fn create_private(folder: &Path) -> std::io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// Tạo một thư mục tạm chưa ai dùng, chỉ người dùng này đọc được; được dọn sau một ngày.
pub fn inside_folder() -> Result<PathBuf> {
    let name = fc_engine::platform::temporary_file("");
    let folder = inside_root().join(name.file_name().unwrap_or_default());
    create_private(&folder)?;
    Ok(folder)
}

/// Lấy riêng một file trong file nén ra thư mục tạm.
pub fn extract_one(archive_path: &Path, member: &[String], password: &str) -> Result<PathBuf> {
    let folder = inside_folder()?;
    archive::unpack(archive_path, &[member.to_vec()], password, &folder, &Default::default())?;
    let path = member.iter().fold(folder, |path, part| path.join(part));
    anyhow::ensure!(path.exists(), "{}", member.join("/"));
    Ok(path)
}

impl ArchiveView {
    fn new(path: &Path, listing: Arc<Listing>, password: &str) -> ArchiveView {
        ArchiveView { path: path.to_owned(), listing, password: password.to_owned(), filter: String::new(), selected: None, opening: None, error: None }
    }

    fn summary(&self) -> String {
        let files = self.listing.items.iter().filter(|i| !i.folder);
        let size: u64 = files.clone().filter_map(|i| i.size).sum();
        format!("{} {}  ·  {}", files.count(), tr("files", "file"), readable_size(size))
    }

    fn show(&mut self, ui: &mut egui::Ui) -> Option<Inside> {
        let mut result = None;
        if let Some(opened) = finished(&mut self.opening) {
            match opened {
                Ok(path) => result = Some(Inside::Open(path)),
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("Filter by name", "Lọc theo tên")).desired_width(200.0));
            if self.listing.locked {
                ui.label(tr("Password", "Mật khẩu"));
                let edit = ui.add(egui::TextEdit::singleline(&mut self.password).password(true).desired_width(130.0));
                if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && self.listing.items.is_empty() {
                    result = Some(Inside::Password(self.password.clone()));
                }
            }
            if self.opening.is_some() {
                ui.spinner();
            }
            if let Some(error) = &self.error {
                ui.colored_label(FAILURE, error);
            }
        });
        ui.separator();
        let wanted = self.filter.to_lowercase();
        let shown: Vec<usize> = (0..self.listing.items.len()).filter(|i| wanted.is_empty() || self.listing.items[*i].path.join("/").to_lowercase().contains(&wanted)).collect();
        let mut open = None;
        egui::ScrollArea::vertical().id_salt("archive").auto_shrink(false).show_rows(ui, 24.0, shown.len(), |ui, rows| {
            for index in rows.map(|r| shown[r]) {
                let item = &self.listing.items[index];
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                let visuals = ui.visuals();
                if self.selected == Some(index) || response.hovered() {
                    let fill = if self.selected == Some(index) { visuals.selection.bg_fill.gamma_multiply(0.5) } else { visuals.widgets.hovered.weak_bg_fill };
                    ui.painter().rect_filled(rect, 3.0, fill);
                }
                let color = visuals.text_color();
                let font = egui::FontId::proportional(14.0);
                let name = format!("{} {}", if item.folder { "📁" } else { "📄" }, item.path.join("/"));
                ui.painter_at(rect.with_max_x(rect.right() - 250.0)).text(rect.left_center() + vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, name, font.clone(), color);
                if let Some(size) = item.size.filter(|_| !item.folder) {
                    ui.painter().text(rect.right_center() - vec2(150.0, 0.0), egui::Align2::RIGHT_CENTER, readable_size(size), font.clone(), color);
                }
                if let Some(time) = item.modified {
                    ui.painter().text(rect.right_center() - vec2(10.0, 0.0), egui::Align2::RIGHT_CENTER, date(time), font, visuals.weak_text_color());
                }
                if response.clicked() {
                    self.selected = Some(index);
                }
                if response.double_clicked() && !item.folder {
                    open = Some(index);
                }
            }
        });
        if let Some(index) = open.filter(|_| self.opening.is_none()) {
            let (path, member, password) = (self.path.clone(), self.listing.items[index].path.clone(), self.password.clone());
            self.error = None;
            self.opening = Some(work(ui.ctx(), move || extract_one(&path, &member, &password)));
        }
        result
    }
}

pub fn date(time: std::time::SystemTime) -> String {
    let [year, month, day, hour, minute] = fc_tools::system::local_time(time);
    format!("{day:02}/{month:02}/{year} {hour:02}:{minute:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_copies_are_cleaned_but_not_those_in_use() {
        let root = std::env::temp_dir().join(format!("ctrlaltkit-clean-{}", std::process::id()));
        let day = Duration::from_secs(24 * 3600);
        for name in ["saved", "edited", "left"] {
            create_private(&root.join(name)).unwrap();
            std::fs::write(root.join(name).join("a.txt"), name).unwrap();
        }
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&root.join("saved").metadata().unwrap().permissions()) & 0o777, 0o700);
        // Còn mới thì không đụng tới.
        clean(&root, day);
        assert!(root.join("left").exists());
        let kept = keep_inside(&root.join("edited")).unwrap();
        // File vừa lưu lại; giờ ở tương lai không tính là mới, kẻo không bao giờ được dọn.
        std::thread::sleep(Duration::from_millis(1500));
        std::fs::write(root.join("saved").join("a.txt"), "moi").unwrap();
        std::fs::File::options().write(true).open(root.join("left").join("a.txt")).unwrap().set_modified(std::time::SystemTime::now() + day).unwrap();
        clean(&root, Duration::from_secs(1));
        assert_eq!(["saved", "edited", "left"].map(|n| root.join(n).exists()), [true, true, false]);
        drop(kept);
        std::thread::sleep(Duration::from_millis(1500));
        clean(&root, Duration::from_secs(1));
        assert!(!root.join("edited").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
