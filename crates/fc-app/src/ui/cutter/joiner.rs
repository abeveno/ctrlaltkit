//! Cửa sổ ghép nhiều file thành một, không mã hoá lại.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use eframe::egui::{self, RichText, vec2};
use fc_capture::tr;
use fc_cut::export::Report;
use fc_cut::{Media, merge, time};
use fc_model::paths::extension_of;

use super::super::{ACCENT, FAILURE, SUCCESS, file_name, fonts, primary_button, show_in_folder};
use super::background::{Outcome, Task};
use super::preferences::Preferences;

pub fn run(files: Vec<PathBuf>) -> ExitCode {
    super::super::open_window(tr("Merge files - Ctrl-Alt-Kit", "Ghép file - Ctrl-Alt-Kit"), [720.0, 560.0], move |context| {
        let mut joiner = Joiner { files: Vec::new(), preferences: Preferences::load(), task: None, saved: None, error: None, fonts: fonts::Fonts::install(context) };
        joiner.add(files, context);
        Box::new(joiner)
    })
}

struct Joiner {
    files: Vec<Media>,
    preferences: Preferences,
    task: Option<Task>,
    saved: Option<PathBuf>,
    error: Option<String>,
    fonts: fonts::Fonts,
}

/// So tên có số như người đọc: `phần 2` đứng trước `phần 10`.
fn natural_key(name: &str) -> Vec<(u8, u64, String)> {
    let mut parts: Vec<(u8, u64, String)> = Vec::new();
    for c in name.to_lowercase().chars() {
        match (c.to_digit(10), parts.last_mut()) {
            (Some(digit), Some((0, number, _))) => *number = number.saturating_mul(10).saturating_add(digit as u64),
            (Some(digit), _) => parts.push((0, digit as u64, String::new())),
            (None, Some((1, _, text))) => text.push(c),
            (None, _) => parts.push((1, 0, c.to_string())),
        }
    }
    parts
}

impl Joiner {
    fn add(&mut self, files: Vec<PathBuf>, context: &egui::Context) {
        self.fonts.ensure(context, files.iter().map(|f| f.to_string_lossy().into_owned()));
        // Mỗi file phải chạy ffmpeg một lần để đọc thông tin, nên làm song song.
        let opened: Vec<_> = std::thread::scope(|scope| {
            let mut results = Vec::new();
            for group in files.chunks(8) {
                let threads: Vec<_> = group.iter().map(|path| scope.spawn(move || Media::open(path))).collect();
                results.extend(threads.into_iter().filter_map(|t| t.join().ok()));
            }
            results
        });
        let mut failed = Vec::new();
        for media in opened {
            match media {
                Ok(media) if media.duration > 0.0 => self.files.push(media),
                Ok(media) => failed.push(file_name(&media.path)),
                Err(error) => failed.push(format!("{error:#}")),
            }
        }
        if !failed.is_empty() {
            self.error = Some(failed.join("\n"));
        }
        self.saved = None;
    }

    fn start(&mut self, context: &egui::Context) {
        let Some(suggested) = merge::suggested_output(&self.files) else { return };
        let extension = extension_of(&suggested);
        let mut dialog = rfd::FileDialog::new().add_filter(extension.to_uppercase(), &[&extension]).add_filter("MKV", &["mkv"]).add_filter("MP4", &["mp4"]).set_file_name(file_name(&suggested));
        if let Some(folder) = suggested.parent() {
            dialog = dialog.set_directory(folder);
        }
        let Some(output) = dialog.save_file() else { return };
        let _ = self.preferences.save();
        let (files, options) = (self.files.clone(), self.preferences.merge_options());
        (self.saved, self.error) = (None, None);
        self.task = Some(Task::start(tr("Merging...", "Đang ghép..."), context, move |control| {
            merge::merge(&files, options, &output, control)?;
            Ok(Outcome::Files(Report { files: vec![output], notices: Vec::new() }))
        }));
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        let mut moved = None;
        let mut removed = None;
        for (index, media) in self.files.iter().enumerate() {
            let row = ui.horizontal(|ui| {
                let handle = ui.add(egui::Label::new(RichText::new("≡").color(ACCENT)).selectable(false).sense(egui::Sense::drag())).on_hover_cursor(egui::CursorIcon::Grab);
                handle.dnd_set_drag_payload(index);
                ui.label(format!("{}.", index + 1));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").clicked() {
                        removed = Some(index);
                    }
                    if ui.add_enabled(index + 1 < self.files.len(), egui::Button::new("↓").small()).clicked() {
                        moved = Some((index, index + 1));
                    }
                    if ui.add_enabled(index > 0, egui::Button::new("↑").small()).clicked() {
                        moved = Some((index, index - 1));
                    }
                    ui.monospace(time::clock(media.duration));
                    let video = media.video().map_or_else(String::new, |v| format!("{} {}×{}", v.codec, v.width, v.height));
                    let audio = media.audio().next().map_or_else(String::new, |a| a.codec.clone());
                    ui.weak(format!("{video} {audio}"));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(file_name(&media.path)).truncate()).on_hover_text(media.path.display().to_string());
                    });
                });
            });
            let response = ui.interact(row.response.rect, ui.id().with(("file", index)), egui::Sense::hover());
            if response.dnd_hover_payload::<usize>().is_some() {
                ui.painter().hline(response.rect.x_range(), response.rect.top(), egui::Stroke::new(2.0, ACCENT));
            }
            if let Some(from) = response.dnd_release_payload::<usize>() {
                moved = Some((*from, index));
            }
        }
        if let Some((from, to)) = moved.filter(|(a, b)| a != b) {
            let media = self.files.remove(from);
            self.files.insert(to, media);
        }
        if let Some(index) = removed {
            self.files.remove(index);
        }
    }
}

impl eframe::App for Joiner {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        let dropped: Vec<PathBuf> = context.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.as_deref().map(crate::launch::composed)).collect());
        if !dropped.is_empty() && self.task.is_none() {
            self.add(dropped, context);
        }
        if let Some(result) = self.task.as_mut().and_then(Task::finished) {
            self.task = None;
            match result {
                Ok(Outcome::Files(report)) => self.saved = report.files.into_iter().next(),
                Ok(_) => {}
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }

        egui::TopBottomPanel::top("title").show(context, |ui| {
            super::super::title_bar(ui, tr("Merge files", "Ghép file"), |ui| {
                if ui.button(tr("Add files...", "Thêm file...")).clicked() && self.task.is_none() {
                    if let Some(files) = super::media_dialog().pick_files() {
                        self.add(files, context);
                    }
                }
                if ui.add_enabled(self.files.len() > 1, egui::Button::new(tr("Sort by name", "Xếp theo tên"))).clicked() {
                    self.files.sort_by_cached_key(|f| natural_key(&file_name(&f.path)));
                }
            });
        });
        egui::TopBottomPanel::bottom("options").show(context, |ui| {
            ui.add_space(6.0);
            let notes = merge::differences(&self.files);
            if !notes.is_empty() {
                ui.colored_label(FAILURE, tr("These files differ, so the merged file may not play well. Convert them to the same settings first.", "Các file này khác nhau nên file ghép có thể phát lỗi. Nên chuyển đổi chúng về cùng thông số trước."));
                egui::ScrollArea::vertical().max_height(90.0).show(ui, |ui| {
                    for note in &notes {
                        ui.small(note);
                    }
                });
            }
            ui.checkbox(&mut self.preferences.merge_chapters, tr("Each file becomes a chapter", "Mỗi file thành một chương"));
            ui.checkbox(&mut self.preferences.merge_metadata, tr("Keep the tags of the first file", "Giữ thẻ của file đầu tiên"));
            if let Some(task) = &self.task {
                ui.add(egui::ProgressBar::new(task.control.progress()).show_percentage());
                if ui.button(tr("Cancel", "Huỷ")).clicked() {
                    task.control.cancel();
                }
                context.request_repaint_after(Duration::from_millis(100));
            } else {
                ui.horizontal(|ui| {
                    if ui.add_enabled(self.files.len() > 1, primary_button(tr("Merge...", "Ghép...")).min_size(vec2(120.0, 30.0))).clicked() {
                        self.start(context);
                    }
                    ui.label(format!("{} file  ·  {}", self.files.len(), time::clock(self.files.iter().map(|f| f.duration).sum())));
                });
            }
            if let Some(path) = &self.saved {
                ui.horizontal(|ui| {
                    ui.colored_label(SUCCESS, format!("{} {}", tr("Saved:", "Đã lưu:"), file_name(path)));
                    if ui.button(tr("Show in folder", "Mở thư mục")).clicked() {
                        show_in_folder(path);
                    }
                });
            }
            if let Some(error) = &self.error {
                ui.colored_label(FAILURE, error);
            }
            ui.add_space(6.0);
        });
        egui::CentralPanel::default().show(context, |ui| {
            if self.files.is_empty() {
                ui.centered_and_justified(|ui| ui.label(RichText::new(tr("Drop files here, in the order you want", "Kéo thả các file vào đây, theo thứ tự muốn ghép")).size(18.0)));
            } else {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| ui.add_enabled_ui(self.task.is_none(), |ui| self.list(ui)));
            }
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(task) = self.task.take() {
            task.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_sort_like_people_do() {
        let mut names = vec!["phần 10.mp4", "Phần 2.mp4", "phần 1.mp4", "a.mp4", "2.mp4"];
        names.sort_by_cached_key(|n| natural_key(n));
        assert_eq!(names, ["2.mp4", "a.mp4", "phần 1.mp4", "Phần 2.mp4", "phần 10.mp4"]);
    }
}
