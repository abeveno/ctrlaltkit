//! Trang đổi phím và phím tắt riêng, trong màn hình cài đặt. Mọi thay đổi có tác dụng ngay.

use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use fc_keys::config::problem;
use fc_keys::powertoys::{self, Found};
use fc_keys::recorder::{Recorder, Want};
use fc_keys::{Combo, Config, Remap, Shortcut, Target, keys};
use fc_model::lang::tr;

use super::{ACCENT, FAILURE, SUCCESS, primary_button};
use crate::{command, service};

#[derive(Default)]
pub struct Panel {
    config: Config,
    checked: Option<Instant>,
    running: bool,
    /// Keyboard Manager của PowerToys đang chạy cùng lúc.
    rival: bool,
    /// Thiết lập tìm thấy ở PowerToys; `None` là chưa tìm.
    found: Option<Option<Found>>,
    edit: Option<Edit>,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Keys,
    Text,
    Open,
    App,
    Nothing,
}

impl Kind {
    const ALL: [Kind; 5] = [Kind::Keys, Kind::App, Kind::Open, Kind::Text, Kind::Nothing];

    fn name(self) -> &'static str {
        match self {
            Kind::Keys => tr("Press another key or shortcut", "Bấm phím hoặc phím tắt khác"),
            Kind::Text => tr("Type a text", "Gõ một đoạn chữ"),
            Kind::Open => tr("Open a program, file or web page", "Mở chương trình, file hoặc trang web"),
            Kind::App => tr("Run a Ctrl-Alt-Kit feature", "Chạy một tính năng của Ctrl-Alt-Kit"),
            Kind::Nothing => tr("Nothing (turn the key off)", "Không làm gì (tắt phím)"),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    From,
    To,
}

/// Dòng đang được thêm hoặc sửa. Giữ dữ liệu của mọi kiểu để đổi qua lại không mất chữ đã gõ.
struct Edit {
    is_shortcut: bool,
    index: Option<usize>,
    from: Combo,
    kind: Kind,
    keys: Combo,
    text: String,
    path: String,
    arguments: String,
    action: String,
    app: String,
    enabled: bool,
    listening: Option<(Side, Recorder)>,
    /// Chỉ báo thiếu sót sau khi người dùng bấm Lưu.
    tried: bool,
}

impl Edit {
    fn new(is_shortcut: bool, index: Option<usize>, from: Combo, to: &Target, app: &str, enabled: bool) -> Edit {
        let mut edit = Edit {
            is_shortcut,
            index,
            from,
            kind: Kind::Keys,
            keys: Combo::default(),
            text: String::new(),
            path: String::new(),
            arguments: String::new(),
            action: String::new(),
            app: app.to_owned(),
            enabled,
            listening: None,
            tried: false,
        };
        match to.clone() {
            Target::Nothing => edit.kind = Kind::Nothing,
            Target::Keys(combo) => edit.keys = combo,
            Target::Text(text) => (edit.kind, edit.text) = (Kind::Text, text),
            Target::Open { path, arguments } => (edit.kind, edit.path, edit.arguments) = (Kind::Open, path, arguments),
            Target::App(action) => (edit.kind, edit.action) = (Kind::App, action),
        }
        edit
    }

    fn target(&self) -> Target {
        match self.kind {
            Kind::Keys => Target::Keys(self.keys),
            Kind::Text => Target::Text(self.text.clone()),
            Kind::Open => Target::Open { path: self.path.trim().to_owned(), arguments: self.arguments.trim().to_owned() },
            Kind::App => Target::App(self.action.clone()),
            Kind::Nothing => Target::Nothing,
        }
    }

    fn problem(&self, config: &Config) -> Option<&'static str> {
        let used = if self.is_shortcut {
            config.shortcuts.iter().enumerate().any(|(i, s)| Some(i) != self.index && s.from == self.from && s.app.eq_ignore_ascii_case(self.app.trim()))
        } else {
            config.keys.iter().enumerate().any(|(i, k)| Some(i) != self.index && k.from == self.from.key)
        };
        problem(self.from, &self.target(), self.is_shortcut).or_else(|| used.then(|| tr("This key is already in the list.", "Phím này đã có trong danh sách.")))
    }
}

/// Một phím vẽ như phím trên bàn phím.
fn cap(ui: &mut egui::Ui, text: &str) {
    let visuals = &ui.visuals().widgets.inactive;
    egui::Frame::new().fill(visuals.weak_bg_fill).stroke(ui.visuals().widgets.noninteractive.bg_stroke).corner_radius(4.0).inner_margin(egui::Margin::symmetric(7, 2)).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(text).strong()).extend());
    });
}

fn caps(ui: &mut egui::Ui, combo: Combo) {
    ui.spacing_mut().item_spacing.x = 4.0;
    for (bit, name) in keys::MODIFIERS {
        if combo.modifiers & bit != 0 {
            cap(ui, name);
        }
    }
    cap(ui, &keys::name(combo.key));
}

fn preview(text: &str) -> String {
    let line: String = text.chars().take(120).map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("“{}”", line.trim())
}

fn show_target(ui: &mut egui::Ui, to: &Target) {
    match to {
        Target::Keys(combo) => _ = ui.horizontal(|ui| caps(ui, *combo)),
        Target::Nothing => _ = ui.weak(tr("nothing", "không làm gì")),
        Target::Text(text) => _ = ui.add(egui::Label::new(preview(text)).truncate()).on_hover_text(text.chars().take(600).collect::<String>()),
        Target::Open { path, arguments } => _ = ui.add(egui::Label::new(format!("{path} {arguments}")).truncate()).on_hover_text(path),
        Target::App(action) => _ = ui.label(command::feature_name(action)),
    }
}

/// Chọn phím: bấm thật trên bàn phím, hoặc lấy từ danh sách. Trả về `true` khi bấm nút nghe phím.
fn picker(ui: &mut egui::Ui, id: &str, combo: &mut Combo, modifiers: bool, listening: bool) -> bool {
    let mut listen = false;
    ui.horizontal(|ui| {
        let text = if listening { tr("Press it now...", "Bấm phím đi...") } else { tr("Press the key", "Bấm phím") };
        let button = if listening { egui::Button::new(RichText::new(text).color(egui::Color32::WHITE)).fill(ACCENT) } else { egui::Button::new(text) };
        let hint = tr("Click, then press the key on your keyboard.", "Bấm vào đây rồi bấm phím trên bàn phím.");
        listen = ui.add(button).on_hover_text(hint).clicked();
        if modifiers {
            for (bit, name) in keys::MODIFIERS {
                let mut on = combo.modifiers & bit != 0;
                if ui.toggle_value(&mut on, name).changed() {
                    combo.modifiers ^= bit;
                }
            }
        }
        egui::ComboBox::from_id_salt(id).width(150.0).height(360.0).selected_text(keys::name(combo.key)).show_ui(ui, |ui| {
            for key in keys::all() {
                ui.selectable_value(&mut combo.key, key, keys::name(key));
            }
        });
    });
    listen
}

impl Panel {
    fn refresh(&mut self) {
        if self.checked.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) {
            return;
        }
        self.config = Config::load();
        self.running = service::is_running();
        self.rival = powertoys::is_changing_keys();
        self.found.get_or_insert_with(powertoys::find);
        self.checked = Some(Instant::now());
    }

    /// Ghi phần bàn phím; phần giữ máy thức do trang khác lo nên để nguyên.
    fn save(&mut self) {
        let Config { enabled, keys, shortcuts, .. } = self.config.clone();
        self.error = service::change(|c| (c.enabled, c.keys, c.shortcuts) = (enabled, keys, shortcuts)).err().map(|e| format!("{e:#}"));
        self.checked = None;
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.refresh();
        ui.ctx().request_repaint_after(Duration::from_secs(2));
        ui.add_space(6.0);
        ui.label(tr("Make a key do something else, or give a shortcut a job. Changes work right away, in every program.", "Cho một phím làm việc khác, hoặc giao việc cho một phím tắt. Thay đổi có tác dụng ngay, trong mọi chương trình."));
        ui.add_space(6.0);
        self.import(ui);
        let mut changed = false;
        if !self.config.keys.is_empty() || !self.config.shortcuts.is_empty() {
            ui.horizontal(|ui| {
                changed |= ui.checkbox(&mut self.config.enabled, tr("Use my keys and shortcuts", "Dùng phím và phím tắt của tôi")).changed();
                if self.config.changes_keys() {
                    if self.running {
                        ui.colored_label(SUCCESS, "●").on_hover_text(tr("The background program is running.", "Chương trình nền đang chạy."));
                    } else {
                        ui.colored_label(FAILURE, "●");
                        changed |= ui.button(tr("Start it", "Chạy")).clicked();
                    }
                }
            });
        }
        if self.rival && self.config.changes_keys() {
            ui.colored_label(FAILURE, tr("Keyboard Manager in PowerToys is running too. Turn it off there so only one program changes your keys.", "Keyboard Manager của PowerToys cũng đang chạy. Hãy tắt nó bên đó để chỉ một chương trình đổi phím."));
        }
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error);
        }

        ui.add_space(8.0);
        ui.label(RichText::new(tr("Keys", "Phím")).strong().size(16.0));
        let mut remove = None;
        for index in 0..self.config.keys.len() {
            let mut remap = self.config.keys[index].clone();
            let done = row(ui, ("key", index), &mut remap.enabled, |ui| caps(ui, Combo::key(remap.from)), &remap.to, "");
            changed |= remap.enabled != self.config.keys[index].enabled;
            match done {
                Some(Row::Remove) => remove = Some(index),
                Some(Row::Edit) => self.edit = Some(Edit::new(false, Some(index), Combo::key(remap.from), &remap.to, "", remap.enabled)),
                None => {}
            }
            self.config.keys[index] = remap;
        }
        if let Some(index) = remove {
            self.config.keys.remove(index);
            changed = true;
        }
        if ui.button(tr("Change a key...", "Đổi một phím...")).clicked() {
            self.edit = Some(Edit::new(false, None, Combo::default(), &Target::Keys(Combo::default()), "", true));
        }
        let lost = self.config.lost_keys();
        if !lost.is_empty() {
            let names: Vec<String> = lost.into_iter().map(keys::name).collect();
            ui.weak(tr("No key types these any more: {}", "Không còn phím nào cho ra: {}").replace("{}", &names.join(", ")));
        }

        ui.add_space(14.0);
        ui.label(RichText::new(tr("Shortcuts", "Phím tắt")).strong().size(16.0));
        let mut remove = None;
        for index in 0..self.config.shortcuts.len() {
            let mut shortcut = self.config.shortcuts[index].clone();
            let done = row(ui, ("shortcut", index), &mut shortcut.enabled, |ui| caps(ui, shortcut.from), &shortcut.to, &shortcut.app);
            changed |= shortcut.enabled != self.config.shortcuts[index].enabled;
            match done {
                Some(Row::Remove) => remove = Some(index),
                Some(Row::Edit) => self.edit = Some(Edit::new(true, Some(index), shortcut.from, &shortcut.to, &shortcut.app, shortcut.enabled)),
                None => {}
            }
            self.config.shortcuts[index] = shortcut;
        }
        if let Some(index) = remove {
            self.config.shortcuts.remove(index);
            changed = true;
        }
        if ui.button(tr("Add a shortcut...", "Thêm phím tắt...")).clicked() {
            self.edit = Some(Edit::new(true, None, Combo { modifiers: 3, key: 0 }, &Target::App(String::new()), "", true));
        }

        ui.add_space(14.0);
        ui.weak(tr("Windows does not let any of this work on the lock screen or in programs run as administrator.", "Windows không cho những thay đổi này có tác dụng ở màn hình khoá và trong chương trình chạy bằng quyền quản trị."));
        ui.add_space(8.0);
        if self.editor(ui.ctx()) || changed {
            self.save();
        }
    }

    /// Lời mời lấy thiết lập từ PowerToys.
    fn import(&mut self, ui: &mut egui::Ui) {
        let Some(Some(found)) = self.found.as_ref() else { return };
        if !found.has_new_keys(&self.config) {
            return;
        }
        let found = found.clone();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(primary_button(tr("Bring them over", "Lấy sang đây"))).clicked() {
                        found.add_keys(&mut self.config);
                        self.save();
                        if self.error.is_none() && found.awake.is_some() {
                            self.error = service::change(|c| found.add_awake(c)).err().map(|e| format!("{e:#}"));
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let text = tr("Found in PowerToys: {keys} keys, {shortcuts} shortcuts.", "Có sẵn trong PowerToys: {keys} phím, {shortcuts} phím tắt.");
                        let text = text.replace("{keys}", &found.keys.len().to_string()).replace("{shortcuts}", &found.shortcuts.len().to_string());
                        let awake = if found.awake.is_some() { tr("Awake is on there too and comes along.", "Awake bên đó cũng đang bật nên lấy sang luôn.") } else { "" };
                        ui.add(egui::Label::new(format!("{text} {awake}")).wrap());
                    });
                });
            });
            if found.skipped > 0 {
                ui.weak(tr("{} of a kind this app does not have are left out.", "Bỏ qua {} mục thuộc kiểu chưa có ở đây.").replace("{}", &found.skipped.to_string()));
            }
        });
        ui.add_space(8.0);
    }

    /// Hộp thoại thêm, sửa một dòng. Trả về `true` khi danh sách vừa đổi.
    fn editor(&mut self, context: &egui::Context) -> bool {
        let Some(edit) = &mut self.edit else { return false };
        if let Some((side, recorder)) = &edit.listening {
            context.request_repaint_after(Duration::from_millis(30));
            if let Some(combo) = recorder.heard().done {
                if *side == Side::From { edit.from = combo } else { edit.keys = combo }
                edit.listening = None;
            }
        }
        let problem = edit.problem(&self.config);
        let (mut close, mut keep) = (false, false);
        egui::Modal::new("key".into()).show(context, |ui| {
            ui.set_width(600.0);
            ui.heading(match (edit.is_shortcut, edit.index) {
                (false, _) => tr("Change a key", "Đổi một phím"),
                (true, None) => tr("New shortcut", "Phím tắt mới"),
                (true, Some(_)) => tr("Edit the shortcut", "Sửa phím tắt"),
            });
            ui.add_space(8.0);
            let heard = |side| edit.listening.as_ref().is_some_and(|(s, _)| *s == side);
            let (hears_from, hears_to) = (heard(Side::From), heard(Side::To));
            let mut listen = None;
            egui::Grid::new("edit").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
                ui.label(tr("When I press", "Khi tôi bấm"));
                if picker(ui, "from", &mut edit.from, edit.is_shortcut, hears_from) {
                    listen = Some((Side::From, if edit.is_shortcut { Want::Shortcut } else { Want::Key }));
                }
                ui.end_row();
                ui.label(tr("Do this", "Thì"));
                egui::ComboBox::from_id_salt("kind").width(330.0).selected_text(edit.kind.name()).show_ui(ui, |ui| {
                    for kind in Kind::ALL {
                        ui.selectable_value(&mut edit.kind, kind, kind.name());
                    }
                });
                ui.end_row();
                match edit.kind {
                    Kind::Keys => {
                        ui.label(tr("New key", "Phím mới"));
                        if picker(ui, "to", &mut edit.keys, true, hears_to) {
                            listen = Some((Side::To, Want::Any));
                        }
                        ui.end_row();
                    }
                    Kind::Text => {
                        ui.label(tr("Text", "Đoạn chữ"));
                        ui.vertical(|ui| {
                            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                                ui.add(egui::TextEdit::multiline(&mut edit.text).desired_width(450.0).desired_rows(4));
                            });
                            // Đoạn chép từ nơi khác hay mang theo dấu viết tắt của ngôn ngữ lập trình.
                            if edit.text.contains("\\n") && ui.button(tr("Turn \\n into line breaks", "Đổi \\n thành xuống dòng")).clicked() {
                                edit.text = unescape(&edit.text);
                            }
                        });
                        ui.end_row();
                    }
                    Kind::Open => {
                        ui.label(tr("Open", "Mở"));
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut edit.path).desired_width(360.0).hint_text("https://...   C:\\...\\app.exe"));
                            if ui.button("...").clicked() {
                                if let Some(path) = rfd::FileDialog::new().pick_file() {
                                    edit.path = path.to_string_lossy().into_owned();
                                }
                            }
                            if ui.button("📁").on_hover_text(tr("Choose a folder", "Chọn thư mục")).clicked() {
                                if let Some(path) = rfd::FileDialog::new().pick_folder() {
                                    edit.path = path.to_string_lossy().into_owned();
                                }
                            }
                        });
                        ui.end_row();
                        ui.label(tr("Options", "Tuỳ chọn"));
                        ui.add(egui::TextEdit::singleline(&mut edit.arguments).desired_width(360.0).hint_text(tr("may be empty", "có thể để trống")));
                        ui.end_row();
                    }
                    Kind::App => {
                        ui.label(tr("Feature", "Tính năng"));
                        let name = if edit.action.is_empty() { tr("Choose...", "Chọn...").to_owned() } else { command::feature_name(&edit.action) };
                        egui::ComboBox::from_id_salt("feature").width(330.0).height(360.0).selected_text(name).show_ui(ui, |ui| {
                            for (action, name) in command::features() {
                                ui.selectable_value(&mut edit.action, action, name);
                            }
                        });
                        ui.end_row();
                    }
                    Kind::Nothing => {}
                }
                if edit.is_shortcut {
                    ui.label(tr("Only in", "Chỉ trong"));
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut edit.app).desired_width(220.0).hint_text(tr("every program", "mọi chương trình")));
                        ui.menu_button(tr("Open programs", "Chương trình đang mở"), |ui| {
                            for name in fc_keys::hook::open_apps() {
                                if ui.button(&name).clicked() {
                                    edit.app = name;
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                    ui.end_row();
                }
            });
            if let Some((side, want)) = listen {
                // Bấm lại lần nữa là thôi nghe.
                let again = edit.listening.take().is_some_and(|(s, _)| s == side);
                edit.listening = if again { None } else { Recorder::start(want).map(|r| (side, r)) };
            }
            if edit.is_shortcut {
                let taken = fc_capture::config::Config::load().hotkeys.into_iter().find(|(_, k)| k.modifiers == edit.from.modifiers && k.key == edit.from.key);
                if let Some((mode, _)) = taken {
                    ui.weak(format!("{} {}", tr("This shortcut comes before the one of the capture toolbar:", "Phím tắt này được ưu tiên hơn phím của thanh chụp màn hình:"), mode.name()));
                }
            }
            ui.add_space(6.0);
            if let Some(problem) = problem.filter(|_| edit.tried) {
                ui.colored_label(FAILURE, problem);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary_button(tr("Save", "Lưu"))).clicked() {
                    edit.tried = true;
                    keep = problem.is_none();
                }
                close = ui.button(tr("Cancel", "Huỷ")).clicked() || edit.listening.is_none() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        });
        if close || keep {
            let edit = self.edit.take().filter(|_| keep);
            if let Some(edit) = edit {
                let (to, enabled) = (edit.target(), edit.enabled);
                if edit.is_shortcut {
                    put(&mut self.config.shortcuts, edit.index, Shortcut { from: edit.from, to, app: edit.app.trim().to_owned(), enabled });
                } else {
                    put(&mut self.config.keys, edit.index, Remap { from: edit.from.key, to, enabled });
                }
                // Vừa thêm một phím thì hẳn là muốn dùng nó.
                self.config.enabled = true;
            }
        }
        keep
    }
}

fn put<T>(list: &mut Vec<T>, index: Option<usize>, item: T) {
    match index.and_then(|i| list.get_mut(i)) {
        Some(place) => *place = item,
        None => list.push(item),
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let next = if c == '\\' { rest.peek().copied() } else { None };
        let real = match next {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => {
                rest.next();
                continue;
            }
            Some(c @ ('"' | '\'' | '\\')) => c,
            _ => {
                out.push(c);
                continue;
            }
        };
        rest.next();
        out.push(real);
    }
    out
}

enum Row {
    Edit,
    Remove,
}

fn row(ui: &mut egui::Ui, id: impl std::hash::Hash, enabled: &mut bool, from: impl FnOnce(&mut egui::Ui), to: &Target, app: &str) -> Option<Row> {
    let mut result = None;
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(enabled, "");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("×").on_hover_text(tr("Remove", "Xoá")).clicked() {
                    result = Some(Row::Remove);
                }
                if ui.button(tr("Edit", "Sửa")).clicked() {
                    result = Some(Row::Edit);
                }
                if !app.is_empty() {
                    ui.weak(app);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.scope(|ui| {
                        if !*enabled {
                            ui.multiply_opacity(0.5);
                        }
                        ui.allocate_ui_with_layout(egui::vec2(230.0, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_min_width(230.0);
                            from(ui);
                        });
                        ui.weak("→");
                        show_target(ui, to);
                    });
                });
            });
        });
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_text_becomes_readable() {
        assert_eq!(unescape(r#"a\nb \"c\" \\n \x\"#), "a\nb \"c\" \\n \\x\\");
        assert_eq!(unescape("không đổi\n"), "không đổi\n");
    }

    #[test]
    fn a_line_survives_editing() {
        for to in [Target::Nothing, Target::Keys(Combo { modifiers: 2, key: 0x43 }), Target::Text("a\nb".into()), Target::Open { path: "calc".into(), arguments: "-x".into() }, Target::App("--files".into())] {
            assert_eq!(Edit::new(true, None, Combo { modifiers: 2, key: 0x4a }, &to, "", true).target(), to);
        }
        let config = Config { keys: vec![Remap { from: 0x14, to: Target::Nothing, enabled: true }], ..Config::default() };
        let again = |index| Edit::new(false, index, Combo::key(0x14), &Target::Nothing, "", true).problem(&config);
        assert!(again(None).is_some() && again(Some(0)).is_none());
    }
}
