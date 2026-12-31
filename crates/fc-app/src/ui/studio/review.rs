//! Duyệt lời thoại: nhân vật bên trái, từng câu bên phải.

use std::collections::HashMap;

use eframe::egui::{self, RichText, vec2};
use fc_capture::tr;
use fc_tools::Values;
use fc_tools::components::{self, State};
use fc_tools::dub::{self, Line, Person, Project, mix};
use fc_tools::narrate::voices::{Language, Voice};

use super::Studio;
use crate::ui::components::Download;
use crate::ui::tools::edit;
use crate::ui::{ACCENT, FAILURE};

const ROW: f32 = 90.0;
/// Hàng nút phía trên hai ô chữ.
const HEAD: f32 = 34.0;

#[derive(Default)]
pub struct View {
    only_long: bool,
    only_person: Option<usize>,
    /// Số câu có thể đọc không kịp, tính ở lần vẽ gần nhất.
    long: usize,
    /// Số giây thật của những câu đã nghe thử, theo lời và giọng.
    pub heard: HashMap<(String, String, bool), f64>,
}

/// Câu này đọc bằng giọng nào.
pub fn voicing(project: &Project, line: &Line) -> (String, String, bool) {
    let person = project.people.get(line.person);
    (line.translated.clone(), person.map_or_else(String::new, |p| p.voice.clone()), person.is_some_and(|p| p.own))
}

enum Act {
    Play(usize),
    Speak(usize),
    Translate(usize),
    Delete(usize),
    /// Gộp với câu ngay sau.
    Merge(usize),
    Stop,
}

pub fn summary(ui: &mut egui::Ui, project: &Project, view: &View) {
    let mut text = format!("{} {}", tr("Lines:", "Số câu:"), project.lines.len());
    if view.long > 0 {
        text += &format!(",  {} {}", tr("too long:", "quá dài:"), view.long);
    }
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.weak(text));
}

/// Màu riêng của từng người, để lướt mắt là biết ai nói.
fn color(person: usize) -> egui::Color32 {
    const COLORS: [(u8, u8, u8); 8] = [(0x2f, 0x7f, 0xd6), (0xd9, 0x77, 0x2b), (0x2e, 0x9e, 0x5b), (0xb0, 0x4c, 0xc2), (0xc9, 0x3f, 0x5f), (0x2a, 0x9d, 0xa8), (0x9a, 0x7a, 0x1f), (0x6b, 0x6f, 0xd8)];
    let (r, g, b) = COLORS[person % COLORS.len()];
    egui::Color32::from_rgb(r, g, b)
}

fn clock(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let (hours, minutes, seconds) = (tenths / 36_000, tenths / 600 % 60, tenths as f64 % 600.0 / 10.0);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:04.1}") } else { format!("{minutes}:{seconds:04.1}") }
}

/// Người mới lấy giọng chưa ai dùng, nếu còn.
fn add_person(project: &mut Project, language: Option<&'static Language>) {
    let number = (project.people.len() + 1..).find(|n| project.people.iter().all(|p| !p.name.ends_with(&format!(" {n}")))).unwrap_or(0);
    let free = |v: &&Voice| project.people.iter().all(|p| p.voice != v.id);
    let voice = language.and_then(|l| l.voices.iter().filter(|v| v.is_talk()).find(free).or(l.voices.first()));
    let person = Person { name: format!("{} {number}", tr("Person", "Người")), woman: voice.is_some_and(|v| v.woman), voice: voice.map_or_else(String::new, |v| v.id.to_owned()), ..Person::default() };
    project.people.push(person);
}

/// Máy đôi khi tách một người thành hai: chuyển hết câu của `from` sang `into` rồi bỏ `from`.
fn join_people(project: &mut Project, from: usize, into: usize) {
    project.people.remove(from);
    for line in &mut project.lines {
        let person = if line.person == from { into } else { line.person };
        line.person = person - usize::from(person > from);
    }
}

/// Những câu mà đọc nhanh hết mức tự nhiên vẫn không kịp.
fn too_long(project: &Project, heard: &HashMap<(String, String, bool), f64>) -> Vec<bool> {
    let lengths: Vec<Option<f64>> = project.lines.iter().map(|l| (!l.translated.trim().is_empty()).then(|| heard.get(&voicing(project, l)).copied().unwrap_or_else(|| project.estimate(l)))).collect();
    mix::plan(&project.lines, &lengths, project.duration.max(1.0)).iter().map(|p| p.is_some_and(|p| p.speed >= mix::NATURAL - 0.001)).collect()
}

impl Studio {
    pub fn show_review(&mut self, context: &egui::Context) {
        let dubbing = self.tool.id == "dub";
        let long = if dubbing { too_long(&self.project, &self.view.heard) } else { vec![false; self.project.lines.len()] };
        self.view.long = long.iter().filter(|l| **l).count();
        let mut act = None;
        egui::SidePanel::left("people").exact_width(330.0).resizable(false).show(context, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.add_space(4.0);
                self.show_people(ui, dubbing, &mut act);
                self.show_notes(ui);
                self.show_options(ui);
            });
        });
        egui::CentralPanel::default().show(context, |ui| self.show_lines(ui, dubbing, &long, &mut act));
        match act {
            Some(Act::Play(index)) => self.play(context, index),
            Some(Act::Speak(index)) => self.speak(context, index),
            Some(Act::Translate(index)) => self.translate(context, vec![index]),
            Some(Act::Delete(index)) => drop(self.project.lines.remove(index)),
            Some(Act::Merge(index)) => {
                let next = self.project.lines.remove(index + 1);
                let line = &mut self.project.lines[index];
                line.end = line.end.max(next.end);
                for (text, more) in [(&mut line.text, next.text), (&mut line.translated, next.translated)] {
                    *text = format!("{} {}", text.trim(), more.trim()).trim().to_owned();
                }
                line.alone = line.alone.min(next.alone);
            }
            Some(Act::Stop) => self.clip = None,
            None => {}
        }
    }

    fn show_people(&mut self, ui: &mut egui::Ui, dubbing: bool, act: &mut Option<Act>) {
        let voices = self.project.voices().filter(|_| dubbing);
        let copying = dubbing && self.project.can_copy_voices();
        let has_timbre = components::find("timbre").is_some_and(|c| components::state(c) == State::Ready);
        ui.label(RichText::new(tr("Who is speaking", "Nhân vật")).strong());
        let mut wants_timbre = false;
        let mut join = None;
        let vietnamese = self.project.target == "vi";
        let names: Vec<String> = self.project.people.iter().map(|p| p.name.clone()).collect();
        for index in 0..self.project.people.len() {
            let heard = copying && self.project.is_heard_enough(index);
            let sample = self.sample_of(index);
            let count = self.project.lines.iter().filter(|l| l.person == index).count();
            let busy = self.speaking.is_some() || self.translating.is_some();
            let person = &mut self.project.people[index];
            ui.push_id(index, |ui| {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (dot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 5.0, color(index));
                        ui.add(egui::TextEdit::singleline(&mut person.name).desired_width(140.0));
                        ui.weak(format!("{count} {}", tr("lines", "câu")));
                        if names.len() > 1 {
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.menu_button("...", |ui| {
                                    ui.weak(tr("Same person as", "Cùng một người với"));
                                    for (other, name) in names.iter().enumerate().filter(|(other, _)| *other != index) {
                                        if ui.button(name).clicked() {
                                            join = Some((index, other));
                                            ui.close_menu();
                                        }
                                    }
                                });
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        let before = person.woman;
                        ui.radio_value(&mut person.woman, true, tr("Woman", "Nữ"));
                        ui.radio_value(&mut person.woman, false, tr("Man", "Nam"));
                        // Đổi giới thì đổi sang giọng đầu tiên hợp với nó.
                        if let Some(language) = voices.filter(|_| before != person.woman) {
                            if let Some(voice) = language.voices.iter().find(|v| v.woman == person.woman && v.is_talk()).or(language.voices.iter().find(|v| v.woman == person.woman)) {
                                person.voice = voice.id.to_owned();
                            }
                        }
                    });
                    if let Some(language) = voices {
                        ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled(!busy && sample.is_some(), egui::Button::new(tr("Try", "Nghe thử"))).clicked() {
                                *act = sample.map(Act::Speak);
                            }
                            let current = language.voices.iter().find(|v| v.id == person.voice).unwrap_or(&language.voices[0]);
                            ui.add_enabled_ui(!(person.own && heard), |ui| {
                                egui::ComboBox::from_id_salt("voice").width(ui.available_width()).height(360.0).selected_text(current.label()).truncate().show_ui(ui, |ui| {
                                    for voice in language.voices {
                                        ui.selectable_value(&mut person.voice, voice.id.to_owned(), voice.label());
                                    }
                                });
                            });
                        });
                    }
                    if copying {
                        let hint = if heard { tr("Only use this when that person has given permission.", "Chỉ dùng khi người đó đã cho phép.") } else { tr("This person says too little for that.", "Người này nói quá ít nên không bắt chước được.") };
                        let mut own = person.own && heard;
                        if ui.add_enabled(heard, egui::Checkbox::new(&mut own, tr("Sound like the original speaker", "Giọng giống người nói gốc"))).on_hover_text(hint).on_disabled_hover_text(hint).changed() {
                            if own && !has_timbre {
                                wants_timbre = true;
                            } else {
                                person.own = own;
                            }
                        }
                        if own {
                            ui.weak(hint);
                        }
                    }
                    // Chỉ tiếng Việt cần, và chỉ tiếng Việt làm được chắc chắn.
                    if vietnamese {
                        ui.horizontal(|ui| {
                            ui.weak(tr("Says \"I\" as", "Tự xưng"));
                            ui.add(egui::TextEdit::singleline(&mut person.me).desired_width(60.0));
                            ui.weak(tr("\"you\" as", "gọi người kia"));
                            ui.add(egui::TextEdit::singleline(&mut person.you).desired_width(60.0));
                        });
                    }
                });
            });
        }
        // File phụ đề không cho biết ai nói, và đôi khi máy gộp hai người làm một.
        if ui.button(tr("Add a person", "Thêm nhân vật")).clicked() {
            add_person(&mut self.project, voices);
        }
        if let Some((from, into)) = join {
            join_people(&mut self.project, from, into);
            self.view.only_person = None;
        }
        if wants_timbre && self.download.is_none() {
            self.download = components::find("timbre").map(|c| Download::new(vec![c]));
        }
        let mut close = false;
        if let Some(download) = &mut self.download {
            download.show(ui, tr("This needs", "Việc này cần"));
            ui.horizontal(|ui| {
                if download.is_running() {
                    download.cancel_button(ui);
                } else {
                    if ui.button(tr("Download", "Tải về")).clicked() {
                        download.start(ui.ctx());
                    }
                    close = ui.button(tr("Not now", "Để sau")).clicked();
                }
            });
        }
        if close {
            self.download = None;
        }
        ui.add_space(8.0);
    }

    /// Câu hợp để nghe thử giọng của người này: đủ dài nhưng không quá dài.
    fn sample_of(&self, person: usize) -> Option<usize> {
        let own = self.project.lines.iter().enumerate().filter(|(_, l)| l.person == person && !l.translated.trim().is_empty());
        own.min_by_key(|(_, l)| l.translated.chars().count().abs_diff(60)).map(|(i, _)| i)
    }

    fn show_notes(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("Notes for the translator", "Dặn người dịch")).strong());
        ui.add(egui::TextEdit::multiline(&mut self.project.notes).desired_rows(3).desired_width(f32::INFINITY).hint_text(tr("Who is who, names to keep...", "Ai là ai, tên riêng cần giữ...")));
        ui.weak(tr(
            "After changing names or how people address each other, press Translate again. Lines you edited yourself are kept.",
            "Đổi tên hay cách xưng hô xong thì bấm Dịch lại. Câu nào bạn đã tự sửa thì được giữ nguyên.",
        ));
        ui.add_space(8.0);
    }

    /// Những lựa chọn chỉ ảnh hưởng tới lúc xuất nên đổi ở đây được.
    fn show_options(&mut self, ui: &mut egui::Ui) {
        let mut values = Values(std::mem::take(&mut self.project.values));
        // Lúc này "source" luôn có, nên ô nào không dùng tới vẫn tự ẩn.
        for field in self.fields.iter().filter(|f| ["format", "line", "both", "burn", "subtitles"].contains(&f.key) && f.is_visible(&values)).cloned().collect::<Vec<_>>() {
            let value = values.0.entry(field.key.to_owned()).or_insert_with(|| field.default.clone());
            ui.push_id(field.key, |ui| edit(ui, &field, value));
            ui.add_space(6.0);
        }
        self.project.values = values.0;
    }

    fn show_lines(&mut self, ui: &mut egui::Ui, dubbing: bool, long: &[bool], act: &mut Option<Act>) {
        let several = self.project.people.len() > 1;
        ui.horizontal(|ui| {
            if several {
                let name = |p: Option<usize>| p.and_then(|p| self.project.people.get(p)).map_or_else(|| tr("Everyone", "Mọi người").to_owned(), |p| p.name.clone());
                egui::ComboBox::from_id_salt("filter").selected_text(name(self.view.only_person)).show_ui(ui, |ui| {
                    for person in std::iter::once(None).chain((0..self.project.people.len()).map(Some)) {
                        ui.selectable_value(&mut self.view.only_person, person, name(person));
                    }
                });
            }
            if dubbing {
                ui.checkbox(&mut self.view.only_long, tr("Only lines that are too long", "Chỉ hiện câu quá dài"))
                    .on_hover_text(tr("These would have to be read very fast. Use fewer words.", "Các câu này phải đọc rất nhanh mới kịp. Hãy viết ngắn lại."));
            }
            if self.clip.as_ref().is_some_and(|c| c.is_playing()) && ui.button(tr("Stop", "Dừng")).clicked() {
                *act = Some(Act::Stop);
            }
        });
        let shown: Vec<usize> = (0..self.project.lines.len()).filter(|i| (!self.view.only_long || long[*i]) && self.view.only_person.is_none_or(|p| self.project.lines[*i].person == p)).collect();
        if shown.is_empty() {
            ui.add_space(20.0);
            ui.weak(tr("(nothing here)", "(không có câu nào)"));
        }
        let has_sound = !dub::is_subtitles(&self.file);
        let (translating, speaking) = (self.translating.is_some(), self.speaking.as_ref().map(|s| s.0));
        let names: Vec<String> = self.project.people.iter().map(|p| p.name.clone()).collect();
        let count = self.project.lines.len();
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW, shown.len(), |ui, rows| {
            for index in shown[rows].iter().copied() {
                let line = &mut self.project.lines[index];
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), egui::Sense::hover());
                let head = egui::Rect::from_min_size(rect.min, vec2(rect.width(), HEAD));
                let mut row = ui.new_child(egui::UiBuilder::new().max_rect(head).id_salt(("line", index)).layout(egui::Layout::left_to_right(egui::Align::Center)));
                let ui = &mut row;
                ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], ui.visuals().widgets.noninteractive.bg_stroke);
                {
                    if has_sound && ui.button("▶").on_hover_text(tr("Play the original", "Nghe câu gốc")).clicked() {
                        *act = Some(Act::Play(index));
                    }
                    ui.monospace(clock(line.start));
                    if several {
                        let current = names.get(line.person).map_or("", String::as_str);
                        egui::ComboBox::from_id_salt("person").width(120.0).selected_text(RichText::new(current).color(color(line.person))).show_ui(ui, |ui| {
                            for (person, name) in names.iter().enumerate() {
                                ui.selectable_value(&mut line.person, person, name);
                            }
                        });
                    }
                    if dubbing {
                        if speaking == Some(index) {
                            ui.spinner();
                        } else if ui.add_enabled(speaking.is_none() && !line.translated.trim().is_empty(), egui::Button::new(tr("Listen", "Nghe bản dịch"))).clicked() {
                            *act = Some(Act::Speak(index));
                        }
                    }
                    ui.add_enabled_ui(!translating && speaking.is_none(), |ui| {
                        ui.menu_button("...", |ui| {
                            let mut item = |ui: &mut egui::Ui, text: &str, action: Act| {
                                if ui.button(text).clicked() {
                                    *act = Some(action);
                                    ui.close_menu();
                                }
                            };
                            item(ui, tr("Translate this line again", "Dịch lại câu này"), Act::Translate(index));
                            if index + 1 < count {
                                item(ui, tr("Join with the next line", "Gộp với câu sau"), Act::Merge(index));
                            }
                            item(ui, tr("Delete this line", "Xoá câu này"), Act::Delete(index));
                        });
                    });
                    if long[index] {
                        ui.colored_label(FAILURE, tr("Too long", "Quá dài")).on_hover_text(tr("This would have to be read very fast. Use fewer words.", "Câu này phải đọc rất nhanh mới kịp. Hãy viết ngắn lại."));
                    } else if line.edited {
                        ui.colored_label(ACCENT, tr("Edited", "Đã sửa"));
                    }
                }
                let size = vec2((rect.width() - 8.0) / 2.0, ROW - HEAD - 6.0);
                let left = egui::Rect::from_min_size(rect.min + vec2(0.0, HEAD), size);
                text_box(ui, "text", &mut line.text, left);
                if text_box(ui, "translated", &mut line.translated, left.translate(vec2(size.x + 8.0, 0.0))) {
                    line.edited = true;
                }
            }
        });
    }
}

/// Ô chữ nằm đúng khung này, câu dài thì cuộn bên trong.
fn text_box(ui: &mut egui::Ui, id: &str, text: &mut String, place: egui::Rect) -> bool {
    let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(place).id_salt(id).layout(egui::Layout::top_down(egui::Align::Min)));
    let edit = |ui: &mut egui::Ui| ui.add(egui::TextEdit::multiline(text).id_salt(id).desired_rows(2).desired_width(f32::INFINITY)).changed();
    egui::ScrollArea::vertical().id_salt(id).max_height(place.height()).show(&mut inside, edit).inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_person_gets_a_new_voice() {
        let language = Language::find("vi");
        let mut project = Project { people: vec![Person { name: "Người 1".into(), ..Person::default() }], ..Project::default() };
        for _ in 0..3 {
            add_person(&mut project, language);
        }
        assert!(project.people[3].name.ends_with(" 4") && !project.people[3].voice.is_empty());
        assert!(project.people[1].voice != project.people[2].voice && project.people[2].voice != project.people[3].voice);
        add_person(&mut project, None);
        assert!(project.people[4].voice.is_empty());
    }

    #[test]
    fn two_people_become_one() {
        let person = |name: &str| dub::Person { name: name.into(), ..Default::default() };
        let line = |person| Line { person, ..Line::default() };
        let project = Project { people: ["a", "b", "c"].map(person).into(), lines: [0, 1, 2, 1].map(line).into(), ..Project::default() };
        for (from, into, names, lines) in [(1, 2, ["a", "c"], [0, 1, 1, 1]), (2, 0, ["a", "b"], [0, 1, 0, 1]), (0, 1, ["b", "c"], [0, 0, 1, 0])] {
            let mut joined = project.clone();
            join_people(&mut joined, from, into);
            assert_eq!(joined.people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), names);
            assert_eq!(joined.lines.iter().map(|l| l.person).collect::<Vec<_>>(), lines);
        }
    }

    #[test]
    fn long_lines_are_marked() {
        assert_eq!((clock(3.21), clock(3725.0)), ("0:03.2".into(), "1:02:05.0".into()));
        let line = |start: f64, text: &str| Line { start, end: start + 1.5, translated: text.into(), ..Line::default() };
        let project = Project { target: "vi".into(), duration: 10.0, lines: vec![line(0.0, "Chào em."), line(1.6, "Câu này có quá nhiều chữ để đọc cho kịp trong một giây rưỡi, dù có lấn sang cả khoảng nghỉ ngay phía sau câu này đi nữa."), line(3.2, "")], ..Project::default() };
        assert_eq!(too_long(&project, &HashMap::new()), [false, true, false]);
        // Nghe thử rồi thì tin số đo thật.
        let heard = HashMap::from([(voicing(&project, &project.lines[1]), 1.4)]);
        assert_eq!(too_long(&project, &heard), [false; 3]);
    }
}
