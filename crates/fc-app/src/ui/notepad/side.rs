//! Khung bên trái: cây thư mục và danh sách hàm.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText};
use fc_capture::tr;

use super::Notepad;
use crate::ui::file_name;

#[derive(Default)]
pub struct Tree {
    open: HashSet<PathBuf>,
    /// Thư mục đã đọc: thư mục con rồi file.
    known: HashMap<PathBuf, Vec<(PathBuf, bool)>>,
}

fn read(folder: &Path) -> Vec<(PathBuf, bool)> {
    let mut list: Vec<(PathBuf, bool)> = std::fs::read_dir(folder).into_iter().flatten().flatten().take(5000).map(|e| (e.path(), e.file_type().is_ok_and(|t| t.is_dir()))).collect();
    list.sort_by_key(|(path, folder)| (!folder, file_name(path).to_lowercase()));
    list
}

impl Tree {
    fn show(&mut self, ui: &mut egui::Ui, folder: &Path, depth: usize, chosen: &mut Option<PathBuf>) {
        let list = self.known.entry(folder.to_owned()).or_insert_with(|| read(folder)).clone();
        for (path, is_folder) in list {
            let open = is_folder && self.open.contains(&path);
            ui.horizontal(|ui| {
                ui.add_space(depth as f32 * 14.0);
                let text = if is_folder { format!("{} {}", if open { "⏷" } else { "⏵" }, file_name(&path)) } else { format!("    {}", file_name(&path)) };
                let label = egui::Label::new(if is_folder { RichText::new(text).strong() } else { RichText::new(text) }).truncate().selectable(false).sense(egui::Sense::click());
                if ui.add(label).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    if !is_folder {
                        *chosen = Some(path.clone());
                    } else if open {
                        self.open.remove(&path);
                        self.known.remove(&path);
                    } else {
                        self.open.insert(path.clone());
                    }
                }
            });
            if open {
                self.show(ui, &path, depth + 1, chosen);
            }
        }
    }
}

impl Notepad {
    pub fn side_panel(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let both = self.look.functions && self.look.folder;
        let half = ui.available_height() / 2.0;
        if self.look.folder {
            ui.horizontal(|ui| {
                ui.strong(self.session.folder.as_deref().map_or_else(|| tr("Folder", "Thư mục").to_owned(), file_name));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").clicked() {
                        self.look.folder = false;
                    }
                    if ui.small_button("...").on_hover_text(tr("Choose a folder", "Chọn thư mục")).clicked() {
                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                            self.session.folder = Some(folder);
                            self.tree = Tree::default();
                        }
                    }
                    if ui.small_button("↻").on_hover_text(tr("Refresh", "Làm mới")).clicked() {
                        self.tree.known.clear();
                    }
                });
            });
            let mut chosen = None;
            let height = if both { half - 30.0 } else { f32::INFINITY };
            egui::ScrollArea::vertical().id_salt("tree").auto_shrink([false, both]).max_height(height).show(ui, |ui| match self.session.folder.clone() {
                Some(folder) => self.tree.show(ui, &folder, 0, &mut chosen),
                None => _ = ui.weak(tr("Choose a folder to see its files here.", "Chọn một thư mục để thấy các file ở đây.")),
            });
            if let Some(path) = chosen {
                self.open(context, path, None);
            }
        }
        if both {
            ui.separator();
        }
        if self.look.functions {
            ui.horizontal(|ui| {
                ui.strong(tr("Functions", "Danh sách hàm"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").clicked() {
                        self.look.functions = false;
                    }
                });
            });
            let mut go = None;
            if let Some(tab) = self.tab() {
                let line = tab.document.line_of(tab.document.caret().head);
                let list = tab.symbols().to_vec();
                if list.is_empty() {
                    ui.weak(tr("Nothing to list in this file.", "File này không có gì để liệt kê."));
                }
                let here = list.iter().rposition(|s| s.line <= line);
                egui::ScrollArea::vertical().id_salt("functions").auto_shrink(false).show_rows(ui, 18.0, list.len(), |ui, rows| {
                    for index in rows {
                        let symbol = &list[index];
                        ui.horizontal(|ui| {
                            ui.add_space(symbol.depth.min(8) as f32 * 12.0);
                            let text = RichText::new(&symbol.name);
                            let text = if here == Some(index) { text.strong().color(crate::ui::ACCENT) } else { text };
                            if ui.add(egui::Label::new(text).truncate().selectable(false).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                go = Some(symbol.line);
                            }
                        });
                    }
                });
            }
            if let Some(line) = go {
                self.go(line);
                context.memory_mut(|m| m.request_focus(super::keys_id()));
            }
        }
    }
}
