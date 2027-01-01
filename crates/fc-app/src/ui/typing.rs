//! Trang bộ gõ, trong màn hình cài đặt. Mọi thay đổi có tác dụng ngay.

use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use fc_keys::{Config, powertoys};
use fc_model::lang::{self, tr};
use fc_tools::components::{self, State};
use fc_typing::{Charset, Macro, Method, Toggle, Typing};

use super::components::Download;
use super::{FAILURE, SUCCESS, primary_button};
use crate::service;

#[derive(Default)]
pub struct Panel {
    typing: Typing,
    checked: Option<Instant>,
    running: bool,
    /// Bộ gõ khác đang chạy.
    rival: Option<String>,
    /// Từ điển còn thiếu của kiểu gõ đang chọn.
    download: Option<(Method, Download)>,
    /// Ô chọn đang mở phần ngôn ngữ khác.
    others: bool,
    new: Macro,
    /// Danh sách gõ tắt như đã lưu, để biết ô nào vừa sửa.
    saved: Vec<Macro>,
    skip: String,
    attempt: String,
    message: Option<String>,
    error: Option<String>,
}

/// Một dòng trong danh sách kiểu gõ: tên và ví dụ ngắn cho thấy gõ gì ra gì.
fn example(method: Method) -> &'static str {
    match method {
        Method::Telex => "tieengs Vieetj → tiếng Việt",
        Method::Vni => "tie61ng Vie65t → tiếng Việt",
        Method::Viqr => "tie^'ng Vie^.t → tiếng Việt",
        Method::SimpleTelex => "tieengs Vieetj → tiếng Việt, w → w",
        Method::Hangul => "dkssud → 안녕",
        Method::Romaji => "nihongo → 日本語",
        Method::Pinyin => "nihao → 你好",
        Method::Zhuyin => "su3cl3 → 你好",
        Method::Accents => "voc^e, n~ao, a'gua → você, não, água",
    }
}

/// File gõ tắt của UniKey, EVKey: mỗi dòng "chữ tắt:chữ đầy đủ", dòng chú thích mở đầu bằng dấu chấm phẩy.
fn read_macros(text: &str) -> Vec<Macro> {
    let lines = text.trim_start_matches('\u{feff}').lines().filter(|l| !l.starts_with(';'));
    let pairs = lines.filter_map(|l| l.split_once(':')).map(|(from, to)| (from.trim(), to.trim()));
    pairs.filter(|(from, to)| !from.is_empty() && !to.is_empty() && from.chars().all(char::is_alphanumeric)).map(|(from, to)| Macro { from: from.into(), to: to.into() }).collect()
}

fn names(text: &str) -> Vec<String> {
    text.split([',', ';', '\n']).map(str::trim).filter(|n| !n.is_empty()).map(String::from).collect()
}

impl Panel {
    fn refresh(&mut self, context: &egui::Context) {
        if let Some((_, download)) = &mut self.download {
            if download.poll(context) {
                self.download = None;
                self.error = service::reload().err().map(|e| format!("{e:#}"));
            }
        }
        // Đang gõ trong một ô thì chưa đọc lại, không thì chữ đang gõ dở bị thay bằng bản đã lưu.
        let editing = self.checked.is_some() && context.memory(|m| m.focused().is_some());
        if editing || self.checked.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) {
            return;
        }
        let first = self.checked.is_none();
        self.typing = Config::load().typing;
        self.saved = self.typing.macros.clone();
        if first {
            self.skip = self.typing.skip.join(", ");
            self.others = Method::here().next().is_none() || self.typing.method.is_some_and(|m| m.language() != lang::current());
        }
        self.running = service::is_running();
        self.rival = powertoys::other_typing_tool();
        self.find_missing();
        self.checked = Some(Instant::now());
    }

    fn find_missing(&mut self) {
        let wanted = self.typing.method().filter(|m| m.component().and_then(components::find).is_some_and(|c| components::state(c) != State::Ready));
        if self.download.as_ref().is_some_and(|(method, download)| Some(*method) == wanted || download.is_running()) {
            return;
        }
        self.download = wanted.and_then(|m| Some((m, Download::new(vec![components::find(m.component()?)?]))));
    }

    /// Ghi phần bộ gõ. Trạng thái bật tắt và ghi nhớ từng chương trình do chương trình nền giữ.
    fn save(&mut self, turn_on: bool) {
        let typing = self.typing.clone();
        let result = service::change(|c| {
            let (on, apps) = (c.typing.on || turn_on, std::mem::take(&mut c.typing.apps));
            c.typing = Typing { on, apps, ..typing };
        });
        self.error = result.err().map(|e| format!("{e:#}"));
        self.saved = self.typing.macros.clone();
        self.find_missing();
        self.checked = Some(Instant::now());
        self.running = service::is_running();
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.refresh(ui.ctx());
        ui.ctx().request_repaint_after(Duration::from_secs(2));
        let (mut changed, mut turn_on) = (false, false);
        ui.add_space(6.0);
        ui.label(tr("Type your language in every program, with the keyboard you already have. What you type stays on this computer.", "Gõ tiếng của bạn trong mọi chương trình, bằng chính bàn phím đang dùng. Những gì bạn gõ chỉ nằm trên máy này."));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.checkbox(&mut self.typing.enabled, RichText::new(tr("Use the typing tool", "Dùng bộ gõ")).strong().size(16.0)).changed() {
                // Chưa chọn gì thì lấy kiểu gõ quen dùng nhất của ngôn ngữ này.
                let usual = if self.others { Some(Method::Telex) } else { None };
                self.typing.method = self.typing.method().or(usual);
                (changed, turn_on) = (true, self.typing.enabled);
            }
            if self.typing.enabled {
                if self.running {
                    ui.colored_label(SUCCESS, "●").on_hover_text(tr("The background program is running.", "Chương trình nền đang chạy."));
                } else {
                    ui.colored_label(FAILURE, "●");
                    changed |= ui.button(tr("Start it", "Chạy")).clicked();
                }
            }
        });
        if let Some(name) = self.rival.as_ref().filter(|_| self.typing.enabled) {
            ui.colored_label(FAILURE, tr("{} is running too, so every letter would be changed twice. Close it, or turn this one off.", "{} cũng đang chạy nên mỗi chữ sẽ bị sửa hai lần. Hãy thoát nó, hoặc tắt bộ gõ này.").replace("{}", name));
        }
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error);
        }

        ui.add_space(10.0);
        if self.methods(ui) {
            (changed, turn_on) = (true, true);
        }
        let context = ui.ctx().clone();
        if let Some((_, download)) = &mut self.download {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                download.show(ui, tr("This way of typing needs", "Kiểu gõ này cần"));
                if download.is_running() {
                    download.cancel_button(ui);
                } else if ui.add(primary_button(tr("Download", "Tải về"))).clicked() {
                    download.start(&context);
                }
            });
        }

        ui.add_space(12.0);
        let method = self.typing.method();
        egui::Grid::new("typing").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
            ui.label(tr("Turn on and off with", "Phím bật tắt"));
            let mut toggle = self.typing.toggle();
            egui::ComboBox::from_id_salt("toggle").width(220.0).selected_text(toggle.name()).show_ui(ui, |ui| {
                for choice in Toggle::ALL {
                    if ui.selectable_value(&mut toggle, choice, choice.name()).changed() {
                        self.typing.toggle = Some(toggle);
                        changed = true;
                    }
                }
            });
            ui.end_row();
            if method.is_some_and(Method::is_vietnamese) {
                ui.label(tr("Encoding", "Bảng mã"));
                egui::ComboBox::from_id_salt("charset").width(220.0).selected_text(self.typing.charset.name()).show_ui(ui, |ui| {
                    for charset in Charset::ALL {
                        changed |= ui.selectable_value(&mut self.typing.charset, charset, charset.name()).changed();
                    }
                });
                ui.end_row();
            }
        });
        ui.add_space(6.0);
        if method.is_some_and(Method::is_vietnamese) {
            changed |= ui.checkbox(&mut self.typing.spelling, tr("Check spelling: leave English words as they were typed", "Kiểm tra chính tả: từ tiếng Anh giữ nguyên như đã gõ")).changed();
            changed |= ui.checkbox(&mut self.typing.modern, tr("Put the mark as in oà, uý (instead of òa, úy)", "Đặt dấu oà, uý (thay vì òa, úy)")).changed();
            changed |= ui.checkbox(&mut self.typing.foreign, tr("Allow f, j, w, z at the start of a word", "Cho phép f, j, w, z ở đầu từ")).changed();
        }
        changed |= ui.checkbox(&mut self.typing.fix_suggestions, tr("Fix lost letters in the address bar of browsers and in Excel", "Sửa lỗi mất chữ ở thanh địa chỉ trình duyệt và trong Excel")).changed();
        changed |= ui.checkbox(&mut self.typing.remember_apps, tr("Remember on or off for each program", "Nhớ bật hay tắt cho từng chương trình")).changed();
        ui.horizontal(|ui| {
            ui.label(tr("Never type in", "Không gõ trong"));
            let field = ui.add(egui::TextEdit::singleline(&mut self.skip).desired_width(320.0).hint_text("game.exe, ..."));
            let mut add = None;
            ui.menu_button(tr("Open programs", "Chương trình đang mở"), |ui| {
                for name in fc_keys::hook::open_apps() {
                    if ui.button(&name).clicked() {
                        add = Some(name);
                        ui.close_menu();
                    }
                }
            });
            if let Some(name) = &add {
                self.skip = names(&format!("{}, {name}", self.skip)).join(", ");
            }
            if (add.is_some() || field.lost_focus()) && names(&self.skip) != self.typing.skip {
                self.typing.skip = names(&self.skip);
                changed = true;
            }
        });

        ui.add_space(14.0);
        changed |= self.macros(ui);

        ui.add_space(14.0);
        ui.label(RichText::new(tr("Try it here", "Gõ thử ở đây")).strong().size(16.0));
        ui.add(egui::TextEdit::multiline(&mut self.attempt).desired_width(f32::INFINITY).desired_rows(3).hint_text(method.map_or("", example)));
        ui.add_space(8.0);
        ui.weak(tr("Windows does not let any of this work on the lock screen or in programs run as administrator.", "Windows không cho những thay đổi này có tác dụng ở màn hình khoá và trong chương trình chạy bằng quyền quản trị."));
        ui.add_space(8.0);
        if changed {
            self.save(turn_on);
        }
    }

    /// Danh sách kiểu gõ: của ngôn ngữ giao diện trước, các thứ tiếng khác gấp lại bên dưới.
    fn methods(&mut self, ui: &mut egui::Ui) -> bool {
        let before = self.typing.method();
        let mut chosen = before;
        let mut list = |ui: &mut egui::Ui, methods: &[Method]| {
            for method in methods {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut chosen, Some(*method), method.name());
                    ui.weak(example(*method));
                });
            }
        };
        let here: Vec<Method> = Method::here().collect();
        let others: Vec<Method> = Method::ALL.into_iter().filter(|m| !here.contains(m)).collect();
        ui.label(RichText::new(tr("Way of typing", "Kiểu gõ")).strong().size(16.0));
        if here.is_empty() {
            ui.label(tr("Your language needs no typing tool. Here are the others:", "Ngôn ngữ của bạn không cần bộ gõ. Đây là các thứ tiếng khác:"));
            list(ui, &others);
        } else {
            list(ui, &here);
            egui::CollapsingHeader::new(tr("Other languages", "Ngôn ngữ khác")).default_open(self.others).show(ui, |ui| list(ui, &others));
        }
        if chosen != before {
            self.typing.method = chosen;
        }
        chosen != before
    }

    fn macros(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.label(RichText::new(tr("Abbreviations", "Gõ tắt")).strong().size(16.0));
        ui.weak(tr("Type the short form and a space to get the whole text.", "Gõ chữ tắt rồi phím cách để ra cả đoạn chữ."));
        ui.add_space(4.0);
        let mut remove = None;
        // Không dùng Grid: nó bóp ô chữ theo bề rộng của lần vẽ trước.
        for (index, entry) in self.typing.macros.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let from = ui.add(egui::TextEdit::singleline(&mut entry.from).desired_width(110.0)).lost_focus();
                let to = ui.add(egui::TextEdit::singleline(&mut entry.to).desired_width(430.0)).lost_focus();
                changed |= (from || to) && self.saved.get(index) != Some(&*entry);
                if ui.button("×").on_hover_text(tr("Remove", "Bỏ")).clicked() {
                    remove = Some(index);
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new.from).desired_width(110.0).hint_text(tr("short", "chữ tắt")));
            let last = ui.add(egui::TextEdit::singleline(&mut self.new.to).desired_width(430.0).hint_text(tr("whole text", "chữ đầy đủ")));
            let ready = !self.new.from.trim().is_empty() && !self.new.to.is_empty();
            let enter = last.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add_enabled(ready, egui::Button::new(tr("Add", "Thêm"))).clicked() || ready && enter {
                let new = std::mem::take(&mut self.new);
                self.typing.macros.push(Macro { from: new.from.trim().to_owned(), to: new.to });
                changed = true;
            }
        });
        if let Some(index) = remove {
            self.typing.macros.remove(index);
            changed = true;
        }
        ui.horizontal(|ui| {
            changed |= ui.checkbox(&mut self.typing.macros_when_off, tr("Also when the typing tool is turned off", "Dùng cả khi đang tắt bộ gõ")).changed();
            if ui.button(tr("Import from UniKey or EVKey...", "Nhập từ UniKey, EVKey...")).clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("TXT", &["txt"]).pick_file() {
                    match std::fs::read(&path) {
                        Ok(bytes) => {
                            let fresh: Vec<Macro> = read_macros(&String::from_utf8_lossy(&bytes)).into_iter().filter(|m| !self.typing.macros.iter().any(|o| o.from == m.from)).collect();
                            self.message = Some(tr("Added {}.", "Đã thêm {} mục.").replace("{}", &fresh.len().to_string()));
                            changed |= !fresh.is_empty();
                            self.typing.macros.extend(fresh);
                        }
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
            }
            if let Some(message) = &self.message {
                ui.weak(message);
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unikey_files_are_read() {
        let found = read_macros("\u{feff};DO NOT DELETE THIS LINE*** version=1 ***\r\nvn:Việt Nam\r\nlk:http://a.vn:80\r\n:x\r\nko:\r\n");
        assert_eq!(found, [("vn", "Việt Nam"), ("lk", "http://a.vn:80")].map(|(from, to)| Macro { from: from.into(), to: to.into() }));
        assert_eq!(names(" a.exe, ;b.exe ,"), ["a.exe", "b.exe"]);
    }
}
