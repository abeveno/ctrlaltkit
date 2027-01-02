//! Bảng lọc của một cột: điều kiện, và danh sách giá trị để đánh dấu như Excel.

use eframe::egui::{self, Pos2, vec2};
use fc_capture::tr;
use fc_csv::{Document, Filter, Finder, Test};

use crate::ui::{FAILURE, primary_button};

/// Nhiều giá trị khác nhau hơn mức này thì danh sách để đánh dấu không còn ích gì.
const MOST: usize = 2000;

#[derive(Clone)]
pub struct Rule {
    /// Số riêng của cột, không đổi khi cột dời chỗ.
    pub column: u32,
    test: Test,
    kind: Kind,
    first: String,
    second: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Values,
    Contains,
    Lacks,
    Equals,
    Pattern,
    Less,
    More,
    Between,
    Empty,
    Filled,
}

const KINDS: [Kind; 10] = [Kind::Values, Kind::Contains, Kind::Lacks, Kind::Equals, Kind::Pattern, Kind::Less, Kind::More, Kind::Between, Kind::Empty, Kind::Filled];

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Values => tr("One of these values", "Một trong các giá trị"),
            Kind::Contains => tr("Contains", "Có chứa"),
            Kind::Lacks => tr("Does not contain", "Không chứa"),
            Kind::Equals => tr("Is exactly", "Đúng bằng"),
            Kind::Pattern => tr("Regular expression", "Biểu thức chính quy"),
            Kind::Less => tr("Less than, before", "Nhỏ hơn, trước"),
            Kind::More => tr("More than, after", "Lớn hơn, sau"),
            Kind::Between => tr("Between", "Trong khoảng"),
            Kind::Empty => tr("Is empty", "Trống"),
            Kind::Filled => tr("Is not empty", "Không trống"),
        }
    }
}

pub fn apply(document: &Document, rules: &[Rule]) -> Option<Vec<usize>> {
    let filters: Vec<Filter> = rules.iter().filter_map(|r| Some(Filter { column: Some(document.column_of(r.column)?), test: r.test.clone() })).collect();
    (!filters.is_empty()).then(|| document.filter(&filters))
}

pub struct Draft {
    pub column: u32,
    name: String,
    at: Pos2,
    shape: fc_csv::Shape,
    kind: Kind,
    first: String,
    second: String,
    values: Option<Vec<(String, usize, bool)>>,
    look: String,
    error: Option<String>,
}

pub enum Answer {
    Open,
    Close,
    Apply(Option<Rule>),
    Sort(bool),
}

impl Draft {
    /// `others`: bộ lọc của các cột khác, để danh sách chỉ gồm giá trị còn thấy được.
    pub fn new(document: &Document, column: usize, at: Pos2, rules: &[Rule], others: &[Rule]) -> Option<Draft> {
        let id = document.column_id(column)?;
        let old = rules.iter().find(|r| r.column == id);
        let rows = apply(document, others).unwrap_or_else(|| (document.first_row()..document.rows()).collect());
        let on = |text: &str| !matches!(old, Some(Rule { test: Test::OneOf(list), .. }) if !list.contains(text));
        let values = document.distinct(column, &rows, MOST).map(|list| list.into_iter().map(|(text, count)| (text.clone(), count, on(&text))).collect::<Vec<_>>());
        let kind = old.map_or(if values.is_some() { Kind::Values } else { Kind::Contains }, |r| r.kind);
        Some(Draft {
            column: id,
            name: document.column_name(column),
            at,
            shape: document.shape(column),
            kind: if values.is_none() && kind == Kind::Values { Kind::Contains } else { kind },
            first: old.map(|r| r.first.clone()).unwrap_or_default(),
            second: old.map(|r| r.second.clone()).unwrap_or_default(),
            values,
            look: String::new(),
            error: None,
        })
    }

    fn rule(&self) -> Result<Option<Rule>, String> {
        let number = |text: &str| self.shape.date(text).filter(|_| self.shape.meaning == fc_csv::Meaning::Date).or_else(|| self.shape.number(text)).ok_or_else(|| tr("Enter a number or a date.", "Hãy nhập một số hoặc ngày.").to_owned());
        let finder = |exact: bool, whole: bool, regex: bool| Finder::new(&self.first, exact, whole, regex).map_err(|e| format!("{e:#}"));
        let blank = self.first.is_empty();
        let test = match self.kind {
            Kind::Values => {
                let values = self.values.as_deref().unwrap_or_default();
                if values.iter().all(|v| v.2) {
                    return Ok(None);
                }
                Test::OneOf(values.iter().filter(|v| v.2).map(|v| v.0.clone()).collect())
            }
            Kind::Contains | Kind::Lacks | Kind::Pattern if blank => return Ok(None),
            Kind::Contains => Test::Contains(finder(false, false, false)?),
            Kind::Lacks => Test::Lacks(finder(false, false, false)?),
            Kind::Equals => Test::Contains(finder(false, true, false)?),
            Kind::Pattern => Test::Contains(finder(true, false, true)?),
            Kind::Less => Test::Less(number(&self.first)?),
            Kind::More => Test::More(number(&self.first)?),
            Kind::Between => Test::Between(number(&self.first)?, number(&self.second)?),
            Kind::Empty => Test::Empty,
            Kind::Filled => Test::Filled,
        };
        Ok(Some(Rule { column: self.column, test, kind: self.kind, first: self.first.clone(), second: self.second.clone() }))
    }

    pub fn show(&mut self, context: &egui::Context) -> Answer {
        let mut answer = Answer::Open;
        let mut apply = context.input(|i| i.key_pressed(egui::Key::Enter));
        if context.input(|i| i.key_pressed(egui::Key::Escape)) {
            return Answer::Close;
        }
        let mut open = true;
        let at = self.at.min(context.screen_rect().right_bottom() - vec2(360.0, 440.0)).max(Pos2::ZERO);
        egui::Window::new(format!("{}: {}", tr("Filter", "Lọc"), self.name)).id(egui::Id::new("filter")).open(&mut open).collapsible(false).resizable(false).default_pos(at).show(context, |ui| {
            ui.set_width(310.0);
            ui.horizontal(|ui| {
                if ui.button(tr("Sort ascending", "Xếp tăng dần")).clicked() {
                    answer = Answer::Sort(false);
                }
                if ui.button(tr("Sort descending", "Xếp giảm dần")).clicked() {
                    answer = Answer::Sort(true);
                }
            });
            ui.separator();
            egui::ComboBox::from_id_salt("kind").width(290.0).selected_text(self.kind.name()).show_ui(ui, |ui| {
                for kind in KINDS.into_iter().filter(|k| *k != Kind::Values || self.values.is_some()) {
                    ui.selectable_value(&mut self.kind, kind, kind.name());
                }
            });
            match self.kind {
                Kind::Empty | Kind::Filled => {}
                Kind::Values => {
                    if let Some(values) = &mut self.values {
                        let look = self.look.to_lowercase();
                        let fits = |text: &str| look.is_empty() || text.to_lowercase().contains(&look);
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.look).hint_text(tr("Find a value", "Tìm giá trị")).desired_width(150.0));
                            for (name, on) in [(tr("All", "Tất cả"), true), (tr("None", "Không"), false)] {
                                if ui.button(name).clicked() {
                                    values.iter_mut().filter(|v| fits(&v.0)).for_each(|v| v.2 = on);
                                }
                            }
                        });
                        let list: Vec<usize> = (0..values.len()).filter(|i| fits(&values[*i].0)).collect();
                        egui::ScrollArea::vertical().max_height(230.0).auto_shrink([false, true]).show_rows(ui, 20.0, list.len(), |ui, range| {
                            for index in range {
                                let (text, count, on) = &mut values[list[index]];
                                let name: String = if text.is_empty() { tr("(empty)", "(trống)").into() } else { text.chars().take(36).map(|c| if c.is_control() { ' ' } else { c }).collect() };
                                ui.checkbox(on, format!("{name}  ({count})"));
                            }
                        });
                    }
                }
                _ => {
                    ui.add(egui::TextEdit::singleline(&mut self.first).desired_width(290.0));
                    if self.kind == Kind::Between {
                        ui.add(egui::TextEdit::singleline(&mut self.second).desired_width(290.0));
                    }
                }
            }
            if let Some(error) = &self.error {
                ui.colored_label(FAILURE, error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                apply |= ui.add(primary_button(tr("Apply", "Áp dụng"))).clicked();
                if ui.button(tr("Clear this filter", "Bỏ lọc cột này")).clicked() {
                    answer = Answer::Apply(None);
                }
            });
        });
        if matches!(answer, Answer::Open) {
            if !open {
                return Answer::Close;
            }
            if apply {
                match self.rule() {
                    Ok(rule) => return Answer::Apply(rule),
                    Err(error) => self.error = Some(error),
                }
            }
        }
        answer
    }
}
