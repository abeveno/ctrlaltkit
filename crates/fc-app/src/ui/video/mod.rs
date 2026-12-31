//! Trình cắt video: cắt đầu đuôi, bỏ đoạn giữa, chú thích, phóng to, tiêu đề và xuất ra định dạng khác.

pub mod export;
pub mod player;
pub mod speaker;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::Context as _;
use eframe::egui::{self, Color32, Key, Sense, Stroke, StrokeKind, pos2, vec2};
use fc_capture::annotate::{Kind, Object, Style};
use fc_capture::config::Config;
use fc_capture::{icons, output, tr};
use fc_cut::Media;

use super::editor::canvas::{Canvas, Icons, Tool, kind_name};
use super::editor::{style_controls, picture_dialog};
use super::{ACCENT, FAILURE, fonts, primary_button, show_in_folder};
use crate::launch::launch;
use export::{Export, Format, Info, Note, Project, Title, Zoom};
use player::Player;

/// Bút dạ quang và tô sáng cần nhân màu với hình nền, ffmpeg không làm được bằng một lớp phủ.
const TOOLS: [Kind; 14] = [
    Kind::Arrow, Kind::Line, Kind::DoubleArrow, Kind::Rectangle, Kind::Rounded, Kind::Ellipse, Kind::Pencil, Kind::Polyline, Kind::Bracket, Kind::Text,
    Kind::Callout, Kind::Step, Kind::Blur, Kind::Pixelate,
];

pub fn run(path: PathBuf) -> ExitCode {
    let opened = Media::open(&path).and_then(|media| {
        let info = Info::of(&media).with_context(|| format!("{} {}", tr("This file has no video:", "File này không có hình:"), path.display()))?;
        Ok((media, info))
    });
    let (media, info) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            crate::print_error(&format!("{error:#}"));
            fc_capture::tools::toast(&format!("{error:#}"), 5000);
            return ExitCode::FAILURE;
        }
    };
    std::thread::spawn(fc_capture::annotate::preload_fonts);
    let title = format!("{} - Ctrl-Alt-Kit", super::file_name(&path));
    super::open_window(&title, [1180.0, 800.0], move |context| Box::new(Editor::new(context, media, info)))
}

struct Editor {
    project: Project,
    player: Player,
    canvas: Canvas,
    icons: Icons,
    /// Chú thích đang hiện trên khung vẽ, theo thứ tự.
    shown: Vec<usize>,
    time: f64,
    /// Điểm cuối của đoạn đang phát; `None` khi người dùng đã dừng.
    playing_until: Option<f64>,
    /// Đoạn đang chọn trên thanh thời gian.
    range: Option<(f64, f64)>,
    export: Option<Export>,
    done: Option<PathBuf>,
    error: Option<String>,
    config: Config,
    _fonts: fonts::Fonts,
}

fn clock(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let (minutes, rest) = (tenths / 600, tenths % 600);
    format!("{minutes:02}:{:02}.{}", rest / 10, rest % 10)
}

/// Đồng bộ các hình trên khung vẽ trở lại danh sách chú thích.
fn merge_notes(notes: &mut Vec<Note>, shown: &mut Vec<usize>, before: &[Object], objects: Vec<Object>, time: f64, end: f64) {
    if objects.len() < before.len() {
        let removed = (0..objects.len()).find(|i| objects[*i] != before[*i]).unwrap_or(objects.len());
        notes.remove(shown[removed]);
        let gone = shown.remove(removed);
        shown.iter_mut().filter(|i| **i > gone).for_each(|i| *i -= 1);
    }
    for (index, object) in objects.into_iter().enumerate() {
        match shown.get(index) {
            Some(note) => notes[*note].object = object,
            None => {
                notes.push(Note { object, from: time, to: (time + 3.0).min(end) });
                shown.push(notes.len() - 1);
            }
        }
    }
}

impl Editor {
    fn new(context: &egui::Context, media: Media, info: Info) -> Editor {
        let config = Config::load();
        Editor {
            project: Project::new(media.path.clone(), info),
            player: Player::new(media, info, context.clone()),
            canvas: Canvas::new(config.editor_style.clone(), config.marker_style.clone()),
            icons: Icons::default(),
            shown: Vec::new(),
            time: 0.0,
            playing_until: None,
            range: None,
            export: None,
            done: None,
            error: None,
            config,
            _fonts: fonts::Fonts::install(context),
        }
    }

    fn seek(&mut self, time: f64) {
        self.playing_until = None;
        self.time = time.clamp(0.0, self.project.info.duration);
        self.player.seek(self.time);
    }

    /// Phát tiếp từ chỗ đang đứng, nhảy qua các đoạn đã bỏ.
    fn play(&mut self) {
        let kept = self.project.kept();
        let next = kept.iter().find(|(_, b)| self.time < b - 0.05).or(kept.first());
        if let Some((a, b)) = next.copied() {
            let from = if self.time < b - 0.05 { self.time.max(a) } else { a };
            self.time = from;
            self.canvas.selected = None;
            self.playing_until = Some(b);
            self.player.play(from, b, self.project.volume.min(1.0), 1.0);
        }
    }

    fn toggle(&mut self) {
        if self.player.is_playing() { self.seek(self.time) } else { self.play() }
    }

    fn save_frame(&mut self) {
        let Some((_, frame)) = self.player.frame() else { return };
        let objects: Vec<Object> = self.shown.iter().map(|i| self.project.notes[*i].object.clone()).collect();
        let image = fc_capture::annotate::flatten(&frame, &objects);
        let title = self.project.path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let result = output::temporary_png(&image).and_then(|path| launch([Path::new("--edit-captured"), &path, Path::new("--title"), Path::new(&title)]));
        self.error = result.err().map(|e| format!("{e:#}"));
    }

    fn start_export(&mut self) {
        let extension = self.project.format.extension();
        let folder = self.project.path.parent().unwrap_or(Path::new("")).to_owned();
        let stem = self.project.path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let suggested = fc_model::paths::unique_path(&folder.join(format!("{stem} edited.{extension}")).to_string_lossy(), |p| Path::new(p).exists());
        let name = Path::new(&suggested).file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Some(path) = rfd::FileDialog::new().add_filter(extension.to_uppercase(), &[extension]).set_directory(&folder).set_file_name(name).save_file() else { return };
        self.seek(self.time);
        self.done = None;
        self.error = None;
        self.export = Some(Export::start(self.project.clone(), path));
    }

    fn timeline(&mut self, ui: &mut egui::Ui) {
        let duration = self.project.info.duration;
        ui.horizontal(|ui| {
            let playing = self.player.is_playing();
            let icon = if playing { icons::PAUSE } else { icons::PLAY };
            if self.icons.button(ui, icon, false, tr("Play or pause (Space)", "Phát hoặc dừng (Phím cách)")).clicked() {
                self.toggle();
            }
            ui.monospace(format!("{} / {}", clock(self.time), clock(duration)));
            ui.separator();
            if ui.button(tr("Start here", "Bắt đầu từ đây")).clicked() {
                self.project.start = self.time.min(self.project.end - 0.1).max(0.0);
            }
            if ui.button(tr("End here", "Kết thúc ở đây")).clicked() {
                self.project.end = self.time.max(self.project.start + 0.1).min(duration);
            }
            ui.separator();
            ui.add_enabled_ui(self.range.is_some(), |ui| {
                if ui.button(tr("Remove the selected part", "Bỏ đoạn đang chọn")).on_disabled_hover_text(tr("Drag on the lower strip to select a part", "Kéo trên dải bên dưới để chọn một đoạn")).clicked() {
                    self.project.cuts.extend(self.range.take());
                }
            });
            if !self.project.cuts.is_empty() && ui.button(tr("Restore the last cut", "Khôi phục đoạn vừa bỏ")).clicked() {
                self.project.cuts.pop();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(format!("{} {}", tr("Result:", "Kết quả:"), clock(self.project.length())));
            });
        });

        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click_and_drag());
        let x_of = |time: f64| rect.left() + (time / duration) as f32 * rect.width();
        let time_at = |x: f32| (((x - rect.left()) / rect.width()) as f64 * duration).clamp(0.0, duration);
        let painter = ui.painter_at(rect.expand2(vec2(2.0, 40.0)));
        painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
        for (a, b) in self.project.kept() {
            painter.rect_filled(egui::Rect::from_min_max(pos2(x_of(a), rect.top()), pos2(x_of(b), rect.bottom())), 3.0, ACCENT.gamma_multiply(0.55));
        }
        if let Some(pointer) = response.interact_pointer_pos() {
            self.seek(time_at(pointer.x));
        }

        // Dải dưới: chọn đoạn cần bỏ, và cho thấy thời gian của chú thích.
        let (strip, response) = ui.allocate_exact_size(vec2(width, 18.0), Sense::click_and_drag());
        painter.rect_filled(strip, 3.0, ui.visuals().faint_bg_color);
        for (from, to, color) in self.project.notes.iter().map(|n| (n.from, n.to, super::SUCCESS)).chain(self.project.zooms.iter().map(|z| (z.from, z.to, Color32::from_rgb(0xd9, 0x8a, 0x1f)))) {
            painter.rect_filled(egui::Rect::from_min_max(pos2(x_of(from), strip.top() + 5.0), pos2(x_of(to).max(x_of(from) + 2.0), strip.bottom() - 5.0)), 2.0, color.gamma_multiply(0.7));
        }
        if response.clicked() {
            self.range = None;
        }
        if response.dragged() {
            if let (Some(start), Some(now)) = (ui.input(|i| i.pointer.press_origin()), response.interact_pointer_pos()) {
                let (a, b) = (time_at(start.x), time_at(now.x));
                self.range = Some((a.min(b), a.max(b)));
            }
        }
        if let Some((a, b)) = self.range {
            let area = egui::Rect::from_min_max(pos2(x_of(a), rect.top()), pos2(x_of(b), strip.bottom()));
            painter.rect(area, 0.0, FAILURE.gamma_multiply(0.35), Stroke::new(1.0, FAILURE), StrokeKind::Inside);
        }
        let x = x_of(self.time);
        painter.line_segment([pos2(x, rect.top() - 3.0), pos2(x, strip.bottom() + 2.0)], Stroke::new(2.0, FAILURE));
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        let duration = self.project.info.duration;
        let span = |ui: &mut egui::Ui, from: &mut f64, to: &mut f64| {
            ui.add(egui::DragValue::new(from).range(0.0..=duration).speed(0.05).fixed_decimals(1).suffix(" s"));
            ui.label("→");
            ui.add(egui::DragValue::new(to).range(0.0..=duration).speed(0.05).fixed_decimals(1).suffix(" s"));
            *to = to.max(*from);
        };
        ui.strong(tr("Annotations", "Chú thích"));
        if self.project.notes.is_empty() {
            ui.weak(tr("Pick a drawing tool, then draw on the video.", "Chọn công cụ vẽ rồi vẽ lên video."));
        }
        let mut removed = None;
        let mut jump = None;
        for (index, note) in self.project.notes.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let name = kind_name(note.object.kind).split(" (").next().unwrap_or_default();
                if ui.link(name).clicked() {
                    jump = Some(note.from);
                }
                span(ui, &mut note.from, &mut note.to);
                if ui.small_button("×").clicked() {
                    removed = Some(index);
                }
            });
        }
        if let Some(index) = removed {
            self.project.notes.remove(index);
            self.shown.clear();
            self.canvas.reset();
        }
        if let Some(time) = jump {
            self.seek(time);
        }

        ui.separator();
        ui.strong(tr("Zoom", "Phóng to"));
        let area = self.canvas.area;
        if ui.add_enabled(area.is_some(), egui::Button::new(tr("Zoom into the selected area", "Phóng vào vùng đang chọn"))).on_disabled_hover_text(tr("Select an area on the video first", "Hãy chọn một vùng trên video trước")).clicked() {
            if let Some(area) = area {
                let (from, to) = self.range.unwrap_or((self.time, (self.time + 4.0).min(duration)));
                self.project.zooms.push(Zoom { area, from, to });
                self.canvas.area = None;
            }
        }
        let mut removed = None;
        for (index, zoom) in self.project.zooms.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{:.0} x {:.0}", zoom.area[2] - zoom.area[0], zoom.area[3] - zoom.area[1]));
                span(ui, &mut zoom.from, &mut zoom.to);
                if ui.small_button("×").clicked() {
                    removed = Some(index);
                }
            });
        }
        if let Some(index) = removed {
            self.project.zooms.remove(index);
        }

        ui.separator();
        let mut titled = self.project.title.is_some();
        if ui.checkbox(&mut titled, tr("Title page at the start", "Trang tiêu đề ở đầu")).changed() {
            self.project.title = titled.then(|| Title { text: String::new(), seconds: 3.0, color: [255; 4], background: [0x1f, 0x3a, 0x5f, 255] });
        }
        if let Some(title) = &mut self.project.title {
            ui.add(egui::TextEdit::multiline(&mut title.text).desired_rows(2).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                ui.color_edit_button_srgba_unmultiplied(&mut title.color);
                ui.color_edit_button_srgba_unmultiplied(&mut title.background);
                ui.add(egui::DragValue::new(&mut title.seconds).range(0.5..=30.0).speed(0.1).suffix(" s"));
            });
        }

        ui.separator();
        ui.strong(tr("Sound and speed", "Âm lượng và tốc độ"));
        ui.add_enabled(self.project.info.audio, egui::Slider::new(&mut self.project.volume, 0.0..=3.0).text(tr("Volume", "Âm lượng")));
        ui.add(egui::Slider::new(&mut self.project.speed, 0.25..=4.0).logarithmic(true).text(tr("Speed", "Tốc độ")));

        ui.separator();
        ui.strong(tr("Save as", "Lưu thành"));
        ui.horizontal_wrapped(|ui| {
            for format in Format::ALL {
                ui.selectable_value(&mut self.project.format, format, format.extension().to_uppercase());
            }
        });
        if self.project.format.has_video() {
            ui.horizontal(|ui| {
                for (value, name) in [(1, tr("Small", "Nhỏ")), (2, tr("Balanced", "Cân bằng")), (3, tr("High", "Cao"))] {
                    ui.radio_value(&mut self.project.quality, value, name);
                }
            });
            egui::ComboBox::from_label(tr("Width", "Bề ngang")).selected_text(width_name(self.project.max_width)).show_ui(ui, |ui| {
                for width in [0, 1920, 1280, 960, 640, 480] {
                    ui.selectable_value(&mut self.project.max_width, width, width_name(width));
                }
            });
        }
        ui.add_space(8.0);
        self.export_status(ui);
    }

    fn export_status(&mut self, ui: &mut egui::Ui) {
        if let Some(result) = self.export.as_mut().and_then(Export::finished) {
            let export = self.export.take();
            match result {
                Ok(()) => self.done = export.map(|e| e.output),
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
        if let Some(export) = &self.export {
            let progress = export.progress.load(Ordering::Relaxed) as f32 / 1000.0;
            ui.add(egui::ProgressBar::new(progress).show_percentage());
            if ui.button(tr("Cancel", "Huỷ")).clicked() {
                export.cancel.store(true, Ordering::Relaxed);
            }
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            return;
        }
        ui.horizontal(|ui| {
            if ui.add(primary_button(tr("Export...", "Xuất video...")).min_size(vec2(140.0, 32.0))).clicked() {
                self.start_export();
            }
        });
        if let Some(path) = &self.done {
            ui.label(format!("{} {}", tr("Saved:", "Đã lưu:"), super::file_name(path)));
            if ui.button(tr("Show in folder", "Mở thư mục")).clicked() {
                show_in_folder(path);
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error);
        }
    }

    fn tools(&mut self, ui: &mut egui::Ui, objects: &mut Vec<Object>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding = vec2(4.0, 4.0);
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            let mut tools = vec![(Tool::Select, icons::SELECT, tr("Select and move", "Chọn và di chuyển")), (Tool::Area, icons::AREA, tr("Select an area to zoom into", "Chọn vùng để phóng to"))];
            tools.extend(TOOLS.map(|k| (Tool::Draw(k), icons::kind(k), kind_name(k))));
            for (tool, icon, name) in tools {
                if self.icons.button(ui, icon, self.canvas.tool == tool, name).clicked() {
                    if self.player.is_playing() {
                        self.seek(self.time);
                    }
                    self.canvas.set_tool(tool, objects);
                }
            }
            if self.icons.button(ui, icons::kind(Kind::Image), false, tr("Insert a picture", "Chèn ảnh")).clicked() {
                if let Some(Ok(png)) = picture_dialog().pick_file().map(|p| output::open(&p).and_then(|i| Ok((i.dimensions(), output::png_bytes(&i)?)))) {
                    let ((w, h), png) = png;
                    let scale = (self.project.info.width as f32 * 0.5 / w as f32).min(1.0);
                    let mut object = Object::new(Kind::Image, [20.0, 20.0], Style::default());
                    object.b = [20.0 + w as f32 * scale, 20.0 + h as f32 * scale];
                    object.image = Some(png.into());
                    self.canvas.insert(object, objects);
                }
            }
            ui.separator();
            if ui.button(tr("Save this frame as a picture", "Lưu khung hình này thành ảnh")).clicked() {
                self.save_frame();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().slider_width = 90.0;
            let tool = self.canvas.tool;
            let (kind, style) = self.canvas.current_style(objects);
            if kind.is_some() {
                let before = style.clone();
                style_controls(ui, kind, tool, style);
                if *style != before {
                    if let Some(object) = self.canvas.selected.and_then(|i| objects.get_mut(i)) {
                        object.fit_text();
                        self.canvas.style = object.style.clone();
                    }
                }
            }
        });
    }
}

fn width_name(width: u32) -> String {
    if width == 0 { tr("Automatic", "Tự động").into() } else { format!("{width} px") }
}

impl eframe::App for Editor {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        let frame = self.player.frame();
        if self.player.is_playing() {
            if let Some((time, _)) = &frame {
                self.time = *time;
            }
        } else if self.playing_until.is_some() {
            // Vừa phát hết một đoạn: nhảy qua chỗ đã bỏ và phát tiếp nếu còn.
            let ended = self.playing_until.take().unwrap_or(0.0);
            if let Some((next, _)) = self.project.kept().into_iter().find(|(a, _)| *a >= ended) {
                self.time = next;
                self.play();
            }
        }
        if !context.wants_keyboard_input() {
            let (space, left, right, delete, shift) = context.input(|i| (i.key_pressed(Key::Space), i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight), i.key_pressed(Key::Delete), i.modifiers.shift));
            if space {
                self.toggle();
            }
            let step = if shift { 1.0 } else { 1.0 / self.project.info.fps };
            if left || right {
                self.seek(self.time + if right { step } else { -step });
            }
            if let Some(index) = self.canvas.selected.filter(|_| delete).and_then(|i| self.shown.get(i).copied()) {
                self.project.notes.remove(index);
                self.shown.clear();
                self.canvas.reset();
            }
        }

        // Chỉ đổi danh sách hình khi không vẽ dở, để số thứ tự hình không lệch giữa chừng.
        if !self.canvas.busy() {
            let time = self.time;
            let visible: Vec<usize> = (0..self.project.notes.len()).filter(|i| (self.project.notes[*i].from..=self.project.notes[*i].to).contains(&time)).collect();
            if visible != self.shown {
                self.shown = visible;
                self.canvas.selected = None;
            }
        }
        let before: Vec<Object> = self.shown.iter().map(|i| self.project.notes[*i].object.clone()).collect();
        let mut objects = before.clone();

        egui::TopBottomPanel::top("tools").show(context, |ui| {
            ui.add_space(4.0);
            self.tools(ui, &mut objects);
            ui.add_space(4.0);
        });
        egui::TopBottomPanel::bottom("timeline").show(context, |ui| {
            ui.add_space(6.0);
            self.timeline(ui);
            ui.add_space(8.0);
        });
        let mut notes_changed = false;
        let count = self.project.notes.len();
        egui::SidePanel::right("project").default_width(300.0).resizable(false).show(context, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.side_panel(ui));
            notes_changed = self.project.notes.len() != count;
        });
        let background = egui::Frame::new().fill(context.style().visuals.extreme_bg_color);
        egui::CentralPanel::default().frame(background).show(context, |ui| match &frame {
            Some((_, image)) => {
                self.canvas.show(ui, image, &mut objects);
            }
            None => {
                ui.centered_and_justified(|ui| ui.spinner());
            }
        });
        if !notes_changed {
            merge_notes(&mut self.project.notes, &mut self.shown, &before, objects, self.time, self.project.info.duration);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.player.stop();
        if let Some(export) = &self.export {
            export.cancel.store(true, Ordering::Relaxed);
        }
        let style = self.canvas.style.clone();
        if style != self.config.editor_style {
            Config::update(|c| c.editor_style = style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_and_deleting_keep_the_right_notes() {
        let object = |x: f32| {
            let mut object = Object::new(Kind::Line, [x, 0.0], Style::default());
            object.b = [x + 9.0, 9.0];
            object
        };
        let mut notes: Vec<Note> = [0.0, 10.0, 20.0].map(|x| Note { object: object(x), from: 0.0, to: 5.0 }).to_vec();
        // Chỉ chú thích 0 và 2 đang hiện; xoá chú thích đầu rồi vẽ thêm.
        let mut shown = vec![0, 2];
        merge_notes(&mut notes, &mut shown, &[object(0.0), object(20.0)], vec![object(20.0)], 1.0, 10.0);
        assert_eq!(notes.iter().map(|n| n.object.a[0]).collect::<Vec<_>>(), [10.0, 20.0]);
        assert_eq!(shown, [1]);
        merge_notes(&mut notes, &mut shown, &[object(20.0)], vec![object(21.0), object(30.0)], 8.0, 10.0);
        assert_eq!(notes.iter().map(|n| n.object.a[0]).collect::<Vec<_>>(), [10.0, 21.0, 30.0]);
        assert_eq!((notes[2].from, notes[2].to), (8.0, 10.0));
    }

    #[test]
    fn clocks() {
        assert_eq!(clock(0.0), "00:00.0");
        assert_eq!(clock(75.26), "01:15.3");
        assert_eq!(clock(59.97), "01:00.0");
    }
}
