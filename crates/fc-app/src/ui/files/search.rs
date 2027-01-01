//! Hộp thoại tìm file.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, RichText};
use fc_capture::tr;
use fc_files::search::{Query, search};
use fc_files::{Item, Progress};
use fc_tools::output::readable_size;

use crate::ui::viewer::date;
use crate::ui::{primary_button, show_in_folder};

/// Nhiều hơn nữa thì không ai đọc hết, mà danh sách lại ngốn bộ nhớ.
const MOST: usize = 50_000;

pub struct Search {
    folder: PathBuf,
    query: Query,
    megabytes: [f32; 2],
    results: Vec<Item>,
    found: Option<Receiver<Item>>,
    progress: Arc<Progress>,
    selected: Option<usize>,
    started: bool,
}

pub enum Chosen {
    Go(PathBuf),
    View(PathBuf),
    /// Đưa kết quả trong một thư mục ra khung: đánh dấu chúng.
    Close,
}

impl Search {
    pub fn new(folder: &Path) -> Search {
        Search { folder: folder.to_owned(), query: Query { subfolders: true, ..Query::default() }, megabytes: [0.0; 2], results: Vec::new(), found: None, progress: Arc::default(), selected: None, started: false }
    }

    fn start(&mut self, context: &egui::Context) {
        self.progress.cancel();
        self.progress = Arc::default();
        self.results.clear();
        self.selected = None;
        self.started = true;
        [self.query.at_least, self.query.at_most] = self.megabytes.map(|m| (m.max(0.0) as f64 * 1024.0 * 1024.0) as u64);
        let (sender, found) = channel();
        self.found = Some(found);
        let (folder, query, progress, context) = (self.folder.clone(), self.query.clone(), Arc::clone(&self.progress), context.clone());
        std::thread::spawn(move || {
            let mut count = 0;
            search(&folder, &query, &progress, &mut |item| {
                count += 1;
                if count > MOST || sender.send(item).is_err() {
                    progress.cancel();
                }
            });
            drop(sender);
            context.request_repaint();
        });
    }

    pub fn show(&mut self, context: &egui::Context) -> Option<Chosen> {
        let mut chosen = None;
        if let Some(found) = &self.found {
            loop {
                match found.try_recv() {
                    Ok(item) => self.results.push(item),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        context.request_repaint_after(std::time::Duration::from_millis(100));
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        self.found = None;
                        break;
                    }
                }
            }
        }
        let size = context.screen_rect().size();
        egui::Modal::new(egui::Id::new("search")).show(context, |ui| {
            ui.set_width((size.x - 80.0).min(900.0));
            ui.heading(tr("Find files", "Tìm file"));
            ui.add(egui::Label::new(RichText::new(self.folder.display().to_string()).weak()).truncate());
            ui.add_space(6.0);
            let mut go = false;
            egui::Grid::new("query").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label(tr("File name", "Tên file"));
                let edit = ui.add(egui::TextEdit::singleline(&mut self.query.names).desired_width(420.0).hint_text(tr("*.jpg;*.png or part of a name", "*.jpg;*.png hoặc một phần của tên")));
                if !self.started && ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                go |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.end_row();
                ui.label(tr("Containing text", "Có chứa chữ"));
                let edit = ui.add(egui::TextEdit::singleline(&mut self.query.text).desired_width(420.0));
                go |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.end_row();
                ui.label(tr("Size (MB)", "Dung lượng (MB)"));
                ui.horizontal(|ui| {
                    ui.label(tr("from", "từ"));
                    ui.add(egui::DragValue::new(&mut self.megabytes[0]).range(0.0..=1e6).speed(0.5));
                    ui.label(tr("to", "đến"));
                    ui.add(egui::DragValue::new(&mut self.megabytes[1]).range(0.0..=1e6).speed(0.5));
                    ui.weak(tr("0 = no limit", "0 = không giới hạn"));
                });
                ui.end_row();
                ui.label(tr("Changed in the last", "Sửa trong vòng"));
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.query.days).range(0..=36_500).suffix(tr(" days", " ngày")));
                    ui.weak(tr("0 = no limit", "0 = không giới hạn"));
                });
                ui.end_row();
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.query.subfolders, tr("Subfolders too", "Cả thư mục con"));
                ui.checkbox(&mut self.query.hidden, tr("Hidden files too", "Cả file ẩn"));
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if self.found.is_none() {
                    go |= ui.add(primary_button(tr("Find", "Tìm"))).clicked();
                } else if ui.button(tr("Stop", "Dừng")).clicked() {
                    self.progress.cancel();
                }
                if self.found.is_some() {
                    ui.spinner();
                    ui.add(egui::Label::new(RichText::new(self.progress.current().display().to_string()).weak()).truncate());
                } else if self.started {
                    ui.label(format!("{} {}", self.results.len(), tr("found", "kết quả")));
                }
            });
            if go {
                self.start(context);
            }
            ui.separator();
            let height = (size.y - 400.0).clamp(80.0, 460.0);
            egui::ScrollArea::vertical().auto_shrink(false).max_height(height).min_scrolled_height(height).show_rows(ui, 20.0, self.results.len(), |ui, rows| {
                for index in rows {
                    let item = &self.results[index];
                    ui.horizontal(|ui| {
                        let name = item.path.strip_prefix(&self.folder).unwrap_or(&item.path).display().to_string();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.weak(item.modified.map(date).unwrap_or_default());
                            ui.weak(item.size.map(readable_size).unwrap_or_default());
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                let sign = if item.folder { "📁 " } else { "" };
                                let response = ui.add(egui::Button::new(format!("{sign}{name}")).frame(false).selected(self.selected == Some(index)).truncate());
                                if response.clicked() {
                                    self.selected = Some(index);
                                }
                                if response.double_clicked() {
                                    chosen = Some(Chosen::Go(item.path.clone()));
                                }
                            });
                        });
                    });
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                let path = self.selected.and_then(|i| self.results.get(i)).map(|i| i.path.clone());
                ui.add_enabled_ui(path.is_some(), |ui| {
                    let path = path.unwrap_or_default();
                    if ui.button(tr("Go to the file", "Tới chỗ file")).clicked() {
                        chosen = Some(Chosen::Go(path.clone()));
                    }
                    if ui.button(tr("View", "Xem")).clicked() {
                        chosen = Some(Chosen::View(path.clone()));
                    }
                    if ui.button(tr("Show in Explorer", "Hiện trong Explorer")).clicked() {
                        show_in_folder(&path);
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Close", "Đóng")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        chosen = Some(Chosen::Close);
                    }
                });
            });
        });
        chosen
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}
