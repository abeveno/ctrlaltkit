//! Trang chọn loại file mở bằng trình xem khi bấm đúp.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{self, RichText};
use fc_model::lang::tr;

use super::{FAILURE, SUCCESS, primary_button};
use crate::default_apps::{self, GROUPS, Holder};

#[derive(Default)]
pub struct Panel {
    /// Trống khi chưa hỏi Windows lần nào.
    holders: BTreeMap<&'static str, Holder>,
    wanted: BTreeSet<String>,
    applied: BTreeSet<String>,
    error: Option<String>,
    /// Vừa bấm Áp dụng: cuộn tới phần còn phải làm.
    show_state: bool,
}

impl Panel {
    fn refresh(&mut self) {
        let first = self.holders.is_empty();
        self.holders = GROUPS.iter().flat_map(|g| g.extensions).map(|e| (*e, default_apps::holder(e))).collect();
        self.applied = default_apps::chosen();
        if first {
            self.wanted = if self.applied.is_empty() { default_apps::suggested() } else { self.applied.clone() };
        }
    }

    fn apply(&mut self, wanted: BTreeSet<String>) {
        self.error = default_apps::apply(&wanted).err().map(|e| format!("{e:#}"));
        self.wanted = wanted;
        self.show_state = true;
        self.refresh();
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        // Người dùng vừa từ Cài đặt của Windows quay lại.
        let back = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true))));
        if self.holders.is_empty() || back {
            self.refresh();
        }
        ui.add_space(4.0);
        ui.label(tr(
            "Choose the files that open in the Ctrl-Alt-Kit viewer when you double-click them.",
            "Chọn những loại file sẽ mở bằng trình xem của Ctrl-Alt-Kit khi bấm đúp.",
        ));
        ui.add_space(8.0);
        for group in GROUPS {
            self.group(ui, group);
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let changed = self.wanted != self.applied;
            if ui.add_enabled(changed, primary_button(tr("Apply", "Áp dụng"))).clicked() {
                self.apply(self.wanted.clone());
            }
            let give_back = egui::Button::new(tr("Stop using it for all files", "Thôi dùng cho mọi loại file"));
            if ui.add_enabled(!self.applied.is_empty(), give_back).clicked() {
                self.apply(BTreeSet::new());
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error.as_str());
        }
        if !self.applied.is_empty() {
            ui.add_space(12.0);
            let state = ui.scope(|ui| self.state(ui)).response;
            if std::mem::take(&mut self.show_state) {
                state.scroll_to_me(Some(egui::Align::BOTTOM));
            }
        }
        ui.add_space(10.0);
    }

    fn group(&mut self, ui: &mut egui::Ui, group: &default_apps::Group) {
        let count = group.extensions.iter().filter(|e| self.wanted.contains(**e)).count();
        let ours = group.extensions.iter().filter(|e| self.holders.get(*e) == Some(&Holder::Us)).count();
        let id = ui.make_persistent_id(("default-apps", group.id));
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
            .show_header(ui, |ui| {
                let mut all = count == group.extensions.len();
                let some = count > 0 && !all;
                let title = RichText::new(group.title()).strong();
                if ui.add(egui::Checkbox::new(&mut all, title).indeterminate(some)).changed() {
                    for extension in group.extensions {
                        if all { self.wanted.insert((*extension).to_owned()) } else { self.wanted.remove(*extension) };
                    }
                }
                let examples = group.extensions.iter().take(5).copied().collect::<Vec<_>>().join(", ");
                ui.weak(if group.extensions.len() > 5 { format!("{examples}...") } else { examples });
                if ours > 0 {
                    ui.colored_label(SUCCESS, format!("{}: {ours}/{}", tr("Opens here", "Đang mở ở đây"), group.extensions.len()));
                }
            })
            .body(|ui| {
                ui.horizontal_wrapped(|ui| {
                    for extension in group.extensions {
                        let on = self.wanted.contains(*extension);
                        let hint = match self.holders.get(extension) {
                            Some(Holder::Us) => "Ctrl-Alt-Kit",
                            Some(Holder::Other(name)) => name,
                            _ => tr("No program yet", "Chưa có chương trình nào"),
                        };
                        if ui.selectable_label(on, *extension).on_hover_text(format!("{} {hint}", tr("Opens with:", "Đang mở bằng:"))).clicked() {
                            if on { self.wanted.remove(*extension) } else { self.wanted.insert((*extension).to_owned()) };
                        }
                    }
                });
            });
    }

    /// Những loại đã đăng ký nhưng Windows còn để cho chương trình khác.
    fn state(&self, ui: &mut egui::Ui) {
        let mut others: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (extension, holder) in self.holders.iter().filter(|(e, _)| self.applied.contains(**e)) {
            if let Holder::Other(name) = holder {
                others.entry(name).or_default().push(extension);
            }
        }
        if others.is_empty() {
            ui.colored_label(SUCCESS, tr("All the chosen files open in Ctrl-Alt-Kit.", "Mọi loại file đã chọn đều mở bằng Ctrl-Alt-Kit."));
            return;
        }
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr("These still open in another program:", "Các loại này vẫn mở bằng chương trình khác:")).strong());
            ui.label(tr(
                "Windows only lets you change these yourself, so no program can take them over. Open Windows Settings, click a file type and pick Ctrl-Alt-Kit. Or double-click such a file: if Windows asks, pick Ctrl-Alt-Kit and press Always.",
                "Windows chỉ cho chính bạn đổi các loại này, không chương trình nào tự giành được. Mở Cài đặt Windows, bấm vào từng đuôi file rồi chọn Ctrl-Alt-Kit. Hoặc bấm đúp vào file loại đó: nếu Windows hỏi thì chọn Ctrl-Alt-Kit rồi bấm Luôn luôn.",
            ));
            ui.add_space(4.0);
            if ui.add(primary_button(tr("Open Windows Settings", "Mở Cài đặt Windows"))).clicked() {
                default_apps::open_windows_settings();
            }
            ui.add_space(4.0);
            for (name, extensions) in &others {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{name}:"));
                    ui.weak(extensions.join(", "));
                });
            }
        });
    }
}
