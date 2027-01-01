//! Trang thư mục tự làm việc, trong màn hình cài đặt.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use eframe::egui::{self, RichText};
use fc_model::Settings;
use fc_model::lang::tr;
use fc_model::watch::{Watch, Work};

use super::viewer::date;
use super::{FAILURE, SUCCESS, file_name, primary_button, show_in_folder};
use crate::capture;
use crate::launch::launch;
use crate::watch::{self, Event, Ledger};

#[derive(Default)]
pub struct Panel {
    /// Điều còn thiếu của từng thư mục. Phải đọc đĩa nên chỉ xem lại khi có gì đổi và mỗi vài giây.
    problems: Vec<Option<String>>,
    checked: Option<(Instant, Vec<Watch>)>,
    recent: Vec<Event>,
    running: bool,
    startup: bool,
    error: Option<String>,
}

impl Panel {
    fn refresh(&mut self, settings: &Settings) {
        let fresh = self.checked.as_ref().is_some_and(|(at, watches)| at.elapsed() < Duration::from_secs(2) && *watches == settings.watches);
        if fresh {
            return;
        }
        self.problems = settings.watches.iter().map(|w| watch::problem(w, settings)).collect();
        self.recent = Ledger::load().recent;
        self.running = fc_capture::panel::is_running();
        self.startup = capture::starts_with_windows();
        self.checked = Some((Instant::now(), settings.watches.clone()));
    }

    fn add(&mut self, settings: &mut Settings) {
        let Some(folder) = rfd::FileDialog::new().pick_folder() else { return };
        let folder = folder.to_string_lossy().into_owned();
        if settings.watches.iter().any(|w| Watch::same_folder(&w.folder, &folder)) {
            self.error = Some(tr("This folder is already in the list.", "Thư mục này đã có trong danh sách.").to_owned());
            return;
        }
        self.error = None;
        let work = match settings.recipes.first() {
            Some(recipe) => Work::Recipe(recipe.name.clone()),
            None => Work::Preset(settings.presets.first().map(|p| p.full_name()).unwrap_or_default()),
        };
        let output = Path::new(&folder).join(tr("Results", "Kết quả")).to_string_lossy().into_owned();
        settings.watches.push(Watch { folder, work, output, enabled: true, move_originals: false });
    }

    pub fn show(&mut self, ui: &mut egui::Ui, settings: &mut Settings) {
        self.refresh(settings);
        ui.ctx().request_repaint_after(Duration::from_secs(2));
        ui.add_space(6.0);
        ui.label(tr(
            "Drop a file into one of these folders and a recipe or a preset runs on it by itself. Files already there are left alone.",
            "Thả file vào một trong các thư mục này là quy trình hoặc preset tự chạy. File có sẵn từ trước thì không đụng tới.",
        ));
        ui.add_space(8.0);
        let mut remove = None;
        for index in 0..settings.watches.len() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.push_id(index, |ui| {
                    if self.watch(ui, settings, index) {
                        remove = Some(index);
                    }
                });
            });
        }
        if let Some(index) = remove {
            settings.watches.remove(index);
            self.checked = None;
        }
        ui.add_space(6.0);
        if ui.add(primary_button(tr("Add a folder...", "Thêm thư mục..."))).clicked() {
            self.add(settings);
        }
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error);
        }
        if !settings.watches.is_empty() {
            self.background(ui);
        }
        self.log(ui);
    }

    /// Trả về `true` khi bấm xoá.
    fn watch(&mut self, ui: &mut egui::Ui, settings: &mut Settings, index: usize) -> bool {
        let mut remove = false;
        let mut watch = settings.watches[index].clone();
        ui.horizontal(|ui| {
            ui.checkbox(&mut watch.enabled, "").on_hover_text(tr("Watch this folder", "Theo dõi thư mục này"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                remove = ui.button("×").on_hover_text(tr("Stop watching (nothing is deleted)", "Thôi theo dõi (không xoá gì)")).clicked();
                if ui.button(tr("Open", "Mở")).clicked() {
                    super::tools::open(Path::new(&watch.folder));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&watch.folder).strong().size(15.0)).truncate()).on_hover_text(&watch.folder);
                });
            });
        });
        egui::Grid::new("watch").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label(tr("Run", "Chạy"));
            egui::ComboBox::from_id_salt("work").width(300.0).height(400.0).selected_text(watch.work.title(settings)).show_ui(ui, |ui| {
                ui.weak(tr("Recipes", "Quy trình"));
                for recipe in &settings.recipes {
                    ui.selectable_value(&mut watch.work, Work::Recipe(recipe.name.clone()), recipe.title());
                }
                ui.separator();
                ui.weak(tr("Presets", "Preset"));
                for preset in &settings.presets {
                    ui.selectable_value(&mut watch.work, Work::Preset(preset.full_name()), preset.full_name());
                }
            });
            ui.end_row();
            ui.label(tr("Put results in", "Đặt kết quả vào"));
            ui.horizontal(|ui| {
                let usual = Path::new(&watch.folder).join("Results").to_string_lossy().into_owned();
                ui.add(egui::TextEdit::singleline(&mut watch.output).hint_text(usual).desired_width(360.0));
                if ui.button("...").clicked() {
                    if let Some(folder) = rfd::FileDialog::new().set_directory(&watch.folder).pick_folder() {
                        watch.output = folder.to_string_lossy().into_owned();
                    }
                }
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut watch.move_originals, tr("Move finished originals into a subfolder", "Xong thì chuyển file gốc vào thư mục con"));
            ui.end_row();
        });
        if let Some(problem) = self.problems.get(index).cloned().flatten().filter(|_| watch.enabled) {
            ui.colored_label(FAILURE, problem);
        }
        settings.watches[index] = watch;
        remove
    }

    /// Việc theo dõi nằm trong chương trình nền, cùng chỗ với phím tắt chụp màn hình.
    fn background(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if self.running {
                ui.colored_label(SUCCESS, "●");
                ui.label(tr("The background program is running.", "Chương trình nền đang chạy."));
            } else {
                ui.colored_label(FAILURE, "●");
                ui.label(tr("The background program is not running, so nothing is watched.", "Chương trình nền chưa chạy nên chưa theo dõi gì."));
                if ui.button(tr("Start it", "Chạy")).clicked() {
                    self.error = launch(["--capture", "--background"]).err().map(|e| format!("{e:#}"));
                }
            }
        });
        if ui.checkbox(&mut self.startup, tr("Start it with Windows", "Chạy cùng Windows")).changed() {
            self.error = capture::start_with_windows(self.startup).err().map(|e| format!("{e:#}"));
        }
    }

    fn log(&mut self, ui: &mut egui::Ui) {
        if self.recent.is_empty() {
            return;
        }
        ui.add_space(12.0);
        ui.label(RichText::new(tr("Recent", "Gần đây")).strong().size(15.0));
        for event in &self.recent {
            ui.horizontal(|ui| {
                ui.weak(date(UNIX_EPOCH + Duration::from_millis(event.time)));
                let name = file_name(&event.file);
                if event.error.is_empty() {
                    ui.colored_label(SUCCESS, "✔");
                    if ui.link(name).on_hover_text(event.file.to_string_lossy()).clicked() {
                        show_in_folder(&event.file);
                    }
                } else {
                    ui.colored_label(FAILURE, "✖");
                    ui.add(egui::Label::new(format!("{name}: {}", event.error.strip_prefix(&format!("{name}: ")).unwrap_or(&event.error))).truncate()).on_hover_text(&event.error);
                }
            });
        }
        ui.add_space(8.0);
    }
}

/// Không để lưu hai dòng cùng thư mục, hay kết quả không biết đặt đâu.
pub fn validate(watches: &[Watch]) -> Result<(), String> {
    for watch in watches {
        if !watch.output.trim().is_empty() && !PathBuf::from(watch.output.trim()).is_absolute() {
            return Err(format!("{} {}", tr("Choose a full path for the results of", "Hãy chọn đường dẫn đầy đủ cho kết quả của"), watch.folder));
        }
    }
    Ok(())
}
