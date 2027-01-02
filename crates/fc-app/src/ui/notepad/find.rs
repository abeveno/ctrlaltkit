//! Thanh tìm và thay, và danh sách kết quả.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;

use anyhow::Result;
use eframe::egui::{self, Key, RichText};
use fc_capture::tr;
use fc_text::{Finder, Hit, Hunt, Mode};

use crate::ui::tools::{finished, work};
use crate::ui::{FAILURE, file_name};

#[derive(Clone, Copy, PartialEq)]
pub enum Scope {
    Here,
    /// Mọi tab đang mở.
    Open,
    Folder,
}

/// Điều thanh tìm muốn cửa sổ làm.
pub enum Ask {
    Next(bool),
    Replace,
    ReplaceAll,
    Count,
    SelectAll,
    Mark,
    List,
    Go(Hit),
}

pub struct Search {
    pub open: bool,
    pub focus: bool,
    pub query: String,
    with: String,
    mode: Mode,
    exact: bool,
    whole: bool,
    pub chosen_only: bool,
    pub scope: Scope,
    pub folder: String,
    names: String,
    deep: bool,
    pub finder: Option<Finder>,
    error: Option<String>,
    hunting: Option<(Option<JoinHandle<Result<Vec<Hit>>>>, Arc<Hunt>)>,
    replacing: Option<JoinHandle<Result<(usize, Vec<String>)>>>,
    confirm: bool,
    pub hits: Option<Vec<Hit>>,
    /// Lần tìm trong thư mục đang chạy, và lần đã cho ra danh sách này, tìm gì và ở đâu.
    asked: String,
    found: Option<String>,
}

impl Default for Search {
    fn default() -> Search {
        Search { open: false, focus: false, query: String::new(), with: String::new(), mode: Mode::Plain, exact: false, whole: false, chosen_only: false, scope: Scope::Here, folder: String::new(), names: String::new(), deep: true, finder: None, error: None, hunting: None, replacing: None, confirm: false, hits: None, asked: String::new(), found: None }
    }
}

impl Search {
    pub fn refresh(&mut self) {
        (self.error, self.finder, self.confirm) = (None, None, false);
        if !self.query.is_empty() {
            match Finder::new(&self.query, self.mode, self.exact, self.whole) {
                Ok(finder) => self.finder = Some(finder),
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
    }

    /// Mở thanh tìm, lấy luôn chữ đang chọn.
    pub fn start(&mut self, chosen: &str, scope: Scope) {
        (self.open, self.focus, self.scope) = (true, true, scope);
        if !chosen.is_empty() && !chosen.contains('\n') && chosen.chars().count() < 500 {
            self.query = chosen.to_owned();
            self.mode = Mode::Plain;
        }
        self.refresh();
    }

    pub fn with(&self) -> &str {
        &self.with
    }

    pub fn is_regex(&self) -> bool {
        self.mode == Mode::Regex
    }

    fn key(&self) -> String {
        format!("{:?}", (&self.query, mode_name(self.mode), self.exact, self.whole, &self.folder, &self.names, self.deep))
    }

    /// Kết quả trong các tab đang mở: không dùng để thay file trên đĩa.
    pub fn list(&mut self, hits: Vec<Hit>) {
        (self.hits, self.found) = (Some(hits), None);
    }

    fn hunt(&mut self, context: &egui::Context) {
        let Some(finder) = self.finder.clone() else { return };
        let (folder, names, deep, hunt) = (PathBuf::from(self.folder.trim()), self.names.clone(), self.deep, Arc::new(Hunt::default()));
        let shared = hunt.clone();
        self.asked = self.key();
        self.hunting = Some((Some(work(context, move || {
            anyhow::ensure!(folder.is_dir(), "{} {}", tr("There is no such folder:", "Không có thư mục này:"), folder.display());
            Ok(fc_text::hunt(&folder, &names, deep, &finder, &shared))
        })), hunt));
    }

    /// Nhận kết quả từ luồng nền. Trả về lời nhắn và `true` nếu tốt.
    pub fn poll(&mut self, context: &egui::Context) -> Option<(String, bool)> {
        if let Some((thread, hunt)) = &mut self.hunting {
            context.request_repaint_after(std::time::Duration::from_millis(100));
            if let Some(result) = finished(thread) {
                let files = hunt.files.load(Ordering::Relaxed);
                self.hunting = None;
                return Some(match result {
                    Ok(hits) => {
                        let text = format!("{} {}, {files} {}", hits.len(), tr("matches", "chỗ khớp"), tr("files searched", "file đã tìm"));
                        (self.hits, self.found) = (Some(hits), Some(std::mem::take(&mut self.asked)));
                        (text, true)
                    }
                    Err(error) => (format!("{error:#}"), false),
                });
            }
        }
        match finished(&mut self.replacing)? {
            Ok((count, errors)) if errors.is_empty() => {
                self.hits = None;
                Some((format!("{count} {}", tr("replaced", "chỗ đã thay")), true))
            }
            Ok((_, errors)) => Some((errors.join("; "), false)),
            Err(error) => Some((format!("{error:#}"), false)),
        }
    }

    /// Các file sẽ bị sửa khi thay trong thư mục. Đã đổi chữ cần tìm hay thư mục thì phải tìm lại mới được thay.
    fn files(&self) -> Vec<PathBuf> {
        if self.found.as_ref() != Some(&self.key()) {
            return Vec::new();
        }
        let mut files: Vec<PathBuf> = self.hits.iter().flatten().map(|h| h.path.clone()).collect();
        files.dedup();
        files
    }

    pub fn bar(&mut self, context: &egui::Context, ui: &mut egui::Ui) -> Option<Ask> {
        let mut ask = None;
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut self.query).hint_text(tr("Find", "Tìm")).desired_width(260.0));
            if std::mem::take(&mut self.focus) {
                edit.request_focus();
                if let Some(mut state) = egui::TextEdit::load_state(context, edit.id) {
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(self.query.chars().count()))));
                    state.store(context, edit.id);
                }
            }
            changed |= edit.changed();
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                let back = ui.input(|i| i.modifiers.shift);
                if self.scope == Scope::Here {
                    ask = Some(Ask::Next(back));
                } else {
                    ask = Some(Ask::List);
                }
                edit.request_focus();
            }
            if ui.button("⏶").on_hover_text("Shift+F3").clicked() {
                ask = Some(Ask::Next(true));
            }
            if ui.button("⏷").on_hover_text("F3").clicked() {
                ask = Some(Ask::Next(false));
            }
            changed |= ui.toggle_value(&mut self.exact, "Aa").on_hover_text(tr("Match case", "Phân biệt hoa thường")).changed();
            changed |= ui.toggle_value(&mut self.whole, tr("Whole word", "Trọn từ")).changed();
            egui::ComboBox::from_id_salt("mode").width(150.0).selected_text(mode_name(self.mode)).show_ui(ui, |ui| {
                for mode in [Mode::Plain, Mode::Extended, Mode::Regex] {
                    changed |= ui.selectable_value(&mut self.mode, mode, mode_name(mode)).changed();
                }
            });
            egui::ComboBox::from_id_salt("scope").width(150.0).selected_text(scope_name(self.scope)).show_ui(ui, |ui| {
                for scope in [Scope::Here, Scope::Open, Scope::Folder] {
                    ui.selectable_value(&mut self.scope, scope, scope_name(scope));
                }
            });
            if ui.button("×").on_hover_text("Esc").clicked() {
                self.open = false;
            }
            if let Some(error) = &self.error {
                ui.colored_label(FAILURE, error.lines().next().unwrap_or_default());
            }
        });
        if changed {
            self.refresh();
        }
        let ready = self.finder.is_some();
        if self.scope == Scope::Folder {
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.folder).hint_text(tr("Folder", "Thư mục")).desired_width(380.0));
                if ui.button(tr("Browse...", "Chọn...")).clicked() {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        self.folder = folder.display().to_string();
                    }
                }
                ui.add(egui::TextEdit::singleline(&mut self.names).hint_text("*.txt;*.md;!*.min.js").desired_width(170.0)).on_hover_text(tr("Which files to search. Empty means all.", "Tìm trong những file nào. Để trống là mọi file."));
                ui.checkbox(&mut self.deep, tr("Subfolders", "Cả thư mục con"));
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.with).hint_text(tr("Replace with", "Thay bằng")).desired_width(260.0));
            match self.scope {
                Scope::Here => {
                    for (text, what) in [(tr("Replace", "Thay"), Ask::Replace), (tr("Replace all", "Thay hết"), Ask::ReplaceAll)] {
                        if ui.add_enabled(ready, egui::Button::new(text)).clicked() {
                            ask = Some(what);
                        }
                    }
                    ui.checkbox(&mut self.chosen_only, tr("In the selection only", "Chỉ trong vùng chọn"));
                    ui.separator();
                    for (text, what) in [(tr("Count", "Đếm"), Ask::Count), (tr("List all", "Liệt kê"), Ask::List), (tr("Select all", "Chọn hết"), Ask::SelectAll), (tr("Bookmark the lines", "Đánh dấu dòng"), Ask::Mark)] {
                        if ui.add_enabled(ready, egui::Button::new(text)).clicked() {
                            ask = Some(what);
                        }
                    }
                }
                Scope::Open => {
                    if ui.add_enabled(ready, egui::Button::new(tr("Find all", "Tìm hết"))).clicked() {
                        ask = Some(Ask::List);
                    }
                    if ui.add_enabled(ready, egui::Button::new(tr("Replace all", "Thay hết"))).clicked() {
                        ask = Some(Ask::ReplaceAll);
                    }
                }
                Scope::Folder => {
                    if let Some((_, hunt)) = &self.hunting {
                        ui.spinner();
                        ui.label(format!("{} {}", hunt.files.load(Ordering::Relaxed), tr("files searched", "file đã tìm")));
                        if ui.button(tr("Stop", "Dừng")).clicked() {
                            hunt.canceled.store(true, Ordering::Relaxed);
                        }
                    } else if self.replacing.is_some() {
                        ui.spinner();
                    } else {
                        if ui.add_enabled(ready && !self.folder.trim().is_empty(), egui::Button::new(tr("Find all", "Tìm hết"))).clicked() {
                            ask = Some(Ask::List);
                        }
                        // Chỉ thay sau khi đã xem danh sách, vì không hoàn tác được.
                        let count = self.files().len();
                        if self.confirm && count > 0 {
                            ui.label(format!("{} ({count} {})", tr("Files on disk change at once and cannot be undone here.", "File trên đĩa đổi ngay, không hoàn tác được ở đây."), tr("files", "file")));
                            if ui.button(tr("Replace them", "Thay luôn")).clicked() {
                                self.confirm = false;
                                if let Some(finder) = self.finder.clone() {
                                    let (files, with) = (self.files(), self.with.clone());
                                    self.replacing = Some(work(context, move || Ok(fc_text::replace_in_files(&files, &finder, &with, &Hunt::default()))));
                                }
                            }
                            if ui.button(tr("Cancel", "Huỷ")).clicked() {
                                self.confirm = false;
                            }
                        } else if ui.add_enabled(ready && count > 0, egui::Button::new(tr("Replace in the found files...", "Thay trong các file tìm thấy..."))).clicked() {
                            self.confirm = true;
                        }
                    }
                }
            }
        });
        if matches!(ask, Some(Ask::List)) && self.scope == Scope::Folder {
            ask = None;
            self.confirm = false;
            self.hunt(context);
        }
        ask
    }

    /// Danh sách các chỗ khớp; bấm vào để tới đó.
    pub fn results(&mut self, ui: &mut egui::Ui) -> Option<Ask> {
        let hits = self.hits.as_ref()?;
        let mut ask = None;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.strong(format!("{} {}", hits.len(), tr("matches", "chỗ khớp")));
            if ui.button(tr("Copy the list", "Chép danh sách")).clicked() {
                let lines: Vec<String> = hits.iter().map(|h| format!("{}:{}: {}", h.path.display(), h.line + 1, h.text)).collect();
                ui.ctx().copy_text(lines.join("\n"));
            }
            close = ui.button("×").clicked();
        });
        // Mỗi file một hàng tên, rồi tới các dòng của nó.
        let mut rows: Vec<Result<usize, usize>> = Vec::with_capacity(hits.len() + 8);
        for (index, hit) in hits.iter().enumerate() {
            if index == 0 || hits[index - 1].path != hit.path {
                rows.push(Err(index));
            }
            rows.push(Ok(index));
        }
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 18.0, rows.len(), |ui, range| {
            for row in &rows[range] {
                match row {
                    Err(index) => {
                        let path = &hits[*index].path;
                        ui.horizontal(|ui| {
                            ui.strong(file_name(path));
                            ui.weak(path.parent().map(|p| p.display().to_string()).unwrap_or_default());
                        });
                    }
                    Ok(index) => {
                        let hit = &hits[*index];
                        let text = format!("{:>6}   {}", hit.line + 1, hit.text.trim());
                        if ui.add(egui::Label::new(RichText::new(text).monospace()).truncate().selectable(false).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            ask = Some(Ask::Go(hit.clone()));
                        }
                    }
                }
            }
        });
        if close {
            self.hits = None;
        }
        ask
    }
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Plain => tr("Plain text", "Chữ thường"),
        Mode::Extended => tr("With \\n, \\t, \\x41", "Có \\n, \\t, \\x41"),
        Mode::Regex => tr("Regular expression", "Biểu thức chính quy"),
    }
}

fn scope_name(scope: Scope) -> &'static str {
    match scope {
        Scope::Here => tr("This file", "File này"),
        Scope::Open => tr("All open files", "Mọi file đang mở"),
        Scope::Folder => tr("A folder", "Một thư mục"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_listed_can_be_replaced() {
        let hit = Hit { path: "a.txt".into(), line: 0, start: 0, length: 1, text: "a".into() };
        let mut search = Search { query: "a".into(), ..Search::default() };
        search.list(vec![hit.clone()]);
        assert!(search.files().is_empty());
        (search.hits, search.found, search.confirm) = (Some(vec![hit]), Some(search.key()), true);
        assert_eq!(search.files(), [PathBuf::from("a.txt")]);
        search.query = "b".into();
        search.refresh();
        assert!(search.files().is_empty() && !search.confirm);
    }
}
