//! Trình xem mọi loại file: lật qua các file trong thư mục, phóng to, trình chiếu, ảnh thu nhỏ.

mod book;
mod bytes;
mod canvas;
mod loader;
mod media;
pub mod scroll;
mod table;
mod text;
pub mod thumbs;
pub mod view;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, RichText, vec2};
use fc_capture::{effects, icons, output, tr};
use fc_engine::platform::KeepAwake;
use fc_model::tools::{Selection, matching};
use fc_tools::output::readable_size;
use fc_view::Kind;
use fc_view::kind::by_name;
use serde::{Deserialize, Serialize};

use super::editor::canvas::Icons;
use super::paste::PasteKey;
use super::tools::{finished, open, work};
use super::{FAILURE, file_name, fonts, primary_button, show_in_folder};
use crate::launch::{composed, launch};
use crate::selection::{Asked, open_command};
use canvas::Fit;
pub use loader::Mode;
use thumbs::Thumbs;
pub use view::{Event, View, date};
use view::Body;

/// Thứ tự lật file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
enum Order {
    #[default]
    Name,
    Newest,
    Largest,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    fit: Fit,
    order: Order,
    /// Lật qua mọi loại file, không chỉ loại đang xem.
    every_kind: bool,
    information: bool,
    thumbnails: bool,
    pub volume: f32,
    pub autoplay: bool,
    pub wrap: bool,
    pub text_size: f32,
    /// Giây cho mỗi ảnh khi trình chiếu.
    seconds: f32,
    shuffle: bool,
    repeat: bool,
}

impl Default for Preferences {
    fn default() -> Preferences {
        Preferences {
            fit: Fit::default(),
            order: Order::default(),
            every_kind: false,
            information: false,
            thumbnails: false,
            volume: 0.7,
            autoplay: true,
            wrap: true,
            text_size: 15.0,
            seconds: 4.0,
            shuffle: false,
            repeat: true,
        }
    }
}

fn preferences_path() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("View.json"))
}

/// Ghi một file thiết lập: qua file tạm để không bao giờ để lại file dở dang.
pub fn save_json(path: Option<PathBuf>, value: &impl Serialize) -> std::io::Result<()> {
    let Some(path) = path else { return Ok(()) };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&temporary, &path)
}

impl Preferences {
    pub fn load() -> Preferences {
        let text = preferences_path().and_then(|p| std::fs::read_to_string(p).ok());
        let mut preferences: Preferences = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        preferences.volume = preferences.volume.clamp(0.0, 1.0);
        preferences.text_size = preferences.text_size.clamp(8.0, 48.0);
        preferences.seconds = preferences.seconds.clamp(0.5, 600.0);
        preferences
    }
}

/// Mở trình xem. `files` có một file thì lật được qua cả thư mục, nhiều file thì chỉ lật trong số đó.
pub fn run(files: Vec<PathBuf>) -> ExitCode {
    view::clean_inside();
    super::open_window(tr("Viewer - Ctrl-Alt-Kit", "Trình xem - Ctrl-Alt-Kit"), [1180.0, 800.0], move |context| Box::new(Viewer::new(context, files)))
}

fn family(path: &Path) -> u8 {
    match by_name(path) {
        Some(Kind::Picture | Kind::Media) => 1,
        Some(Kind::Pdf | Kind::Book | Kind::Office | Kind::Text | Kind::Table) => 2,
        Some(Kind::Archive) => 3,
        _ => 0,
    }
}

/// Các file cạnh file đang xem mà người xem có lẽ muốn lật qua.
fn siblings(path: &Path, every_kind: bool, order: Order) -> Vec<PathBuf> {
    let Some(folder) = path.parent() else { return vec![path.to_owned()] };
    let wanted = family(path);
    let mut files: Vec<(PathBuf, Option<std::fs::Metadata>)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
        .map(|e| (e.path(), e.metadata().ok()))
        .filter(|(p, m)| {
            let hidden = m.as_ref().is_some_and(fc_tools::system::is_hidden);
            p == path || !hidden && if every_kind { family(p) > 0 } else { wanted > 0 && family(p) == wanted }
        })
        .collect();
    files.sort_by(|a, b| {
        let key = |m: &Option<std::fs::Metadata>| m.as_ref().map(|m| (m.modified().ok(), m.len()));
        let by = match order {
            Order::Name => std::cmp::Ordering::Equal,
            Order::Newest => key(&b.1).map(|k| k.0).cmp(&key(&a.1).map(|k| k.0)),
            Order::Largest => key(&b.1).map(|k| k.1).cmp(&key(&a.1).map(|k| k.1)),
        };
        by.then_with(|| fc_tools::system::natural_order(&a.0, &b.0))
    });
    files.into_iter().map(|(p, _)| p).collect()
}

enum Dialog {
    Rename(String),
    Delete,
    Resize { width: u32, height: u32, keep: bool },
    Go(String),
    Keys,
    /// Mở file khác hoặc đóng mà chưa lưu chỉnh sửa.
    Unsaved(Leave),
}

#[derive(Clone)]
enum Leave {
    Open(PathBuf),
    Close,
}

struct Slideshow {
    since: Instant,
    /// File đã chiếu, để trộn thứ tự mà không lặp lại.
    seen: Vec<PathBuf>,
    _awake: KeepAwake,
}

struct Viewer {
    view: View,
    files: Vec<PathBuf>,
    /// Danh sách do người dùng chọn sẵn, không lấy từ thư mục.
    chosen: bool,
    scanning: Option<JoinHandle<Result<Vec<PathBuf>>>>,
    preferences: Preferences,
    saved: Preferences,
    fonts: fonts::Fonts,
    icons: Icons,
    thumbs: Option<Thumbs>,
    follow: bool,
    full: bool,
    show: Option<Slideshow>,
    dialog: Option<Dialog>,
    message: Option<(String, bool, Instant)>,
    /// Thông tin EXIF của file đang xem.
    details: Option<(PathBuf, fc_view::exif::Info)>,
    paste: PasteKey,
    title: String,
    /// Lúc con trỏ đứng yên, để giấu nó khi xem toàn màn hình.
    idle: Instant,
    allow_close: bool,
    asked: Asked,
}

/// Một mục menu kèm phím tắt viết ở bên phải.
pub fn item(ui: &mut egui::Ui, enabled: bool, text: &str, key: &str) -> bool {
    let clicked = ui.add_enabled(enabled, egui::Button::new(text).shortcut_text(key)).clicked();
    if clicked {
        ui.close_menu();
    }
    clicked
}

impl Viewer {
    fn new(context: &egui::Context, files: Vec<PathBuf>) -> Viewer {
        let preferences = Preferences::load();
        let mut viewer = Viewer {
            view: View::new(context),
            files: Vec::new(),
            chosen: false,
            scanning: None,
            saved: preferences.clone(),
            preferences,
            fonts: fonts::Fonts::install_with_bold(context),
            icons: Icons::default(),
            thumbs: None,
            follow: true,
            full: false,
            show: None,
            dialog: None,
            message: None,
            details: None,
            paste: PasteKey::default(),
            title: String::new(),
            idle: Instant::now(),
            allow_close: false,
            asked: Asked::new(context),
        };
        viewer.view.canvas.fit = viewer.preferences.fit;
        viewer.start(context, files);
        viewer
    }

    fn start(&mut self, context: &egui::Context, files: Vec<PathBuf>) {
        let Some(first) = files.first().cloned() else { return };
        self.chosen = files.len() > 1;
        if first.is_dir() && files.len() == 1 {
            // Thư mục: xem những file bên trong.
            let order = self.preferences.order;
            let mut inside = siblings(&first.join("x.png"), false, order);
            if inside.is_empty() {
                inside = siblings(&first.join("x.png"), true, order);
            }
            match inside.first().cloned() {
                Some(path) => {
                    self.files = inside;
                    self.go(context, &path);
                }
                None => self.tell(tr("There is nothing to view in this folder.", "Thư mục này không có gì để xem."), true),
            }
            return;
        }
        self.files = files;
        self.go(context, &first);
        self.scan(context);
    }

    fn scan(&mut self, context: &egui::Context) {
        let Some(path) = self.view.path.clone().filter(|_| !self.chosen) else { return };
        let (every, order) = (self.preferences.every_kind, self.preferences.order);
        self.scanning = Some(work(context, move || Ok(siblings(&path, every, order))));
    }

    fn index(&self) -> Option<usize> {
        let path = self.view.path.as_ref()?;
        self.files.iter().position(|f| f == path)
    }

    fn go(&mut self, context: &egui::Context, path: &Path) {
        if self.view.is_changed() && self.view.path.as_deref() != Some(path) {
            self.dialog = Some(Dialog::Unsaved(Leave::Open(path.to_owned())));
            return;
        }
        self.fonts.ensure(context, std::iter::once(file_name(path)));
        let index = self.files.iter().position(|f| f == path);
        let next = index.and_then(|i| self.files.get(i + 1)).cloned();
        self.view.open(path, Mode::Auto, next);
        self.follow = true;
        if let Some(show) = &mut self.show {
            show.since = Instant::now();
            show.seen.push(path.to_owned());
        }
        self.details = None;
    }

    fn step(&mut self, context: &egui::Context, by: i32) {
        let count = self.files.len();
        let (Some(index), true) = (self.index(), count > 0) else { return };
        let next = (index as i64 + by as i64).rem_euclid(count as i64) as usize;
        if next != index {
            let path = self.files[next].clone();
            self.go(context, &path);
        }
    }

    fn tell(&mut self, text: impl Into<String>, error: bool) {
        self.message = Some((text.into(), error, Instant::now()));
    }

    /// Báo lỗi nếu việc không xong, hoặc báo `done`.
    fn report(&mut self, result: Result<()>, done: &str) {
        match result {
            Ok(()) if done.is_empty() => {}
            Ok(()) => self.tell(done, false),
            Err(error) => self.tell(format!("{error:#}"), true),
        }
    }

    fn full_screen(&mut self, context: &egui::Context, on: bool) {
        self.full = on;
        self.idle = Instant::now();
        context.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        if !on {
            self.show = None;
        }
    }

    fn toggle_show(&mut self, context: &egui::Context) {
        if self.show.take().is_some() {
            return;
        }
        let seen = self.view.path.iter().cloned().collect();
        self.show = Some(Slideshow { since: Instant::now(), seen, _awake: KeepAwake::new(true) });
        self.full_screen(context, true);
    }

    /// Sang ảnh kế khi hết giờ; phim thì chờ phát xong.
    fn advance_show(&mut self, context: &egui::Context) {
        let Some(show) = &mut self.show else { return };
        let wait = Duration::from_secs_f32(self.preferences.seconds);
        let done = match &self.view.body {
            Body::Media(media) if media.is_playing() => false,
            Body::Media(media) if media.ended => true,
            _ => show.since.elapsed() >= wait,
        };
        if !done {
            context.request_repaint_after(wait.saturating_sub(show.since.elapsed()).max(Duration::from_millis(50)));
            return;
        }
        let mut left: Vec<PathBuf> = self.files.iter().filter(|f| !show.seen.contains(f)).cloned().collect();
        if left.is_empty() {
            if !self.preferences.repeat || self.files.len() < 2 {
                self.full_screen(context, false);
                return;
            }
            show.seen.clear();
            left = self.files.clone();
        }
        let next = if self.preferences.shuffle {
            let mut random = [0; 4];
            let _ = fc_tools::system::random(&mut random);
            left.swap_remove(u32::from_le_bytes(random) as usize % left.len())
        } else {
            let after = self.index().map_or(0, |i| i + 1);
            self.files[after..].iter().find(|f| left.contains(f)).cloned().unwrap_or_else(|| left.swap_remove(0))
        };
        self.go(context, &next);
    }

    fn save_as(&mut self) {
        let (Some(image), Some(path)) = (self.view.picture(false), self.view.path.clone()) else { return };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let page = if let Body::Pages(p) = &self.view.body { format!(" {}", p.index + 1) } else { String::new() };
        let mut dialog = rfd::FileDialog::new().set_file_name(format!("{stem}{page}.png"));
        if let Some(folder) = path.parent().filter(|f| f.exists()) {
            dialog = dialog.set_directory(folder);
        }
        for extension in ["png", "jpg", "webp", "bmp", "gif", "tif", "tga", "avif", "ico", "pdf"] {
            dialog = dialog.add_filter(extension.to_uppercase(), &[extension]);
        }
        let Some(target) = dialog.save_file() else { return };
        let result = output::save(&image, &target, 92);
        let saved = result.is_ok();
        self.report(result, &format!("{} {}", tr("Saved", "Đã lưu"), file_name(&target)));
        if saved && target == path {
            self.view.undo();
            self.view.open(&path, Mode::Auto, None);
        }
    }

    fn delete(&mut self, context: &egui::Context) {
        let Some(path) = self.view.path.clone() else { return };
        let index = self.index();
        self.view.close();
        if let Err(error) = fc_engine::platform::recycle(&path) {
            self.report(Err(error), "");
            self.view.open(&path, Mode::Auto, None);
            return;
        }
        self.files.retain(|f| *f != path);
        self.tell(format!("{} {}", tr("Moved to the Recycle Bin:", "Đã bỏ vào Thùng rác:"), file_name(&path)), false);
        if let Some(next) = index.and_then(|i| self.files.get(i).or(self.files.last())).cloned() {
            self.go(context, &next);
        }
    }

    fn rename(&mut self, context: &egui::Context, name: &str) -> Result<()> {
        let path = self.view.path.clone().context("")?;
        let name = name.trim();
        if name.is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
            bail!("{}", tr("This name cannot be used.", "Tên này không dùng được."));
        }
        let target = path.with_file_name(name);
        if target == path {
            return Ok(());
        }
        // Chỉ đổi hoa thường thì file đích chính là file này.
        if target.exists() && !file_name(&path).eq_ignore_ascii_case(name) {
            bail!("{}", tr("There is already a file with this name.", "Đã có file mang tên này."));
        }
        std::fs::rename(&path, &target)?;
        if let Some(file) = self.files.iter_mut().find(|f| **f == path) {
            *file = target.clone();
        }
        self.go(context, &target);
        Ok(())
    }

    /// Chép hoặc chuyển file đang xem sang thư mục khác.
    fn send_to_folder(&mut self, context: &egui::Context, moving: bool) {
        let Some(path) = self.view.path.clone() else { return };
        let Some(folder) = rfd::FileDialog::new().set_title(if moving { tr("Move to", "Chuyển tới") } else { tr("Copy to", "Chép tới") }).pick_folder() else { return };
        let target = fc_tools::output::unused(folder.join(file_name(&path)));
        let result = std::fs::copy(&path, &target).map_err(anyhow::Error::from).and_then(|_| {
            if let Ok(metadata) = path.metadata() {
                let _ = fc_engine::platform::copy_timestamps(&metadata, &target);
            }
            Ok(())
        });
        let copied = result.is_ok();
        self.report(result, &format!("{} {}", if moving { tr("Moved to", "Đã chuyển tới") } else { tr("Copied to", "Đã chép tới") }, folder.display()));
        if moving && copied {
            let message = self.message.take();
            self.delete(context);
            self.message = self.message.take().filter(|m| m.1).or(message);
        }
    }

    #[cfg(windows)]
    fn set_wallpaper(&mut self) {
        use windows::Win32::UI::WindowsAndMessaging::{SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW};
        use windows::core::HSTRING;
        let Some(image) = self.view.picture(false) else { return };
        let result = (|| {
            // Windows đọc lại file này mỗi lần đăng nhập nên phải để ở chỗ lâu dài.
            let path = fc_model::settings::user_settings_path().context("AppData")?.with_file_name("Wallpaper.png");
            output::save(&image, &path, 95)?;
            unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(HSTRING::from(path.as_path()).as_ptr() as *mut _), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE)? };
            Ok(())
        })();
        self.report(result, tr("The wallpaper was changed.", "Đã đổi hình nền."));
    }

    fn print(&mut self) {
        let Some(image) = self.view.picture(false) else { return };
        let result = output::print(None, &image, &self.view.path.as_deref().map(file_name).unwrap_or_default());
        self.report(result.map(drop), "");
    }

    fn choose(&mut self, context: &egui::Context) {
        if let Some(files) = rfd::FileDialog::new().pick_files() {
            self.start(context, files);
        }
    }

    fn close(&mut self, context: &egui::Context) {
        if self.view.is_changed() {
            self.dialog = Some(Dialog::Unsaved(Leave::Close));
        } else {
            self.allow_close = true;
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn reload(&mut self, mode: Mode) {
        if let Some(path) = self.view.path.clone() {
            self.view.open(&path, mode, None);
        }
    }

    fn keys(&mut self, context: &egui::Context) {
        if self.dialog.is_some() || context.memory(|m| m.focused().is_some()) {
            return;
        }
        if self.paste.pressed(context).is_some() {
            self.paste_picture(context);
        }
        let press = |modifiers: Modifiers, key: Key| context.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)));
        let (plain, command) = (Modifiers::NONE, Modifiers::COMMAND);
        if press(command, Key::S) || press(plain, Key::S) {
            self.save_as();
        }
        if press(command, Key::O) || press(plain, Key::O) {
            self.choose(context);
        }
        if press(command, Key::P) {
            self.print();
        }
        if press(command, Key::F) || press(plain, Key::F3) {
            self.view.start_search();
        }
        if press(command, Key::R) || press(plain, Key::F5) {
            self.reload(self.view.mode);
        }
        if press(command, Key::Y) {
            self.view.crop();
        }
        if press(command, Key::Z) {
            self.view.undo();
        }
        if press(command, Key::G) {
            self.dialog = Some(Dialog::Go(String::new()));
        }
        if context.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            match self.view.copy(context, false) {
                Ok(true) => self.tell(tr("Copied", "Đã chép"), false),
                Ok(false) => {}
                Err(error) => self.tell(format!("{error:#}"), true),
            }
        }
        if press(plain, Key::Enter) || press(plain, Key::F11) {
            self.full_screen(context, !self.full);
        }
        if press(plain, Key::Escape) {
            if self.full {
                self.full_screen(context, false);
            } else if self.view.canvas.selection.take().is_none() {
                self.close(context);
            }
        }
        if press(plain, Key::Delete) && self.view.path.is_some() {
            self.dialog = Some(Dialog::Delete);
        }
        if press(plain, Key::F2) {
            self.dialog = self.view.path.as_deref().map(|p| Dialog::Rename(file_name(p)));
        }
        if press(plain, Key::F7) {
            self.send_to_folder(context, true);
        }
        if press(plain, Key::F8) {
            self.send_to_folder(context, false);
        }
        if press(plain, Key::F1) {
            self.dialog = Some(Dialog::Keys);
        }
        if press(plain, Key::T) {
            self.preferences.thumbnails ^= true;
            self.follow = true;
        }
        if press(plain, Key::I) {
            self.preferences.information ^= true;
        }
        if press(plain, Key::W) {
            self.toggle_show(context);
        }
        if press(plain, Key::E) {
            self.edit_outside();
        }
        for (key, turn) in [(Key::R, 0), (Key::L, 1), (Key::H, 2), (Key::V, 3)] {
            if press(plain, key) {
                self.turn(turn);
            }
        }
        let scrolls = self.view.scrolls();
        let canvas = &mut self.view.canvas;
        if press(plain, Key::Plus) || press(plain, Key::Equals) || press(command, Key::Plus) || press(command, Key::Equals) {
            if scrolls { self.preferences.text_size = (self.preferences.text_size + 1.0).min(48.0) } else { canvas.zoom_by(1.25) }
        } else if press(plain, Key::Minus) || press(command, Key::Minus) {
            if scrolls { self.preferences.text_size = (self.preferences.text_size - 1.0).max(8.0) } else { canvas.zoom_by(0.8) }
        } else if press(plain, Key::Num1) || press(command, Key::Num0) {
            canvas.actual_size();
        } else if press(plain, Key::F) {
            self.set_fit(if self.view.canvas.fit == Fit::Window { Fit::Shrink } else { Fit::Window });
        }
        self.moving_keys(context);
    }

    fn set_fit(&mut self, fit: Fit) {
        self.view.canvas.fit = fit;
        self.preferences.fit = fit;
    }

    fn moving_keys(&mut self, context: &egui::Context) {
        let press = |key: Key| context.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let jump = |key: Key| context.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));
        if let Body::Media(media) = &mut self.view.body {
            let volume = self.preferences.volume;
            if press(Key::Space) || press(Key::P) {
                media.toggle(volume);
            }
            for (key, by) in [(Key::ArrowRight, 5.0), (Key::ArrowLeft, -5.0)] {
                if context.input_mut(|i| i.consume_key(Modifiers::SHIFT, key)) {
                    media.skip(by, volume);
                }
            }
        }
        if let Body::Picture(picture) = &mut self.view.body {
            if picture.frames.len() > 1 {
                let count = picture.frames.len();
                if press(Key::P) || press(Key::G) {
                    picture.playing ^= true;
                }
                for (key, by) in [(Key::Period, 1), (Key::Comma, count - 1)] {
                    if press(key) {
                        picture.playing = false;
                        picture.index = (picture.index + by) % count;
                    }
                }
            }
        }
        if jump(Key::ArrowRight) || press(Key::Space) || press(Key::N) {
            self.step(context, 1);
        }
        if jump(Key::ArrowLeft) || press(Key::Backspace) || press(Key::B) {
            self.step(context, -1);
        }
        if self.view.scrolls() {
            return;
        }
        let [wide, tall] = self.view.canvas.overflows();
        for (key, by) in [(Key::ArrowUp, -0.2), (Key::ArrowDown, 0.2)] {
            if tall && press(key) {
                self.view.canvas.pan(vec2(0.0, by));
            }
        }
        // Ảnh đã phóng to quá cửa sổ thì mũi tên để xê dịch.
        for (key, by) in [(Key::ArrowLeft, -1), (Key::ArrowRight, 1)] {
            if press(key) && !(wide && self.view.canvas.fit == Fit::Free && self.view.canvas.pan(vec2(by as f32 * 0.2, 0.0))) {
                self.step(context, by);
            }
        }
        for (key, by) in [(Key::PageUp, -1), (Key::PageDown, 1)] {
            if !press(key) {
                continue;
            }
            if tall && self.view.canvas.pan(vec2(0.0, by as f32 * 0.9)) {
                continue;
            }
            match &mut self.view.body {
                Body::Pages(paper) if paper.names.len() > 1 => _ = paper.turn(by as isize),
                _ => self.step(context, by),
            }
        }
        for (key, last) in [(Key::Home, false), (Key::End, true)] {
            if !press(key) {
                continue;
            }
            match &mut self.view.body {
                Body::Pages(paper) if paper.names.len() > 1 => paper.go(if last { usize::MAX } else { 0 }),
                _ => {
                    if let Some(path) = if last { self.files.last() } else { self.files.first() }.cloned() {
                        self.go(context, &path);
                    }
                }
            }
        }
    }

    fn turn(&mut self, which: u8) {
        let turn = self.view.canvas.turn;
        self.view.canvas.selection = None;
        self.view.canvas.turn = match which {
            0 => turn.right(),
            1 => turn.left(),
            2 => turn.flip_horizontal(),
            _ => turn.flip_vertical(),
        };
    }

    /// Mở trong trình chỉnh sửa ảnh. Trình đó mở thẳng được vài định dạng; còn lại thì gửi ảnh đang thấy.
    fn edit_outside(&mut self) {
        let Some(path) = self.view.path.clone() else { return };
        if matches!(self.view.body, Body::Table(_)) && matches!(fc_model::paths::extension_of(&path).as_str(), "csv" | "tsv" | "tab") {
            self.report(launch([Path::new("--table"), &path]), "");
            return;
        }
        if matches!(self.view.body, Body::Text(_)) {
            self.report(launch([Path::new("--text"), &path]), "");
            return;
        }
        let plain = matches!(fc_model::paths::extension_of(&path).as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff");
        let result = if plain && !self.view.is_changed() && matches!(self.view.body, Body::Picture(_)) {
            launch([Path::new("--edit"), &path])
        } else {
            let Some(image) = self.view.picture(true) else { return };
            output::temporary_png(&image).and_then(|file| launch([Path::new("--edit-captured"), &file, Path::new("--title"), Path::new(&file_name(&path))]))
        };
        self.report(result, "");
    }

    fn paste_picture(&mut self, context: &egui::Context) {
        let files = output::clipboard_files();
        if !files.is_empty() {
            self.start(context, files);
            return;
        }
        let Some(image) = output::clipboard_image() else { return };
        match output::temporary_png(&image) {
            Ok(file) => self.start(context, vec![file]),
            Err(error) => self.tell(format!("{error:#}"), true),
        }
    }

    fn menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        let has = self.view.path.is_some();
        let picture = self.view.shown().is_some();
        let editable = self.view.is_editable();
        egui::menu::bar(ui, |ui| {
            ui.menu_button(tr("File", "File"), |ui| {
                if item(ui, true, tr("Open...", "Mở..."), "O") {
                    self.choose(context);
                }
                if item(ui, has, tr("Open in another program", "Mở bằng chương trình khác"), "") {
                    self.view.path.as_deref().inspect(|p| self.open_elsewhere(p));
                }
                if item(ui, picture, tr("Open in the image editor", "Mở trong trình chỉnh sửa ảnh"), "E") {
                    self.edit_outside();
                }
                let table = self.view.path.clone().filter(|p| matches!(fc_model::paths::extension_of(p).as_str(), "csv" | "tsv" | "tab"));
                if item(ui, table.is_some(), tr("Edit the table", "Sửa bảng"), "E") {
                    self.edit_outside();
                }
                if item(ui, has, tr("Show in folder", "Mở thư mục"), "") {
                    self.view.path.as_deref().inspect(|p| show_in_folder(p));
                }
                if item(ui, has, tr("Show in the file manager", "Hiện trong trình quản lý file"), "") {
                    if let Some(path) = self.view.path.clone() {
                        self.report(launch([Path::new("--files"), &path]), "");
                    }
                }
                ui.separator();
                if item(ui, picture, tr("Save as...", "Lưu thành..."), "S") {
                    self.save_as();
                }
                if item(ui, picture, tr("Print...", "In..."), "Ctrl+P") {
                    self.print();
                }
                #[cfg(windows)]
                if item(ui, picture, tr("Set as wallpaper", "Đặt làm hình nền"), "") {
                    self.set_wallpaper();
                }
                ui.separator();
                if item(ui, has, tr("Rename...", "Đổi tên..."), "F2") {
                    self.dialog = self.view.path.as_deref().map(|p| Dialog::Rename(file_name(p)));
                }
                if item(ui, has, tr("Move to...", "Chuyển tới..."), "F7") {
                    self.send_to_folder(context, true);
                }
                if item(ui, has, tr("Copy to...", "Chép tới..."), "F8") {
                    self.send_to_folder(context, false);
                }
                if item(ui, has, tr("Delete", "Xoá"), "Delete") {
                    self.dialog = Some(Dialog::Delete);
                }
                ui.separator();
                #[cfg(windows)]
                if item(ui, true, tr("Open files with this viewer...", "Mở file bằng trình xem này..."), "") {
                    self.report(launch(["--default-apps"]), "");
                }
                if item(ui, true, tr("Close", "Đóng"), "Esc") {
                    self.close(context);
                }
            });
            ui.menu_button(tr("Edit", "Sửa"), |ui| {
                if item(ui, has, tr("Copy", "Chép"), "Ctrl+C") {
                    let result = self.view.copy(context, true).map(drop);
                    self.report(result, tr("Copied", "Đã chép"));
                }
                if item(ui, has, tr("Copy the file", "Chép file"), "") {
                    let files: Vec<PathBuf> = self.view.path.iter().cloned().collect();
                    self.report(fc_engine::platform::copy_files_to_clipboard(&files), tr("Copied", "Đã chép"));
                }
                if item(ui, true, tr("Paste", "Dán"), "Ctrl+V") {
                    self.paste_picture(context);
                }
                if item(ui, has, tr("Find...", "Tìm..."), "Ctrl+F") {
                    self.view.start_search();
                }
                ui.separator();
                for (which, text, key) in [(0, tr("Rotate right", "Xoay phải"), "R"), (1, tr("Rotate left", "Xoay trái"), "L"), (2, tr("Flip horizontally", "Lật ngang"), "H"), (3, tr("Flip vertically", "Lật dọc"), "V")] {
                    if item(ui, picture, text, key) {
                        self.turn(which);
                    }
                }
                ui.separator();
                let mut selecting = self.view.canvas.selecting;
                if ui.add_enabled(picture, egui::Checkbox::new(&mut selecting, tr("Select an area (or Shift + drag)", "Chọn vùng (hoặc Shift + kéo)"))).changed() {
                    self.view.canvas.selecting = selecting;
                    ui.close_menu();
                }
                if item(ui, editable && self.view.canvas.selection.is_some(), tr("Crop to the selection", "Cắt theo vùng chọn"), "Ctrl+Y") {
                    self.view.crop();
                }
                if item(ui, editable, tr("Resize...", "Đổi kích thước..."), "") {
                    self.dialog = self.view.shown().map(|i| Dialog::Resize { width: i.width(), height: i.height(), keep: true });
                }
                if item(ui, editable, tr("Auto adjust colors", "Tự chỉnh màu"), "") {
                    self.view.edit(stretch);
                }
                if item(ui, editable, tr("Sharpen", "Làm nét"), "") {
                    self.view.edit(|i| effects::sharpen(i, 0.6));
                }
                if item(ui, editable, tr("Grayscale", "Đen trắng"), "") {
                    self.view.edit(effects::grayscale);
                }
                if item(ui, editable, tr("Negative", "Âm bản"), "") {
                    self.view.edit(effects::negative);
                }
                if item(ui, self.view.is_changed(), tr("Undo the changes", "Bỏ các chỉnh sửa"), "Ctrl+Z") {
                    self.view.undo();
                }
            });
            ui.menu_button(tr("View", "Xem"), |ui| self.view_menu(context, ui));
            if has {
                ui.menu_button(tr("Tools", "Công cụ"), |ui| self.tools_menu(ui));
            }
            if item(ui, true, tr("Keys", "Phím tắt"), "") {
                self.dialog = Some(Dialog::Keys);
            }
        });
    }

    fn view_menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        if item(ui, true, tr("Full screen", "Toàn màn hình"), "Enter") {
            self.full_screen(context, !self.full);
        }
        if item(ui, self.files.len() > 1, tr("Slideshow", "Trình chiếu"), "W") {
            self.toggle_show(context);
        }
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut self.preferences.seconds).range(0.5..=600.0).speed(0.1).suffix(tr(" s per picture", " giây mỗi ảnh")));
            ui.checkbox(&mut self.preferences.shuffle, tr("Shuffle", "Trộn"));
            ui.checkbox(&mut self.preferences.repeat, tr("Loop", "Lặp"));
        });
        ui.separator();
        let mut fit = self.view.canvas.fit;
        for (value, text) in [
            (Fit::Shrink, tr("Fit large pictures only", "Ảnh lớn thì thu vừa cửa sổ")),
            (Fit::Window, tr("Fit to the window", "Luôn vừa cửa sổ")),
            (Fit::Width, tr("Fit to the width", "Vừa bề ngang")),
        ] {
            if ui.radio_value(&mut fit, value, text).clicked() {
                self.set_fit(fit);
                ui.close_menu();
            }
        }
        if item(ui, true, tr("Actual size", "Cỡ thật (100%)"), "1") {
            self.view.canvas.actual_size();
        }
        ui.separator();
        let mut thumbnails = self.preferences.thumbnails;
        if ui.checkbox(&mut thumbnails, format!("{}  (T)", tr("Thumbnails", "Ảnh thu nhỏ"))).changed() {
            self.preferences.thumbnails = thumbnails;
            self.follow = true;
        }
        ui.checkbox(&mut self.preferences.information, format!("{}  (I)", tr("Information and EXIF", "Thông tin và EXIF")));
        ui.checkbox(&mut self.preferences.wrap, tr("Wrap long lines", "Xuống dòng chữ dài"));
        ui.checkbox(&mut self.preferences.autoplay, tr("Play video and sound right away", "Phát phim, nhạc ngay khi mở"));
        ui.separator();
        ui.label(tr("Show as", "Xem dưới dạng"));
        for (mode, text) in [(Mode::Auto, tr("By file type", "Theo loại file")), (Mode::Text, tr("Text", "Chữ")), (Mode::Bytes, tr("Bytes (hex)", "Từng byte (hex)"))] {
            if ui.radio(self.view.mode == mode, text).clicked() {
                self.reload(mode);
                ui.close_menu();
            }
        }
        ui.separator();
        ui.label(tr("Next and previous files", "Thứ tự lật file"));
        let before = (self.preferences.order, self.preferences.every_kind);
        ui.radio_value(&mut self.preferences.order, Order::Name, tr("By name", "Theo tên"));
        ui.radio_value(&mut self.preferences.order, Order::Newest, tr("Newest first", "Mới nhất trước"));
        ui.radio_value(&mut self.preferences.order, Order::Largest, tr("Largest first", "Lớn nhất trước"));
        ui.checkbox(&mut self.preferences.every_kind, tr("Go through every kind of file", "Lật qua mọi loại file"));
        if before != (self.preferences.order, self.preferences.every_kind) {
            self.scan(context);
        }
    }

    /// Khi trình xem đang là chương trình mặc định thì "mở bằng chương trình mặc định" chỉ mở lại chính nó.
    #[cfg(windows)]
    fn open_elsewhere(&self, path: &Path) {
        use crate::default_apps::{Holder, holder};
        if holder(&fc_model::paths::extension_of(path)) == Holder::Us { super::tools::open_with(path) } else { open(path) }
    }

    #[cfg(not(windows))]
    fn open_elsewhere(&self, path: &Path) {
        open(path);
    }

    fn tools_menu(&mut self, ui: &mut egui::Ui) {
        let Some(path) = self.view.path.clone() else { return };
        if let Some(error) = file_tools(ui, std::slice::from_ref(&path)) {
            self.tell(error, true);
        }
    }

    fn toolbar(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let several = self.files.len() > 1;
            ui.add_enabled_ui(several, |ui| {
                if self.icons.button(ui, icons::FRAME_BACK, false, &format!("{} (←)", tr("Previous file", "File trước"))).clicked() {
                    self.step(context, -1);
                }
                if self.icons.button(ui, icons::FRAME_NEXT, false, &format!("{} (→)", tr("Next file", "File sau"))).clicked() {
                    self.step(context, 1);
                }
                if self.icons.button(ui, icons::PLAY, false, &format!("{} (W)", tr("Slideshow", "Trình chiếu"))).clicked() {
                    self.toggle_show(context);
                }
            });
            ui.separator();
            let picture = self.view.shown().is_some();
            ui.add_enabled_ui(picture, |ui| {
                if ui.button("−").on_hover_text(tr("Zoom out", "Thu nhỏ")).clicked() {
                    self.view.canvas.zoom_by(0.8);
                }
                if ui.button(format!("{:.0}%", self.view.canvas.zoom * 100.0)).on_hover_text(tr("Actual size", "Cỡ thật (100%)")).clicked() {
                    self.view.canvas.actual_size();
                }
                if ui.button("+").on_hover_text(tr("Zoom in", "Phóng to")).clicked() {
                    self.view.canvas.zoom_by(1.25);
                }
                if ui.button("⛶").on_hover_text(format!("{} (F)", tr("Fit to the window", "Luôn vừa cửa sổ"))).clicked() {
                    self.set_fit(if self.view.canvas.fit == Fit::Window { Fit::Shrink } else { Fit::Window });
                }
                if self.icons.button(ui, icons::ROTATE, false, &format!("{} (R)", tr("Rotate right", "Xoay phải"))).clicked() {
                    self.turn(0);
                }
                let selecting = self.view.canvas.selecting;
                if self.icons.button(ui, icons::AREA, selecting, tr("Select an area (or Shift + drag)", "Chọn vùng (hoặc Shift + kéo)")).clicked() {
                    self.view.canvas.selecting = !selecting;
                }
                if self.icons.button(ui, icons::EDITOR, false, &format!("{} (E)", tr("Open in the image editor", "Mở trong trình chỉnh sửa ảnh"))).clicked() {
                    self.edit_outside();
                }
            });
            if self.view.path.as_deref().is_some_and(|p| matches!(fc_model::paths::extension_of(p).as_str(), "csv" | "tsv" | "tab")) && ui.button(tr("Edit the table", "Sửa bảng")).clicked() {
                self.edit_outside();
            }
            if let Body::Pages(paper) = &mut self.view.body {
                if paper.names.len() > 1 {
                    ui.separator();
                    if ui.button("⏶").on_hover_text(format!("{} (PageUp)", tr("Previous page", "Trang trước"))).clicked() {
                        paper.turn(-1);
                    }
                    let mut page = paper.index + 1;
                    let count = paper.names.len();
                    if ui.add(egui::DragValue::new(&mut page).range(1..=count).suffix(format!(" / {count}"))).changed() {
                        paper.go(page - 1);
                    }
                    if ui.button("⏷").on_hover_text(format!("{} (PageDown)", tr("Next page", "Trang sau"))).clicked() {
                        paper.turn(1);
                    }
                }
            }
            if let Body::Picture(picture) = &mut self.view.body {
                if picture.frames.len() > 1 {
                    ui.separator();
                    let (icon, tip) = if picture.playing { (icons::PAUSE, tr("Pause", "Tạm dừng")) } else { (icons::PLAY, tr("Play", "Phát")) };
                    if self.icons.button(ui, icon, false, tip).clicked() {
                        picture.playing ^= true;
                    }
                }
            }
            ui.separator();
            ui.add_enabled_ui(self.view.path.is_some(), |ui| {
                if self.icons.button(ui, icons::TRASH, false, &format!("{} (Delete)", tr("Delete", "Xoá"))).clicked() {
                    self.dialog = Some(Dialog::Delete);
                }
            });
        });
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some((text, error, since)) = &self.message {
                let color = if *error { FAILURE } else { super::SUCCESS };
                ui.colored_label(color, text);
                if since.elapsed() > Duration::from_secs(if *error { 12 } else { 4 }) {
                    self.message = None;
                }
                ui.ctx().request_repaint_after(Duration::from_secs(1));
                return;
            }
            let mut parts = Vec::new();
            if let Some(index) = self.index() {
                parts.push(format!("{}/{}", index + 1, self.files.len()));
            }
            parts.push(self.view.summary());
            if let Some(loaded) = &self.view.loaded {
                parts.push(readable_size(loaded.size));
                parts.extend(loaded.modified.map(date));
            }
            if let Some(selection) = self.view.canvas.selection {
                parts.push(format!("{} {} × {}", tr("selected", "vùng chọn"), selection.width(), selection.height()));
            }
            parts.retain(|p| !p.is_empty());
            ui.label(parts.join("  ·  "));
            if let Some(note) = self.view.note() {
                ui.colored_label(egui::Color32::from_rgb(0xc7, 0x86, 0x1b), note);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((x, y, [r, g, b, a])) = self.view.pointer {
                    let alpha = if a < 255 { format!(" {a}") } else { String::new() };
                    ui.label(format!("{x}, {y}   #{r:02X}{g:02X}{b:02X}{alpha}"));
                    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, egui::Color32::from_rgb(r, g, b));
                }
            });
        });
    }

    fn information(&mut self, ui: &mut egui::Ui) {
        let (Some(path), Some(loaded)) = (self.view.path.clone(), &self.view.loaded) else { return };
        if self.details.as_ref().is_none_or(|(p, _)| *p != path) {
            let found = loaded.exif.as_ref().map(|e| (**e).clone()).or_else(|| (by_name(&path) == Some(Kind::Picture)).then(|| fc_view::exif::in_file(&path)).flatten());
            self.details = Some((path.clone(), found.map(|e| fc_view::exif::read(&e)).unwrap_or_default()));
        }
        ui.add_space(6.0);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(file_name(&path)).strong().size(16.0)).wrap());
            ui.add(egui::Label::new(RichText::new(path.parent().unwrap_or(Path::new("")).display().to_string()).weak()).wrap());
            ui.add_space(6.0);
            let mut lines = vec![(tr("Size", "Dung lượng"), format!("{} ({} byte)", readable_size(loaded.size), loaded.size))];
            lines.extend(loaded.modified.map(|t| (tr("Modified", "Sửa lúc"), date(t))));
            lines.push((tr("Content", "Nội dung"), self.view.summary()));
            let details = self.details.as_ref().map(|(_, d)| d);
            lines.extend(details.iter().flat_map(|d| d.lines.iter().cloned()));
            for (name, value) in lines.iter().filter(|(_, v)| !v.is_empty()) {
                ui.label(RichText::new(*name).weak().size(13.0));
                ui.add(egui::Label::new(value).wrap());
                ui.add_space(3.0);
            }
            if let Some((latitude, longitude)) = details.and_then(|d| d.place) {
                ui.label(RichText::new(tr("Place", "Nơi chụp")).weak().size(13.0));
                ui.label(format!("{latitude:.6}, {longitude:.6}"));
                let map = format!("https://www.openstreetmap.org/?mlat={latitude:.6}&mlon={longitude:.6}#map=15/{latitude:.6}/{longitude:.6}");
                ui.hyperlink_to(tr("Show on a map (opens the browser)", "Xem trên bản đồ (mở trình duyệt)"), map);
            }
        });
    }

    fn dialogs(&mut self, context: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let name = self.view.path.as_deref().map(file_name).unwrap_or_default();
        let title = match &dialog {
            Dialog::Rename(_) => tr("Rename", "Đổi tên"),
            Dialog::Delete => tr("Delete", "Xoá"),
            Dialog::Resize { .. } => tr("Resize", "Đổi kích thước"),
            Dialog::Go(_) => tr("Go to page", "Tới trang"),
            Dialog::Keys => tr("Keys", "Phím tắt"),
            Dialog::Unsaved(_) => tr("The changes are not saved", "Chỉnh sửa chưa được lưu"),
        };
        let (mut accept, mut cancel, mut save) = (false, context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)), false);
        let enter = context.input(|i| i.key_pressed(Key::Enter));
        egui::Modal::new(egui::Id::new("dialog")).show(context, |ui| {
            ui.set_width(if matches!(dialog, Dialog::Keys) { 560.0 } else { 420.0 });
            ui.heading(title);
            ui.add_space(6.0);
            match &mut dialog {
                Dialog::Rename(text) | Dialog::Go(text) => {
                    let edit = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
                    if !edit.has_focus() && !edit.lost_focus() {
                        edit.request_focus();
                    }
                }
                Dialog::Delete => drop(ui.label(format!("{} {name}", tr("Move this file to the Recycle Bin?", "Bỏ file này vào Thùng rác?")))),
                Dialog::Resize { width, height, keep } => {
                    let ratio = *height as f32 / (*width).max(1) as f32;
                    ui.horizontal(|ui| {
                        let wide = ui.add(egui::DragValue::new(width).range(1..=20_000));
                        ui.label("×");
                        let tall = ui.add(egui::DragValue::new(height).range(1..=20_000));
                        ui.checkbox(keep, tr("Keep proportions", "Giữ tỉ lệ"));
                        if *keep && wide.changed() {
                            *height = ((*width as f32 * ratio).round() as u32).max(1);
                        } else if *keep && tall.changed() {
                            *width = ((*height as f32 / ratio).round() as u32).max(1);
                        }
                    });
                }
                Dialog::Keys => key_list(ui),
                Dialog::Unsaved(_) => drop(ui.label(tr("The file itself has not been changed. Save a copy first?", "File gốc vẫn như cũ. Lưu một bản trước không?"))),
            }
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match &dialog {
                Dialog::Keys => cancel |= ui.button(tr("Close", "Đóng")).clicked() || enter,
                Dialog::Unsaved(_) => {
                    save = ui.add(primary_button(tr("Save as...", "Lưu thành..."))).clicked();
                    accept = ui.button(tr("Discard", "Không lưu")).clicked();
                    cancel |= ui.button(tr("Cancel", "Huỷ")).clicked();
                }
                _ => {
                    accept = ui.add(primary_button(if matches!(dialog, Dialog::Delete) { tr("Delete", "Xoá") } else { "OK" })).clicked() || enter;
                    cancel |= ui.button(tr("Cancel", "Huỷ")).clicked();
                }
            });
        });
        if save {
            self.save_as();
            return;
        }
        if accept {
            match dialog {
                Dialog::Rename(text) => {
                    let result = self.rename(context, &text);
                    self.report(result, "");
                }
                Dialog::Delete => self.delete(context),
                Dialog::Resize { width, height, .. } => self.view.edit(|i| effects::resize(i, width, height)),
                Dialog::Go(text) => {
                    if let (Body::Pages(paper), Ok(page)) = (&mut self.view.body, text.trim().parse::<usize>()) {
                        paper.go(page.saturating_sub(1));
                    }
                }
                Dialog::Unsaved(leave) => {
                    self.view.undo();
                    match leave {
                        Leave::Open(path) => self.go(context, &path),
                        Leave::Close => self.close(context),
                    }
                }
                Dialog::Keys => {}
            }
        } else if !cancel {
            self.dialog = Some(dialog);
        }
    }
}

/// Kéo giãn từng kênh màu cho hết dải sáng tối, bỏ qua nửa phần trăm ở mỗi đầu.
fn stretch(image: &image::RgbaImage) -> image::RgbaImage {
    let mut counts = [[0u32; 256]; 3];
    for pixel in image.pixels() {
        for channel in 0..3 {
            counts[channel][pixel.0[channel] as usize] += 1;
        }
    }
    let skip = image.width() * image.height() / 200;
    let tables = counts.map(|count| {
        let past = |seen: &mut u32, level: &usize| {
            *seen += count[*level];
            *seen > skip
        };
        let (mut below, mut above) = (0, 0);
        let low = (0..256).find(|l| past(&mut below, l)).unwrap_or(0) as f32;
        let high = (0..256).rev().find(|l| past(&mut above, l)).unwrap_or(255) as f32;
        std::array::from_fn::<u8, 256, _>(|l| if high > low { ((l as f32 - low) / (high - low) * 255.0).round().clamp(0.0, 255.0) as u8 } else { l as u8 })
    });
    let mut image = image.clone();
    for pixel in image.pixels_mut() {
        for channel in 0..3 {
            pixel.0[channel] = tables[channel][pixel.0[channel] as usize];
        }
    }
    image
}

/// Các công cụ hợp với những file này, mở ở cửa sổ riêng. Trả về lỗi nếu không mở được.
pub fn file_tools(ui: &mut egui::Ui, files: &[PathBuf]) -> Option<String> {
    let (special, general) = matching(&Selection::of(files));
    let mut result = None;
    egui::ScrollArea::vertical().max_height(ui.ctx().screen_rect().height() * 0.75).show(ui, |ui| {
        if item(ui, true, tr("Convert to another format...", "Chuyển sang định dạng khác..."), "") {
            result = Some(super::home::launch_with(&["--open"], files));
        }
        for group in [special, general] {
            if !group.is_empty() {
                ui.separator();
            }
            for tool in group {
                if item(ui, true, tool.name(), "") {
                    result = Some(super::home::launch_with(&["--tool", tool.id], files));
                }
            }
        }
    });
    result?.err().map(|e| format!("{e:#}"))
}

fn key_list(ui: &mut egui::Ui) {
    let keys = [
        ("←  →   Space  Backspace", tr("Previous and next file", "File trước, file sau")),
        ("PageUp  PageDown", tr("Previous and next page", "Trang trước, trang sau")),
        ("Ctrl + ⟳", tr("Zoom at the pointer", "Phóng to tại chỗ con trỏ")),
        ("+  −  1  F", tr("Zoom in, out, 100%, fit", "Phóng to, thu nhỏ, 100%, vừa cửa sổ")),
        ("R  L  H  V", tr("Rotate right, left, flip", "Xoay phải, trái, lật ngang, lật dọc")),
        ("Enter  F11", tr("Full screen", "Toàn màn hình")),
        ("W", tr("Slideshow", "Trình chiếu")),
        ("T", tr("Thumbnails", "Ảnh thu nhỏ")),
        ("I", tr("Information and EXIF", "Thông tin và EXIF")),
        ("P  ,  .", tr("Pause, one frame back or forward", "Tạm dừng, lùi hoặc tới một khung hình")),
        ("Shift + kéo,  Ctrl + Y", tr("Select an area, crop", "Chọn vùng, cắt theo vùng")),
        ("S  E  Ctrl + P", tr("Save as, edit, print", "Lưu thành, chỉnh sửa, in")),
        ("F2  F7  F8  Delete", tr("Rename, move, copy, delete", "Đổi tên, chuyển, chép, xoá")),
        ("Ctrl + F", tr("Find in text or bytes", "Tìm trong chữ hoặc byte")),
        ("Esc", tr("Leave full screen, close", "Thoát toàn màn hình, đóng")),
    ];
    egui::Grid::new("keys").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
        for (key, text) in keys {
            ui.monospace(key.replace("kéo", tr("drag", "kéo")).replace('⟳', tr("wheel", "con lăn")));
            ui.label(text);
            ui.end_row();
        }
    });
}

impl eframe::App for Viewer {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        if self.asked.now(context) {
            let file = self.view.path.clone().filter(|p| p.exists());
            self.report(open_command(file.as_slice()), "");
        }
        let dropped: Vec<PathBuf> = context.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.as_deref().map(composed)).collect());
        if !dropped.is_empty() {
            self.start(context, dropped);
        }
        if context.input(|i| i.viewport().close_requested()) && !self.allow_close && self.view.is_changed() {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Some(Dialog::Unsaved(Leave::Close));
        }
        if let Some(Ok(files)) = finished(&mut self.scanning) {
            if files.iter().any(|f| Some(f) == self.view.path.as_ref()) {
                self.files = files;
                self.follow = true;
            }
        }
        self.keys(context);
        self.advance_show(context);
        let title = match &self.view.path {
            Some(path) => format!("{} - Ctrl-Alt-Kit", file_name(path)),
            None => tr("Viewer - Ctrl-Alt-Kit", "Trình xem - Ctrl-Alt-Kit").to_owned(),
        };
        if title != self.title {
            context.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        if !self.full {
            egui::TopBottomPanel::top("menu").show(context, |ui| {
                ui.add_space(2.0);
                self.menu(context, ui);
                self.toolbar(context, ui);
                ui.add_space(3.0);
            });
            egui::TopBottomPanel::bottom("status").show(context, |ui| self.status(ui));
            if self.preferences.information {
                egui::SidePanel::right("information").resizable(true).default_width(270.0).show(context, |ui| self.information(ui));
            }
            if self.preferences.thumbnails && self.files.len() > 1 {
                egui::SidePanel::left("thumbnails").resizable(true).default_width(330.0).width_range(170.0..=900.0).show(context, |ui| {
                    let thumbs = self.thumbs.get_or_insert_with(|| Thumbs::new(context));
                    let current = self.view.path.as_ref().and_then(|p| self.files.iter().position(|f| f == p)).unwrap_or(0);
                    let clicked = thumbs::grid(ui, thumbs, &self.files, current, std::mem::take(&mut self.follow));
                    if let Some((index, _)) = clicked {
                        let path = self.files[index].clone();
                        self.go(context, &path);
                        self.follow = false;
                    }
                });
            }
        }
        let fill = if self.full { egui::Color32::BLACK } else { context.style().visuals.extreme_bg_color };
        egui::CentralPanel::default().frame(egui::Frame::new().fill(fill)).show(context, |ui| {
            if self.view.path.is_none() {
                self.welcome(context, ui);
                return;
            }
            let keys = self.dialog.is_none();
            let event = self.view.show(ui, &mut self.icons, &mut self.fonts, &mut self.preferences, keys);
            match event {
                Some(Event::Step(by)) => self.step(context, by),
                Some(Event::DoubleClick) => self.full_screen(context, !self.full),
                Some(Event::Open(path)) => {
                    let result = launch([Path::new("--view"), &path]);
                    self.report(result, "");
                }
                None => {}
            }
        });
        if self.full {
            if context.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down()) {
                self.idle = Instant::now();
            }
            if self.idle.elapsed() > Duration::from_secs(2) {
                context.set_cursor_icon(egui::CursorIcon::None);
            } else {
                context.request_repaint_after(Duration::from_secs(2));
            }
        }
        self.dialogs(context);
        if self.preferences != self.saved && !context.input(|i| i.pointer.any_down()) {
            self.saved = self.preferences.clone();
            let _ = save_json(preferences_path(), &self.preferences);
        }
    }
}

impl Viewer {
    fn welcome(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.38);
            ui.label(RichText::new(tr("Drop any file here to view it", "Thả file bất kỳ vào đây để xem")).size(20.0));
            ui.add_space(6.0);
            ui.weak(tr("Pictures, RAW, PDF, Office, books, video, music, drawings, archives, text...", "Ảnh, RAW, PDF, Office, sách, phim, nhạc, bản vẽ, file nén, chữ..."));
            ui.add_space(10.0);
            if ui.add(primary_button(tr("Open...", "Mở..."))).clicked() {
                self.choose(context);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_to_go_through() {
        let folder = std::env::temp_dir().join(format!("ctrlaltkit-view-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("sub.png")).unwrap();
        for (name, size) in [("a10.png", 1), ("a2.jpg", 3), ("b.mp4", 2), ("c.docx", 1), ("d.zip", 1), ("e.unknown", 1)] {
            std::fs::write(folder.join(name), vec![0; size]).unwrap();
        }
        let names = |start: &str, every, order| siblings(&folder.join(start), every, order).iter().map(|p| file_name(p)).collect::<Vec<_>>();
        assert_eq!(names("a2.jpg", false, Order::Name), ["a2.jpg", "a10.png", "b.mp4"]);
        assert_eq!(names("a2.jpg", false, Order::Largest), ["a2.jpg", "b.mp4", "a10.png"]);
        assert_eq!(names("c.docx", true, Order::Name), ["a2.jpg", "a10.png", "b.mp4", "c.docx", "d.zip"]);
        assert_eq!(names("e.unknown", false, Order::Name), ["e.unknown"]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn stretching_uses_the_whole_range() {
        let image = image::RgbaImage::from_fn(100, 10, |x, _| image::Rgba([50 + x as u8, 100, 50 + x as u8 / 2, 200]));
        let result = stretch(&image);
        assert_eq!((result.get_pixel(0, 0).0, result.get_pixel(99, 0).0), ([0, 100, 0, 200], [255, 100, 255, 200]));
    }
}
