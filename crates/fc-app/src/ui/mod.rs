//! Giao diện: màn hình chính, tiến độ chuyển đổi và cài đặt.

#[cfg(windows)]
pub mod capture_settings;
mod about;
#[cfg(windows)]
mod automation;
#[cfg(windows)]
mod awake;
pub mod command;
mod components;
mod convert;
pub mod cutter;
pub mod editor;
#[cfg(windows)]
mod default_apps;
mod fonts;
mod home;
#[cfg(windows)]
mod keyboard;
#[cfg(windows)]
mod typing;
mod mask;
mod paste;
mod recipes;
pub mod rename;
#[cfg(windows)]
pub mod recorder;
mod settings;
#[cfg(windows)]
pub mod recover;
#[cfg(windows)]
pub mod uninstall;
#[cfg(windows)]
pub mod vpn;
pub mod remote;
pub mod notepad;
pub mod sheet;
mod studio;
pub mod terminal;
pub mod tools;
mod update;
pub mod video;
pub mod files;
pub mod viewer;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use eframe::egui;
use fc_engine::Job;
use fc_model::{Settings, lang};

use crate::i18n::{T, t};
pub use home::launch_with;

pub enum Start {
    /// Màn hình chính với các file này.
    Home(Vec<PathBuf>),
    /// Màn hình chính, vừa cập nhật xong.
    Updated,
    Settings,
    /// Trang chọn loại file mở bằng trình xem.
    #[cfg(windows)]
    DefaultApps,
    /// Trang thư mục tự làm việc.
    #[cfg(windows)]
    Automation,
    /// Trang tạo và sửa quy trình.
    Recipes,
    /// Trang tải và xoá mô hình.
    Components,
    #[cfg(windows)]
    Keyboard,
    #[cfg(windows)]
    Typing,
    #[cfg(windows)]
    Awake,
    /// Phiên bản và cập nhật.
    About,
    Convert(Vec<Arc<Job>>),
}

enum Screen {
    Home(home::Home),
    Settings(Box<settings::Editor>),
    Convert(convert::Convert),
}

/// Việc một màn hình yêu cầu ứng dụng làm tiếp.
enum Next {
    Stay,
    Close,
    Home,
    Settings,
    Recipes,
    #[cfg(windows)]
    Keyboard,
    #[cfg(windows)]
    Typing,
    #[cfg(windows)]
    Awake,
    About,
    Convert(Vec<Arc<Job>>),
}

struct App {
    settings: Settings,
    settings_error: Option<String>,
    screen: Screen,
    components: components::Panel,
    update: update::Notice,
    fonts: fonts::Fonts,
    asked: crate::selection::Asked,
}

const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x2f, 0x7f, 0xd6);
const SUCCESS: egui::Color32 = egui::Color32::from_rgb(0x2e, 0x9e, 0x5b);
const FAILURE: egui::Color32 = egui::Color32::from_rgb(0xd1, 0x43, 0x43);

pub fn run(settings: Settings, settings_error: Option<String>, start: Start) -> ExitCode {
    let size = match &start {
        Start::Settings | Start::Recipes | Start::Components | Start::About => [980.0, 660.0],
        #[cfg(windows)]
        Start::DefaultApps | Start::Automation | Start::Keyboard | Start::Typing | Start::Awake => [980.0, 660.0],
        _ => [640.0, 640.0],
    };
    // File của bản trước mà lần cập nhật chưa xoá được vì còn đang chạy.
    if fc_model::settings::is_portable() {
        if let Some(folder) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
            fc_tools::update::clean(folder);
        }
    }
    open_window("Ctrl-Alt-Kit", size, move |context| {
        let mut app = App {
            fonts: fonts::Fonts::install(context),
            asked: crate::selection::Asked::new(context),
            screen: Screen::Home(home::Home::default()),
            components: Default::default(),
            update: Default::default(),
            settings,
            settings_error,
        };
        match start {
            Start::Home(files) => app.screen = Screen::Home(home::Home::with(files)),
            Start::Updated => app.update = update::Notice::just_updated(),
            Start::Settings => app.go(context, Next::Settings),
            #[cfg(windows)]
            Start::DefaultApps => app.open_settings(context, settings::Editor::show_default_apps),
            #[cfg(windows)]
            Start::Automation => app.open_settings(context, settings::Editor::show_automation),
            Start::Recipes => app.go(context, Next::Recipes),
            Start::Components => app.open_settings(context, settings::Editor::show_components),
            #[cfg(windows)]
            Start::Keyboard => app.go(context, Next::Keyboard),
            #[cfg(windows)]
            Start::Typing => app.go(context, Next::Typing),
            #[cfg(windows)]
            Start::Awake => app.go(context, Next::Awake),
            Start::About => app.go(context, Next::About),
            Start::Convert(jobs) => app.go(context, Next::Convert(jobs)),
        }
        Box::new(app)
    })
}

/// Mở một cửa sổ của ứng dụng và chạy tới khi nó đóng.
fn open_window(title: &str, size: [f32; 2], create: impl FnOnce(&egui::Context) -> Box<dyn eframe::App>) -> ExitCode {
    let viewport = egui::ViewportBuilder::default().with_title(title).with_inner_size(size).with_min_inner_size([480.0, 320.0]);
    open_viewport(title, viewport, true, create)
}

fn open_viewport(title: &str, mut viewport: egui::ViewportBuilder, centered: bool, create: impl FnOnce(&egui::Context) -> Box<dyn eframe::App>) -> ExitCode {
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        viewport = viewport.with_app_id(crate::shell_menu::ID);
    }
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered, ..Default::default() };
    let result = eframe::run_native(
        title,
        options,
        Box::new(move |creation| {
            apply_style(&creation.egui_ctx);
            let app = create(&creation.egui_ctx);
            #[cfg(feature = "screenshots")]
            let app = Box::new(screenshots::Watched(app));
            Ok(Box::new(Leaving(app)))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            crate::print_error(&error.to_string());
            ExitCode::FAILURE
        }
    }
}

/// Ẩn cửa sổ ngay khi người dùng đóng. eframe chỉ bỏ cửa sổ sau khi vẽ nốt một khung hình và dọn xong card đồ hoạ
/// lẫn dữ liệu đang mở; lúc dọn chậm thì cửa sổ đứng đó vài giây như bị treo.
struct Leaving(Box<dyn eframe::App>);

impl eframe::App for Leaving {
    fn update(&mut self, context: &egui::Context, frame: &mut eframe::Frame) {
        self.0.update(context, frame);
        // Cửa sổ còn điều muốn hỏi (chưa lưu, đang chép) thì đã xin ở lại trong khung hình này.
        if leaves(context) {
            hide(frame);
        }
    }

    fn raw_input_hook(&mut self, context: &egui::Context, input: &mut egui::RawInput) {
        self.0.raw_input_hook(context, input);
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.0.on_exit(gl);
    }
}

fn leaves(context: &egui::Context) -> bool {
    context.input(|i| i.viewport().close_requested()) && !context.viewport(|v| v.commands.contains(&egui::ViewportCommand::CancelClose))
}

#[cfg(windows)]
fn hide(frame: &eframe::Frame) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    if let Ok(RawWindowHandle::Win32(window)) = frame.window_handle().map(|h| h.as_raw()) {
        let _ = unsafe { ShowWindow(HWND(window.hwnd.get() as *mut _), SW_HIDE) };
    }
}

#[cfg(not(windows))]
fn hide(_frame: &eframe::Frame) {}

#[cfg(feature = "screenshots")]
mod screenshots {
    use eframe::egui;

    /// Khi có file `<FC_SCREENSHOT>.want`, lưu khung hình đang vẽ vào `FC_SCREENSHOT` rồi xoá file đó.
    pub struct Watched(pub Box<dyn eframe::App>);

    impl eframe::App for Watched {
        fn update(&mut self, context: &egui::Context, frame: &mut eframe::Frame) {
            self.0.update(context, frame);
            context.request_repaint_after(std::time::Duration::from_millis(50));
            let Some(path) = std::env::var_os("FC_SCREENSHOT").map(std::path::PathBuf::from) else { return };
            let want = path.with_extension("want");
            let picture = context.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
            // Nhiều yêu cầu có thể trả về liền nhau; chỉ lưu ảnh đầu tiên.
            if let Some(picture) = picture.filter(|_| want.exists()) {
                let [w, h] = picture.size;
                let _ = image::save_buffer(&path, picture.as_raw(), w as u32, h as u32, image::ColorType::Rgba8);
                let _ = std::fs::remove_file(&want);
            } else if want.exists() {
                context.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
        }

        /// Đưa vào sự kiện chuột phím đọc từ `<FC_SCREENSHOT>.events`, mỗi khung hình một dòng.
        fn raw_input_hook(&mut self, context: &egui::Context, input: &mut egui::RawInput) {
            let Some(path) = std::env::var_os("FC_SCREENSHOT").map(|p| std::path::PathBuf::from(p).with_extension("events")) else { return };
            input.events.retain(|e| !matches!(e, egui::Event::PointerGone | egui::Event::PointerMoved(_)));
            let Ok(text) = std::fs::read_to_string(&path) else { return };
            let (line, rest) = text.split_once('\n').unwrap_or((&text, ""));
            let words: Vec<&str> = line.split_whitespace().collect();
            let number = |i: usize| words.get(i).and_then(|w| w.parse::<f32>().ok()).unwrap_or(0.0);
            let pos = egui::pos2(number(1), number(2));
            let held = |name: &str| words.iter().skip(1).any(|w| *w == name);
            let modifiers = egui::Modifiers { ctrl: held("ctrl"), command: held("ctrl"), shift: held("shift"), alt: held("alt"), ..Default::default() };
            input.modifiers = modifiers;
            input.focused = true;
            match words.first().copied() {
                Some("move") => input.events.push(egui::Event::PointerMoved(pos)),
                Some(way @ ("down" | "up")) => input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: way == "down", modifiers }),
                Some("drop") => input.dropped_files.push(egui::DroppedFile { path: Some(line[5..].trim_end().into()), ..Default::default() }),
                Some("text") => input.events.push(egui::Event::Text(line[5..].trim_end().to_owned())),
                Some("key") => {
                    if let Some(key) = words.get(1).and_then(|k| egui::Key::from_name(k)) {
                        for pressed in [true, false] {
                            input.events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
                        }
                    }
                }
                _ => {}
            }
            let _ = if rest.is_empty() { std::fs::remove_file(&path) } else { std::fs::write(&path, rest) };
            context.request_repaint();
        }

        fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
            self.0.on_exit(gl);
            // Giả một lần dọn chậm, để thử rằng cửa sổ vẫn mất ngay.
            let slow = std::env::var("FC_SLOW_EXIT").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
            std::thread::sleep(std::time::Duration::from_millis(slow));
        }
    }
}

fn window_icon() -> Option<egui::IconData> {
    let icon = include_bytes!("../../../../assets/ApplicationIcon.ico");
    let icon = image::load_from_memory_with_format(icon, image::ImageFormat::Ico).ok()?.into_rgba8();
    Some(egui::IconData { width: icon.width(), height: icon.height(), rgba: icon.into_raw() })
}

fn apply_style(context: &egui::Context) {
    context.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.selection.stroke.color = egui::Color32::WHITE;
        style.visuals.hyperlink_color = ACCENT;
        for size in style.text_styles.values_mut() {
            size.size = (size.size * 1.08).round();
        }
    });
}

impl App {
    fn go(&mut self, context: &egui::Context, next: Next) {
        match next {
            Next::Stay => {}
            Next::Close => context.send_viewport_cmd(egui::ViewportCommand::Close),
            Next::Home => self.screen = Screen::Home(home::Home::default()),
            Next::Recipes => self.open_settings(context, settings::Editor::show_recipes),
            #[cfg(windows)]
            Next::Keyboard => self.open_settings(context, settings::Editor::show_keyboard),
            #[cfg(windows)]
            Next::Typing => self.open_settings(context, settings::Editor::show_typing),
            #[cfg(windows)]
            Next::Awake => self.open_settings(context, settings::Editor::show_awake),
            Next::About => self.open_settings(context, settings::Editor::show_about),
            Next::Settings => {
                self.reload();
                let names = self.settings.presets.iter().map(|p| p.full_name()).chain(self.settings.recipes.iter().map(|r| r.name.clone()));
                self.fonts.ensure(context, names);
                let editor = settings::Editor::new(self.settings.clone(), self.settings_error.clone());
                self.screen = Screen::Settings(Box::new(editor));
                self.components.refresh();
                grow_window(context, egui::vec2(900.0, 640.0));
            }
            Next::Convert(jobs) => {
                self.fonts.ensure(context, jobs.iter().map(|j| j.input.to_string_lossy().into_owned()));
                self.screen = Screen::Convert(convert::Convert::start(context, &self.settings, jobs));
            }
        }
    }
}

impl App {
    /// Mở cài đặt ở một trang.
    fn open_settings(&mut self, context: &egui::Context, page: fn(&mut settings::Editor)) {
        self.go(context, Next::Settings);
        if let Screen::Settings(editor) = &mut self.screen {
            page(editor);
        }
    }

    /// Cửa sổ công cụ ghi thẳng vào thiết lập (ghim, logo của quy trình), nên đọc lại để không ghi đè mất.
    fn reload(&mut self) {
        if self.settings_error.is_none() {
            if let Ok(settings) = Settings::load() {
                self.settings = settings;
            }
        }
    }
}

fn grow_window(context: &egui::Context, wanted: egui::Vec2) {
    if let Some(current) = context.input(|i| i.viewport().inner_rect) {
        if current.width() < wanted.x || current.height() < wanted.y {
            context.send_viewport_cmd(egui::ViewportCommand::InnerSize(current.size().max(wanted)));
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.components.advance(context);
        self.fonts.follow_language(context);
        self.update.advance(context, self.settings.check_upgrade);
        if !matches!(self.screen, Screen::Settings(_)) {
            self.update.show(context);
        }
        if matches!(self.screen, Screen::Home(_)) && context.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true)))) {
            self.reload();
        }
        if self.asked.now(context) {
            let files = if let Screen::Home(home) = &self.screen { home.files() } else { &[] };
            let _ = crate::selection::open_command(files);
        }
        let next = match &mut self.screen {
            Screen::Home(home) => {
                self.fonts.ensure(context, home.files().iter().map(|f| f.to_string_lossy().into_owned()));
                home.show(context, &self.settings)
            }
            Screen::Convert(convert) => convert.show(context, &self.settings),
            Screen::Settings(editor) => {
                if editor.lists_languages() {
                    self.fonts.ensure(context, lang::ALL.iter().map(|l| l.name().to_owned()));
                }
                let next = editor.show(context, &mut self.components, &mut self.update);
                if let Some(saved) = editor.take_saved() {
                    self.settings = saved;
                    self.settings_error = None;
                }
                next
            }
        };
        self.go(context, next);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Screen::Convert(convert) = &mut self.screen {
            convert.stop();
        }
    }
}

/// Logo ba phím, thu sẵn về đúng số điểm ảnh sẽ vẽ để không bị răng cưa.
fn logo(ui: &mut egui::Ui, height: f32) {
    let pixels = (height * ui.ctx().pixels_per_point()).round() as u32;
    let id = egui::Id::new(("logo", pixels));
    let texture = ui.ctx().data(|d| d.get_temp::<egui::TextureHandle>(id)).or_else(|| {
        let picture = image::load_from_memory(include_bytes!("../../../../assets/logo.png")).ok()?;
        let picture = picture.resize(u32::MAX, pixels, image::imageops::FilterType::Lanczos3).into_rgba8();
        let size = [picture.width() as usize, picture.height() as usize];
        let texture = ui.ctx().load_texture("logo", egui::ColorImage::from_rgba_unmultiplied(size, &picture), egui::TextureOptions::LINEAR);
        ui.ctx().data_mut(|d| d.insert_temp(id, texture.clone()));
        Some(texture)
    });
    if let Some(texture) = texture {
        let size = texture.size_vec2() * (height / texture.size_vec2().y);
        ui.add(egui::Image::new((texture.id(), size)).alt_text("Ctrl-Alt-Kit"));
    }
}

fn title_bar(ui: &mut egui::Ui, title: &str, buttons: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.heading(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), buttons);
    });
    ui.add_space(4.0);
}

/// Như `hold_keys`, cho `id` là một ô có thật đã vẽ trong khung hình này. Xin tiêu điểm làm mất khoá phím, nên phải đặt lại ngay sau đó.
pub(crate) fn take_keys(context: &egui::Context, id: egui::Id) {
    context.memory_mut(|m| {
        m.request_focus(id);
        m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true });
    });
}

/// Giữ bàn phím cho `id`, kể cả Tab, Esc và các phím mũi tên mà egui vốn dùng để chuyển giữa các nút.
pub(crate) fn hold_keys(context: &egui::Context, id: egui::Id) {
    // egui bỏ tiêu điểm của `id` không thuộc ô nào được vẽ trong khung hình, nên phải khai như một ô không có diện tích.
    context.check_for_id_clash(id, egui::Rect::ZERO, "keys");
    context.memory_mut(|m| {
        m.interested_in_focus(id, egui::LayerId::background());
    });
    take_keys(context, id);
    // egui chỉ nhận việc giữ phím từ khung hình thứ hai, nên phải vẽ thêm một lần kẻo phím Tab kế tiếp đi lạc.
    if !context.memory(|m| m.had_focus_last_frame(id)) {
        context.request_repaint();
    }
}

fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(egui::Color32::WHITE)).fill(ACCENT)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn show_in_folder(path: &Path) {
    let path = path.to_owned();
    // Trình quản lý file chưa chạy thì phải đợi nó mở.
    std::thread::spawn(move || fc_engine::platform::show_in_folder(&path));
}

#[cfg(target_os = "macos")]
fn show_in_folder(path: &Path) {
    let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
}

#[cfg(windows)]
fn show_in_folder(path: &Path) {
    use std::os::windows::process::CommandExt;
    // explorer.exe có cú pháp riêng: phần đường dẫn phải nằm trong ngoặc kép, sau "/select,".
    let argument = format!("/select,\"{}\"", path.display());
    let _ = std::process::Command::new(windows_folder().join("explorer.exe")).raw_arg(argument).spawn();
}

/// Chương trình của Windows phải gọi bằng đường dẫn đủ: chỉ có tên thì file cùng tên nằm cạnh bản portable được chạy trước.
#[cfg(windows)]
pub fn windows_folder() -> PathBuf {
    std::env::var_os("SystemRoot").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn settings_button(ui: &mut egui::Ui) -> bool {
    ui.button(t(T::Settings)).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_keys_never_reach_the_buttons() {
        let list = egui::Id::new("list");
        never_leaves(list, |context| hold_keys(context, list));
        let cell = egui::Id::new("cell");
        never_leaves(cell, |context| {
            egui::TopBottomPanel::bottom("cell").show(context, |ui| ui.add(egui::TextEdit::multiline(&mut String::new()).id(cell)));
            take_keys(context, cell);
        });
    }

    #[test]
    fn closing_waits_for_questions() {
        let close = || {
            let mut input = egui::RawInput::default();
            input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
            input
        };
        let context = egui::Context::default();
        let _ = context.run(egui::RawInput::default(), |context| assert!(!leaves(context)));
        let _ = context.run(close(), |context| {
            assert!(leaves(context));
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            assert!(!leaves(context));
        });
        let _ = context.run(egui::RawInput::default(), |context| assert!(!leaves(context)));
    }

    fn never_leaves(list: egui::Id, hold: impl Fn(&egui::Context)) {
        let context = egui::Context::default();
        // Bấm Tab ở khung hình thứ mấy cũng không được chuyển sang nút.
        for frame in 0..12 {
            let pressed = frame >= 2;
            let key = egui::Event::Key { key: [egui::Key::Tab, egui::Key::ArrowUp, egui::Key::Escape][frame % 3], physical_key: None, pressed, repeat: false, modifiers: Default::default() };
            let input = egui::RawInput { events: vec![key], ..Default::default() };
            let _ = context.run(input, |context| {
                hold(context);
                egui::CentralPanel::default().show(context, |ui| (ui.button("a"), ui.button("b")));
                assert_eq!(context.memory(|m| m.focused()), Some(list), "{frame}");
            });
        }
    }
}
