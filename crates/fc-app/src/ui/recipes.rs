//! Trang tạo và sửa quy trình, trong màn hình cài đặt.

use std::collections::HashMap;

use eframe::egui::{self, RichText};
use fc_model::Recipe;
use fc_model::lang::{self, Language, tr};
use fc_model::recipe::Step;
use fc_tools::{Field, Input, Values, recipe};

use super::{ACCENT, FAILURE, tools};
use crate::i18n::{T, t};

#[derive(Default)]
pub struct Panel {
    selected: usize,
    /// Bước đang mở phần tuỳ chọn.
    open: Option<usize>,
    /// Các ô của từng công cụ. Có công cụ phải hỏi hệ thống (giọng đọc) nên chỉ lấy một lần cho mỗi ngôn ngữ.
    fields: HashMap<String, Vec<Field>>,
    language: Option<Language>,
}

/// Việc bấm ở đầu mỗi bước.
enum Press {
    Up,
    Down,
    Remove,
}

impl Panel {
    pub fn show(&mut self, context: &egui::Context, recipes: &mut Vec<Recipe>) {
        if self.language != Some(lang::current()) {
            self.language = Some(lang::current());
            self.fields.clear();
        }
        egui::SidePanel::left("recipes").default_width(240.0).min_width(200.0).show(context, |ui| self.list(ui, recipes));
        egui::CentralPanel::default().show(context, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                // Chừa chỗ cho thanh cuộn.
                ui.set_max_width(ui.available_width() - 10.0);
                match recipes.get_mut(self.selected) {
                    Some(recipe) => self.edit(ui, recipe),
                    None => {
                        ui.add_space(6.0);
                        ui.weak(tr("Press New to make a recipe.", "Bấm Mới để làm một quy trình."));
                    }
                }
            });
        });
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.open = None;
    }

    fn insert(&mut self, recipes: &mut Vec<Recipe>, mut recipe: Recipe) {
        let base = recipe.title().to_owned();
        let mut number = 2;
        while recipes.iter().any(|r| r.title() == recipe.title()) {
            recipe.name = format!("{base} ({number})");
            number += 1;
        }
        let index = (self.selected + 1).min(recipes.len());
        recipes.insert(index, recipe);
        self.select(index);
    }

    fn list(&mut self, ui: &mut egui::Ui, recipes: &mut Vec<Recipe>) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button(t(T::New)).clicked() {
                self.insert(recipes, Recipe { name: tr("New recipe", "Quy trình mới").into(), steps: Vec::new() });
            }
            if self.selected >= recipes.len() {
                return;
            }
            if ui.button(t(T::Duplicate)).clicked() {
                self.insert(recipes, recipes[self.selected].clone());
            }
            if ui.button(t(T::Delete)).clicked() {
                recipes.remove(self.selected);
                self.select(self.selected.min(recipes.len().saturating_sub(1)));
            }
        });
        ui.horizontal_wrapped(|ui| {
            let (index, count) = (self.selected, recipes.len());
            if ui.add_enabled(index > 0 && index < count, egui::Button::new(t(T::MoveUp))).clicked() {
                recipes.swap(index, index - 1);
                self.select(index - 1);
            }
            if ui.add_enabled(index + 1 < count, egui::Button::new(t(T::MoveDown))).clicked() {
                recipes.swap(index, index + 1);
                self.select(index + 1);
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (index, recipe) in recipes.iter().enumerate() {
                if ui.selectable_label(self.selected == index, recipe.title()).clicked() && self.selected != index {
                    self.select(index);
                }
            }
        });
    }

    fn edit(&mut self, ui: &mut egui::Ui, recipe: &mut Recipe) {
        ui.add_space(6.0);
        ui.label(tr(
            "A recipe runs several tools one after the other on every file you select. Only the final result is kept, next to the original.",
            "Quy trình chạy nhiều công cụ nối nhau trên mọi file bạn chọn. Chỉ giữ lại kết quả cuối, đặt cạnh file gốc.",
        ));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(t(T::Name));
            let mut name = recipe.title().to_owned();
            if ui.add(egui::TextEdit::singleline(&mut name).desired_width(320.0)).changed() {
                recipe.name = name;
            }
        });
        let broken = recipe.broken_step();
        if broken.is_none() && !recipe.steps.is_empty() {
            ui.weak(format!("{} {}", tr("Works with:", "Dùng cho:"), recipe.inputs().join(", ")));
        }
        ui.add_space(6.0);

        let mut press = None;
        let count = recipe.steps.len();
        for (index, step) in recipe.steps.iter_mut().enumerate() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.push_id(index, |ui| {
                    if let Some(what) = self.step(ui, step, index, count) {
                        press = Some((index, what));
                    }
                    if broken == Some(index) {
                        ui.colored_label(FAILURE, if step.tool().is_none() { tr("This version does not have this tool.", "Bản này không có công cụ này.") } else { tr("This step cannot work with what the step before it makes.", "Bước này không dùng được kết quả của bước trước.") });
                    }
                });
            });
        }
        match press {
            Some((index, Press::Up)) => {
                recipe.steps.swap(index, index - 1);
                self.open = None;
            }
            Some((index, Press::Down)) => {
                recipe.steps.swap(index, index + 1);
                self.open = None;
            }
            Some((index, Press::Remove)) => {
                recipe.steps.remove(index);
                self.open = None;
            }
            None => {}
        }

        ui.add_space(4.0);
        let next = recipe.next_tools();
        if next.is_empty() {
            if broken.is_none() {
                ui.weak(tr("Nothing can follow the last step.", "Không thêm được gì sau bước cuối."));
            }
            return;
        }
        let button = egui::Button::new(RichText::new(tr("Add a step", "Thêm bước")).color(egui::Color32::WHITE)).fill(ACCENT);
        egui::menu::menu_custom_button(ui, button, |ui| {
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for tool in next {
                    if ui.button(tool.title()).clicked() {
                        recipe.steps.push(Step::new(tool.id, &[]));
                        self.open = Some(recipe.steps.len() - 1);
                        ui.close_menu();
                    }
                }
            });
        });
        ui.add_space(12.0);
    }

    fn step(&mut self, ui: &mut egui::Ui, step: &mut Step, index: usize, count: usize) -> Option<Press> {
        let mut press = None;
        let open = self.open == Some(index);
        let fields = self.fields.entry(step.tool.clone()).or_insert_with_key(|id| recipe::step_fields(id).unwrap_or_default());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}. {}", index + 1, step.tool().map_or(step.tool.as_str(), |t| t.title()))).strong().size(15.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("×").on_hover_text(t(T::Delete)).clicked() {
                    press = Some(Press::Remove);
                }
                if ui.add_enabled(index + 1 < count, egui::Button::new("↓")).on_hover_text(t(T::MoveDown)).clicked() {
                    press = Some(Press::Down);
                }
                if ui.add_enabled(index > 0, egui::Button::new("↑")).on_hover_text(t(T::MoveUp)).clicked() {
                    press = Some(Press::Up);
                }
                if !fields.is_empty() && ui.selectable_label(open, tr("Options", "Tuỳ chọn")).clicked() {
                    self.open = (!open).then_some(index);
                }
            });
        });
        // Bản sao có đủ mọi ô; chỉ ghi lại ô mà người dùng thật sự đổi.
        let mut values = Values::defaults(fields);
        values.0.extend(step.options.iter().map(|(k, v)| (k.clone(), v.clone())));
        if !open {
            ui.weak(summary(fields, &values));
            return press;
        }
        ui.add_space(4.0);
        for field in fields.iter() {
            if !field.is_visible(&values) {
                continue;
            }
            let value = values.0.entry(field.key.to_owned()).or_default();
            let before = value.clone();
            ui.push_id(field.key, |ui| tools::edit(ui, field, value));
            if *value != before {
                step.options.insert(field.key.to_owned(), value.clone());
            }
            ui.add_space(8.0);
        }
        press
    }
}

/// "Khung: 1:1 · Cách làm: Cắt bớt", để khỏi phải mở từng bước ra xem.
fn summary(fields: &[Field], values: &Values) -> String {
    let shown = fields.iter().filter(|f| f.is_visible(values)).filter_map(|field| {
        let value = values.text(field.key);
        let text = match &field.input {
            Input::Choice(options) => options.iter().find(|(key, _)| key == value)?.1.clone(),
            Input::Switch if value == "true" => return Some(field.label.to_owned()),
            Input::Switch => return None,
            Input::Number { unit, .. } => format!("{value} {unit}"),
            Input::File(_) if value.is_empty() => tr("asked when it runs", "hỏi khi chạy").to_owned(),
            Input::File(_) => super::file_name(std::path::Path::new(value)),
            Input::Grid => return None,
            _ if value.is_empty() => return None,
            _ => value.to_owned(),
        };
        Some(format!("{}: {}", field.label, text.trim_end()))
    });
    shown.collect::<Vec<_>>().join("  ·  ")
}

/// Lỗi khiến quy trình không lưu được.
pub fn validate(recipes: &[Recipe]) -> Result<(), String> {
    let mut names = std::collections::HashSet::new();
    for recipe in recipes {
        let name = recipe.title().trim();
        if name.is_empty() {
            return Err(tr("A recipe has no name.", "Có quy trình chưa đặt tên.").to_owned());
        }
        if !names.insert(name.to_lowercase()) {
            return Err(format!("{} {name}", tr("Two recipes are named", "Hai quy trình cùng tên")));
        }
        if recipe.steps.is_empty() || recipe.broken_step().is_some() {
            return Err(format!("{name}: {}", tr("add steps that can follow each other", "hãy chọn các bước nối tiếp nhau được")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipes_are_checked_and_summed_up() {
        let mut recipes = Recipe::samples();
        assert_eq!(validate(&recipes), Ok(()));
        recipes.push(Recipe { name: "VERTICAL video".into(), steps: recipes[0].steps.clone() });
        assert!(validate(&recipes).is_err());
        recipes[2].name = "x".into();
        assert_eq!(validate(&recipes), Ok(()));
        recipes[2].steps.push(Step::new("vertical", &[]));
        assert!(validate(&recipes).is_err());
        recipes[2].steps.clear();
        assert!(validate(&recipes).is_err());

        let fields = recipe::step_fields("crop-ratio").unwrap();
        assert_eq!(summary(&fields, &Values::defaults(&fields)), "Frame: 1:1  ·  How: Crop  ·  Part to keep (0 = left/top, 100 = right/bottom): 50 %  ·  Width in pixels (0 = keep): 0 px");
        let fields = recipe::step_fields("add-logo").unwrap();
        assert!(summary(&fields, &Values::defaults(&fields)).starts_with("Logo picture: asked when it runs"));
    }
}
