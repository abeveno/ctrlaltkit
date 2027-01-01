//! Hộp thoại so sánh và đồng bộ hai thư mục.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;

use anyhow::Result;
use eframe::egui::{self, Color32, RichText};
use fc_capture::tr;
use fc_files::Progress;
use fc_files::compare::{Action, Options, Pair, State, compare, suggest};
use fc_tools::output::readable_size;

use crate::ui::tools::{finished, work};
use crate::ui::viewer::date;
use crate::ui::{FAILURE, SUCCESS, primary_button};

pub struct Sync {
    pub left: PathBuf,
    pub right: PathBuf,
    filter: String,
    options: Options,
    /// Làm bên phải giống hệt bên trái.
    mirror: bool,
    hide_same: bool,
    rows: Vec<(Pair, Action)>,
    comparing: Option<JoinHandle<Result<Vec<Pair>>>>,
    progress: Arc<Progress>,
    error: Option<String>,
    compared: bool,
    /// Đã bấm đồng bộ và đang chờ xác nhận.
    asking: bool,
}

pub enum Done {
    Start(Vec<(String, Action)>),
    Close,
}

fn arrow(action: Action) -> (&'static str, Color32) {
    match action {
        Action::Nothing => ("=", Color32::GRAY),
        Action::ToRight => ("→", SUCCESS),
        Action::ToLeft => ("←", SUCCESS),
        Action::DeleteLeft => ("🗑 ←", FAILURE),
        Action::DeleteRight => ("→ 🗑", FAILURE),
    }
}

/// Việc kế tiếp khi bấm vào mũi tên.
fn next(pair: &Pair, action: Action) -> Action {
    let steps: &[Action] = match (&pair.left, &pair.right) {
        (Some(_), Some(_)) => &[Action::Nothing, Action::ToRight, Action::ToLeft],
        (Some(_), None) => &[Action::Nothing, Action::ToRight, Action::DeleteLeft],
        _ => &[Action::Nothing, Action::ToLeft, Action::DeleteRight],
    };
    let at = steps.iter().position(|s| *s == action).unwrap_or(0);
    steps[(at + 1) % steps.len()]
}

impl Sync {
    pub fn new(left: &Path, right: &Path) -> Sync {
        Sync {
            left: left.to_owned(),
            right: right.to_owned(),
            filter: String::new(),
            options: Options { subfolders: true, contents: false },
            mirror: false,
            hide_same: true,
            rows: Vec::new(),
            comparing: None,
            progress: Arc::default(),
            error: None,
            compared: false,
            asking: false,
        }
    }

    fn start(&mut self, context: &egui::Context) {
        self.progress = Arc::default();
        self.rows.clear();
        (self.error, self.asking) = (None, false);
        let (left, right, filter, options, progress) = (self.left.clone(), self.right.clone(), self.filter.clone(), self.options, Arc::clone(&self.progress));
        self.comparing = Some(work(context, move || compare(&left, &right, &filter, options, &progress)));
    }

    pub fn show(&mut self, context: &egui::Context) -> Option<Done> {
        if let Some(result) = finished(&mut self.comparing) {
            match result {
                Ok(pairs) => {
                    self.rows = pairs.into_iter().map(|p| (suggest(p.state, self.mirror), p)).map(|(a, p)| (p, a)).collect();
                    self.compared = true;
                }
                Err(_) if self.progress.is_canceled() => {}
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        } else if self.comparing.is_some() {
            context.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let mut result = None;
        let size = context.screen_rect().size();
        egui::Modal::new(egui::Id::new("sync")).show(context, |ui| {
            ui.set_width(size.x - 80.0);
            ui.heading(tr("Compare and synchronize folders", "So sánh và đồng bộ hai thư mục"));
            ui.add_space(4.0);
            ui.add(egui::Label::new(format!("{}  {}", tr("Left:", "Trái:"), self.left.display())).truncate());
            ui.add(egui::Label::new(format!("{}  {}", tr("Right:", "Phải:"), self.right.display())).truncate());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.options.subfolders, tr("Subfolders too", "Cả thư mục con"));
                ui.checkbox(&mut self.options.contents, tr("Compare the contents (slow)", "So cả nội dung (chậm)"));
                if ui.checkbox(&mut self.mirror, tr("Make the right side the same as the left", "Làm bên phải giống hệt bên trái")).changed() {
                    for (pair, action) in &mut self.rows {
                        *action = suggest(pair.state, self.mirror);
                    }
                    self.asking = false;
                }
                ui.checkbox(&mut self.hide_same, tr("Hide identical files", "Ẩn file giống nhau"));
                ui.label(tr("Filter", "Lọc"));
                ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(120.0).hint_text("*.jpg"));
                if self.comparing.is_none() {
                    if ui.add(primary_button(tr("Compare", "So sánh"))).clicked() {
                        self.start(context);
                    }
                } else {
                    if ui.button(tr("Stop", "Dừng")).clicked() {
                        self.progress.cancel();
                    }
                    ui.spinner();
                }
            });
            ui.separator();
            let shown: Vec<usize> = (0..self.rows.len()).filter(|i| !(self.hide_same && self.rows[*i].0.state == State::Same)).collect();
            let height = (size.y - 330.0).clamp(80.0, 900.0);
            egui::ScrollArea::vertical().auto_shrink(false).max_height(height).min_scrolled_height(height).show_rows(ui, 22.0, shown.len(), |ui, rows| {
                for index in &shown[rows] {
                    let (pair, action) = &mut self.rows[*index];
                    ui.horizontal(|ui| {
                        let (text, color) = arrow(*action);
                        if ui.add_sized([46.0, 20.0], egui::Button::new(RichText::new(text).color(color))).on_hover_text(tr("Click to change", "Bấm để đổi")).clicked() {
                            *action = next(pair, *action);
                            self.asking = false;
                        }
                        let side = |ui: &mut egui::Ui, item: &Option<fc_files::Item>| {
                            let text = item.as_ref().map_or_else(|| "-".to_owned(), |i| format!("{}  {}", i.modified.map(date).unwrap_or_default(), readable_size(i.size.unwrap_or(0))));
                            ui.add_sized([190.0, 18.0], egui::Label::new(RichText::new(text).weak().size(13.0)));
                        };
                        side(ui, &pair.left);
                        side(ui, &pair.right);
                        ui.add(egui::Label::new(&pair.name).truncate());
                    });
                }
                if shown.is_empty() && self.compared && self.comparing.is_none() {
                    ui.weak(tr("The two folders have the same files.", "Hai thư mục có các file giống nhau."));
                }
            });
            ui.separator();
            if let Some(error) = &self.error {
                ui.colored_label(FAILURE, error);
            }
            let count = |wanted: &[Action]| self.rows.iter().filter(|(_, a)| wanted.contains(a)).count();
            let (right, left, deleted) = (count(&[Action::ToRight]), count(&[Action::ToLeft]), count(&[Action::DeleteLeft, Action::DeleteRight]));
            ui.horizontal(|ui| {
                ui.label(format!("→ {right}   ← {left}"));
                if deleted > 0 {
                    ui.colored_label(FAILURE, format!("{} {deleted}", tr("To the Recycle Bin:", "Vào Thùng rác:")));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let work = right + left + deleted;
                    if self.asking {
                        // Đồng bộ đè lên bản cũ nên phải bấm hai lần.
                        if ui.add(primary_button(tr("Yes, start", "Đúng, bắt đầu"))).clicked() {
                            let work = self.rows.iter().filter(|(_, a)| *a != Action::Nothing).map(|(p, a)| (p.name.clone(), *a)).collect();
                            result = Some(Done::Start(work));
                        }
                        ui.label(tr("Older copies will be replaced. Continue?", "Bản cũ sẽ bị thay. Tiếp tục?"));
                    } else if ui.add_enabled(work > 0 && self.comparing.is_none(), primary_button(tr("Synchronize", "Đồng bộ"))).clicked() {
                        self.asking = true;
                    }
                    if ui.button(tr("Close", "Đóng")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        result = Some(Done::Close);
                    }
                });
            });
        });
        result
    }
}

impl Drop for Sync {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}
