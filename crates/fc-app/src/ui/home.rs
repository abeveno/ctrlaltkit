//! Màn hình chính: kéo thả file, chọn preset và bật menu chuột phải.

use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(windows)]
use std::time::{Duration, Instant};

use eframe::egui;
use fc_engine::Job;
use fc_model::tools::{Selection, matching};
use fc_model::lang::tr;
use fc_model::{Preset, Settings, paths};
use fc_tools::output::readable_size;

use super::paste::PasteKey;
use super::{FAILURE, Next, file_name, primary_button, settings_button, logo};
use crate::i18n::{T, t};
use crate::launch::launch;
#[cfg(windows)]
use crate::{capture, top_menu};
use crate::shell_menu;

/// Danh sách file đi qua một file tạm, vì dòng lệnh của Windows có giới hạn độ dài.
pub fn launch_with(arguments: &[&str], files: &[PathBuf]) -> anyhow::Result<()> {
    let mut arguments: Vec<PathBuf> = arguments.iter().map(PathBuf::from).collect();
    if files.is_empty() {
        return launch(arguments);
    }
    let list = fc_engine::platform::temporary_file("files.txt");
    std::fs::write(&list, files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\r\n"))?;
    arguments.extend(["--input-files-once".into(), list]);
    launch(arguments)
}

/// Mọi file trong các thư mục con, theo thứ tự tên. Thư mục không đọc được thì bỏ qua.
fn files_inside(folder: &Path, found: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        // Liên kết có thể trỏ ngược lên thư mục cha.
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => files_inside(&entry.path(), found),
            Ok(kind) if kind.is_file() => found.push(entry.path()),
            _ => {}
        }
    }
}

/// "5 file · 12.3 MB · 3 docx, 2 mp3".
fn summary(files: &[PathBuf]) -> String {
    let mut kinds: Vec<(String, usize)> = Vec::new();
    let mut size = 0;
    for file in files {
        let kind = if file.is_dir() { tr("folder", "thư mục").to_owned() } else { paths::extension_of(file) };
        size += file.metadata().map_or(0, |m| if m.is_file() { m.len() } else { 0 });
        match kinds.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((kind, 1)),
        }
    }
    kinds.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let more = if kinds.len() > 6 { ", ..." } else { "" };
    let kinds: Vec<String> = kinds.iter().take(6).map(|(kind, count)| format!("{count} {}", if kind.is_empty() { "?" } else { kind })).collect();
    if let [_] = files {
        return format!("{}  ·  {}", readable_size(size), kinds.join(", ").trim_start_matches("1 "));
    }
    format!("{} {}  ·  {}  ·  {}{more}", files.len(), tr("items", "mục"), readable_size(size), kinds.join(", "))
}

#[derive(Default)]
pub struct Home {
    files: Vec<PathBuf>,
    preset: Option<String>,
    /// Tính lại khi danh sách đổi, vì phải hỏi ổ đĩa dung lượng từng file.
    summary: Option<String>,
    /// Ghi kết quả vào đây; không có thì theo preset.
    folder: Option<PathBuf>,
    paste: PasteKey,
    registered: Option<bool>,
    #[cfg(windows)]
    /// Windows 11 đang giấu mục này trong "Show more options".
    hidden: Option<bool>,
    #[cfg(windows)]
    /// Thanh chụp ẩn có tự bật cùng Windows không.
    startup: Option<bool>,
    #[cfg(windows)]
    /// Vừa bấm bật hoặc tắt thanh: vẽ lại đều cho tới lúc này để thấy trạng thái mới.
    refresh_until: Option<Instant>,
    /// Trang mà một nút ở phần dưới muốn mở.
    go: Option<Next>,
    error: Option<String>,
}

impl Home {
    pub fn with(files: Vec<PathBuf>) -> Home {
        let mut home = Home::default();
        home.add(files);
        home
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    fn add(&mut self, files: impl IntoIterator<Item = PathBuf>) {
        for file in files {
            if file.exists() && !self.files.contains(&file) {
                self.files.push(file);
                self.summary = None;
            }
        }
    }

    /// Thay các thư mục bằng những file bên trong.
    fn open_folders(&mut self) {
        let mut found = Vec::new();
        for item in std::mem::take(&mut self.files) {
            if item.is_dir() { files_inside(&item, &mut found) } else { found.push(item) }
        }
        self.summary = None;
        let mut seen = std::collections::HashSet::new();
        self.files = found.into_iter().filter(|f| seen.insert(f.clone())).collect();
    }

    fn keys(&mut self, context: &egui::Context) {
        if self.paste.pressed(context).is_some() {
            self.add(fc_capture::output::clipboard_files());
        }
        if context.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
            self.choose_files();
        }
    }

    fn compatible<'a>(&self, settings: &'a Settings) -> Vec<&'a Preset> {
        let mut extensions: Vec<String> = self.files.iter().map(|f| paths::extension_of(f)).collect();
        extensions.sort();
        extensions.dedup();
        settings
            .presets
            .iter()
            .filter(|p| extensions.iter().all(|e| p.input_types.contains(e)))
            .collect()
    }

    pub fn show(&mut self, context: &egui::Context, settings: &Settings) -> Next {
        let mut next = Next::Stay;
        self.add(context.input(|i| {
            i.raw.dropped_files.iter().filter_map(|f| f.path.as_deref().map(crate::launch::composed)).collect::<Vec<_>>()
        }));

        self.keys(context);
        egui::TopBottomPanel::top("title").show(context, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                logo(ui, 32.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if settings_button(ui) {
                        next = Next::Settings;
                    }
                    if ui.button(tr("About", "Giới thiệu")).clicked() {
                        next = Next::About;
                    }
                    let hint = tr(
                        "Type what you want to do. While the hidden toolbar is on, the shortcut works anywhere, with the files you have selected.",
                        "Gõ điều bạn muốn làm. Khi thanh công cụ ẩn đang bật, phím tắt dùng được ở mọi nơi, với các file đang chọn.",
                    );
                    let button = egui::Button::new(tr("Command box", "Ô lệnh")).shortcut_text(if cfg!(windows) { "Ctrl+Alt+K" } else { "" });
                    if ui.add(button).on_hover_text(hint).clicked() {
                        self.error = crate::selection::open_command(&self.files).err().map(|e| format!("{e:#}"));
                    }
                });
            });
            ui.add_space(4.0);
        });
        egui::TopBottomPanel::bottom("menu").show(context, |ui| self.context_menu(ui));
        egui::CentralPanel::default().show(context, |ui| {
            if self.files.is_empty() {
                self.drop_zone(ui);
            } else {
                next = self.selection(ui, settings);
            }
        });
        self.go.take().unwrap_or(next)
    }

    fn drop_zone(&mut self, ui: &mut egui::Ui) {
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
        let size = ui.available_size();
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let stroke = if hovering {
            egui::Stroke::new(2.0, super::ACCENT)
        } else {
            egui::Stroke::new(1.5, ui.visuals().weak_text_color())
        };
        let outline = rect.shrink(10.0);
        let corners = [
            outline.left_top(), outline.right_top(), outline.right_bottom(), outline.left_bottom(), outline.left_top(),
        ];
        ui.painter().extend(egui::Shape::dashed_line(&corners, stroke, 8.0, 6.0));

        let content = egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width() - 40.0, 80.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(t(T::DropHere)).size(20.0));
                ui.add_space(6.0);
                if ui.button(t(T::ChooseFiles)).clicked() {
                    self.choose_files();
                }
            });
        });
    }

    fn choose_files(&mut self) {
        if let Some(files) = rfd::FileDialog::new().pick_files() {
            self.add(files);
        }
    }

    fn selection(&mut self, ui: &mut egui::Ui, settings: &Settings) -> Next {
        let compatible = self.compatible(settings);
        let extension = paths::extension_of(&self.files[0]);
        if self.preset.is_none() {
            // Chuỗi rỗng: đã hỏi rồi, chưa có gì để nhớ.
            self.preset = Some(super::tools::last_preset(&extension).unwrap_or_default());
        }
        let selected = self
            .preset
            .as_ref()
            .and_then(|name| compatible.iter().find(|p| p.full_name() == *name))
            .or(compatible.first())
            .copied();

        let (mut start, mut manage) = (false, false);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let Some(selected) = selected else {
                ui.label(t(T::NoCompatiblePreset));
                return;
            };
            ui.label(t(T::ConvertWith));
            egui::ComboBox::from_id_salt("preset").width(260.0).height(360.0).selected_text(selected.full_name()).show_ui(
                ui,
                |ui| {
                    for preset in &compatible {
                        let name = preset.full_name();
                        if ui.selectable_label(std::ptr::eq(*preset, selected), &name).clicked() {
                            self.preset = Some(name);
                        }
                    }
                },
            );
            start = ui.add(primary_button(t(T::Convert))).clicked();
            // Enter khi không đứng ở nút nào.
            start |= ui.ctx().memory(|m| m.focused().is_none()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        self.destination(ui);
        ui.horizontal(|ui| {
            if ui.button(t(T::ChooseFiles)).clicked() {
                self.choose_files();
            }
            if ui.button(t(T::Clear)).clicked() {
                self.files.clear();
                self.preset = None;
            }
            manage = self.tools_menu(ui, settings);
        });
        ui.separator();
        let text = self.summary.get_or_insert_with(|| summary(&self.files)).clone();
        let has_folder = text.contains(tr("folder", "thư mục"));
        ui.horizontal(|ui| {
            ui.weak(text);
            if has_folder && ui.button(tr("Use the files inside the folders", "Lấy các file trong thư mục")).clicked() {
                self.open_folders();
            }
        });
        let mut removed = None;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ui.spacing().interact_size.y, self.files.len(), |ui, rows| {
            for index in rows {
                let file = &self.files[index];
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new("×").frame(false)).on_hover_text(tr("Remove from the list", "Bỏ khỏi danh sách")).clicked() {
                        removed = Some(index);
                    }
                    ui.add(egui::Label::new(file_name(file)).truncate()).on_hover_text(file.display().to_string());
                });
            }
        });
        if let Some(index) = removed {
            self.files.remove(index);
            self.summary = None;
        }

        if manage {
            return Next::Recipes;
        }
        let Some(selected) = selected.filter(|_| start && !self.files.is_empty()) else { return Next::Stay };
        super::tools::remember_preset(&extension, &selected.full_name());
        let preset = Arc::new(selected.clone());
        Next::Convert(self.files.iter().map(|f| Job::into_folder(f.clone(), Arc::clone(&preset), self.folder.clone())).collect())
    }

    /// Nơi ghi kết quả: theo preset, hoặc một thư mục chọn riêng cho lần này.
    fn destination(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(tr("Save in", "Lưu vào"));
            let name = self.folder.as_ref().map_or_else(|| tr("the folder set by the preset", "thư mục theo preset").to_owned(), |f| f.display().to_string());
            ui.menu_button(name, |ui| {
                if ui.button(tr("The folder set by the preset", "Thư mục theo preset")).clicked() {
                    self.folder = None;
                    ui.close_menu();
                }
                if ui.button(tr("Another folder...", "Thư mục khác...")).clicked() {
                    ui.close_menu();
                    self.folder = rfd::FileDialog::new().pick_folder().or(self.folder.take());
                }
            });
        });
    }

    /// Các công cụ hợp với những file đang có, như trong menu chuột phải. Trả `true` khi muốn sửa quy trình.
    fn tools_menu(&mut self, ui: &mut egui::Ui, settings: &Settings) -> bool {
        enum Choice {
            Open(&'static str, String),
            Manage,
        }
        let response = ui.menu_button(t(T::Tools), |ui| {
            let selection = Selection::of(&self.files);
            let (special, general) = matching(&selection);
            let pinned: Vec<_> = settings.pinned_tools().filter(|t| t.accepts(&selection)).collect();
            let recipes: Vec<_> = settings.recipes.iter().filter(|r| r.accepts(&selection)).map(|r| ("--recipe", r.name.clone(), r.title())).collect();
            let tools = |list: Vec<&'static fc_model::tools::Tool>| list.into_iter().map(|t| ("--tool", t.id.to_owned(), t.name())).collect::<Vec<_>>();
            let mut chosen = None;
            egui::ScrollArea::vertical().max_height(ui.ctx().screen_rect().height() * 0.8).show(ui, |ui| {
                for (index, group) in [tools(pinned), recipes, tools(special), tools(general)].into_iter().enumerate() {
                    if index > 1 && !group.is_empty() {
                        ui.separator();
                    }
                    for (option, name, title) in group {
                        if ui.button(title).clicked() {
                            chosen = Some(Choice::Open(option, name));
                        }
                    }
                    if index == 1 && ui.button(tr("Make or edit recipes...", "Tạo, sửa quy trình...")).clicked() {
                        chosen = Some(Choice::Manage);
                    }
                }
            });
            if chosen.is_some() {
                ui.close_menu();
            }
            chosen
        });
        match response.inner.flatten() {
            Some(Choice::Open(option, name)) => {
                self.error = launch_with(&[option, &name], &self.files).err().map(|e| format!("{e:#}"));
                false
            }
            Some(Choice::Manage) => true,
            None => false,
        }
    }

    /// Mở trình xem với các file đang có, hoặc trình quản lý file.
    fn browse_tools(&mut self, ui: &mut egui::Ui) {
        let mut result = None;
        ui.horizontal(|ui| {
            ui.strong(tr("View and manage files", "Xem và quản lý file"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("File manager", "Quản lý file")).clicked() {
                    result = Some(launch(["--files"]));
                }
                if ui.button(tr("Viewer", "Trình xem")).clicked() {
                    result = Some(launch_with(&["--view"], &self.files));
                }
                if ui.button(tr("Rename", "Đổi tên")).clicked() {
                    result = Some(launch_with(&["--rename"], &self.files));
                }
            });
        });
        ui.horizontal(|ui| {
            ui.strong(tr("Servers, tables and lost files", "Máy chủ, bảng tính, file bị mất"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                #[cfg(windows)]
                if ui.button(tr("Recover deleted files", "Khôi phục file đã xoá")).clicked() {
                    result = Some(launch(["--recover"]));
                }
                if ui.button(tr("CSV table", "Bảng CSV")).clicked() {
                    let tables: Vec<PathBuf> = self.files.iter().filter(|f| ["csv", "tsv", "tab"].contains(&paths::extension_of(f).as_str())).take(1).cloned().collect();
                    result = Some(launch_with(&["--table"], &tables));
                }
                if ui.button(tr("Terminal (SSH)", "Dòng lệnh (SSH)")).clicked() {
                    result = Some(launch(["--ssh"]));
                }
            });
        });
        ui.horizontal(|ui| {
            ui.strong(tr("Text and apps", "Văn bản và ứng dụng"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                #[cfg(windows)]
                if ui.button("VPN").clicked() {
                    result = Some(launch(["--vpn"]));
                }
                #[cfg(windows)]
                if ui.button(tr("Uninstall apps", "Gỡ ứng dụng")).clicked() {
                    result = Some(launch(["--uninstall"]));
                }
                if ui.button(tr("Text editor", "Soạn thảo")).clicked() {
                    let texts: Vec<PathBuf> = self.files.iter().filter(|f| fc_model::tools::is_text(&paths::extension_of(f))).cloned().collect();
                    result = Some(launch_with(&["--text"], &texts));
                }
            });
        });
        if let Some(result) = result {
            self.error = result.err().map(|e| format!("{e:#}"));
        }
    }

    /// Mở cửa sổ cắt hoặc ghép, kèm các file đang có nếu chúng là video, âm thanh.
    fn cut_tools(&mut self, ui: &mut egui::Ui) {
        let extensions: Vec<String> = self.files.iter().map(|f| paths::extension_of(f)).collect();
        let files = if fc_model::menu::can_cut(&extensions) { self.files.as_slice() } else { &[] };
        let mut error = None;
        ui.horizontal(|ui| {
            ui.strong(t(T::CutTitle));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (name, option) in [(T::Merge, "--merge"), (T::Cut, "--cut")] {
                    if ui.button(t(name)).clicked() {
                        error = Some(launch_with(&[option], files).err().map(|e| format!("{e:#}")));
                    }
                }
            });
        });
        if let Some(result) = error {
            self.error = result;
        }
    }

    /// Bản macOS chưa có phần chụp và quay màn hình; bản Linux chụp bằng hộp chụp của hệ thống.
    #[cfg(not(windows))]
    fn capture_tools(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong(t(T::ImageEditor));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("Open...", "Mở...")).clicked() {
                    self.error = launch(["--edit"]).err().map(|e| format!("{e:#}"));
                }
                #[cfg(not(any(windows, target_os = "macos")))]
                if ui.button(tr("New capture", "Chụp mới")).clicked() {
                    self.error = launch(["--capture"]).err().map(|e| format!("{e:#}"));
                }
            });
        });
    }

    #[cfg(windows)]
    fn capture_tools(&mut self, ui: &mut egui::Ui) {
        let running = fc_capture::panel::is_running();
        ui.horizontal(|ui| {
            ui.strong(t(T::CaptureTitle));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t(if running { T::ToolbarStop } else { T::ToolbarStart })).clicked() {
                    self.error = None;
                    if running {
                        capture::exit_panel();
                    } else {
                        self.error = launch(["--capture"]).err().map(|e| format!("{e:#}"));
                    }
                    self.refresh_until = Some(Instant::now() + Duration::from_secs(3));
                }
                for (name, option) in [(T::ScreenRecorder, "--recorder"), (T::ImageEditor, "--edit")] {
                    if ui.button(t(name)).clicked() {
                        self.error = launch([option]).err().map(|e| format!("{e:#}"));
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(t(if running { T::ToolbarOn } else { T::ToolbarOff }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut startup = *self.startup.get_or_insert_with(capture::starts_with_windows);
                if ui.checkbox(&mut startup, t(T::ToolbarStartup)).changed() {
                    self.error = capture::start_with_windows(startup).err().map(|e| format!("{e:#}"));
                    self.startup = None;
                }
            });
        });
        if self.refresh_until.is_some_and(|t| Instant::now() < t) {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong(tr("Typing, keyboard and sleep", "Gõ chữ, bàn phím, chế độ ngủ"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("Keep awake", "Giữ máy thức")).clicked() {
                    self.go = Some(Next::Awake);
                }
                if ui.button(tr("Change keys and shortcuts", "Đổi phím, phím tắt riêng")).clicked() {
                    self.go = Some(Next::Keyboard);
                }
                if ui.button(tr("Typing", "Bộ gõ")).clicked() {
                    self.go = Some(Next::Typing);
                }
            });
        });
    }

    /// Mục trong menu chuột phải của Finder, Dolphin hay Files.
    #[cfg(not(windows))]
    fn context_menu(&mut self, ui: &mut egui::Ui) {
        let registered = *self.registered.get_or_insert_with(shell_menu::is_registered);
        ui.add_space(6.0);
        self.browse_tools(ui);
        ui.separator();
        self.cut_tools(ui);
        ui.separator();
        self.capture_tools(ui);
        ui.separator();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.strong(if cfg!(target_os = "macos") { tr("Finder context menu", "Menu chuột phải trong Finder") } else { tr("File manager context menu", "Menu chuột phải của trình quản lý file") });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t(if registered { T::Disable } else { T::Enable })).clicked() {
                    let result = if registered { shell_menu::unregister() } else { shell_menu::register() };
                    self.error = result.err().map(|e| format!("{e:#}"));
                    self.registered = None;
                }
            });
        });
        ui.label(if registered && !cfg!(target_os = "macos") {
            tr("Enabled. Right-click files and pick Ctrl-Alt-Kit; in GNOME Files it is under Scripts.", "Đang bật. Chuột phải vào file rồi chọn Ctrl-Alt-Kit; trong Files của GNOME thì ở mục Tập lệnh.")
        } else if registered {
            tr("Enabled. Right-click files in Finder and pick Quick Actions > Ctrl-Alt-Kit.", "Đang bật. Chuột phải vào file trong Finder rồi chọn Tác vụ nhanh > Ctrl-Alt-Kit.")
        } else {
            t(T::ContextMenuOff)
        });
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error);
        }
        ui.add_space(8.0);
    }

    #[cfg(windows)]
    fn context_menu(&mut self, ui: &mut egui::Ui) {
        let registered = *self.registered.get_or_insert_with(shell_menu::is_registered);
        let hidden = registered && *self.hidden.get_or_insert_with(|| top_menu::is_supported() && !top_menu::has_folders());
        ui.add_space(6.0);
        self.browse_tools(ui);
        ui.separator();
        self.cut_tools(ui);
        ui.separator();
        self.capture_tools(ui);
        ui.separator();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.strong(t(T::ContextMenu));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t(if registered { T::Disable } else { T::Enable })).clicked() {
                    let result = if registered { shell_menu::unregister() } else { shell_menu::register() };
                    self.error = result.err().map(|e| format!("{e:#}"));
                    self.registered = None;
                    self.hidden = None;
                }
                if hidden && ui.button(t(T::MoveToTop)).on_hover_text(t(T::MoveToTopHint)).clicked() {
                    self.error = shell_menu::move_to_top_level().err().map(|e| format!("{e:#}"));
                    self.hidden = None;
                }
            });
        });
        ui.label(t(if hidden { T::ContextMenuHidden } else if registered { T::ContextMenuOn } else { T::ContextMenuOff }));
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error);
        }
        ui.add_space(8.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_replaced_by_their_files() {
        let root = std::env::temp_dir().join(format!("fileconverter-home-{}", std::process::id()));
        std::fs::create_dir_all(root.join("b/c")).unwrap();
        for name in ["a.mp3", "b/x.mp3", "b/c/y.wav"] {
            std::fs::write(root.join(name), [0; 2048]).unwrap();
        }
        let mut home = Home::default();
        home.add([root.join("b"), root.join("b/x.mp3"), root.join("a.mp3"), root.join("không có.mp3")]);
        assert_eq!(home.files.len(), 3);
        home.open_folders();
        let names: Vec<_> = home.files.iter().map(|f| file_name(f)).collect();
        let text = summary(&home.files);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(names, ["y.wav", "x.mp3", "a.mp3"]);
        assert!(text.starts_with("3 ") && text.contains("6.0 KB") && text.ends_with("2 mp3, 1 wav"), "{text}");
    }
}
