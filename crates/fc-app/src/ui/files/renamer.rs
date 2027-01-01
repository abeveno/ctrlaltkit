//! Hộp thoại đổi tên hàng loạt, có xem trước.

use std::path::PathBuf;

use eframe::egui::{self, RichText};
use fc_capture::tr;
use fc_files::rename::{Case, Rule, apply, plan, problems};

use crate::ui::{FAILURE, file_name, primary_button};

pub struct Renamer {
    paths: Vec<PathBuf>,
    rule: Rule,
    names: Vec<String>,
    problems: Vec<(usize, &'static str)>,
    error: Option<String>,
}

pub enum Renamed {
    Done(Vec<PathBuf>),
    Close,
}

impl Renamer {
    pub fn new(paths: Vec<PathBuf>) -> Renamer {
        let mut renamer = Renamer { paths, rule: Rule::default(), names: Vec::new(), problems: Vec::new(), error: None };
        renamer.update();
        renamer
    }

    fn update(&mut self) {
        self.names = plan(&self.paths, &self.rule);
        self.problems = problems(&self.paths, &self.names);
        self.error = None;
    }

    pub fn show(&mut self, context: &egui::Context) -> Option<Renamed> {
        let mut result = None;
        let size = context.screen_rect().size();
        egui::Modal::new(egui::Id::new("renamer")).show(context, |ui| {
            ui.set_width((size.x - 80.0).min(860.0));
            ui.heading(format!("{} ({})", tr("Rename many files", "Đổi tên hàng loạt"), self.paths.len()));
            ui.add_space(6.0);
            let before = self.rule.clone();
            let rule = &mut self.rule;
            egui::Grid::new("rule").num_columns(4).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label(tr("New name", "Tên mới"));
                ui.add(egui::TextEdit::singleline(&mut rule.name).desired_width(250.0));
                ui.label(tr("Extension", "Đuôi"));
                ui.add(egui::TextEdit::singleline(&mut rule.extension).desired_width(120.0));
                ui.end_row();
                ui.label(tr("Replace", "Thay"));
                ui.add(egui::TextEdit::singleline(&mut rule.search).desired_width(250.0).hint_text("a|b|c"));
                ui.label(tr("with", "bằng"));
                ui.add(egui::TextEdit::singleline(&mut rule.replacement).desired_width(120.0).hint_text("x|y|z"));
                ui.end_row();
                ui.label(tr("Counter", "Số thứ tự"));
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut rule.start).prefix(tr("from ", "từ ")));
                    ui.add(egui::DragValue::new(&mut rule.step).prefix(tr("step ", "bước ")));
                    ui.add(egui::DragValue::new(&mut rule.digits).range(1..=12).suffix(tr(" digits", " chữ số")));
                });
                ui.label(tr("Letters", "Kiểu chữ"));
                let names = [
                    (Case::Keep, tr("Unchanged", "Giữ nguyên")),
                    (Case::Lower, tr("lower case", "chữ thường")),
                    (Case::Upper, tr("UPPER CASE", "CHỮ HOA")),
                    (Case::Title, tr("Capital First Letters", "Hoa Chữ Đầu")),
                    (Case::Plain, tr("Without Vietnamese marks", "Bỏ dấu tiếng Việt")),
                ];
                egui::ComboBox::from_id_salt("case").selected_text(names.iter().find(|(c, _)| *c == rule.case).map_or("", |(_, n)| n)).show_ui(ui, |ui| {
                    for (case, name) in names {
                        ui.selectable_value(&mut rule.case, case, name);
                    }
                });
                ui.end_row();
            });
            ui.horizontal_wrapped(|ui| {
                for (code, tip) in [
                    ("[N]", tr("old name", "tên cũ")),
                    ("[N1-5]", tr("letters 1 to 5 of the old name", "chữ thứ 1 tới 5 của tên cũ")),
                    ("[E]", tr("extension", "đuôi")),
                    ("[C]", tr("counter", "số thứ tự")),
                    ("[P]", tr("folder name", "tên thư mục")),
                    ("[YMD]", tr("date", "ngày")),
                    ("[hm]", tr("time", "giờ")),
                ] {
                    if ui.small_button(code).on_hover_text(tip).clicked() {
                        rule.name += code;
                    }
                    ui.weak(tip);
                }
            });
            if before != self.rule {
                self.update();
            }
            ui.separator();
            let height = (size.y - 380.0).clamp(80.0, 460.0);
            egui::ScrollArea::vertical().auto_shrink(false).max_height(height).min_scrolled_height(height).show_rows(ui, 20.0, self.paths.len(), |ui, rows| {
                let half = ui.available_width() / 2.0 - 20.0;
                for index in rows {
                    ui.horizontal(|ui| {
                        let problem = self.problems.iter().find(|(i, _)| *i == index).map(|(_, why)| *why);
                        ui.allocate_ui_with_layout(egui::vec2(half, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_min_width(half);
                            ui.add(egui::Label::new(RichText::new(file_name(&self.paths[index])).weak()).truncate());
                        });
                        ui.weak("→");
                        let mut text = RichText::new(&self.names[index]);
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
            ui.separator();
            if let Some(error) = self.error.as_deref().or(self.problems.first().map(|(_, why)| *why)) {
                ui.colored_label(FAILURE, error);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(self.problems.is_empty(), primary_button(tr("Rename", "Đổi tên"))).clicked() {
                    match apply(&self.paths, &self.names) {
                        Ok(paths) => result = Some(Renamed::Done(paths)),
                        Err(error) => self.error = Some(format!("{error:#}")),
                    }
                }
                if ui.button(tr("Cancel", "Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    result = Some(Renamed::Close);
                }
            });
        });
        result
    }
}
