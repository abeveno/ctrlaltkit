//! Cài đặt chụp màn hình: nơi nhận ảnh, thanh công cụ, phím tắt và công cụ.

use std::process::ExitCode;

use eframe::egui;
use fc_capture::config::{Config, Destination, Hotkey, Mode};
use fc_capture::{output, panel, tools, tr};

use super::{FAILURE, fonts, primary_button};
use crate::capture;

pub fn run() -> ExitCode {
    super::open_window(tr("Capture settings", "Cài đặt chụp màn hình"), [640.0, 640.0], |context| {
        let config = Config::load();
        Box::new(Window { saved: config.clone(), config, startup: capture::starts_with_windows(), error: None, _fonts: fonts::Fonts::install(context) })
    })
}

struct Window {
    config: Config,
    saved: Config,
    startup: bool,
    error: Option<String>,
    _fonts: fonts::Fonts,
}

/// Ô chọn phím tắt: các phím bổ trợ và một phím chính.
fn hotkey(ui: &mut egui::Ui, id: impl std::hash::Hash, key: &mut Hotkey) {
    for (bit, name) in [(2, "Ctrl"), (4, "Shift"), (1, "Alt"), (8, "Win")] {
        let mut on = key.modifiers & bit != 0;
        if ui.toggle_value(&mut on, name).changed() {
            key.modifiers ^= bit;
        }
    }
    let name = |key: u32| Hotkey { modifiers: 0, key }.text();
    egui::ComboBox::from_id_salt(id).width(80.0).selected_text(name(key.key)).show_ui(ui, |ui| {
        for value in Hotkey::keys() {
            ui.selectable_value(&mut key.key, value, name(value));
        }
    });
}

fn folder(ui: &mut egui::Ui, text: &str, value: &mut String, default: &std::path::Path) {
    ui.horizontal(|ui| {
        ui.label(text);
        ui.add(egui::TextEdit::singleline(value).desired_width(330.0).hint_text(default.display().to_string()));
        if ui.button("...").clicked() {
            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                *value = path.to_string_lossy().into_owned();
            }
        }
    });
}

impl Window {
    fn output(&mut self, ui: &mut egui::Ui) {
        let default = Config { folder: String::new(), ..Config::default() }.picture_folder();
        let config = &mut self.config;
        ui.horizontal(|ui| {
            ui.label(tr("Send captures to", "Đưa ảnh chụp tới"));
            egui::ComboBox::from_id_salt("destination").width(200.0).selected_text(config.destination.name()).show_ui(ui, |ui| {
                for destination in Destination::ALL {
                    ui.selectable_value(&mut config.destination, destination, destination.name());
                }
            });
        });
        ui.checkbox(&mut config.copy_always, tr("Always copy to the clipboard too", "Luôn chép thêm vào clipboard"));
        folder(ui, tr("Folder", "Thư mục"), &mut config.folder, &default);
        ui.horizontal(|ui| {
            ui.label(tr("File name", "Tên file"));
            ui.add(egui::TextEdit::singleline(&mut config.template).desired_width(260.0));
            egui::ComboBox::from_id_salt("format").width(80.0).selected_text(config.format.to_uppercase()).show_ui(ui, |ui| {
                for format in output::FORMATS {
                    ui.selectable_value(&mut config.format, format.to_owned(), format.to_uppercase());
                }
            });
        });
        ui.weak(tr("(f): window title    (d:yyyy-MM-dd HH.mm.ss): date and time", "(f): tiêu đề cửa sổ    (d:yyyy-MM-dd HH.mm.ss): ngày giờ"));
        ui.add(egui::Slider::new(&mut config.quality, 10..=100).text(tr("Quality (JPG, WebP, AVIF)", "Chất lượng (JPG, WebP, AVIF)")));
        ui.horizontal(|ui| {
            ui.label(tr("External editor", "Trình sửa ảnh khác"));
            ui.add(egui::TextEdit::singleline(&mut config.external_editor).desired_width(260.0));
            if ui.button("...").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("EXE", &["exe"]).pick_file() {
                    config.external_editor = path.to_string_lossy().into_owned();
                }
            }
        });
    }

    fn capturing(&mut self, ui: &mut egui::Ui) {
        let config = &mut self.config;
        ui.checkbox(&mut config.cursor, tr("Include the mouse pointer", "Chụp cả con trỏ chuột"));
        ui.checkbox(&mut config.all_screens, tr("Full screen covers every monitor", "Toàn màn hình gồm mọi màn hình"));
        ui.checkbox(&mut config.magnifier, tr("Show the magnifier while selecting", "Hiện kính lúp khi chọn vùng"));
        ui.checkbox(&mut config.date_stamp, tr("Add date and time to the picture", "Đóng dấu ngày giờ lên ảnh"));
        ui.horizontal(|ui| {
            ui.label(tr("Delay before capture", "Chờ trước khi chụp"));
            ui.add(egui::DragValue::new(&mut config.delay).range(0..=60).suffix(" s"));
            ui.label(tr("Automatic capture every", "Tự động chụp mỗi"));
            let mut interval = if config.interval == 0 { 10 } else { config.interval };
            if ui.add(egui::DragValue::new(&mut interval).range(1..=86400).suffix(" s")).changed() {
                config.interval = interval;
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("Fixed size", "Cỡ cố định"));
            ui.add(egui::DragValue::new(&mut config.fixed_width).range(8..=7680));
            ui.label("x");
            ui.add(egui::DragValue::new(&mut config.fixed_height).range(8..=4320));
        });
        ui.horizontal(|ui| {
            ui.label(tr("Color format", "Kiểu ghi mã màu"));
            let current = tools::COLOR_FORMATS[config.color_format.min(tools::COLOR_FORMATS.len() - 1)];
            egui::ComboBox::from_id_salt("color").selected_text(current).show_ui(ui, |ui| {
                for (index, name) in tools::COLOR_FORMATS.into_iter().enumerate() {
                    ui.selectable_value(&mut config.color_format, index, name);
                }
            });
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.startup, tr("Start with Windows", "Khởi động cùng Windows"));
        let panel = &mut self.config.panel;
        ui.checkbox(&mut panel.auto_hide, tr("Hide automatically at the top of the screen", "Tự ẩn khi đặt ở mép trên màn hình"));
        ui.add_enabled_ui(panel.auto_hide, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Show after", "Hiện sau"));
                ui.add(egui::DragValue::new(&mut panel.show_delay_ms).range(0..=3000).speed(10).suffix(" ms"));
                ui.label(tr("Hide after", "Ẩn sau"));
                ui.add(egui::DragValue::new(&mut panel.hide_delay_ms).range(100..=10000).speed(10).suffix(" ms"));
            });
        });
        ui.checkbox(&mut panel.locked, tr("Lock position", "Khoá vị trí"));
        ui.checkbox(&mut panel.large, tr("Larger buttons", "Nút lớn hơn"));
        ui.checkbox(&mut panel.hide_while_recording, tr("Hide while recording", "Ẩn trong lúc quay"));
        ui.label(tr("Buttons", "Các nút"));
        ui.horizontal_wrapped(|ui| {
            for mode in Mode::ALL.into_iter().filter(|m| *m != Mode::TogglePanel) {
                let mut on = panel.buttons.contains(&mode);
                if ui.toggle_value(&mut on, mode.name()).changed() {
                    if on { panel.buttons.push(mode) } else { panel.buttons.retain(|b| *b != mode) }
                    // Giữ thứ tự chuẩn.
                    panel.buttons.sort();
                }
            }
        });
    }

    fn keys(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("keys").num_columns(3).striped(true).show(ui, |ui| {
            for mode in Mode::ALL {
                let position = self.config.hotkeys.iter().position(|(m, _)| *m == mode);
                let mut on = position.is_some();
                if ui.checkbox(&mut on, mode.name()).changed() {
                    match position {
                        Some(index) => drop(self.config.hotkeys.remove(index)),
                        None => self.config.hotkeys.push((mode, Hotkey { modifiers: 2 | 1, key: 0x70 + mode as u32 % 12 })),
                    }
                }
                if let Some((_, key)) = self.config.hotkeys.iter_mut().find(|(m, _)| *m == mode) {
                    ui.horizontal(|ui| hotkey(ui, ("key", mode as u32), key));
                }
                ui.end_row();
            }
            let recorder = &mut self.config.recorder;
            for (name, key) in [
                (tr("Recorder: stop", "Bộ quay: dừng"), &mut recorder.stop_key),
                (tr("Recorder: pause", "Bộ quay: tạm dừng"), &mut recorder.pause_key),
                (tr("Recorder: zoom", "Bộ quay: phóng to"), &mut recorder.zoom_key),
            ] {
                ui.label(name);
                ui.horizontal(|ui| hotkey(ui, name, key));
                ui.end_row();
            }
        });
    }

    /// Phím không dùng được và lý do.
    fn bad_key(&self) -> Option<(&'static str, Hotkey)> {
        let recorder = &self.config.recorder;
        let mut seen = std::collections::HashSet::new();
        let keys = self.config.hotkeys.iter().map(|(_, k)| *k).chain([recorder.stop_key, recorder.pause_key, recorder.zoom_key]);
        keys.into_iter().find_map(|k| {
            if k.blocks_typing() {
                Some((tr("Add Ctrl, Alt or Win, or this key can no longer be typed:", "Hãy thêm Ctrl, Alt hoặc Win, không thì không gõ được phím này nữa:"), k))
            } else {
                (!seen.insert((k.modifiers, k.key))).then_some((tr("Used twice:", "Bị trùng phím:"), k))
            }
        })
    }

    fn save(&mut self, context: &egui::Context) {
        let config = self.config.clone();
        // Các mục do thanh công cụ và bộ quay tự ghi thì giữ bản mới nhất.
        let result = Config::load();
        let mut config = Config { last_region: result.last_region, editor_style: result.editor_style, marker_style: result.marker_style, ..config };
        config.panel.position = result.panel.position;
        config.panel.visible = result.panel.visible;
        let recorder = config.recorder.clone();
        config.recorder = result.recorder;
        config.recorder.folder = recorder.folder;
        (config.recorder.stop_key, config.recorder.pause_key, config.recorder.zoom_key) = (recorder.stop_key, recorder.pause_key, recorder.zoom_key);
        let result = config.save().and_then(|_| if self.startup == capture::starts_with_windows() { Ok(()) } else { capture::start_with_windows(self.startup) });
        match result {
            Ok(()) => {
                panel::reload();
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }
}

impl eframe::App for Window {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::bottom("actions").show(context, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let bad = self.bad_key();
                if ui.add_enabled(bad.is_none(), primary_button(tr("Save", "Lưu"))).clicked() {
                    self.save(context);
                }
                if ui.button(tr("Cancel", "Huỷ")).clicked() {
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if ui.button(tr("Restore defaults", "Về mặc định")).clicked() {
                    self.config = Config { last_region: self.saved.last_region, ..Config::default() };
                }
                if let Some((reason, key)) = bad {
                    ui.colored_label(FAILURE, format!("{reason} {}", key.text()));
                }
                if let Some(error) = &self.error {
                    ui.colored_label(FAILURE, error);
                }
            });
            ui.add_space(8.0);
        });
        egui::CentralPanel::default().show(context, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.heading(tr("Output", "Đầu ra"));
                self.output(ui);
                ui.separator();
                ui.heading(tr("Capture", "Chụp"));
                self.capturing(ui);
                ui.separator();
                ui.heading(tr("Toolbar", "Thanh công cụ"));
                self.toolbar(ui);
                ui.separator();
                ui.heading(tr("Shortcuts", "Phím tắt"));
                self.keys(ui);
                ui.separator();
                ui.heading(tr("Recordings", "Bản quay"));
                let default = Config::default().video_folder();
                folder(ui, tr("Folder", "Thư mục"), &mut self.config.recorder.folder, &default);
            });
        });
    }
}
