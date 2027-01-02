//! Các menu, và phần bảng mã ở thanh dưới cùng.

use std::path::Path;

use eframe::egui;
use fc_capture::{icons, tr};
use fc_text::{Case, Coding, Command, Language, LineJob, Newline, Recode, pretty_json, pretty_xml, small_json};

use super::compare::Compare;
use super::dialogs::Dialog;
use super::find::Scope;
use super::theme::THEMES;
use super::{Notepad, item, newline_name};
use crate::launch::launch;
use crate::ui::file_name;
use crate::ui::primary_button;
use crate::ui::tools::{open, open_with};

impl Notepad {
    pub fn choose(&mut self, context: &egui::Context) {
        let mut dialog = rfd::FileDialog::new();
        if let Some(folder) = self.tab().and_then(|t| t.path.as_deref()?.parent().map(Path::to_owned)) {
            dialog = dialog.set_directory(folder);
        }
        for path in dialog.pick_files().unwrap_or_default() {
            self.open(context, path, None);
        }
    }

    /// Đổi phần đang chọn, hoặc cả văn bản khi không chọn gì.
    fn convert(&mut self, change: impl Fn(&str) -> anyhow::Result<String>) {
        let Some(tab) = self.tab() else { return };
        // Nhiều vùng chọn thì đổi riêng từng vùng, chứ không lấy vùng cuối dán vào mọi chỗ.
        if tab.document.carets().iter().filter(|c| !c.is_empty()).count() > 1 {
            if tab.read_only {
                return self.say(tr("This file is open for reading only. Turn that off in the View menu.", "File này đang mở chỉ để đọc. Tắt ở menu Xem."), false);
            }
            let result = tab.document.convert(change);
            self.report(result);
            return self.reveal();
        }
        let chosen = !tab.document.caret().is_empty();
        let text = if chosen { tab.document.slice(tab.document.caret().range()).into_owned() } else { tab.document.whole().to_string() };
        let Some(new) = self.report(change(&text)) else { return };
        if !chosen {
            self.act(Command::SelectAll);
        }
        self.act(Command::Paste(new));
    }

    fn unit(&mut self) -> String {
        self.tab().map_or_else(|| "    ".into(), |t| if t.spaces { " ".repeat(t.tab) } else { "\t".into() })
    }

    pub fn menus(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.menu_button(tr("File", "Tệp"), |ui| self.file_menu(context, ui));
            ui.menu_button(tr("Edit", "Sửa"), |ui| {
                self.edit_menu(context, ui);
                ui.separator();
                ui.menu_button(tr("Change case", "Chữ hoa, chữ thường"), |ui| {
                    for (case, name, key) in [(Case::Upper, tr("UPPER CASE", "CHỮ HOA"), "Ctrl+Shift+U"), (Case::Lower, tr("lower case", "chữ thường"), "Ctrl+U"), (Case::Title, tr("Capitalize Each Word", "Viết Hoa Đầu Từ"), ""), (Case::Sentence, tr("Capitalize sentences", "Viết hoa đầu câu"), ""), (Case::Swap, tr("sWAP cASE", "đẢO hOA tHƯỜNG"), "")] {
                        if item(ui, true, name, key) {
                            self.act(Command::Case(case));
                        }
                    }
                });
                ui.menu_button(tr("Comments", "Chú thích"), |ui| {
                    if item(ui, true, tr("Comment the lines, or undo it", "Thêm hoặc bỏ chú thích dòng"), "Ctrl+Q") {
                        self.act(Command::Comment);
                    }
                    if item(ui, true, tr("Comment the block, or undo it", "Thêm hoặc bỏ chú thích khối"), "Ctrl+Shift+Q") {
                        self.act(Command::BlockComment);
                    }
                });
                if item(ui, true, tr("Insert numbers...", "Chèn dãy số..."), "") {
                    self.dialog = Some(Dialog::Numbers { from: "1".into(), step: "1".into(), digits: "1".into() });
                }
                if item(ui, true, tr("Insert the date and time", "Chèn ngày giờ"), "") {
                    self.act(Command::Paste(crate::ui::viewer::view::date(std::time::SystemTime::now())));
                }
            });
            ui.menu_button(tr("Search", "Tìm"), |ui| self.search_menu(ui));
            ui.menu_button(tr("Lines", "Dòng"), |ui| self.line_menu(ui));
            ui.menu_button(tr("View", "Xem"), |ui| self.view_menu(context, ui));
            ui.menu_button(tr("Tools", "Công cụ"), |ui| self.tool_menu(context, ui));
            ui.menu_button(tr("Macro", "Macro"), |ui| self.macro_menu(ui));
            ui.separator();
            let (undo, redo, changed) = self.tab().map_or((false, false, false), |t| (t.document.can_undo(), t.document.can_redo(), t.document.is_changed() && !t.is_blank()));
            if ui.add_enabled_ui(undo, |ui| self.icons.button(ui, icons::UNDO, false, &format!("{} (Ctrl+Z)", tr("Undo", "Hoàn tác")))).inner.clicked() {
                self.act(Command::Undo);
            }
            if ui.add_enabled_ui(redo, |ui| self.icons.button(ui, icons::REDO, false, &format!("{} (Ctrl+Y)", tr("Redo", "Làm lại")))).inner.clicked() {
                self.act(Command::Redo);
            }
            if ui.add_enabled(changed, primary_button(tr("Save", "Lưu"))).on_hover_text("Ctrl+S").clicked() {
                self.save(self.shown[self.side]);
            }
        });
    }

    fn file_menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        let here = self.shown[self.side];
        let path = self.tab().and_then(|t| t.path.clone());
        if item(ui, true, tr("New", "Mới"), "Ctrl+N") {
            self.blank();
        }
        if item(ui, true, tr("Open...", "Mở..."), "Ctrl+O") {
            self.choose(context);
        }
        if item(ui, true, tr("Open a folder...", "Mở thư mục..."), "") {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                self.open(context, folder, None);
            }
        }
        ui.menu_button(tr("Recent files", "File gần đây"), |ui| {
            if self.session.recent.is_empty() {
                ui.weak(tr("None yet", "Chưa có"));
            }
            for path in self.session.recent.clone() {
                let clicked = ui.button(file_name(&path)).on_hover_text(path.display().to_string()).clicked();
                if clicked {
                    self.open(context, path, None);
                    ui.close_menu();
                }
            }
            if !self.session.recent.is_empty() {
                ui.separator();
                if item(ui, true, tr("Forget them", "Xoá danh sách"), "") {
                    self.session.recent.clear();
                }
            }
        });
        if item(ui, !self.closed.is_empty(), tr("Open the closed tab again", "Mở lại tab vừa đóng"), "Ctrl+Shift+T") {
            if let Some(path) = self.closed.pop() {
                self.open(context, path, None);
            }
        }
        ui.separator();
        if item(ui, true, tr("Save", "Lưu"), "Ctrl+S") {
            self.save(here);
        }
        if item(ui, true, tr("Save as...", "Lưu thành..."), "Ctrl+Alt+S") {
            self.save_as(here);
        }
        if item(ui, true, tr("Save all", "Lưu tất cả"), "Ctrl+Shift+S") {
            self.save_all();
        }
        if item(ui, path.is_some(), tr("Read the file again", "Đọc lại file"), "") {
            if self.tabs[here].document.is_changed() {
                self.dialog = Some(Dialog::Outside(self.tabs[here].id));
            } else {
                self.reload(here, None);
            }
        }
        ui.separator();
        if let Some(path) = &path {
            if item(ui, true, tr("Show in its folder", "Mở thư mục chứa"), "") {
                crate::ui::show_in_folder(path);
            }
            if item(ui, true, tr("Open with the default program", "Mở bằng chương trình mặc định"), "") {
                open(path);
            }
            if item(ui, true, tr("Open with...", "Mở bằng..."), "") {
                open_with(path);
            }
            if item(ui, true, tr("Preview", "Xem trước"), "") {
                let result = launch([Path::new("--view"), path]);
                self.report(result);
            }
            ui.separator();
        }
        if item(ui, true, tr("Close", "Đóng"), "Ctrl+W") {
            let id = self.tabs[here].id;
            self.close(vec![id]);
        }
        if item(ui, true, tr("Close all", "Đóng tất cả"), "") {
            let ids = self.tabs.iter().map(|t| t.id).collect();
            self.close(ids);
        }
    }

    pub fn edit_menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        let (undo, redo) = self.tab().map_or((false, false), |t| (t.document.can_undo(), t.document.can_redo()));
        if item(ui, undo, tr("Undo", "Hoàn tác"), "Ctrl+Z") {
            self.act(Command::Undo);
        }
        if item(ui, redo, tr("Redo", "Làm lại"), "Ctrl+Y") {
            self.act(Command::Redo);
        }
        ui.separator();
        if item(ui, true, tr("Cut", "Cắt"), "Ctrl+X") {
            self.copy(context, true);
        }
        if item(ui, true, tr("Copy", "Chép"), "Ctrl+C") {
            self.copy(context, false);
        }
        if item(ui, true, tr("Paste", "Dán"), "Ctrl+V") {
            context.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
        if item(ui, true, tr("Select all", "Chọn tất cả"), "Ctrl+A") {
            self.act(Command::SelectAll);
        }
        ui.separator();
        if item(ui, true, tr("Also select the next same text", "Chọn thêm chỗ giống kế tiếp"), "Ctrl+Shift+D") {
            self.act(Command::SelectNext);
        }
        if item(ui, true, tr("Select every same text", "Chọn mọi chỗ giống"), "Ctrl+Shift+A") {
            self.act(Command::SelectSame);
        }
    }

    fn search_menu(&mut self, ui: &mut egui::Ui) {
        if item(ui, true, tr("Find and replace", "Tìm và thay"), "Ctrl+F") {
            self.start_search(Scope::Here);
        }
        if item(ui, true, tr("Find in a folder", "Tìm trong thư mục"), "Ctrl+Shift+F") {
            self.start_search(Scope::Folder);
        }
        if item(ui, true, tr("Next", "Chỗ tiếp theo"), "F3") {
            self.seek(false);
        }
        if item(ui, true, tr("Previous", "Chỗ trước đó"), "Shift+F3") {
            self.seek(true);
        }
        ui.separator();
        if item(ui, true, tr("Go to line...", "Tới dòng..."), "Ctrl+G") {
            self.dialog = Some(Dialog::Go(String::new()));
        }
        if item(ui, true, tr("Go to the matching bracket", "Tới dấu ngoặc khớp"), "Ctrl+B") {
            self.to_bracket(false);
        }
        ui.separator();
        let marked = self.tab().is_some_and(|t| !t.document.marks().is_empty());
        if item(ui, true, tr("Bookmark this line", "Đánh dấu dòng này"), "Ctrl+F2") {
            if let Some(tab) = self.tab() {
                let line = tab.document.line_of(tab.document.caret().head);
                tab.document.toggle_mark(line);
            }
        }
        for (name, key, back) in [(tr("Next bookmark", "Dấu tiếp theo"), "F2", false), (tr("Previous bookmark", "Dấu trước đó"), "Shift+F2", true)] {
            if item(ui, marked, name, key) {
                let next = self.tab().and_then(|t| t.document.next_mark(t.document.line_of(t.document.caret().head), back));
                if let Some(line) = next {
                    self.go(line);
                }
            }
        }
        if item(ui, marked, tr("Copy the bookmarked lines", "Chép các dòng đã đánh dấu"), "") {
            if let Some(tab) = self.tab() {
                let lines: Vec<String> = tab.document.marks().iter().map(|l| tab.document.line(*l).into_owned()).collect();
                ui.ctx().copy_text(lines.join("\n"));
            }
        }
        for (name, drop) in [(tr("Delete the bookmarked lines", "Xoá các dòng đã đánh dấu"), true), (tr("Keep only the bookmarked lines", "Chỉ giữ các dòng đã đánh dấu"), false)] {
            if item(ui, marked, name, "") {
                if let Some(tab) = self.tab().filter(|t| !t.read_only) {
                    tab.document.drop_marked(drop);
                }
                self.reveal();
            }
        }
        if item(ui, marked, tr("Remove all bookmarks", "Bỏ mọi dấu"), "") {
            if let Some(tab) = self.tab() {
                tab.document.set_marks([]);
            }
        }
    }

    fn line_menu(&mut self, ui: &mut egui::Ui) {
        for (name, key, command) in [
            (tr("Duplicate", "Nhân đôi"), "Ctrl+D", Command::Duplicate),
            (tr("Delete", "Xoá dòng"), "Ctrl+Shift+L", Command::DeleteLines),
            (tr("Move up", "Dời lên"), "Alt+↑", Command::MoveLines { down: false }),
            (tr("Move down", "Dời xuống"), "Alt+↓", Command::MoveLines { down: true }),
            (tr("Join into one line", "Nối thành một dòng"), "Ctrl+J", Command::Lines(LineJob::Join)),
        ] {
            if item(ui, true, name, key) {
                self.act(command);
            }
        }
        ui.separator();
        for (name, job) in [
            (tr("Sort A to Z", "Xếp A tới Z"), LineJob::SortUp),
            (tr("Sort Z to A", "Xếp Z tới A"), LineJob::SortDown),
            (tr("Sort by number", "Xếp theo số"), LineJob::SortNumbers),
            (tr("Reverse the order", "Đảo thứ tự"), LineJob::Reverse),
            (tr("Remove repeated lines", "Bỏ dòng trùng"), LineJob::DropRepeats),
            (tr("Remove empty lines", "Bỏ dòng trống"), LineJob::DropEmpty),
        ] {
            if item(ui, true, name, "") {
                self.act(Command::Lines(job));
            }
        }
        ui.separator();
        for (name, job) in [
            (tr("Remove spaces at the ends", "Bỏ khoảng trắng cuối dòng"), LineJob::TrimEnds),
            (tr("Remove spaces at both sides", "Bỏ khoảng trắng hai đầu"), LineJob::TrimBoth),
            (tr("Tabs to spaces", "Dấu tab thành khoảng trắng"), LineJob::TabsToSpaces),
            (tr("Spaces to tabs", "Khoảng trắng thành dấu tab"), LineJob::SpacesToTabs),
        ] {
            if item(ui, true, name, "") {
                self.act(Command::Lines(job));
            }
        }
        ui.weak(tr("Acts on the selected lines, or on the whole text.", "Làm trên các dòng đang chọn, hoặc cả văn bản."));
    }

    fn view_menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        let mut done = false;
        for (on, name, key) in [
            (&mut self.look.wrap, tr("Wrap long lines", "Tự xuống dòng"), "Alt+Z"),
            (&mut self.look.numbers, tr("Line numbers", "Số dòng"), ""),
            (&mut self.look.marks, tr("Spaces, tabs and line ends", "Dấu cách, tab, xuống dòng"), ""),
            (&mut self.look.map, tr("Small map", "Bản đồ thu nhỏ"), ""),
            (&mut self.look.functions, tr("List of functions", "Danh sách hàm"), ""),
            (&mut self.look.folder, tr("Folder tree", "Cây thư mục"), ""),
        ] {
            let mut text = name.to_owned();
            if !key.is_empty() {
                text.push_str(&format!("   ({key})"));
            }
            done |= ui.checkbox(on, text).changed();
        }
        let mut split = self.split;
        if ui.checkbox(&mut split, tr("Split in two", "Chia đôi")).changed() {
            self.split = split;
            if !split {
                self.shown = [self.shown[self.side]; 2];
            }
            done = true;
        }
        ui.separator();
        if item(ui, true, tr("Fold everything", "Gấp tất cả"), "Alt+0") {
            self.fold_all(true);
        }
        if item(ui, true, tr("Unfold everything", "Mở tất cả"), "Alt+Shift+0") {
            self.fold_all(false);
        }
        ui.separator();
        ui.menu_button(tr("Colours", "Bộ màu"), |ui| {
            for theme in &THEMES {
                done |= ui.selectable_value(&mut self.look.theme, theme.name.to_owned(), theme.name).clicked();
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("Letter size", "Cỡ chữ"));
            ui.add(egui::DragValue::new(&mut self.look.size).range(8.0..=48.0).speed(0.2).max_decimals(0));
        });
        ui.horizontal(|ui| {
            ui.label(tr("Guide at column", "Vạch dọc ở cột"));
            ui.add(egui::DragValue::new(&mut self.look.guide).range(0..=500));
        });
        ui.separator();
        ui.checkbox(&mut self.look.pairs, tr("Close brackets and quotes", "Tự đóng ngoặc, dấu nháy"));
        ui.checkbox(&mut self.look.suggest, tr("Suggest words while typing code", "Gợi ý từ khi gõ mã"));
        ui.checkbox(&mut self.look.keep, tr("Remember open files and unsaved text", "Nhớ file đang mở và chữ chưa lưu"));
        if let Some(tab) = self.tab() {
            ui.checkbox(&mut tab.read_only, tr("This file: reading only", "File này: chỉ đọc"));
            ui.add_enabled_ui(tab.path.is_some(), |ui| ui.checkbox(&mut tab.tail, tr("This file: follow as it grows (logs)", "File này: theo dõi khi nó dài thêm (nhật ký)")));
        }
        ui.separator();
        if item(ui, true, tr("Full screen", "Toàn màn hình"), "F11") {
            self.full = !self.full;
            context.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.full));
        }
        if item(ui, true, tr("Keyboard shortcuts", "Phím tắt"), "F1") {
            self.dialog = Some(Dialog::Keys);
        }
        if done {
            ui.close_menu();
        }
    }

    fn tool_menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        ui.menu_button(tr("Compare with", "So sánh với"), |ui| {
            let here = self.shown[self.side];
            let mut other = None;
            for (index, tab) in self.tabs.iter().enumerate().filter(|(i, _)| *i != here) {
                if item(ui, true, &tab.title(), "") {
                    other = Some(index);
                }
            }
            if self.tabs[here].path.is_some() && item(ui, self.tabs[here].document.is_changed(), tr("The saved file", "Bản đã lưu"), "") {
                other = Some(here);
            }
            if item(ui, true, tr("Another file...", "File khác..."), "") {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    self.open(context, path, None);
                    other = Some(self.shown[self.side]).filter(|i| *i != here);
                    self.show(here);
                }
            }
            if let Some(other) = other {
                let saved = (other == here).then(|| self.tabs[here].path.clone().and_then(|p| fc_text::Document::open(&p, None).ok())).flatten();
                let (left, right) = match saved {
                    Some(mut document) => ((tr("The saved file", "Bản đã lưu").to_owned(), document.whole().to_string()), here),
                    None => ((self.tabs[here].title(), self.tabs[here].document.whole().to_string()), other),
                };
                let right = (self.tabs[right].title(), self.tabs[right].document.whole().to_string());
                self.compare = Some(Compare::new([left.0, right.0], [left.1, right.1], &mut self.fonts, context));
            }
        });
        ui.separator();
        let unit = self.unit();
        if item(ui, true, tr("Tidy up JSON", "Trình bày lại JSON"), "") {
            self.convert(|t| pretty_json(t, &unit));
        }
        if item(ui, true, tr("Squeeze JSON", "Nén JSON"), "") {
            self.convert(small_json);
        }
        if item(ui, true, tr("Tidy up XML", "Trình bày lại XML"), "") {
            self.convert(|t| pretty_xml(t, &unit));
        }
        ui.separator();
        for (name, way) in [
            (tr("To Base64", "Thành Base64"), Recode::ToBase64),
            (tr("From Base64", "Từ Base64"), Recode::FromBase64),
            (tr("To web address codes (%20)", "Thành mã địa chỉ web (%20)"), Recode::ToUrl),
            (tr("From web address codes", "Từ mã địa chỉ web"), Recode::FromUrl),
            (tr("To HTML codes (&lt;)", "Thành mã HTML (&lt;)"), Recode::ToHtml),
            (tr("From HTML codes", "Từ mã HTML"), Recode::FromHtml),
        ] {
            if item(ui, true, name, "") {
                self.convert(|t| fc_text::recode(t, way));
            }
        }
        ui.separator();
        if item(ui, true, tr("Hashes (MD5, SHA)...", "Mã băm (MD5, SHA)..."), "") {
            if let Some(tab) = self.tab() {
                // Cả file thì băm đúng các byte sẽ được lưu.
                let data = if tab.document.caret().is_empty() { tab.document.bytes() } else { Ok(tab.document.selected().into_bytes()) };
                if let Some(data) = self.report(data) {
                    self.dialog = Some(Dialog::Hashes(fc_text::hashes(&data).to_vec()));
                }
            }
        }
        if item(ui, true, tr("Count words...", "Đếm từ..."), "") {
            if let Some(tab) = self.tab() {
                let text = if tab.document.caret().is_empty() { tab.document.whole().to_string() } else { tab.document.selected() };
                let lines = vec![
                    (tr("Words", "Từ"), text.split_whitespace().count().to_string()),
                    (tr("Characters", "Ký tự"), text.chars().count().to_string()),
                    (tr("Characters without spaces", "Ký tự không kể khoảng trắng"), text.chars().filter(|c| !c.is_whitespace()).count().to_string()),
                    (tr("Lines", "Dòng"), text.split('\n').count().to_string()),
                ];
                self.dialog = Some(Dialog::Hashes(lines));
            }
        }
    }

    fn macro_menu(&mut self, ui: &mut egui::Ui) {
        if item(ui, true, if self.recording.is_some() { tr("Stop recording", "Dừng ghi") } else { tr("Record", "Ghi") }, "Ctrl+Shift+R") {
            self.record();
        }
        if item(ui, !self.session.macros.is_empty() || self.recording.is_some(), tr("Play the last one", "Chạy macro vừa ghi"), "Ctrl+Shift+P") {
            self.play_last();
        }
        if !self.session.macros.is_empty() {
            ui.separator();
        }
        let (mut play, mut drop, mut name) = (None, None, None);
        for (index, known) in self.session.macros.iter().enumerate() {
            ui.menu_button(&known.name, |ui| {
                for (text, times) in [(tr("Once", "Một lần"), 1), (tr("10 times", "10 lần"), 10), (tr("100 times", "100 lần"), 100), (tr("To the end of the file", "Tới hết file"), 0)] {
                    if item(ui, true, text, "") {
                        play = Some((known.steps.clone(), times));
                    }
                }
                ui.separator();
                if item(ui, true, tr("Name it...", "Đặt tên..."), "") {
                    name = Some(Dialog::Name(index, known.name.clone()));
                }
                if item(ui, true, tr("Delete", "Xoá"), "") {
                    drop = Some(index);
                }
            });
        }
        if let Some((steps, times)) = play {
            self.play(&steps, times);
        }
        if let Some(index) = drop {
            self.session.macros.remove(index);
        }
        if let Some(name) = name {
            self.dialog = Some(name);
        }
    }

    pub fn context_menu(&mut self, context: &egui::Context) {
        let Some(at) = self.menu else { return };
        let response = egui::Area::new(egui::Id::new("notepad-menu")).order(egui::Order::Foreground).fixed_pos(at).constrain(true).show(context, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_max_width(280.0);
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                    self.edit_menu(context, ui);
                    ui.separator();
                    if item(ui, true, tr("Comment the lines, or undo it", "Thêm hoặc bỏ chú thích dòng"), "Ctrl+Q") {
                        self.act(Command::Comment);
                    }
                    if item(ui, true, tr("Find and replace", "Tìm và thay"), "Ctrl+F") {
                        self.start_search(Scope::Here);
                    }
                });
            });
        });
        // Nút đã bấm, hoặc bấm ra ngoài, hoặc Esc.
        let released = context.input(|i| i.pointer.primary_released());
        let outside = context.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !response.response.rect.contains(p)));
        if released || outside || context.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.menu = None;
        }
    }

    /// Ngôn ngữ, bảng mã, kiểu xuống dòng và bậc thụt của file đang mở.
    pub fn formats(&mut self, ui: &mut egui::Ui) {
        let here = self.shown[self.side];
        let mut again = None;
        let Some(tab) = self.tabs.get_mut(here) else { return };
        ui.menu_button(newline_name(tab.document.newline), |ui| {
            for newline in [Newline::Windows, Newline::Unix, Newline::Mac] {
                if ui.selectable_value(&mut tab.document.newline, newline, newline_name(newline)).clicked() {
                    ui.close_menu();
                }
            }
        });
        ui.menu_button(tab.document.coding.name(), |ui| {
            ui.weak(tr("Save with", "Lưu bằng"));
            for coding in Coding::all().into_iter().take(4) {
                if ui.selectable_value(&mut tab.document.coding, coding, coding.name()).clicked() {
                    tab.picked = true;
                    ui.close_menu();
                }
            }
            ui.menu_button(tr("Others", "Khác"), |ui| {
                for coding in Coding::all().into_iter().skip(4) {
                    if ui.selectable_value(&mut tab.document.coding, coding, coding.name()).clicked() {
                        tab.picked = true;
                        ui.close_menu();
                    }
                }
            });
            if tab.path.is_some() {
                ui.separator();
                ui.menu_button(tr("Read the file again with", "Đọc lại file bằng"), |ui| {
                    for coding in Coding::all() {
                        if item(ui, true, coding.name(), "") {
                            again = Some(coding);
                        }
                    }
                });
            }
        });
        let text = if tab.spaces { format!("{}: {}", tr("Spaces", "Khoảng trắng"), tab.tab) } else { format!("Tab: {}", tab.tab) };
        ui.menu_button(text, |ui| {
            ui.radio_value(&mut tab.spaces, true, tr("The Tab key puts spaces", "Phím Tab chèn khoảng trắng"));
            ui.radio_value(&mut tab.spaces, false, tr("The Tab key puts a tab", "Phím Tab chèn dấu tab"));
            ui.separator();
            for wide in [2, 3, 4, 8] {
                if ui.radio_value(&mut tab.tab, wide, format!("{wide} {}", tr("cells wide", "ô"))).clicked() {
                    ui.close_menu();
                }
            }
            (self.look.tab, self.look.spaces) = (tab.tab, tab.spaces);
        });
        let name = if tab.language.is_plain() { tr("Plain text", "Chữ thường") } else { tab.language.name() };
        ui.menu_button(name, |ui| {
            let id = egui::Id::new("language-filter");
            let mut filter = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
            ui.add(egui::TextEdit::singleline(&mut filter).hint_text(tr("Find a language", "Tìm ngôn ngữ")).desired_width(220.0)).request_focus();
            ui.data_mut(|d| d.insert_temp(id, filter.clone()));
            let wanted = filter.to_lowercase();
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                if wanted.is_empty() && ui.selectable_label(tab.language.is_plain(), tr("Plain text", "Chữ thường")).clicked() {
                    tab.set_language(Language::plain());
                    tab.fixed = true;
                    ui.close_menu();
                }
                for language in Language::all() {
                    if !language.is_plain() && language.name().to_lowercase().contains(&wanted) && ui.selectable_label(tab.language == language, language.name()).clicked() {
                        tab.set_language(language);
                        tab.fixed = true;
                        ui.data_mut(|d| d.remove::<String>(id));
                        ui.close_menu();
                    }
                }
            });
        });
        if let Some(coding) = again {
            if self.tabs[here].document.is_changed() {
                self.say(tr("Save or undo your changes before reading the file again.", "Hãy lưu hoặc hoàn tác chỗ đã sửa trước khi đọc lại file."), false);
            } else {
                self.reload(here, Some(coding));
            }
        }
    }
}
