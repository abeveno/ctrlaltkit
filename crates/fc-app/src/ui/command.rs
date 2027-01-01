//! Ô lệnh: bấm Ctrl+Alt+K ở bất cứ đâu, gõ điều muốn làm với file đang chọn.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use eframe::egui::{self, Key, Modifiers, RichText, vec2};
use fc_capture::{config::Config, output, tr};
use fc_model::Settings;
use fc_model::tools::Selection;
use image::RgbaImage;

use super::home::launch_with;
use super::{ACCENT, FAILURE, file_name, fonts};
use crate::command::{Entry, Habits, Target, entries, kind_of, search};
use crate::launch::composed;
use crate::selection::{self, Asked};

const WIDTH: f32 = 640.0;
const ROW: f32 = 36.0;
const ROWS: usize = 9;

/// Thứ mà các việc sẽ làm với nó.
enum Subject {
    Nothing,
    Files(Vec<PathBuf>),
    /// Vừa chép: chỉ ghi ra file khi người dùng thật sự chọn một việc.
    Picture(RgbaImage),
    Text(String),
}

impl Subject {
    /// Thứ đang nằm trong clipboard.
    fn copied() -> Subject {
        let copied = output::clipboard_files();
        if !copied.is_empty() {
            return Subject::Files(copied);
        }
        if let Some(picture) = output::clipboard_image() {
            return Subject::Picture(picture);
        }
        output::clipboard_text().map_or(Subject::Nothing, Subject::Text)
    }

    fn selection(&self) -> Selection {
        match self {
            Subject::Nothing => Selection::default(),
            Subject::Files(files) => Selection::of(files),
            Subject::Picture(_) => Selection { extensions: vec!["png".into()], files: 1, folders: 0 },
            Subject::Text(_) => Selection { extensions: vec!["txt".into()], files: 1, folders: 0 },
        }
    }

    fn summary(&self) -> String {
        match self {
            Subject::Nothing => tr("No file selected", "Chưa chọn file nào").to_owned(),
            Subject::Files(files) if files.len() == 1 => file_name(&files[0]),
            Subject::Files(files) => {
                let names: Vec<String> = files.iter().take(20).map(|f| file_name(f)).collect();
                format!("{} {}: {}", files.len(), tr("items", "mục"), names.join(", "))
            }
            Subject::Picture(image) => format!("{} ({} x {})", tr("Copied picture", "Ảnh vừa chép"), image.width(), image.height()),
            Subject::Text(text) => format!("{}: {}", tr("Copied text", "Chữ vừa chép"), text.trim().chars().take(200).map(|c| if c.is_control() { ' ' } else { c }).collect::<String>()),
        }
    }

    /// Công cụ chỉ làm việc với file, nên thứ vừa chép được ghi vào thư mục Ảnh hoặc Tài liệu, nơi kết quả cũng sẽ nằm.
    fn files(&self) -> Result<Vec<PathBuf>> {
        Ok(match self {
            Subject::Nothing => Vec::new(),
            Subject::Files(files) => files.clone(),
            Subject::Picture(image) => vec![output::save_automatically(image, "Clipboard", &Config::load())?],
            Subject::Text(text) => {
                let folder = Path::new(&fc_engine::platform::template_context().documents).join("Ctrl-Alt-Kit");
                std::fs::create_dir_all(&folder)?;
                let path = output::automatic_path(&folder, "(f) (d:yyyy-MM-dd HH.mm.ss)", "Clipboard", "txt");
                std::fs::write(&path, text)?;
                vec![path]
            }
        })
    }
}

/// Việc mở sau khi ô lệnh đã đóng hẳn, để nó không lọt vào ảnh chụp.
type Later = Arc<Mutex<Option<Vec<String>>>>;

/// `ask`: không có file thì hỏi cửa sổ đang đứng trước xem nó đang chọn gì.
pub fn run(files: Vec<PathBuf>, ask: bool) -> ExitCode {
    if files.is_empty() && ask && selection::hand_over() {
        return ExitCode::SUCCESS;
    }
    // Tìm trong lúc cửa sổ đang được dựng; phải biết cửa sổ nào đang đứng trước khi ô lệnh che nó.
    let (sender, subject) = channel();
    if files.is_empty() {
        #[cfg(windows)]
        fc_capture::screen::enable_dpi_awareness();
        let (ready, started) = channel();
        std::thread::spawn(move || {
            let files = if ask { selection::in_explorer() } else { Vec::new() };
            let _ = ready.send(());
            let _ = sender.send(if files.is_empty() { Subject::copied() } else { Subject::Files(files) });
        });
        let _ = started.recv();
    } else {
        let _ = sender.send(Subject::Files(files));
    }
    let later = Later::default();
    let shared = Arc::clone(&later);
    let height = 132.0 + ROW * ROWS as f32;
    let mut viewport = egui::ViewportBuilder::default().with_title("Ctrl-Alt-Kit").with_inner_size([WIDTH, height]).with_resizable(false).with_decorations(false).with_always_on_top();
    if let Some(position) = position() {
        viewport = viewport.with_position(position);
    }
    let centered = position().is_none();
    let code = super::open_viewport("Ctrl-Alt-Kit", viewport, centered, move |context| Box::new(Window::new(context, subject, shared)));
    if let Some(arguments) = later.lock().ok().and_then(|mut l| l.take()) {
        if let Err(error) = crate::launch::launch(arguments) {
            crate::print_error(&format!("{error:#}"));
        }
    }
    code
}

/// Giữa màn hình có con trỏ, hơi cao lên trên.
#[cfg(windows)]
fn position() -> Option<egui::Pos2> {
    use fc_capture::screen;
    let monitor = screen::monitor_at(screen::cursor_position());
    let (left, top, width, height) = (monitor.work.left as f32, monitor.work.top as f32, monitor.work.width() as f32, monitor.work.height() as f32);
    Some(egui::pos2((left + (width - WIDTH * monitor.scale) / 2.0) / monitor.scale, (top + height * 0.18) / monitor.scale))
}

#[cfg(not(windows))]
fn position() -> Option<egui::Pos2> {
    None
}

struct Window {
    waiting: Option<Receiver<Subject>>,
    subject: Subject,
    settings: Settings,
    habits: Habits,
    all: Vec<Entry>,
    found: Vec<Entry>,
    text: String,
    selected: usize,
    /// Dòng đang chọn vừa đổi bằng phím: cuộn tới nó.
    follow: bool,
    /// Đã từng đứng trước; mất vị trí đó là người dùng bấm ra ngoài.
    focused: bool,
    error: Option<String>,
    later: Later,
    /// Bấm Ctrl+Alt+K lần nữa thì đóng.
    again: Asked,
    fonts: fonts::Fonts,
}

impl Window {
    fn new(context: &egui::Context, subject: Receiver<Subject>, later: Later) -> Window {
        let mut window = Window {
            waiting: Some(subject),
            subject: Subject::Nothing,
            settings: Settings::load().unwrap_or_else(|_| Settings::defaults()),
            habits: Habits::load(),
            all: Vec::new(),
            found: Vec::new(),
            text: String::new(),
            selected: 0,
            follow: false,
            focused: false,
            error: None,
            later,
            again: Asked::new(context),
            fonts: fonts::Fonts::install(context),
        };
        window.advance(context);
        window
    }

    fn set_subject(&mut self, context: &egui::Context, subject: Subject) {
        self.subject = subject;
        self.all = entries(&self.subject.selection(), &self.settings);
        self.fonts.ensure(context, [self.subject.summary()].into_iter().chain(self.all.iter().map(|e| e.title.clone())));
        self.refresh(context);
    }

    fn refresh(&mut self, context: &egui::Context) {
        let chosen = matches!(self.subject, Subject::Files(_));
        self.found = search(&self.all, &self.text, &self.habits, &kind_of(&self.subject.selection()), chosen);
        self.fonts.ensure(context, self.found.iter().take(40).map(Entry::detail));
        (self.selected, self.follow) = (0, true);
    }

    fn advance(&mut self, context: &egui::Context) {
        if let Some(subject) = self.waiting.as_ref().and_then(|w| w.try_recv().ok()) {
            self.waiting = None;
            self.set_subject(context, subject);
        } else if self.waiting.is_some() {
            context.request_repaint_after(std::time::Duration::from_millis(15));
        }
    }

    fn start(&mut self, context: &egui::Context, index: usize) {
        let Some(entry) = self.found.get(index).cloned() else { return };
        match self.launch(&entry) {
            Ok(()) => {
                Habits::remember(&kind_of(&self.subject.selection()), &entry.key());
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    fn launch(&self, entry: &Entry) -> Result<()> {
        match &entry.target {
            Target::App(app) => {
                if app.arguments[0] == "--capture-now" {
                    if let Ok(mut later) = self.later.lock() {
                        *later = Some(app.arguments.iter().map(|a| a.to_string()).collect());
                    }
                    return Ok(());
                }
                // Mở cửa sổ của ứng dụng thì chỉ đưa vào file mà người dùng thật sự đang chọn.
                let files = if app.takes_files() && matches!(self.subject, Subject::Files(_)) { self.subject.files()? } else { Vec::new() };
                launch_with(app.arguments, &files)
            }
            Target::Recipe(name) => launch_with(&["--recipe", name], &self.subject.files()?),
            Target::Preset(name) => launch_with(&["--conversion-preset", name], &self.subject.files()?),
            Target::Tool(tool) => {
                let mut options: Vec<String> = entry.options.iter().map(|(key, value)| format!("{key}={value}")).collect();
                if let Subject::Text(text) = &self.subject {
                    if tool.id == "qr" && text.len() < 2000 {
                        options.push(format!("text={}", text.trim()));
                    }
                }
                let mut arguments = vec!["--tool", tool.id];
                options.iter().for_each(|o| arguments.extend(["--option", o]));
                launch_with(&arguments, &self.subject.files()?)
            }
        }
    }

    fn keys(&mut self, context: &egui::Context) {
        let pressed = |key| context.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let last = self.found.len().saturating_sub(1);
        let before = self.selected;
        if pressed(Key::ArrowDown) {
            self.selected = if self.selected >= last { 0 } else { self.selected + 1 };
        }
        if pressed(Key::ArrowUp) {
            self.selected = if self.selected == 0 { last } else { self.selected - 1 };
        }
        if pressed(Key::PageDown) {
            self.selected = (self.selected + ROWS - 1).min(last);
        }
        if pressed(Key::PageUp) {
            self.selected = self.selected.saturating_sub(ROWS - 1);
        }
        self.follow |= self.selected != before;
        if pressed(Key::Enter) {
            self.start(context, self.selected);
        }
        if pressed(Key::Escape) {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn list(&mut self, ui: &mut egui::Ui) -> Option<usize> {
        let mut clicked = None;
        let mut area = egui::ScrollArea::vertical().auto_shrink(false).max_height(ROW * ROWS as f32);
        if std::mem::take(&mut self.follow) {
            // Giữ dòng đang chọn trong khung nhìn mà không giật khi nó vốn đã nằm trong đó.
            let id = ui.make_persistent_id(egui::Id::new("commands"));
            let offset = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
            let top = self.selected as f32 * ROW;
            area = area.vertical_scroll_offset(offset.clamp((top - ROW * (ROWS - 1) as f32).max(0.0), top));
        }
        let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        ui.spacing_mut().item_spacing.y = 0.0;
        let id = ui.make_persistent_id(egui::Id::new("commands"));
        let output = area.show_rows(ui, ROW, self.found.len(), |ui, rows| {
            for index in rows {
                let entry = &self.found[index];
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), egui::Sense::click());
                if response.hovered() && moved {
                    self.selected = index;
                }
                let active = self.selected == index;
                if active {
                    ui.painter().rect_filled(rect.shrink2(vec2(6.0, 1.0)), 6.0, ACCENT);
                }
                let (strong, weak) = if active { (egui::Color32::WHITE, egui::Color32::from_white_alpha(200)) } else { (ui.visuals().strong_text_color(), ui.visuals().weak_text_color()) };
                let font = egui::FontId::proportional(15.5);
                let kind = ui.painter().text(rect.right_center() - vec2(18.0, 0.0), egui::Align2::RIGHT_CENTER, entry.kind(), egui::FontId::proportional(12.5), weak);
                let mut text = egui::text::LayoutJob::default();
                text.append(&entry.title, 0.0, egui::TextFormat::simple(font.clone(), strong));
                let detail = entry.detail();
                if !detail.is_empty() {
                    text.append(&detail, 12.0, egui::TextFormat::simple(font, if active { egui::Color32::WHITE } else { ACCENT }));
                }
                text.wrap = egui::text::TextWrapping::truncate_at_width(kind.left() - rect.left() - 32.0);
                let text = ui.painter().layout_job(text);
                ui.painter().galley(egui::pos2(rect.left() + 18.0, rect.center().y - text.size().y / 2.0), text, strong);
                if response.clicked() {
                    clicked = Some(index);
                }
            }
        });
        ui.data_mut(|d| d.insert_temp(id, output.state.offset.y));
        clicked
    }
}

impl eframe::App for Window {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.advance(context);
        let dropped: Vec<PathBuf> = context.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.as_deref().map(composed)).collect());
        if !dropped.is_empty() {
            self.set_subject(context, Subject::Files(dropped));
        }
        let now = context.input(|i| i.viewport().focused.unwrap_or(false));
        self.focused |= now;
        // Khi chụp thử giao diện thì cửa sổ không bao giờ được đứng trước.
        if (self.focused && !now && !cfg!(feature = "screenshots")) || self.again.now(context) {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.keys(context);

        let frame = egui::Frame::new().fill(context.style().visuals.panel_fill).stroke(egui::Stroke::new(1.0, ACCENT));
        egui::CentralPanel::default().frame(frame).show(context, |ui| {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                let hint = if matches!(self.subject, Subject::Nothing) { tr("What do you want to do?", "Bạn muốn làm gì?") } else { tr("What do you want to do with it?", "Bạn muốn làm gì với nó?") };
                let edit = egui::TextEdit::singleline(&mut self.text).hint_text(hint).font(egui::FontId::proportional(20.0)).frame(false).desired_width(WIDTH - 40.0);
                let response = ui.add(edit);
                response.request_focus();
                if response.changed() {
                    self.error = None;
                    self.refresh(context);
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                if !matches!(self.subject, Subject::Nothing) && ui.add(egui::Button::new("×").small().frame(false)).on_hover_text(tr("Not these", "Bỏ thứ này ra")).clicked() {
                    self.set_subject(context, Subject::Nothing);
                }
                ui.add(egui::Label::new(RichText::new(self.subject.summary()).weak()).truncate());
            });
            ui.add_space(4.0);
            ui.separator();
            if let Some(index) = self.list(ui) {
                self.start(context, index);
            }
            if self.found.is_empty() && self.waiting.is_none() {
                let rect = ui.min_rect();
                ui.painter().text(egui::pos2(rect.center().x, rect.center().y), egui::Align2::CENTER_CENTER, tr("Nothing matches.", "Không có việc nào khớp."), egui::FontId::proportional(15.0), ui.visuals().weak_text_color());
            }
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                match &self.error {
                    Some(error) => drop(ui.colored_label(FAILURE, error)),
                    None => drop(ui.weak(RichText::new(tr("↑ ↓ choose    Enter open    Esc close", "↑ ↓ chọn    Enter mở    Esc đóng")).size(12.0))),
                }
            });
        });
    }
}
