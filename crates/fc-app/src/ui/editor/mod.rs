//! Trình chỉnh sửa ảnh chụp: nhiều thẻ, chú thích, hiệu ứng và gửi đi nơi khác.

pub mod canvas;
mod document;
mod effect;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::Result;
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use fc_capture::annotate::{self, Dash, Kind, Object, Style};
use fc_capture::config::{Config, Mode};
use fc_capture::{effects, icons, ocr, output, tools, tr};
use fc_engine::office::OfficeApp;
use image::RgbaImage;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SHIFT, VK_V};

use super::{FAILURE, fonts, primary_button};
use crate::ipc::{self, Item};
use canvas::{Canvas, DRAWING, Icons, Tool, kind_name};
use document::{Document, PROJECT};
use effect::{Answer, Dialog, Effect};

pub const WINDOW: &str = "FileConverterEditorInbox";

/// Đưa file cho cửa sổ đang mở, hoặc mở cửa sổ mới.
pub fn run(items: Vec<Item>) -> ExitCode {
    if ipc::send(WINDOW, &items) {
        return ExitCode::SUCCESS;
    }
    std::thread::spawn(annotate::preload_fonts);
    super::open_window(tr("Editor - Ctrl-Alt-Kit", "Chỉnh sửa ảnh - Ctrl-Alt-Kit"), [1180.0, 780.0], move |context| Box::new(Editor::new(context, items)))
}

pub fn picture_dialog() -> rfd::FileDialog {
    let extensions = ["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff", "tga", "avif", "heic", "ico", "svg", "psd", "jxl", PROJECT];
    rfd::FileDialog::new().add_filter(tr("Pictures", "Ảnh"), &extensions).add_filter(tr("All files", "Mọi file"), &["*"])
}

struct Page {
    document: Document,
    canvas: Canvas,
}

/// Kết quả của việc chạy ở luồng khác.
enum Report {
    Text(String),
    Error(String),
    Recognized(String),
}

enum Closing {
    Page(usize),
    Everything,
}

struct Editor {
    pages: Vec<Page>,
    current: usize,
    config: Config,
    fonts: fonts::Fonts,
    icons: Icons,
    dialog: Option<Dialog>,
    recognized: Option<String>,
    information: Option<String>,
    closing: Option<Closing>,
    allow_close: bool,
    message: Option<(String, bool)>,
    inbox: Receiver<Vec<Item>>,
    reports: (Sender<Report>, Receiver<Report>),
    paste_held: bool,
    pointer: Option<[f32; 2]>,
}

fn shortcut(modifiers: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(modifiers, key)
}

const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::S);
const SAVE_AS: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL.plus(Modifiers::SHIFT), Key::S);
const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::O);
const PRINT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::P);
const CLOSE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::W);
const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::Z);
const REDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::Y);
const DUPLICATE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::D);

impl Editor {
    fn new(context: &egui::Context, items: Vec<Item>) -> Editor {
        let wake = context.clone();
        let mut editor = Editor {
            pages: Vec::new(),
            current: 0,
            config: Config::load(),
            fonts: fonts::Fonts::install(context),
            icons: Icons::default(),
            dialog: None,
            recognized: None,
            information: None,
            closing: None,
            allow_close: false,
            message: None,
            inbox: ipc::listen(WINDOW, move || {
                wake.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                wake.send_viewport_cmd(egui::ViewportCommand::Focus);
                wake.request_repaint();
            }),
            reports: channel(),
            paste_held: false,
            pointer: None,
        };
        editor.open(items);
        editor
    }

    fn add(&mut self, document: Document) {
        // Trang trống đang mở thì thay luôn.
        self.finish_page();
        self.pages.push(Page { document, canvas: Canvas::new(self.config.editor_style.clone(), self.config.marker_style.clone()) });
        self.current = self.pages.len() - 1;
        self.dialog = None;
    }

    fn open(&mut self, items: Vec<Item>) {
        for item in items {
            match Document::open(&item.path) {
                Ok(mut document) => {
                    if item.captured {
                        output::remove_temporary(&item.path);
                        document.path = None;
                        document.title = item.title;
                        document.unsaved = true;
                    }
                    self.add(document);
                }
                Err(error) => self.message = Some((format!("{}: {error:#}", item.path.display()), true)),
            }
        }
    }

    fn finish_page(&mut self) {
        if let Some(page) = self.pages.get_mut(self.current) {
            page.canvas.finish(&mut page.document.objects);
            page.document.commit();
        }
    }

    fn page(&mut self) -> Option<&mut Page> {
        self.pages.get_mut(self.current)
    }

    fn report(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.message = Some((format!("{error:#}"), true));
        }
    }

    /// Chạy việc có thể lâu ở luồng khác, với ảnh đã gộp các hình.
    fn background(&mut self, context: &egui::Context, work: impl FnOnce(RgbaImage, String) -> Result<Report> + Send + 'static) {
        self.finish_page();
        let Some(page) = self.page() else { return };
        let (base, objects, title) = (Arc::clone(&page.document.base), page.document.objects.clone(), page.document.title.clone());
        let (sender, context) = (self.reports.0.clone(), context.clone());
        self.message = Some((tr("Working...", "Đang xử lý...").into(), false));
        std::thread::spawn(move || {
            let _com = fc_engine::platform::ComGuard::multithreaded();
            let report = work(annotate::flatten(&base, &objects), title).unwrap_or_else(|e| Report::Error(format!("{e:#}")));
            let _ = sender.send(report);
            context.request_repaint();
        });
    }

    fn save(&mut self, choose: bool) -> bool {
        self.finish_page();
        let quality = self.config.quality;
        let (folder, template, format) = (self.config.picture_folder(), self.config.template.clone(), self.config.format.clone());
        let Some(page) = self.page() else { return false };
        let known = page.document.path.clone().filter(|p| {
            let extension = fc_model::paths::extension_of(p);
            !choose && !page.document.animated && (output::FORMATS.contains(&extension.as_str()) || extension == PROJECT || extension == "jpeg" || extension == "tif")
        });
        let path = known.or_else(|| {
            let suggested = page.document.path.as_ref().map_or_else(|| output::automatic_path(&folder, &template, &page.document.title, &format), |p| p.with_extension(&format));
            let _ = suggested.parent().map(std::fs::create_dir_all);
            let mut dialog = rfd::FileDialog::new().set_file_name(suggested.file_name().unwrap_or_default().to_string_lossy());
            if let Some(folder) = suggested.parent() {
                dialog = dialog.set_directory(folder);
            }
            // Định dạng hay dùng đứng đầu danh sách.
            let mut formats: Vec<&str> = output::FORMATS.to_vec();
            formats.sort_by_key(|f| *f != format);
            for name in formats {
                let extensions: &[&str] = if name == "jpg" { &["jpg", "jpeg"] } else { &[name] };
                dialog = dialog.add_filter(name.to_uppercase(), extensions);
            }
            dialog.add_filter(tr("Project (keeps objects editable)", "Dự án (giữ các hình để sửa tiếp)"), &[PROJECT]).save_file()
        });
        let Some(path) = path else { return false };
        match page.document.save(&path, quality) {
            Ok(()) => {
                self.message = Some((format!("{} {}", tr("Saved:", "Đã lưu:"), path.display()), false));
                true
            }
            Err(error) => {
                self.message = Some((format!("{error:#}"), true));
                false
            }
        }
    }

    fn save_quickly(&mut self) {
        self.finish_page();
        let config = self.config.clone();
        let Some(page) = self.page() else { return };
        let extension = if output::FORMATS.contains(&config.format.as_str()) { config.format.as_str() } else { "png" };
        let path = output::automatic_path(&config.picture_folder(), &config.template, &page.document.title, extension);
        let result = page.document.save(&path, config.quality);
        if result.is_ok() {
            self.message = Some((format!("{} {}", tr("Saved:", "Đã lưu:"), path.display()), false));
        }
        self.report(result);
    }

    fn save_all_as_pdf(&mut self) {
        self.finish_page();
        let Some(path) = rfd::FileDialog::new().add_filter("PDF", &["pdf"]).set_file_name("Captures.pdf").save_file() else { return };
        let images: Vec<_> = self.pages.iter().map(|p| p.document.flattened()).collect();
        let result = output::save_pdf(&images, &path);
        if result.is_ok() {
            self.message = Some((format!("{} {}", tr("Saved:", "Đã lưu:"), path.display()), false));
        }
        self.report(result);
    }

    fn join_all(&mut self, vertical: bool) {
        self.finish_page();
        let images: Vec<_> = self.pages.iter().map(|p| p.document.flattened()).collect();
        if let Some(image) = effects::join(&images, vertical, 8, [255; 4]) {
            self.add(Document::new(image, tr("Joined", "Ảnh ghép").into(), None, true));
        }
    }

    fn copy(&mut self) {
        self.finish_page();
        let Some(page) = self.page() else { return };
        let image = page.document.flattened();
        let image = match page.canvas.area {
            Some(area) => cut(&image, area),
            None => image,
        };
        let result = output::copy_image(&image);
        if result.is_ok() {
            self.message = Some((tr("Copied to the clipboard.", "Đã chép vào clipboard.").into(), false));
        }
        self.report(result);
    }

    /// Dán ảnh thành một hình dời được; giữ Shift thì mở thành thẻ mới.
    fn paste(&mut self, new_page: bool) {
        let Some(image) = output::clipboard_image() else {
            self.message = Some((tr("There is no picture in the clipboard.", "Trong clipboard không có ảnh.").into(), true));
            return;
        };
        if new_page || self.pages.is_empty() {
            self.add(Document::new(image, "Clipboard".into(), None, true));
        } else {
            self.insert_picture(&image);
        }
    }

    fn insert_picture(&mut self, image: &RgbaImage) {
        let Ok(png) = output::png_bytes(image) else { return };
        let Some(page) = self.page() else { return };
        let mut object = Object::new(Kind::Image, [10.0, 10.0], Style::default());
        object.b = [10.0 + image.width() as f32, 10.0 + image.height() as f32];
        object.image = Some(Arc::new(png));
        page.canvas.insert(object, &mut page.document.objects);
    }

    /// Đổi ảnh đã gộp các hình.
    fn transform(&mut self, change: impl FnOnce(&RgbaImage) -> RgbaImage) {
        self.finish_page();
        if let Some(page) = self.page() {
            let image = change(&page.document.flattened());
            page.document.replace(image);
            page.canvas.reset();
        }
    }

    fn start_effect(&mut self, effect: Effect) {
        self.finish_page();
        if let Some(page) = self.page() {
            let image = Arc::new(page.document.flattened());
            self.dialog = Some(Dialog::new(effect, image));
        }
    }

    fn close_page(&mut self, index: usize) {
        if index < self.pages.len() {
            self.pages.remove(index);
            if self.current > index || self.current >= self.pages.len() {
                self.current = self.current.saturating_sub(1);
            }
            self.dialog = None;
        }
    }

    fn ask_to_close(&mut self, index: usize) {
        self.finish_page();
        match self.pages.get(index) {
            Some(page) if page.document.unsaved => self.closing = Some(Closing::Page(index)),
            Some(_) => self.close_page(index),
            None => {}
        }
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        let context = ui.ctx().clone();
        let has_page = !self.pages.is_empty();
        let item = |ui: &mut egui::Ui, enabled: bool, text: &str, key: Option<KeyboardShortcut>| -> bool {
            let mut button = egui::Button::new(text);
            if let Some(key) = key {
                button = button.shortcut_text(ui.ctx().format_shortcut(&key));
            }
            let clicked = ui.add_enabled(enabled, button).clicked();
            if clicked {
                ui.close_menu();
            }
            clicked
        };
        egui::menu::bar(ui, |ui| {
            ui.menu_button(tr("File", "File"), |ui| {
                if item(ui, true, tr("Open...", "Mở..."), Some(OPEN)) {
                    self.choose_files();
                }
                if item(ui, has_page, tr("Save", "Lưu"), Some(SAVE)) {
                    self.save(false);
                }
                if item(ui, has_page, tr("Save as...", "Lưu thành..."), Some(SAVE_AS)) {
                    self.save(true);
                }
                if item(ui, has_page, tr("Quick save (automatic name)", "Lưu nhanh (tự đặt tên)"), None) {
                    self.save_quickly();
                }
                if item(ui, has_page, tr("Save all tabs as one PDF...", "Lưu mọi thẻ thành một PDF..."), None) {
                    self.save_all_as_pdf();
                }
                ui.separator();
                if item(ui, has_page, tr("Print...", "In..."), Some(PRINT)) {
                    self.print(&context);
                }
                if item(ui, has_page, tr("Close tab", "Đóng thẻ"), Some(CLOSE)) {
                    self.ask_to_close(self.current);
                }
            });
            ui.menu_button(tr("Edit", "Sửa"), |ui| {
                let (undo, redo) = self.pages.get(self.current).map_or((false, false), |p| (p.document.can_undo(), p.document.can_redo()));
                if item(ui, undo, tr("Undo", "Hoàn tác"), Some(UNDO)) {
                    self.step(true);
                }
                if item(ui, redo, tr("Redo", "Làm lại"), Some(REDO)) {
                    self.step(false);
                }
                ui.separator();
                if item(ui, has_page, tr("Copy picture", "Chép ảnh"), Some(shortcut(Modifiers::CTRL, Key::C))) {
                    self.copy();
                }
                if item(ui, true, tr("Paste picture", "Dán ảnh"), Some(shortcut(Modifiers::CTRL, Key::V))) {
                    self.paste(false);
                }
                if item(ui, true, tr("Paste as a new tab", "Dán thành thẻ mới"), Some(shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::V))) {
                    self.paste(true);
                }
                if item(ui, has_page, tr("Insert a picture...", "Chèn ảnh..."), None) {
                    if let Some(path) = picture_dialog().pick_file() {
                        match output::open(&path) {
                            Ok(image) => self.insert_picture(&image),
                            Err(error) => self.message = Some((format!("{error:#}"), true)),
                        }
                    }
                }
                ui.separator();
                let selected = self.pages.get(self.current).is_some_and(|p| p.canvas.selected.is_some());
                if item(ui, selected, tr("Duplicate object", "Nhân đôi hình"), Some(DUPLICATE)) {
                    self.edit_object(ObjectAction::Duplicate);
                }
                if item(ui, selected, tr("Bring to front", "Đưa lên trên cùng"), None) {
                    self.edit_object(ObjectAction::Front);
                }
                if item(ui, selected, tr("Send to back", "Đưa xuống dưới cùng"), None) {
                    self.edit_object(ObjectAction::Back);
                }
                if item(ui, selected, tr("Delete object", "Xoá hình"), Some(shortcut(Modifiers::NONE, Key::Delete))) {
                    self.edit_object(ObjectAction::Delete);
                }
            });
            ui.menu_button(tr("Image", "Ảnh"), |ui| {
                if item(ui, has_page, tr("Resize...", "Đổi kích thước..."), None) {
                    let (width, height) = self.pages[self.current].document.base.dimensions();
                    self.start_effect(Effect::Resize { width, height, keep_ratio: true });
                }
                if item(ui, has_page, tr("Canvas size...", "Mở rộng khung..."), None) {
                    self.start_effect(Effect::Canvas { left: 0, top: 0, right: 0, bottom: 0, color: [255; 4] });
                }
                ui.separator();
                if item(ui, has_page, tr("Rotate right", "Xoay phải"), None) {
                    self.transform(image::imageops::rotate90);
                }
                if item(ui, has_page, tr("Rotate left", "Xoay trái"), None) {
                    self.transform(image::imageops::rotate270);
                }
                if item(ui, has_page, tr("Rotate 180°", "Xoay 180°"), None) {
                    self.transform(image::imageops::rotate180);
                }
                if item(ui, has_page, tr("Rotate by any angle...", "Xoay góc bất kỳ..."), None) {
                    self.start_effect(Effect::Rotate { degrees: 0.0, background: [255; 4] });
                }
                if item(ui, has_page, tr("Flip horizontally", "Lật ngang"), None) {
                    self.transform(image::imageops::flip_horizontal);
                }
                if item(ui, has_page, tr("Flip vertically", "Lật dọc"), None) {
                    self.transform(image::imageops::flip_vertical);
                }
                ui.separator();
                let several = self.pages.len() > 1;
                if item(ui, several, tr("Join all tabs side by side", "Ghép mọi thẻ theo chiều ngang"), None) {
                    self.join_all(false);
                }
                if item(ui, several, tr("Join all tabs top to bottom", "Ghép mọi thẻ theo chiều dọc"), None) {
                    self.join_all(true);
                }
                ui.separator();
                if item(ui, has_page, tr("Information", "Thông tin ảnh"), None) {
                    self.show_information();
                }
            });
            ui.menu_button(tr("Effects", "Hiệu ứng"), |ui| {
                let simple: [(&str, Change); 4] = [
                    (tr("Grayscale", "Đen trắng"), effects::grayscale),
                    (tr("Sepia", "Màu nâu cổ"), effects::sepia),
                    (tr("Negative", "Âm bản"), effects::negative),
                    (tr("Pencil sketch", "Phác hoạ bút chì"), effects::sketch),
                ];
                for (name, change) in simple {
                    if item(ui, has_page, name, None) {
                        self.transform(change);
                    }
                }
                ui.separator();
                if let Some(page) = self.pages.get(self.current) {
                    let list = Effect::starting_points(&page.document.base, page.canvas.area, &self.config.editor_style);
                    for effect in list {
                        if item(ui, true, &format!("{}...", effect.title()), None) {
                            self.start_effect(effect);
                        }
                    }
                }
            });
            ui.menu_button(tr("Send to", "Gửi tới"), |ui| {
                if item(ui, has_page, tr("Pin to screen", "Ghim lên màn hình"), None) {
                    self.background(&context, |image, title| {
                        let path = output::temporary_png(&image)?;
                        std::process::Command::new(std::env::current_exe()?).arg("--pin").arg(path).arg("--title").arg(title).spawn()?;
                        Ok(Report::Text(String::new()))
                    });
                }
                if item(ui, has_page, tr("Recognize text (OCR)", "Nhận dạng chữ (OCR)"), None) {
                    let area = self.pages[self.current].canvas.area;
                    self.background(&context, move |image, _| {
                        let image = area.map_or(image.clone(), |a| cut(&image, a));
                        Ok(Report::Recognized(ocr::recognize(&image, "")?))
                    });
                }
                ui.separator();
                if item(ui, has_page, "Email", None) {
                    self.background(&context, |image, _| output::email(&output::temporary_png(&image)?).map(|_| Report::Text(String::new())));
                }
                for (name, app) in [("Word", OfficeApp::Word), ("Excel", OfficeApp::Excel), ("PowerPoint", OfficeApp::PowerPoint)] {
                    if item(ui, has_page, name, None) {
                        self.background(&context, move |image, _| output::send_to_office(&image, app).map(|_| Report::Text(format!("{} {name}.", tr("Sent to", "Đã gửi tới")))));
                    }
                }
                let program = self.config.external_editor.clone();
                let name = Path::new(&program).file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                if item(ui, has_page && !program.is_empty(), &format!("{} ({name})", tr("External editor", "Trình sửa ảnh khác")), None) {
                    self.background(&context, move |image, _| output::open_external(&image, &program).map(|_| Report::Text(String::new())));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("New capture", "Chụp mới")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    let started = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).args(["--capture-now", Mode::Region.key()]).spawn());
                    self.report(started.map(drop).map_err(Into::into));
                }
            });
        });
    }

    fn choose_files(&mut self) {
        if let Some(files) = picture_dialog().pick_files() {
            self.open(files.into_iter().map(|path| Item { path, captured: false, title: String::new() }).collect());
        }
    }

    fn print(&mut self, context: &egui::Context) {
        self.background(context, |image, title| {
            let printed = output::print(None, &image, &title)?;
            Ok(Report::Text(if printed { tr("Sent to the printer.", "Đã gửi tới máy in.").into() } else { String::new() }))
        });
    }

    fn show_information(&mut self) {
        self.finish_page();
        let Some(page) = self.page() else { return };
        let image = page.document.flattened();
        let (w, h) = image.dimensions();
        let mean = image.as_raw().chunks_exact(4).fold([0u64; 3], |s, p| [s[0] + p[0] as u64, s[1] + p[1] as u64, s[2] + p[2] as u64]);
        let count = w as u64 * h as u64;
        let mean = mean.map(|v| (v / count) as u8);
        let mut text = format!(
            "{} {w} x {h} px ({:.2} MP)\n{} {}\n{} {}",
            tr("Size:", "Kích thước:"), count as f64 / 1e6,
            tr("Different colors:", "Số màu khác nhau:"), effects::count_colors(&image),
            tr("Average color:", "Màu trung bình:"), tools::format_color(mean, 0),
        );
        if let Some(path) = &page.document.path {
            text += &format!("\n{}", path.display());
            if let Ok(data) = std::fs::metadata(path) {
                text += &format!("\n{:.1} KB", data.len() as f64 / 1024.0);
            }
        }
        self.information = Some(text);
    }

    fn step(&mut self, back: bool) {
        self.finish_page();
        if let Some(page) = self.page() {
            page.canvas.reset();
            page.document.step(back);
        }
    }

    fn edit_object(&mut self, action: ObjectAction) {
        let Some(page) = self.page() else { return };
        if page.canvas.busy() {
            // Đang kéo dở thì thao tác kéo còn giữ số thứ tự của hình; xoá lúc này là hỏng.
            return;
        }
        let objects = &mut page.document.objects;
        let Some(index) = page.canvas.selected.filter(|i| *i < objects.len()) else { return };
        match action {
            ObjectAction::Delete => {
                objects.remove(index);
                page.canvas.selected = None;
            }
            ObjectAction::Duplicate => {
                let mut copy = objects[index].clone();
                copy.translate(12.0, 12.0);
                objects.push(copy);
                page.canvas.selected = Some(objects.len() - 1);
            }
            ObjectAction::Front => {
                let object = objects.remove(index);
                objects.push(object);
                page.canvas.selected = Some(objects.len() - 1);
            }
            ObjectAction::Back => {
                let object = objects.remove(index);
                objects.insert(0, object);
                page.canvas.selected = Some(0);
            }
            ObjectAction::Move(dx, dy) => objects[index].translate(dx, dy),
        }
    }

    fn keys(&mut self, context: &egui::Context) {
        // egui không báo Ctrl+V khi clipboard chỉ có ảnh, nên hỏi thẳng Windows.
        let down = |key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0 as i32) } < 0;
        let typing = context.wants_keyboard_input();
        let held = context.input(|i| i.focused) && down(VK_CONTROL) && down(VK_V);
        if held && !self.paste_held && !typing {
            self.paste(down(VK_SHIFT));
        }
        self.paste_held = held;

        let pressed = |key: &KeyboardShortcut| context.input_mut(|i| i.consume_shortcut(key));
        if pressed(&SAVE_AS) {
            self.save(true);
        }
        if pressed(&SAVE) {
            self.save(false);
        }
        if pressed(&OPEN) {
            self.choose_files();
        }
        if pressed(&PRINT) && !self.pages.is_empty() {
            self.print(context);
        }
        if pressed(&CLOSE) {
            self.ask_to_close(self.current);
        }
        if typing || self.dialog.is_some() {
            return;
        }
        // egui coi Ctrl+Shift+Z cũng khớp với Ctrl+Z, nên phải hỏi phím làm lại trước.
        if pressed(&REDO) || pressed(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::Z)) {
            self.step(false);
        }
        if pressed(&UNDO) {
            self.step(true);
        }
        if pressed(&DUPLICATE) {
            self.edit_object(ObjectAction::Duplicate);
        }
        let (copy, delete, escape, nudge) = context.input(|i| {
            let step = if i.modifiers.shift { 10.0 } else { 1.0 };
            let axis = |low: Key, high: Key| (i.key_pressed(high) as i32 - i.key_pressed(low) as i32) as f32 * step;
            (
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                i.key_pressed(Key::Escape),
                (axis(Key::ArrowLeft, Key::ArrowRight), axis(Key::ArrowUp, Key::ArrowDown)),
            )
        });
        if copy {
            self.copy();
        }
        if delete {
            self.edit_object(ObjectAction::Delete);
        }
        if nudge != (0.0, 0.0) {
            self.edit_object(ObjectAction::Move(nudge.0, nudge.1));
        }
        if let Some(page) = self.page() {
            if escape {
                page.canvas.set_tool(Tool::Select, &mut page.document.objects);
                page.canvas.selected = None;
            }
            context.input(|i| {
                if i.modifiers.ctrl && i.key_pressed(Key::Num0) {
                    page.canvas.fit_window();
                }
                if i.modifiers.ctrl && i.key_pressed(Key::Num1) {
                    page.canvas.set_zoom(1.0);
                }
            });
        }
    }

    fn tool_buttons(&mut self, ui: &mut egui::Ui) {
        let Some(page) = self.pages.get_mut(self.current) else { return };
        let mut tools = vec![(Tool::Select, icons::SELECT, tr("Select and move", "Chọn và di chuyển")), (Tool::Area, icons::AREA, tr("Select an area", "Chọn vùng"))];
        tools.extend(DRAWING.map(|k| (Tool::Draw(k), icons::kind(k), kind_name(k))));
        tools.push((Tool::Fill, icons::FILL, tr("Fill with color", "Đổ màu")));
        tools.push((Tool::PickColor, icons::mode(Mode::ColorPicker), tr("Pick a color", "Lấy màu")));
        ui.spacing_mut().button_padding = egui::vec2(5.0, 5.0);
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        egui::Grid::new("tools").num_columns(2).spacing([4.0, 4.0]).show(ui, |ui| {
            for (index, (tool, icon, name)) in tools.into_iter().enumerate() {
                if self.icons.button(ui, icon, page.canvas.tool == tool, name).clicked() {
                    page.canvas.set_tool(tool, &mut page.document.objects);
                }
                if index % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    }

    fn edit_area(&mut self, action: AreaAction, area: [f32; 4]) {
        let [l, t, r, b] = area;
        match action {
            AreaAction::Crop => {
                let Some(page) = self.page() else { return };
                page.canvas.reset();
                let base = cut(&page.document.base, area);
                page.document.replace_keeping_objects(base, -l, -t);
            }
            AreaAction::Copy => self.copy(),
            AreaAction::Erase => {
                let Some(page) = self.page() else { return };
                let mut patch = Object::new(Kind::Rectangle, [l, t], Style { fill: Some([255; 4]), width: 0.0, ..Style::default() });
                patch.b = [r, b];
                page.canvas.area = None;
                page.document.objects.push(patch);
            }
            AreaAction::CutRows => self.transform(|i| effects::cut_out(i, t as u32, b as u32, false)),
            AreaAction::CutColumns => self.transform(|i| effects::cut_out(i, l as u32, r as u32, true)),
            AreaAction::Spotlight => self.start_effect(Effect::Spotlight { area, ellipse: false, darkness: 0.55, softness: 12.0 }),
        }
    }

    fn style_bar(&mut self, ui: &mut egui::Ui) {
        let Some(page) = self.pages.get_mut(self.current) else { return };
        if let Some(area) = page.canvas.area {
            let actions = [
                (tr("Crop", "Cắt lấy vùng này"), AreaAction::Crop),
                (tr("Copy", "Chép"), AreaAction::Copy),
                (tr("Erase", "Xoá trắng"), AreaAction::Erase),
                (tr("Cut out rows", "Bỏ dải ngang"), AreaAction::CutRows),
                (tr("Cut out columns", "Bỏ dải dọc"), AreaAction::CutColumns),
                (tr("Spotlight", "Làm nổi"), AreaAction::Spotlight),
            ];
            let mut chosen = None;
            ui.horizontal_wrapped(|ui| {
                for (name, action) in actions {
                    if ui.button(name).clicked() {
                        chosen = Some(action);
                    }
                }
            });
            if let Some(action) = chosen {
                self.edit_area(action, area);
            }
            return;
        }
        let tool = page.canvas.tool;
        let (kind, style) = page.canvas.current_style(&mut page.document.objects);
        let before = style.clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().slider_width = 90.0;
            style_controls(ui, kind, tool, style);
        });
        let changed = *style != before;
        if changed {
            if let Some(object) = page.canvas.selected.and_then(|i| page.document.objects.get_mut(i)) {
                object.fit_text();
                // Hình vẽ tiếp theo dùng cùng kiểu.
                let style = object.style.clone();
                if matches!(object.kind, Kind::Marker | Kind::Highlight) { page.canvas.marker = style } else { page.canvas.style = style }
            }
            self.config.editor_style = page.canvas.style.clone();
            self.config.marker_style = page.canvas.marker.clone();
        }
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        let mut close = None;
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                for index in 0..self.pages.len() {
                    let document = &self.pages[index].document;
                    let title: String = if document.title.is_empty() { tr("Screenshot", "Ảnh chụp").into() } else { document.title.chars().take(28).collect() };
                    let mark = if document.unsaved { " *" } else { "" };
                    let tab = ui.selectable_label(index == self.current, format!("{title}{mark}")).on_hover_text(&document.title);
                    if tab.clicked() && index != self.current {
                        self.finish_page();
                        self.current = index;
                        self.dialog = None;
                    }
                    if tab.middle_clicked() || ui.small_button("×").clicked() {
                        close = Some(index);
                    }
                    ui.separator();
                }
            });
        });
        if let Some(index) = close {
            self.ask_to_close(index);
        }
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some((text, failed)) = &self.message {
                if *failed { ui.colored_label(FAILURE, text) } else { ui.label(text) };
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let Some(page) = self.pages.get_mut(self.current) else { return };
                if ui.small_button("100%").clicked() {
                    page.canvas.set_zoom(1.0);
                }
                if ui.small_button(tr("Fit", "Vừa khung")).clicked() {
                    page.canvas.fit_window();
                }
                let mut percent = page.canvas.zoom * 100.0;
                if ui.add(egui::Slider::new(&mut percent, 5.0..=800.0).logarithmic(true).suffix("%").fixed_decimals(0)).changed() {
                    page.canvas.set_zoom(percent / 100.0);
                }
                let (w, h) = page.document.base.dimensions();
                ui.label(format!("{w} x {h}"));
                if let Some([x, y]) = self.pointer {
                    ui.weak(format!("{:.0}, {:.0}", x.floor(), y.floor()));
                }
            });
        });
    }

    fn windows(&mut self, context: &egui::Context) {
        if let Some(text) = &mut self.recognized {
            let mut open = true;
            egui::Window::new(tr("Recognized text", "Chữ nhận dạng được")).open(&mut open).default_size([460.0, 320.0]).show(context, |ui| {
                if ui.button(tr("Copy all", "Chép tất cả")).clicked() {
                    let _ = output::copy_text(&text.replace('\n', "\r\n"));
                }
                egui::ScrollArea::vertical().show(ui, |ui| ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY).desired_rows(12)));
            });
            if !open {
                self.recognized = None;
            }
        }
        if let Some(text) = &self.information {
            let mut open = true;
            egui::Window::new(tr("Information", "Thông tin ảnh")).open(&mut open).collapsible(false).resizable(false).show(context, |ui| ui.label(text));
            if !open {
                self.information = None;
            }
        }
        let question = match &self.closing {
            None => return,
            Some(Closing::Page(_)) => tr("Save this picture before closing?", "Lưu ảnh này trước khi đóng?").to_owned(),
            Some(Closing::Everything) => {
                let count = self.pages.iter().filter(|p| p.document.unsaved).count();
                format!("{count} {}", tr("pictures are not saved. Close anyway?", "ảnh chưa lưu. Vẫn đóng?"))
            }
        };
        egui::Modal::new(egui::Id::new("closing")).show(context, |ui| {
            ui.label(egui::RichText::new(question).size(16.0));
            ui.add_space(8.0);
            ui.horizontal(|ui| match self.closing {
                Some(Closing::Page(index)) => {
                    if ui.add(primary_button(tr("Save", "Lưu"))).clicked() {
                        self.current = index;
                        self.closing = None;
                        if self.save(false) {
                            self.close_page(index);
                        }
                    }
                    if ui.button(tr("Don't save", "Không lưu")).clicked() {
                        self.closing = None;
                        self.close_page(index);
                    }
                    if ui.button(tr("Cancel", "Huỷ")).clicked() {
                        self.closing = None;
                    }
                }
                _ => {
                    if ui.add(primary_button(tr("Save all", "Lưu tất cả"))).clicked() {
                        self.closing = None;
                        self.save_everything();
                        if self.pages.iter().all(|p| !p.document.unsaved) {
                            self.allow_close = true;
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    if ui.button(tr("Close without saving", "Đóng, không lưu")).clicked() {
                        self.allow_close = true;
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.button(tr("Cancel", "Huỷ")).clicked() {
                        self.closing = None;
                    }
                }
            });
        });
    }

    /// Lưu mọi ảnh chưa lưu vào thư mục ảnh chụp với tên tự đặt.
    fn save_everything(&mut self) {
        for index in 0..self.pages.len() {
            if self.pages[index].document.unsaved {
                self.current = index;
                if self.pages[index].document.path.is_some() {
                    self.save(false);
                } else {
                    self.save_quickly();
                }
            }
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            ui.label(egui::RichText::new(tr("Drop pictures here", "Kéo thả ảnh vào đây")).size(20.0));
            ui.add_space(8.0);
            if ui.button(tr("Open...", "Mở...")).clicked() {
                self.choose_files();
            }
            if ui.button(tr("Paste from the clipboard", "Dán từ clipboard")).clicked() {
                self.paste(true);
            }
        });
    }
}

#[derive(Clone, Copy)]
enum AreaAction {
    Crop,
    Copy,
    Erase,
    CutRows,
    CutColumns,
    Spotlight,
}

type Change = fn(&RgbaImage) -> RgbaImage;

enum ObjectAction {
    Delete,
    Duplicate,
    Front,
    Back,
    Move(f32, f32),
}

fn cut(image: &RgbaImage, [l, t, r, b]: [f32; 4]) -> RgbaImage {
    effects::crop(image, l as u32, t as u32, (r - l).max(1.0) as u32, (b - t).max(1.0) as u32)
}

/// Các ô chỉnh nét, màu và chữ; chỉ hiện phần có tác dụng với loại hình.
pub fn style_controls(ui: &mut egui::Ui, kind: Option<Kind>, tool: Tool, style: &mut Style) {
    let area_effect = matches!(kind, Some(Kind::Blur | Kind::Pixelate));
    if area_effect {
        ui.add(egui::Slider::new(&mut style.strength, 2.0..=40.0).text(tr("Strength", "Cường độ")));
        return;
    }
    if kind == Some(Kind::Image) {
        opacity(ui, style);
        ui.checkbox(&mut style.shadow, tr("Shadow", "Đổ bóng"));
        return;
    }
    effect::color(ui, tr("Color", "Màu"), &mut style.color);
    let swatches = [[0xe5, 0x2b, 0x2b, 255], [0xf5, 0x9e, 0x0b, 255], [0xff, 0xeb, 0x3c, 255], [0x2e, 0x9e, 0x5b, 255], [0x2f, 0x7f, 0xd6, 255], [0, 0, 0, 255], [255; 4]];
    for color in swatches {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::click());
        ui.painter().rect(rect, 3.0, egui::Color32::from_rgb(color[0], color[1], color[2]), egui::Stroke::new(1.0, egui::Color32::GRAY), egui::StrokeKind::Inside);
        if response.clicked() {
            style.color = color;
        }
    }
    if tool == Tool::Fill || kind == Some(Kind::Highlight) {
        return;
    }
    ui.separator();
    let text = kind.is_some_and(|k| k.has_text());
    if kind != Some(Kind::Text) && kind != Some(Kind::Step) {
        ui.add(egui::Slider::new(&mut style.width, 1.0..=40.0).text(tr("Width", "Nét")).fixed_decimals(0));
    }
    if text {
        ui.add(egui::Slider::new(&mut style.size, 8.0..=120.0).text(tr("Size", "Cỡ")).fixed_decimals(0));
        if kind != Some(Kind::Step) {
            let families = annotate::font_families();
            egui::ComboBox::from_id_salt("font").selected_text(&style.font).width(130.0).height(320.0).show_ui(ui, |ui| {
                for family in families {
                    if ui.selectable_label(style.font == family, &family).clicked() {
                        style.font = family;
                    }
                }
            });
            ui.toggle_value(&mut style.bold, tr("Bold", "Đậm"));
            ui.toggle_value(&mut style.italic, tr("Italic", "Nghiêng"));
        }
    }
    if matches!(kind, None | Some(Kind::Rectangle | Kind::Rounded | Kind::Ellipse | Kind::Polygon | Kind::Text | Kind::Callout)) {
        let mut filled = style.fill.is_some();
        if ui.checkbox(&mut filled, tr("Fill", "Tô nền")).changed() {
            style.fill = filled.then_some([255, 255, 255, 255]);
        }
        if let Some(fill) = &mut style.fill {
            effect::color(ui, "", fill);
        }
    }
    if !text && kind != Some(Kind::Marker) {
        let name = |dash: Dash| match dash {
            Dash::Solid => tr("Solid", "Liền"),
            Dash::Dashed => tr("Dashed", "Gạch"),
            Dash::Dotted => tr("Dotted", "Chấm"),
        };
        egui::ComboBox::from_id_salt("dash").selected_text(name(style.dash)).width(70.0).show_ui(ui, |ui| {
            for dash in [Dash::Solid, Dash::Dashed, Dash::Dotted] {
                ui.selectable_value(&mut style.dash, dash, name(dash));
            }
        });
    }
    if kind != Some(Kind::Marker) {
        if !matches!(kind, Some(Kind::Callout | Kind::Step)) {
            ui.checkbox(&mut style.outline, tr("Outline", "Viền"));
        }
        ui.checkbox(&mut style.shadow, tr("Shadow", "Đổ bóng"));
        opacity(ui, style);
    }
}

fn opacity(ui: &mut egui::Ui, style: &mut Style) {
    let mut percent = style.opacity * 100.0;
    if ui.add(egui::Slider::new(&mut percent, 5.0..=100.0).text(tr("Opacity", "Độ đậm")).fixed_decimals(0)).changed() {
        style.opacity = percent / 100.0;
    }
}

impl eframe::App for Editor {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(items) = self.inbox.try_recv() {
            self.open(items);
        }
        while let Ok(report) = self.reports.1.try_recv() {
            self.message = match report {
                Report::Text(text) => (!text.is_empty()).then_some((text, false)),
                Report::Error(text) => Some((text, true)),
                Report::Recognized(text) if text.is_empty() => Some((tr("No text was found.", "Không tìm thấy chữ.").into(), true)),
                Report::Recognized(text) => {
                    self.recognized = Some(text.replace("\r\n", "\n"));
                    None
                }
            };
        }
        let dropped: Vec<PathBuf> = context.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() {
            self.open(dropped.into_iter().map(|path| Item { path, captured: false, title: String::new() }).collect());
        }
        let titles: Vec<String> = self.pages.iter().map(|p| p.document.title.clone()).chain(self.recognized.clone()).collect();
        self.fonts.ensure(context, titles.into_iter());
        if context.input(|i| i.viewport().close_requested()) && !self.allow_close {
            self.finish_page();
            if self.pages.iter().any(|p| p.document.unsaved) {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.closing = Some(Closing::Everything);
            }
        }
        if self.closing.is_none() {
            self.keys(context);
        }

        egui::TopBottomPanel::top("menu").show(context, |ui| self.menus(ui));
        egui::TopBottomPanel::bottom("status").show(context, |ui| self.status(ui));
        if self.pages.is_empty() {
            egui::CentralPanel::default().show(context, |ui| self.welcome(ui));
        } else {
            if self.pages.len() > 1 {
                egui::TopBottomPanel::top("tabs").show(context, |ui| self.tabs(ui));
            }
            egui::TopBottomPanel::top("style").min_height(36.0).show(context, |ui| {
                ui.add_space(3.0);
                ui.add_enabled_ui(self.dialog.is_none(), |ui| self.style_bar(ui));
                ui.add_space(3.0);
            });
            egui::SidePanel::left("tools").resizable(false).exact_width(82.0).show(context, |ui| {
                ui.add_space(6.0);
                ui.add_enabled_ui(self.dialog.is_none(), |ui| egui::ScrollArea::vertical().show(ui, |ui| self.tool_buttons(ui)));
            });
            let frame = egui::Frame::new().fill(context.style().visuals.extreme_bg_color);
            egui::CentralPanel::default().frame(frame).show(context, |ui| {
                // `style_bar` có thể vừa đóng thẻ.
                let Some(page) = self.pages.get_mut(self.current) else { return };
                if let Some(dialog) = &self.dialog {
                    page.canvas.reset();
                    page.canvas.show(ui, &Arc::clone(dialog.image()), &mut Vec::new());
                    return;
                }
                let base = Arc::clone(&page.document.base);
                let outcome = page.canvas.show(ui, &base, &mut page.document.objects);
                self.pointer = outcome.pointer;
                if let Some(color) = outcome.picked {
                    page.canvas.style.color = color;
                    self.config.editor_style.color = color;
                    let text = tools::format_color([color[0], color[1], color[2]], self.config.color_format);
                    let _ = output::copy_text(&text);
                    self.message = Some((format!("{} {text}", tr("Copied:", "Đã chép:")), false));
                }
                if let Some([x, y]) = outcome.fill_at {
                    let color = page.canvas.style.color;
                    if x >= 0.0 && y >= 0.0 && x < base.width() as f32 && y < base.height() as f32 {
                        let image = effects::fill(&page.document.flattened(), x as u32, y as u32, color, 24, true);
                        page.document.replace(image);
                    }
                }
                if !page.canvas.busy() && !context.input(|i| i.pointer.any_down()) {
                    page.document.commit();
                }
            });
        }
        if let Some(dialog) = &mut self.dialog {
            match dialog.show(context) {
                Answer::Open => {}
                Answer::Cancel => self.dialog = None,
                Answer::Apply(image) => {
                    self.dialog = None;
                    if let Some(page) = self.page() {
                        page.document.base = image;
                        page.document.objects.clear();
                        page.canvas.reset();
                    }
                }
            }
        }
        self.windows(context);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let (style, marker) = (self.config.editor_style.clone(), self.config.marker_style.clone());
        Config::update(|c| {
            c.editor_style = style;
            c.marker_style = marker;
        });
    }
}
