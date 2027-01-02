//! Đổi tên hàng loạt, có xem trước: cửa sổ riêng mở từ Explorer hay ô lệnh, và hộp thoại trong trình quản lý file.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::ExitCode;

use eframe::egui::{self, RichText};
use fc_files::rename::{Case, Date, Done, Item, Part, Rule, apply, collect, plan, problems, undo};
use fc_model::lang::tr;
use serde::{Deserialize, Serialize};

use super::{FAILURE, SUCCESS, file_name, primary_button};
use crate::launch::composed;

/// Số lần tìm và thay gần đây còn nhớ.
const RECENT: usize = 12;

/// Lần dùng trước, lưu cạnh file thiết lập. Chữ cần tìm không tự điền lại, chỉ nằm trong danh sách gần đây.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    options: Rule,
    recent: Vec<(String, String, bool)>,
}

impl Memory {
    fn path() -> Option<PathBuf> {
        Some(fc_model::settings::user_settings_path()?.with_file_name("Rename.json"))
    }

    fn load() -> Memory {
        Self::path().and_then(|p| std::fs::read(p).ok()).and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
    }

    /// Không ghi được thì lần sau chỉ phải chọn lại.
    fn remember(&mut self, rule: &Rule) {
        if !rule.search.is_empty() {
            let used = (rule.search.clone(), rule.replacement.clone(), rule.regex);
            self.recent.retain(|r| *r != used);
            self.recent.insert(0, used);
            self.recent.truncate(RECENT);
        }
        self.options = Rule { name: Rule::default().name, extension: Rule::default().extension, search: String::new(), replacement: String::new(), case: Case::Keep, ..rule.clone() };
        if let (Some(path), Ok(text)) = (Self::path(), serde_json::to_vec_pretty(self)) {
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(path, text);
        }
    }
}

/// Mã và lời giải thích, cho các nút chèn.
fn name_codes() -> [(&'static str, &'static str); 7] {
    [
        ("[N]", tr("old name", "tên cũ")),
        ("[N1-5]", tr("letters 1 to 5 of the old name", "chữ thứ 1 tới 5 của tên cũ")),
        ("[E]", tr("extension", "đuôi")),
        ("[C]", tr("counter", "số thứ tự")),
        ("[P]", tr("folder name", "tên thư mục")),
        ("[YMD]", tr("date", "ngày")),
        ("[hm]", tr("time", "giờ")),
    ]
}

fn more_codes() -> [(&'static str, &'static str); 11] {
    [
        ("$YYYY-$MM-$DD", tr("year, month, day", "năm, tháng, ngày")),
        ("$hh$mm$ss", tr("hours, minutes, seconds", "giờ, phút, giây")),
        ("$MMMM", tr("name of the month", "tên tháng")),
        ("$DDDD", tr("day of the week", "thứ trong tuần")),
        ("${}", tr("number: 0, 1, 2...", "số đếm: 0, 1, 2...")),
        ("${start=1,increment=1,padding=3}", tr("number: 001, 002, 003...", "số đếm: 001, 002, 003...")),
        ("${rstringalnum=8}", tr("8 random letters and digits", "8 chữ và số ngẫu nhiên")),
        ("${rstringdigit=8}", tr("8 random digits", "8 chữ số ngẫu nhiên")),
        ("${ruuidv4}", tr("random id (UUID)", "mã ngẫu nhiên (UUID)")),
        ("$1", tr("first group of the expression", "nhóm thứ nhất của biểu thức")),
        ("$$", tr("a dollar sign", "dấu đô la")),
    ]
}

fn expressions() -> [(&'static str, &'static str); 7] {
    [
        (r"\d+", tr("a number", "một số")),
        (r"\s+", tr("spaces", "các dấu cách")),
        (r"^", tr("start of the name", "đầu tên")),
        (r"$", tr("end of the name", "cuối tên")),
        (r"\s*\(.*?\)", tr("anything in brackets", "mọi thứ trong ngoặc")),
        (r"^(.+) - (.+)$", tr("two parts around a dash: $1 and $2", "hai phần quanh dấu gạch: $1 và $2")),
        (r".*", tr("the whole name", "cả tên")),
    ]
}

fn insert_menu(ui: &mut egui::Ui, text: &mut String, codes: &[(&str, &str)]) {
    ui.menu_button("+", |ui| {
        egui::Grid::new("codes").num_columns(2).show(ui, |ui| {
            for (code, tip) in codes {
                if ui.button(RichText::new(*code).monospace()).clicked() {
                    *text += code;
                    ui.close_menu();
                }
                ui.weak(*tip);
                ui.end_row();
            }
        });
    })
    .response
    .on_hover_text(tr("Insert a code", "Chèn mã"));
}

fn choose<T: Copy + PartialEq>(ui: &mut egui::Ui, id: &str, value: &mut T, names: &[(T, &str)]) {
    egui::ComboBox::from_id_salt(id).selected_text(names.iter().find(|(v, _)| v == value).map_or("", |(_, n)| n)).show_ui(ui, |ui| {
        for (choice, name) in names {
            ui.selectable_value(value, *choice, *name);
        }
    });
}

/// Lần đổi tên trước bị tắt ngang thì file đang mang tên tạm: trả lại tên cũ, rồi nói cho người dùng biết.
pub fn recovered() -> Option<(String, bool)> {
    let (count, left) = fc_files::rename::recover();
    if let Some(path) = left.first() {
        return Some((format!("{} {}", tr("An interrupted rename could not be put back:", "Không trả lại được tên cũ sau lần đổi tên bị tắt ngang:"), path.display()), false));
    }
    (count > 0).then(|| (format!("{} {count}", tr("An earlier rename was interrupted. Names put back:", "Lần đổi tên trước bị tắt ngang. Số tên đã trả lại:")), true))
}

pub struct Renamer {
    /// Những gì người dùng đã chọn; `items` có thể gồm cả bên trong các thư mục này.
    paths: Vec<PathBuf>,
    items: Vec<Item>,
    /// Các mục người dùng bỏ dấu.
    off: HashSet<PathBuf>,
    rule: Rule,
    memory: Memory,
    files: bool,
    folders: bool,
    inside: bool,
    only_changed: bool,
    /// Tên mới của từng mục; `None` là mục không tham gia.
    names: Vec<Option<String>>,
    problems: Vec<(usize, &'static str)>,
    changes: usize,
    error: Option<String>,
}

impl Renamer {
    pub fn new(paths: Vec<PathBuf>) -> Renamer {
        let memory = Memory::load();
        let mut renamer = Renamer {
            paths,
            items: Vec::new(),
            off: HashSet::new(),
            rule: memory.options.clone(),
            memory,
            files: true,
            folders: true,
            inside: false,
            only_changed: false,
            names: Vec::new(),
            problems: Vec::new(),
            changes: 0,
            error: None,
        };
        renamer.collect();
        renamer
    }

    fn collect(&mut self) {
        self.items = collect(&self.paths, self.inside);
        self.update();
    }

    fn takes(&self, item: &Item) -> bool {
        (if item.folder { self.folders } else { self.files }) && !self.off.contains(&item.path)
    }

    fn update(&mut self) {
        let places: Vec<usize> = (0..self.items.len()).filter(|i| self.takes(&self.items[*i])).collect();
        let chosen: Vec<&Item> = places.iter().map(|i| &self.items[*i]).collect();
        self.names = vec![None; self.items.len()];
        self.problems.clear();
        self.changes = 0;
        match plan(&chosen, &self.rule) {
            Ok(names) => {
                self.error = None;
                self.problems = problems(&chosen, &names).into_iter().map(|(i, why)| (places[i], why)).collect();
                for (place, name) in places.into_iter().zip(names) {
                    self.changes += (file_name(&self.items[place].path) != name) as usize;
                    self.names[place] = Some(name);
                }
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    fn rename(&mut self) -> Option<Done> {
        let (chosen, names): (Vec<&Item>, Vec<String>) = self.items.iter().zip(&self.names).filter_map(|(i, n)| Some((i, n.clone()?))).unzip();
        match apply(&chosen, &names) {
            Ok(done) => {
                self.memory.remember(&self.rule);
                Some(done)
            }
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                None
            }
        }
    }

    fn rule(&mut self, ui: &mut egui::Ui) {
        let rule = &mut self.rule;
        let wide = ((ui.available_width() - 310.0) / 2.0).clamp(140.0, 420.0);
        egui::Grid::new("rule").num_columns(4).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label(tr("Find", "Tìm"));
            ui.horizontal(|ui| {
                let hint = if rule.regex { r"(\d+)" } else { "a|b|c" };
                ui.add(egui::TextEdit::singleline(&mut rule.search).desired_width(wide).hint_text(hint));
                if rule.regex {
                    insert_menu(ui, &mut rule.search, &expressions());
                }
                if !self.memory.recent.is_empty() {
                    ui.menu_button("🕘", |ui| {
                        for (search, replacement, regex) in &self.memory.recent {
                            if ui.button(format!("{search}  →  {replacement}")).clicked() {
                                (rule.search, rule.replacement, rule.regex) = (search.clone(), replacement.clone(), *regex);
                                ui.close_menu();
                            }
                        }
                    })
                    .response
                    .on_hover_text(tr("Used before", "Đã dùng trước đây"));
                }
            });
            ui.label(tr("replace with", "thay bằng"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut rule.replacement).desired_width(wide).hint_text(if rule.regex { "$1" } else { "x|y|z" }));
                insert_menu(ui, &mut rule.replacement, &more_codes());
            });
            ui.end_row();
            ui.label(tr("New name", "Tên mới"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut rule.name).desired_width(wide));
                insert_menu(ui, &mut rule.name, &[&name_codes()[..], &more_codes()[..9]].concat());
            });
            ui.label(tr("Extension", "Đuôi"));
            ui.add(egui::TextEdit::singleline(&mut rule.extension).desired_width(120.0));
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut rule.all, tr("Every match", "Mọi chỗ khớp"));
            ui.checkbox(&mut rule.match_case, tr("Match upper and lower case", "Phân biệt hoa thường"));
            ui.checkbox(&mut rule.regex, tr("Regular expression", "Biểu thức chính quy"));
            choose(ui, "part", &mut rule.part, &[(Part::Name, tr("Name only", "Chỉ phần tên")), (Part::Extension, tr("Extension only", "Chỉ phần đuôi")), (Part::Both, tr("Name and extension", "Cả tên và đuôi"))]);
            ui.label(tr("Letters", "Kiểu chữ"));
            let cases = [
                (Case::Keep, tr("Unchanged", "Giữ nguyên")),
                (Case::Lower, tr("lower case", "chữ thường")),
                (Case::Upper, tr("UPPER CASE", "CHỮ HOA")),
                (Case::Title, tr("Capital First Letters", "Hoa Chữ Đầu")),
                (Case::Sentence, tr("First letter of a sentence", "Hoa chữ đầu câu")),
                (Case::Plain, tr("Without accents", "Bỏ dấu tiếng Việt")),
            ];
            choose(ui, "case", &mut rule.case, &cases);
        });
        let uses = |codes: &[&str]| [&rule.name, &rule.extension, &rule.replacement].iter().any(|t| codes.iter().any(|c| t.contains(c)));
        let (counts, dates) = (uses(&["[C]"]), uses(&["[YMD]", "[hm]", "$Y", "$M", "$D", "$H", "$h", "$m", "$s", "$f", "$T", "$t"]));
        // Chỉ hiện khi tên mới có dùng tới.
        if counts || dates {
            ui.horizontal_wrapped(|ui| {
                if counts {
                    ui.label(tr("Counter", "Số thứ tự"));
                    ui.add(egui::DragValue::new(&mut rule.start).prefix(tr("from ", "từ ")));
                    ui.add(egui::DragValue::new(&mut rule.step).prefix(tr("step ", "bước ")));
                    ui.add(egui::DragValue::new(&mut rule.digits).range(1..=12).suffix(tr(" digits", " chữ số")));
                }
                if dates {
                    ui.label(tr("Date and time", "Ngày giờ"));
                    let sources = [(Date::Modified, tr("last changed", "lúc sửa file")), (Date::Created, tr("created", "lúc tạo file")), (Date::Taken, tr("photo taken", "lúc chụp ảnh"))];
                    choose(ui, "date", &mut rule.date, &sources);
                }
            });
        }
    }

    fn scope(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if self.items.iter().any(|i| i.folder) {
                let mut inside = self.inside;
                ui.checkbox(&mut inside, tr("Inside the folders too", "Cả bên trong thư mục"));
                if inside != self.inside {
                    self.inside = inside;
                    self.collect();
                }
                let before = (self.files, self.folders);
                ui.checkbox(&mut self.files, tr("Files", "File"));
                ui.checkbox(&mut self.folders, tr("Folders", "Thư mục"));
                if before != (self.files, self.folders) {
                    self.update();
                }
                ui.separator();
            }
            ui.checkbox(&mut self.only_changed, tr("Show only what changes", "Chỉ hiện mục sẽ đổi"));
            if ui.button(tr("All", "Tất cả")).clicked() {
                self.off.clear();
                self.update();
            }
            if ui.button(tr("None", "Bỏ hết")).clicked() {
                self.off = self.items.iter().map(|i| i.path.clone()).collect();
                self.update();
            }
        });
    }

    fn list(&mut self, ui: &mut egui::Ui, height: f32) {
        let changed = |index: usize| self.names[index].as_ref().is_some_and(|n| *n != file_name(&self.items[index].path));
        let shown: Vec<usize> = (0..self.items.len()).filter(|i| !self.only_changed || changed(*i)).collect();
        let mut switched = None;
        egui::ScrollArea::vertical().auto_shrink(false).max_height(height).min_scrolled_height(height).show_rows(ui, 22.0, shown.len(), |ui, rows| {
            let half = ui.available_width() / 2.0 - 34.0;
            for index in shown[rows].iter().copied() {
                let item = &self.items[index];
                ui.horizontal(|ui| {
                    let mut on = self.names[index].is_some() || self.takes(item);
                    let allowed = if item.folder { self.folders } else { self.files };
                    if ui.add_enabled(allowed, egui::Checkbox::without_text(&mut on)).changed() {
                        switched = Some(item.path.clone());
                    }
                    let old = file_name(&item.path);
                    ui.allocate_ui_with_layout(egui::vec2(half, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_min_width(half);
                        // Mục ở trong thư mục đã chọn thì thụt vào theo độ sâu.
                        let depth = self.paths.iter().filter_map(|p| item.path.strip_prefix(p).ok()).map(|p| p.components().count()).min().unwrap_or(0);
                        ui.add_space(depth as f32 * 14.0);
                        let text = if item.folder { format!("📁 {old}") } else { old.clone() };
                        ui.add(egui::Label::new(text).truncate()).on_hover_text(item.path.display().to_string());
                    });
                    let Some(name) = self.names[index].as_ref().filter(|n| **n != old) else { return };
                    ui.weak("→");
                    let problem = self.problems.iter().find(|(i, _)| *i == index).map(|(_, why)| *why);
                    let mut text = RichText::new(name).strong();
                    if problem.is_some() {
                        text = text.color(FAILURE);
                    }
                    let response = ui.add(egui::Label::new(text).truncate());
                    if let Some(why) = problem {
                        response.on_hover_text(why);
                    }
                });
            }
        });
        if let Some(path) = switched {
            if !self.off.remove(&path) {
                self.off.insert(path);
            }
            self.update();
        }
    }

    /// Cả phần nội dung; `height` là chiều cao còn dành cho danh sách sau khi vẽ phần trên. Trả về lần đổi tên vừa xong.
    fn contents(&mut self, ui: &mut egui::Ui, below: f32, bottom: f32) -> Option<Done> {
        let before = self.rule.clone();
        self.rule(ui);
        if before != self.rule {
            self.update();
        }
        self.scope(ui);
        ui.separator();
        self.list(ui, (bottom - ui.cursor().top() - below).max(80.0));
        ui.separator();
        if let Some(error) = self.error.as_deref().or(self.problems.first().map(|(_, why)| *why)) {
            ui.add(egui::Label::new(RichText::new(error).color(FAILURE)).truncate()).on_hover_text(error);
        }
        let ready = self.changes > 0 && self.problems.is_empty() && self.error.is_none();
        let text = format!("{} ({})", tr("Rename", "Đổi tên"), self.changes);
        // Lỗi của lần ghi trước biến mất khi người dùng đổi luật, nên nút này sáng lại lúc đó.
        if ui.add_enabled(ready, primary_button(&text)).clicked() { self.rename() } else { None }
    }

    /// Hộp thoại trong trình quản lý file. `Some(None)` là đóng mà không đổi gì.
    pub fn modal(&mut self, context: &egui::Context) -> Option<Option<Done>> {
        let mut result = None;
        let size = context.screen_rect().size();
        egui::Modal::new(egui::Id::new("renamer")).show(context, |ui| {
            ui.set_width((size.x - 80.0).min(1000.0));
            ui.horizontal(|ui| {
                ui.heading(format!("{} ({})", tr("Rename many files", "Đổi tên hàng loạt"), self.items.len()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Cancel", "Huỷ")).clicked() {
                        result = Some(None);
                    }
                });
            });
            ui.add_space(6.0);
            let bottom = ui.cursor().top() + (size.y - 150.0).min(640.0);
            if let Some(done) = self.contents(ui, 90.0, bottom) {
                result = Some(Some(done));
            }
        });
        if result.is_none() && context.input(|i| i.key_pressed(egui::Key::Escape)) && context.memory(|m| !m.any_popup_open()) {
            result = Some(None);
        }
        result
    }
}

/// Cửa sổ riêng. Không có file nào thì lấy những gì đang chọn trong Explorer.
pub fn run(mut paths: Vec<PathBuf>) -> ExitCode {
    let message = recovered().map(|(text, good)| if good { Ok(text) } else { Err(text) });
    if paths.is_empty() {
        paths = crate::selection::in_explorer();
    }
    super::open_window(tr("Rename many files - Ctrl-Alt-Kit", "Đổi tên hàng loạt - Ctrl-Alt-Kit"), [980.0, 700.0], move |context| {
        Box::new(Window { _fonts: super::fonts::Fonts::install(context), renamer: Renamer::new(paths), done: None, message })
    })
}

struct Window {
    _fonts: super::fonts::Fonts,
    renamer: Renamer,
    /// Lần đổi tên gần nhất, còn hoàn tác được, kèm các mục đã chọn lúc đó.
    done: Option<(Done, Vec<PathBuf>)>,
    message: Option<Result<String, String>>,
}

impl Window {
    fn add(&mut self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            let all = [std::mem::take(&mut self.renamer.paths), paths].concat();
            self.renamer.paths = all;
            self.renamer.collect();
            self.message = None;
        }
    }

    fn undo(&mut self) {
        if let Some((done, paths)) = self.done.take() {
            self.message = Some(match undo(&done) {
                Ok(()) => {
                    self.renamer.paths = paths;
                    self.renamer.off.clear();
                    self.renamer.collect();
                    Ok(tr("The old names are back.", "Đã trả lại tên cũ."))
                }
                Err(error) => {
                    // Không đổi được thì chưa mục nào đổi cả, nên lần sau vẫn hoàn tác được.
                    self.done = Some((done, paths));
                    Err(format!("{error:#}"))
                }
            }
            .map(str::to_owned));
        }
    }
}

impl eframe::App for Window {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        let dropped: Vec<PathBuf> = context.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.as_deref().map(composed)).collect());
        self.add(dropped);
        egui::TopBottomPanel::top("top").show(context, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button(tr("Add files...", "Thêm file...")).clicked() {
                    let files = rfd::FileDialog::new().pick_files().unwrap_or_default();
                    self.add(files);
                }
                if ui.button(tr("Add a folder...", "Thêm thư mục...")).clicked() {
                    let folders = rfd::FileDialog::new().pick_folders().unwrap_or_default();
                    self.add(folders);
                }
                if !self.renamer.paths.is_empty() && ui.button(tr("Clear the list", "Xoá danh sách")).clicked() {
                    self.renamer = Renamer::new(Vec::new());
                }
                match &self.message {
                    Some(Ok(text)) => _ = ui.colored_label(SUCCESS, text),
                    Some(Err(text)) => _ = ui.add(egui::Label::new(RichText::new(text).color(FAILURE)).truncate()).on_hover_text(text),
                    None => {}
                }
                if self.done.is_some() && ui.button(tr("Undo", "Hoàn tác")).clicked() {
                    self.undo();
                }
            });
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().show(context, |ui| {
            if self.renamer.items.is_empty() {
                ui.centered_and_justified(|ui| ui.weak(tr("Drop files or folders here", "Thả file hoặc thư mục vào đây")));
                return;
            }
            let bottom = ui.max_rect().bottom();
            if let Some(done) = self.renamer.contents(ui, 90.0, bottom) {
                self.message = Some(Ok(format!("{} {}", tr("Renamed:", "Đã đổi tên:"), done.count)));
                let before = self.renamer.paths.clone();
                // Đường dẫn mới của chính những mục người dùng đã đưa vào.
                let moved: std::collections::HashMap<PathBuf, PathBuf> = self.renamer.items.iter().zip(&self.renamer.names).filter(|(_, n)| n.is_some()).map(|(i, _)| i.path.clone()).zip(done.paths.iter().cloned()).collect();
                let off: HashSet<PathBuf> = self.renamer.off.drain().collect();
                self.renamer.paths = before.iter().map(|p| moved.get(p).unwrap_or(p).clone()).collect();
                // Mục bị bỏ dấu trong thư mục vừa đổi tên thì đường dẫn đã khác; lần sau chúng lại được chọn.
                self.renamer.off = off.into_iter().filter(|p| p.exists()).collect();
                (self.renamer.rule.search, self.renamer.rule.replacement) = Default::default();
                (self.renamer.rule.name, self.renamer.rule.extension, self.renamer.rule.case) = (Rule::default().name, Rule::default().extension, Case::Keep);
                self.renamer.collect();
                self.done = Some((done, before));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchecked_items_keep_their_names() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["a1.txt", "a2.txt"] {
            std::fs::write(folder.path().join(name), name).unwrap();
        }
        let mut renamer = Renamer::new(vec![folder.path().join("a1.txt"), folder.path().join("a2.txt")]);
        renamer.rule = Rule { search: "a".into(), replacement: "b".into(), ..Rule::default() };
        renamer.off.insert(folder.path().join("a1.txt"));
        renamer.update();
        assert_eq!(renamer.names, [None, Some("b2.txt".to_owned())]);
        assert_eq!(renamer.changes, 1);
        // Bỏ dấu cả hai thì không còn gì để đổi; biểu thức sai thì báo lỗi chứ không đổi.
        renamer.rule.regex = true;
        renamer.rule.search = "(".into();
        renamer.update();
        assert!(renamer.error.is_some() && renamer.changes == 0);
    }
}
