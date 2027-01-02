//! Các hộp thoại.

use std::path::PathBuf;

use eframe::egui::{self, Key, vec2};
use fc_capture::tr;
use fc_text::Command;

use super::{Notepad, modified};
use crate::ui::primary_button;

pub enum Dialog {
    /// Các tab sắp đóng; tab đầu chưa lưu.
    Unsaved(Vec<u64>),
    /// Đóng cửa sổ mà không giữ hộ chữ được.
    Leave,
    /// Đang lưu thì thấy file đã bị chương trình khác sửa.
    Conflict(u64),
    /// File bị sửa ở ngoài trong lúc ở đây cũng đang sửa dở.
    Outside(u64),
    /// Không có quyền ghi.
    Denied(u64, PathBuf),
    Go(String),
    Numbers { from: String, step: String, digits: String },
    Name(usize, String),
    Hashes(Vec<(&'static str, String)>),
    Keys,
}

type Act = Box<dyn FnOnce(&mut Notepad, &egui::Context)>;

impl Notepad {
    pub fn dialogs(&mut self, context: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let (mut close, mut act) = (context.input(|i| i.key_pressed(Key::Escape)), None::<Act>);
        let enter = context.input(|i| i.key_pressed(Key::Enter));
        let title = match &dialog {
            Dialog::Unsaved(_) | Dialog::Leave => tr("Save the changes?", "Lưu chỗ đã sửa?"),
            Dialog::Conflict(_) | Dialog::Outside(_) => tr("The file has changed", "File đã thay đổi"),
            Dialog::Denied(..) => tr("No permission to write", "Không có quyền ghi"),
            Dialog::Go(_) => tr("Go to line", "Tới dòng"),
            Dialog::Numbers { .. } => tr("Insert numbers", "Chèn dãy số"),
            Dialog::Name(..) => tr("Name the macro", "Đặt tên macro"),
            Dialog::Hashes(_) => tr("Result", "Kết quả"),
            Dialog::Keys => tr("Keyboard shortcuts", "Phím tắt"),
        };
        let name = |id: u64| self.by_id(id).map(|i| self.tabs[i].title()).unwrap_or_default();
        egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, vec2(0.0, -40.0)).show(context, |ui| match &mut dialog {
            Dialog::Unsaved(ids) => {
                let id = ids.first().copied().unwrap_or_default();
                ui.label(format!("{} {}", name(id), tr("has changes that are not saved yet.", "có chỗ sửa chưa lưu.")));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let (first, second) = (ids.clone(), ids.clone());
                    if ui.add(primary_button(tr("Save", "Lưu"))).clicked() || enter {
                        act = Some(Box::new(move |n, _| {
                            if n.by_id(id).is_some_and(|i| n.save(i)) {
                                n.close(first);
                            }
                        }));
                    }
                    if ui.button(tr("Discard them", "Bỏ đi")).clicked() {
                        act = Some(Box::new(move |n, _| {
                            if let Some(index) = n.by_id(id) {
                                n.drop_tab(index);
                            }
                            n.close(second);
                        }));
                    }
                    close |= ui.button(tr("Cancel", "Huỷ")).clicked();
                });
            }
            Dialog::Leave => {
                ui.label(tr("Some tabs have changes that are not saved yet:", "Có tab chưa lưu:"));
                for tab in self.tabs.iter().filter(|t| t.document.is_changed() && !t.is_blank()).take(12) {
                    ui.strong(tab.title());
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary_button(tr("Save all", "Lưu tất cả"))).clicked() || enter {
                        act = Some(Box::new(|n, c| {
                            n.save_all();
                            if !n.tabs.iter().any(|t| t.document.is_changed() && !t.is_blank()) {
                                n.leave(c);
                            }
                        }));
                    }
                    if ui.button(tr("Discard them", "Bỏ đi")).clicked() {
                        act = Some(Box::new(|n, c| n.leave(c)));
                    }
                    close |= ui.button(tr("Cancel", "Huỷ")).clicked();
                });
            }
            Dialog::Conflict(id) => {
                let id = *id;
                ui.label(format!("{}: {}", name(id), tr("another program changed this file after it was opened here.", "một chương trình khác đã sửa file này sau khi bạn mở nó ở đây.")));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(tr("Save over it", "Ghi đè lên")).clicked() {
                        act = Some(Box::new(move |n, _| {
                            if let Some((index, path)) = n.by_id(id).and_then(|i| Some((i, n.tabs[i].path.clone()?))) {
                                n.save_to(index, path);
                            }
                        }));
                    }
                    if ui.button(tr("Save as...", "Lưu thành...")).clicked() {
                        act = Some(Box::new(move |n, _| {
                            if let Some(index) = n.by_id(id) {
                                n.save_as(index);
                            }
                        }));
                    }
                    close |= ui.button(tr("Cancel", "Huỷ")).clicked();
                });
            }
            Dialog::Outside(id) => {
                let id = *id;
                ui.label(format!("{}: {}", name(id), tr("reading the file again drops your unsaved changes.", "đọc lại file thì chỗ sửa chưa lưu của bạn sẽ mất.")));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary_button(tr("Keep my changes", "Giữ bản của tôi"))).clicked() {
                        close = true;
                    }
                    if ui.button(tr("Read it again", "Đọc lại từ đĩa")).clicked() {
                        act = Some(Box::new(move |n, _| {
                            if let Some(index) = n.by_id(id) {
                                n.reload(index, None);
                            }
                        }));
                    }
                });
            }
            Dialog::Denied(id, path) => {
                ui.label(path.display().to_string());
                ui.label(tr("Windows protects this file. Saving it needs administrator permission.", "Windows bảo vệ file này. Muốn lưu cần quyền quản trị."));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    #[cfg(windows)]
                    if ui.add(primary_button(tr("Save as administrator", "Lưu bằng quyền quản trị"))).clicked() {
                        let (id, path) = (*id, path.clone());
                        act = Some(Box::new(move |n, _| n.save_elevated(id, path)));
                    }
                    if ui.button(tr("Save as...", "Lưu thành...")).clicked() {
                        let id = *id;
                        act = Some(Box::new(move |n, _| {
                            if let Some(index) = n.by_id(id) {
                                n.save_as(index);
                            }
                        }));
                    }
                    close |= ui.button(tr("Cancel", "Huỷ")).clicked();
                });
            }
            Dialog::Go(text) => {
                ui.add(egui::TextEdit::singleline(text).desired_width(200.0)).request_focus();
                if enter {
                    close = true;
                    if let Ok(line) = text.trim().parse::<usize>() {
                        act = Some(Box::new(move |n, _| n.go(line.max(1) - 1)));
                    }
                }
            }
            Dialog::Numbers { from, step, digits } => {
                ui.label(tr("Each caret gets its own number. Hold Alt and drag to place many carets in a column.", "Mỗi con trỏ nhận một số. Giữ Alt rồi kéo để đặt nhiều con trỏ theo cột."));
                egui::Grid::new("numbers").num_columns(2).show(ui, |ui| {
                    for (name, value) in [(tr("First number", "Số đầu"), &mut *from), (tr("Step", "Bước"), &mut *step), (tr("At least how many digits", "Ít nhất mấy chữ số"), &mut *digits)] {
                        ui.label(name);
                        ui.add(egui::TextEdit::singleline(value).desired_width(90.0));
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
                let ready = from.trim().parse::<i64>().ok().zip(step.trim().parse::<i64>().ok()).zip(digits.trim().parse::<usize>().ok());
                if (ui.add_enabled(ready.is_some(), primary_button(tr("Insert", "Chèn"))).clicked() || enter) && ready.is_some() {
                    if let Some(((from, step), digits)) = ready {
                        act = Some(Box::new(move |n, _| n.act(Command::Numbers { from, step, digits: digits.min(30) })));
                    }
                }
            }
            Dialog::Name(index, text) => {
                ui.add(egui::TextEdit::singleline(text).desired_width(260.0)).request_focus();
                if enter && !text.trim().is_empty() {
                    let (index, text) = (*index, text.trim().to_owned());
                    act = Some(Box::new(move |n, _| {
                        if let Some(known) = n.session.macros.get_mut(index) {
                            known.name = text;
                        }
                    }));
                }
            }
            Dialog::Hashes(lines) => {
                egui::Grid::new("result").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                    for (name, value) in lines.iter() {
                        ui.label(*name);
                        ui.add(egui::TextEdit::multiline(&mut value.as_str()).desired_rows(1).desired_width(520.0).font(egui::TextStyle::Monospace));
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
                close |= ui.button(tr("Close", "Đóng")).clicked();
            }
            Dialog::Keys => {
                close |= shortcuts(ui);
            }
        });
        if let Some(act) = act {
            act(self, context);
        } else if !close {
            self.dialog = Some(dialog);
        } else if let Dialog::Outside(id) = dialog {
            // Đã chọn giữ bản ở đây: lần sửa này của chương trình khác không hỏi lại nữa, kể cả lúc lưu.
            if let Some(index) = self.by_id(id) {
                self.tabs[index].stamp = self.tabs[index].path.as_deref().and_then(modified);
            }
        }
    }

    fn leave(&mut self, context: &egui::Context) {
        self.allow_close = true;
        context.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

fn shortcuts(ui: &mut egui::Ui) -> bool {
    let keys = [
        ("Ctrl + N,  O,  S,  W", tr("New, open, save, close", "Mới, mở, lưu, đóng")),
        ("Ctrl + Tab,  Ctrl + Shift + T", tr("Next tab, open the closed tab again", "Tab kế tiếp, mở lại tab vừa đóng")),
        ("Ctrl + F,  F3,  Ctrl + Shift + F", tr("Find, next, find in a folder", "Tìm, tiếp, tìm trong thư mục")),
        ("Ctrl + G,  Ctrl + B", tr("Go to line, to the matching bracket", "Tới dòng, tới dấu ngoặc khớp")),
        ("Ctrl + D,  Ctrl + Shift + L", tr("Duplicate, delete the line", "Nhân đôi, xoá dòng")),
        ("Alt + ↑ ↓", tr("Move the lines", "Dời dòng")),
        ("Ctrl + Q,  Ctrl + Shift + Q", tr("Comment lines, comment a block", "Chú thích dòng, chú thích khối")),
        ("Ctrl + U,  Ctrl + Shift + U", tr("lower case, UPPER CASE", "chữ thường, CHỮ HOA")),
        ("Ctrl + ⎀", tr("Click with Ctrl to add a caret", "Giữ Ctrl rồi bấm chuột để thêm con trỏ")),
        ("Ctrl + Alt + ↑ ↓", tr("Add a caret above or below", "Thêm con trỏ ở trên, ở dưới")),
        ("Alt + ⎀,  Alt + Shift + ↑ ↓ ← →", tr("Select a column", "Chọn theo cột")),
        ("Ctrl + Shift + D,  Ctrl + Shift + A", tr("Also select the next same text, every one", "Chọn thêm chỗ giống kế tiếp, mọi chỗ giống")),
        ("Ctrl + F2,  F2", tr("Bookmark the line, next bookmark", "Đánh dấu dòng, tới dấu kế tiếp")),
        ("Ctrl + Space", tr("Suggest words", "Gợi ý từ")),
        ("Alt + 0,  Alt + Shift + 0", tr("Fold everything, unfold", "Gấp tất cả, mở tất cả")),
        ("Ctrl + Shift + R,  Ctrl + Shift + P", tr("Record a macro, play it", "Ghi macro, chạy macro")),
        ("Ctrl + +,  −,  0", tr("Bigger, smaller, normal letters", "Chữ to, nhỏ, về cỡ thường")),
        ("Alt + Z,  F11", tr("Wrap long lines, full screen", "Tự xuống dòng, toàn màn hình")),
    ];
    egui::Grid::new("keys").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
        for (key, text) in keys {
            ui.monospace(key.replace("Ctrl + ⎀", tr("Ctrl + click", "Ctrl + bấm")).replace("Alt + ⎀", tr("Alt + drag", "Alt + kéo")));
            ui.label(text);
            ui.end_row();
        }
    });
    ui.add_space(8.0);
    ui.button(tr("Close", "Đóng")).clicked()
}
