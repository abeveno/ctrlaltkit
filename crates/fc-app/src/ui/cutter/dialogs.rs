//! Các hộp thoại của cửa sổ cắt.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2};
use fc_capture::{output, tr};
use fc_cut::detect::{self, Detector};
use fc_cut::export::{self, CutMode, OutputMode, can_cut_smart};
use fc_cut::images::{self, Pick};
use fc_cut::segments::{self, Random};
use fc_cut::template::{self, Values};
use fc_cut::tracks::CONTAINERS;
use fc_cut::{Segment, keyframes, merge, time};
use fc_model::paths::unique_path;

use super::super::{FAILURE, file_name, primary_button};
use super::background::Outcome;
use super::document::project_path;
use super::Cutter;

pub struct Divide {
    by_count: bool,
    length: f64,
    count: usize,
    inside: bool,
}

impl Default for Divide {
    fn default() -> Self {
        Divide { by_count: false, length: 60.0, count: 5, inside: false }
    }
}

pub struct RandomParts {
    length: (f64, f64),
    gap: (f64, f64),
}

impl Default for RandomParts {
    fn default() -> Self {
        RandomParts { length: (3.0, 8.0), gap: (5.0, 20.0) }
    }
}

pub struct Detect {
    detector: Detector,
    inside: bool,
    /// Lấy phần còn lại: đoạn có hình, có tiếng, thay vì chỗ đen, chỗ lặng.
    rest: bool,
}

impl Detect {
    pub fn new(kind: usize) -> Detect {
        let detector = match kind {
            0 => Detector::Black { shortest: 0.5, level: 0.1 },
            1 => Detector::Silence { shortest: 1.0, level: -50.0 },
            _ => Detector::Scene { level: 0.3 },
        };
        Detect { detector, inside: false, rest: true }
    }
}

pub struct Frames {
    pick: Pick,
    inside: bool,
}

impl Default for Frames {
    fn default() -> Self {
        Frames { pick: Pick::EverySeconds(5.0), inside: false }
    }
}

#[derive(Default)]
pub struct Filter {
    name: String,
    shortest: f64,
    /// 0 là không giới hạn.
    longest: f64,
}

pub enum Dialog {
    Export,
    Divide(Divide),
    Random(RandomParts),
    Detect(Detect),
    Frames(Frames),
    Shift { start: f64, end: f64 },
    Filter(Filter),
    GoTo(String),
    Download(String),
    Recycle { project: bool },
    /// Đóng cửa sổ khi các đoạn chưa được lưu.
    Leave,
    Shortcuts,
    Log,
}

/// Người dùng đã bấm gì trong hộp thoại.
#[derive(Clone, Copy, PartialEq)]
enum Press {
    Nothing,
    Cancel,
    Accept,
}

fn buttons(ui: &mut egui::Ui, accept: &str, enabled: bool) -> Press {
    ui.add_space(8.0);
    let mut press = Press::Nothing;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.add_enabled(enabled, primary_button(accept)).clicked() {
            press = Press::Accept;
        }
        if ui.button(tr("Close", "Đóng")).clicked() {
            press = Press::Cancel;
        }
    });
    press
}

fn seconds(ui: &mut egui::Ui, value: &mut f64, range: std::ops::RangeInclusive<f64>) {
    ui.add(egui::DragValue::new(value).range(range).speed(0.05).max_decimals(3).suffix(" s"));
}

fn labeled(ui: &mut egui::Ui, text: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let size = vec2(215.0, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(size);
            ui.label(text);
        });
        add(ui);
    });
}

/// Tên người dùng đọc được của các phím; cùng phím với LosslessCut.
fn shortcuts() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Space, K", tr("Play or pause", "Phát hoặc dừng")),
        ("J / L", tr("Slower / faster (with Shift: more)", "Chậm hơn / nhanh hơn (kèm Shift: đổi nhiều hơn)")),
        ("P / Shift+P", tr("Repeat the segment / play what will be exported", "Phát lặp đoạn này / phát các đoạn sẽ xuất")),
        ("← / →", tr("Back / forward 1 second", "Lùi / tiến 1 giây")),
        (", / .", tr("Previous / next frame", "Khung hình trước / sau")),
        ("Alt+← / Alt+→", tr("Previous / next keyframe", "Keyframe trước / sau")),
        ("Ctrl+← / Ctrl+→", tr("Back / forward 1% of the file", "Lùi / tiến 1% thời lượng")),
        ("Shift+← / Shift+→", tr("Start / end of the segment", "Đầu / cuối đoạn đang chọn")),
        ("Home / End", tr("Start / end of the file", "Đầu / cuối file")),
        ("G", tr("Go to a time", "Tới một giờ khác")),
        ("I / O", tr("Start / end the segment here", "Bắt đầu / kết thúc đoạn ở đây")),
        ("+", tr("New segment from here", "Thêm đoạn từ đây")),
        ("B", tr("Split here", "Tách đoạn ở đây")),
        ("Backspace, Delete", tr("Remove the segment", "Bỏ đoạn đang chọn")),
        ("Enter", tr("Name the segment", "Đặt nhãn cho đoạn")),
        ("↑ / ↓", tr("Previous / next segment", "Đoạn trước / sau")),
        ("Page Up / Page Down", tr("First / last segment", "Đoạn đầu / cuối")),
        ("Ctrl+Z / Ctrl+Shift+Z", tr("Undo / redo", "Hoàn tác / làm lại")),
        ("Z", tr("Zoom the timeline in or out", "Phóng to / thu nhỏ thanh thời gian")),
        ("Ctrl+↑ / Ctrl+↓", tr("Zoom step by step (or Ctrl + wheel)", "Phóng từng nấc (hoặc Ctrl + lăn chuột)")),
        ("Shift+↑ / Shift+↓", tr("Previous / next file in the list", "File trước / sau trong danh sách")),
        ("C / Shift+C", tr("Save / copy this frame", "Lưu / chép khung hình này")),
        ("R", tr("Rotate 90°", "Xoay 90°")),
        ("T", tr("Show the tracks", "Hiện danh sách track")),
        ("M", tr("Mute", "Tắt tiếng")),
        ("E", tr("Export", "Xuất")),
        ("D", tr("Move the original to the Recycle Bin", "Bỏ file gốc vào Thùng rác")),
        ("F", tr("Full screen", "Toàn màn hình")),
        ("Ctrl+O", tr("Open", "Mở file")),
    ]
}

impl Cutter {
    pub(super) fn show_dialog(&mut self, context: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let wide = matches!(dialog, Dialog::Export | Dialog::Log | Dialog::Shortcuts);
        let answer = egui::Modal::new("dialog".into()).show(context, |ui| {
            ui.set_width(if wide { 620.0 } else { 440.0 });
            self.dialog_body(ui, &mut dialog)
        });
        let mut press = answer.inner;
        // Escape trong ô chữ chỉ thoát khỏi ô đó.
        if press == Press::Nothing && answer.should_close() {
            press = Press::Cancel;
        }
        match press {
            Press::Nothing => self.dialog = Some(dialog),
            Press::Cancel => {
                if matches!(dialog, Dialog::Export) {
                    self.save_preferences();
                }
            }
            Press::Accept => self.accept(context, dialog),
        }
    }

    /// Khoảng thời gian của đoạn đang chọn nếu `inside`, không thì cả file.
    fn scope(&self, inside: bool) -> (f64, f64) {
        let Some(opened) = &self.opened else { return (0.0, 0.0) };
        let whole = (0.0, opened.document.duration());
        if inside { opened.document.segment().and_then(Segment::range).unwrap_or(whole) } else { whole }
    }

    fn scope_choice(&self, ui: &mut egui::Ui, inside: &mut bool) {
        let possible = self.opened.as_ref().is_some_and(|o| o.document.segment().and_then(Segment::range).is_some());
        *inside &= possible;
        ui.add_enabled(possible, egui::Checkbox::new(inside, tr("Only inside the current segment", "Chỉ trong đoạn đang chọn")));
    }

    fn dialog_body(&mut self, ui: &mut egui::Ui, dialog: &mut Dialog) -> Press {
        match dialog {
            Dialog::Export => self.export_dialog(ui),
            Dialog::Divide(options) => {
                ui.heading(tr("Equal parts", "Chia thành các phần bằng nhau"));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut options.by_count, false, tr("Each part lasts", "Mỗi phần dài"));
                    ui.add_enabled_ui(!options.by_count, |ui| seconds(ui, &mut options.length, 0.1..=86400.0));
                });
                ui.horizontal(|ui| {
                    ui.radio_value(&mut options.by_count, true, tr("Number of parts", "Số phần"));
                    ui.add_enabled(options.by_count, egui::DragValue::new(&mut options.count).range(1..=5000));
                });
                self.scope_choice(ui, &mut options.inside);
                buttons(ui, tr("Divide", "Chia"), true)
            }
            Dialog::Random(options) => {
                ui.heading(tr("Random parts", "Các phần ngẫu nhiên"));
                for (name, (low, high)) in [(tr("Length", "Độ dài"), &mut options.length), (tr("Distance", "Khoảng cách"), &mut options.gap)] {
                    labeled(ui, name, |ui| {
                        seconds(ui, low, 0.1..=3600.0);
                        ui.label("–");
                        seconds(ui, high, 0.1..=3600.0);
                        *high = high.max(*low);
                    });
                }
                buttons(ui, tr("Make", "Tạo"), true)
            }
            Dialog::Detect(options) => self.detect_dialog(ui, options),
            Dialog::Frames(options) => self.frames_dialog(ui, options),
            Dialog::Shift { start, end } => {
                ui.heading(tr("Shift the times of the selected segments", "Dời giờ của các đoạn đang chọn"));
                labeled(ui, tr("Start", "Điểm đầu"), |ui| seconds(ui, start, -86400.0..=86400.0));
                labeled(ui, tr("End", "Điểm cuối"), |ui| seconds(ui, end, -86400.0..=86400.0));
                ui.weak(tr("Negative numbers move to the left.", "Số âm là dời về trước."));
                buttons(ui, tr("Shift", "Dời"), *start != 0.0 || *end != 0.0)
            }
            Dialog::Filter(options) => {
                ui.heading(tr("Select segments", "Chọn đoạn"));
                labeled(ui, tr("The label contains", "Nhãn có chứa"), |ui| {
                    ui.add(egui::TextEdit::singleline(&mut options.name).desired_width(190.0));
                });
                labeled(ui, tr("At least", "Dài ít nhất"), |ui| seconds(ui, &mut options.shortest, 0.0..=86400.0));
                labeled(ui, tr("At most (0: any)", "Dài nhiều nhất (0: tuỳ ý)"), |ui| seconds(ui, &mut options.longest, 0.0..=86400.0));
                buttons(ui, tr("Select", "Chọn"), true)
            }
            Dialog::GoTo(text) => {
                ui.heading(tr("Go to a time", "Tới giờ"));
                let field = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY).hint_text("1:02:03.5"));
                if !field.has_focus() && !field.lost_focus() {
                    field.request_focus();
                }
                let valid = time::parse(text).is_some();
                let press = buttons(ui, tr("Go", "Tới"), valid);
                if valid && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { Press::Accept } else { press }
            }
            Dialog::Download(address) => {
                ui.heading(tr("Open a stream from the web", "Mở luồng phát từ mạng"));
                ui.label(tr("Address of a video or HLS playlist (.m3u8). It is saved without re-encoding, then opened.", "Địa chỉ video hoặc danh sách HLS (.m3u8). Luồng được lưu nguyên chất lượng rồi mở ra."));
                ui.add(egui::TextEdit::singleline(address).desired_width(f32::INFINITY).hint_text("https://"));
                ui.weak(tr("Only save what you are allowed to.", "Chỉ lưu nội dung bạn được phép lưu."));
                buttons(ui, tr("Save as...", "Lưu thành..."), merge::is_web_address(address))
            }
            Dialog::Recycle { project } => {
                ui.heading(tr("Move the original to the Recycle Bin?", "Bỏ file gốc vào Thùng rác?"));
                let path = self.opened.as_ref().map(|o| o.document.media().path.clone()).unwrap_or_default();
                ui.add(egui::Label::new(path.display().to_string()).wrap());
                if project_path(&path).is_file() {
                    ui.checkbox(project, format!("{} {}", tr("Also", "Cả"), file_name(&project_path(&path))));
                } else {
                    *project = false;
                }
                buttons(ui, tr("Move to the Recycle Bin", "Bỏ vào Thùng rác"), self.opened.is_some())
            }
            Dialog::Leave => {
                ui.heading(tr("Save the changes?", "Lưu chỗ đã sửa?"));
                ui.label(tr("The segments are not saved beside the video. Closing now loses them.", "Các đoạn cắt chưa được lưu cạnh video. Đóng lúc này sẽ mất chúng."));
                ui.add_space(8.0);
                let mut press = Press::Nothing;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(primary_button(tr("Save as...", "Lưu thành..."))).clicked() {
                        self.export_list(fc_cut::formats::Format::Llc);
                        press = if self.would_lose() { Press::Cancel } else { Press::Accept };
                    }
                    if ui.button(tr("Close anyway", "Vẫn đóng")).clicked() {
                        press = Press::Accept;
                    }
                    if ui.button(tr("Cancel", "Huỷ")).clicked() {
                        press = Press::Cancel;
                    }
                });
                press
            }
            Dialog::Shortcuts => {
                ui.heading(tr("Shortcuts", "Phím tắt"));
                egui::ScrollArea::vertical().max_height((ui.ctx().screen_rect().height() - 160.0).max(120.0)).show(ui, |ui| {
                    egui::Grid::new("shortcuts").num_columns(2).striped(true).spacing(vec2(24.0, 4.0)).show(ui, |ui| {
                        for (keys, text) in shortcuts() {
                            ui.monospace(fc_model::lang::shortcut(keys));
                            ui.label(text);
                            ui.end_row();
                        }
                    });
                });
                if buttons(ui, "OK", true) == Press::Nothing { Press::Nothing } else { Press::Cancel }
            }
            Dialog::Log => {
                ui.heading(tr("FFmpeg commands", "Lệnh FFmpeg"));
                if self.log.is_empty() {
                    ui.weak(tr("Nothing has been run yet.", "Chưa chạy lệnh nào."));
                }
                let mut text = self.log.join("\n\n");
                egui::ScrollArea::vertical().max_height((ui.ctx().screen_rect().height() - 160.0).max(120.0)).stick_to_bottom(true).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
                });
                let press = buttons(ui, tr("Copy", "Chép"), !self.log.is_empty());
                if press == Press::Accept {
                    let result = output::copy_text(&self.log.join("\r\n"));
                    self.check(result);
                    return Press::Cancel;
                }
                press
            }
        }
    }

    fn detect_dialog(&mut self, ui: &mut egui::Ui, options: &mut Detect) -> Press {
        match &mut options.detector {
            Detector::Black { shortest, level } => {
                ui.heading(tr("Find black pictures", "Tìm chỗ hình đen"));
                labeled(ui, tr("Lasts at least", "Kéo dài ít nhất"), |ui| seconds(ui, shortest, 0.04..=600.0));
                labeled(ui, tr("Brightness counted as black", "Mức sáng coi là đen"), |ui| {
                    ui.add(egui::Slider::new(level, 0.0..=0.5));
                });
                ui.checkbox(&mut options.rest, tr("Keep the parts between them", "Lấy phần có hình, bỏ chỗ đen"));
            }
            Detector::Silence { shortest, level } => {
                ui.heading(tr("Find silence", "Tìm chỗ im lặng"));
                labeled(ui, tr("Lasts at least", "Kéo dài ít nhất"), |ui| seconds(ui, shortest, 0.05..=600.0));
                labeled(ui, tr("Volume counted as silence", "Mức âm coi là im lặng"), |ui| {
                    ui.add(egui::Slider::new(level, -90.0..=-10.0).suffix(" dB"));
                });
                ui.checkbox(&mut options.rest, tr("Keep the parts with sound", "Lấy phần có tiếng, bỏ chỗ im lặng"));
            }
            Detector::Scene { level } => {
                ui.heading(tr("Find scene changes", "Tìm chỗ đổi cảnh"));
                labeled(ui, tr("Difference (lower finds more)", "Mức khác nhau (thấp: tìm được nhiều)"), |ui| {
                    ui.add(egui::Slider::new(level, 0.05..=0.9));
                });
            }
        }
        self.scope_choice(ui, &mut options.inside);
        ui.weak(tr("The result replaces the current list; undo brings it back.", "Kết quả thay danh sách hiện có; hoàn tác được."));
        buttons(ui, tr("Find", "Tìm"), true)
    }

    fn frames_dialog(&mut self, ui: &mut egui::Ui, options: &mut Frames) -> Press {
        ui.heading(tr("Save frames as pictures", "Xuất khung hình thành ảnh"));
        let kinds = [
            (Pick::EveryFrames(1), tr("Every so many frames", "Cách một số khung hình")),
            (Pick::EverySeconds(5.0), tr("Every so many seconds", "Cách một số giây")),
            (Pick::Scenes(0.3), tr("When the scene changes", "Khi đổi cảnh")),
            (Pick::BestOf(10.0), tr("The best one in every so many seconds", "Ảnh rõ nhất trong mỗi khoảng")),
        ];
        for (kind, name) in kinds {
            ui.horizontal(|ui| {
                let same = std::mem::discriminant(&kind) == std::mem::discriminant(&options.pick);
                if ui.radio(same, name).clicked() && !same {
                    options.pick = kind;
                }
                if same {
                    match &mut options.pick {
                        Pick::EveryFrames(count) => drop(ui.add(egui::DragValue::new(count).range(1..=100_000))),
                        Pick::EverySeconds(value) | Pick::BestOf(value) => seconds(ui, value, 0.05..=3600.0),
                        Pick::Scenes(level) => drop(ui.add(egui::Slider::new(level, 0.05..=0.9))),
                    }
                }
            });
        }
        self.scope_choice(ui, &mut options.inside);
        let (from, to) = self.scope(options.inside);
        let fps = self.opened.as_ref().map_or(25.0, |o| o.fps());
        let count = match options.pick {
            Pick::EveryFrames(count) => Some((to - from) * fps / count.max(1) as f64),
            Pick::EverySeconds(value) | Pick::BestOf(value) => Some((to - from) / value),
            Pick::Scenes(_) => None,
        };
        if let Some(count) = count {
            ui.weak(format!("≈ {} {}", count.ceil(), tr("pictures, in a new folder", "ảnh, trong một thư mục mới")));
        }
        buttons(ui, tr("Save", "Xuất ảnh"), true)
    }

    fn accept(&mut self, context: &egui::Context, dialog: Dialog) {
        let folder = self.output_folder();
        let picture = self.preferences.picture.clone();
        match dialog {
            Dialog::Export => return self.start_export(context),
            Dialog::Leave => {
                self.allow_close = true;
                return context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Dialog::Recycle { project } => return self.recycle(context, project),
            Dialog::Download(address) => return self.download(context, address),
            _ => {}
        }
        let inside = match &dialog {
            Dialog::Divide(d) => d.inside,
            Dialog::Detect(d) => d.inside,
            Dialog::Frames(d) => d.inside,
            _ => false,
        };
        let (from, to) = self.scope(inside);
        let Some(opened) = &mut self.opened else { return };
        let document = &mut opened.document;
        // Kết quả tìm trong một đoạn chỉ thay chính đoạn đó.
        let others: Vec<Segment> = document.segments.iter().enumerate().filter(|(i, _)| inside && *i != document.current).map(|(_, s)| s.clone()).collect();
        let together = move |mut list: Vec<Segment>| {
            if !others.is_empty() && !list.is_empty() {
                list.extend(others);
                segments::sort(&mut list);
            }
            list
        };
        match dialog {
            Dialog::Divide(options) => {
                let parts = if options.by_count { segments::by_count(from, to, options.count) } else { segments::by_length(from, to, options.length) };
                document.replace(together(parts));
            }
            Dialog::Random(options) => {
                let list = segments::random(from, to, options.length, options.gap, &mut Random::from_clock());
                document.replace(list);
            }
            Dialog::Shift { start, end } => document.shift(start, end),
            Dialog::Filter(filter) => {
                document.checkpoint();
                let name = filter.name.to_lowercase();
                for segment in &mut document.segments {
                    let length = segment.length();
                    segment.selected = segment.name.to_lowercase().contains(&name) && length >= filter.shortest && (filter.longest <= 0.0 || length <= filter.longest);
                }
            }
            Dialog::GoTo(text) => {
                if let Some(time) = time::parse(&text) {
                    opened.seek(time);
                }
            }
            Dialog::Detect(options) => {
                let media = document.media().clone();
                let stream = match options.detector {
                    Detector::Silence { .. } => opened.listening,
                    _ => media.video().map(|v| v.index),
                };
                let Some(stream) = stream else { return };
                self.start_task(context, tr("Searching...", "Đang tìm..."), move |control| {
                    let found = detect::run(&media, stream, options.detector, (from, to), control)?;
                    let list = match options.detector {
                        Detector::Scene { .. } => {
                            let times: Vec<f64> = found.iter().map(|s| s.start).filter(|t| (from..to).contains(t)).collect();
                            if times.is_empty() { Vec::new() } else { clipped(segments::between_times(&times, media.duration), from, to) }
                        }
                        _ if options.rest && !found.is_empty() => clipped(segments::invert(&found, media.duration), from, to),
                        _ => found,
                    };
                    Ok(Outcome::Segments(together(list)))
                });
            }
            Dialog::Frames(options) => {
                let media = document.media().clone();
                let Some(video) = media.video().map(|v| v.index) else { return };
                self.start_task(context, tr("Saving the pictures...", "Đang xuất ảnh..."), move |control| {
                    let stem = media.path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                    let wanted = folder.join(format!("{stem} {}", tr("frames", "khung hình")));
                    let folder = PathBuf::from(unique_path(&wanted.to_string_lossy(), |p| Path::new(p).exists()));
                    let files = images::extract(&media, video, (from, to), options.pick, &picture, &folder, control)?;
                    Ok(Outcome::Files(export::Report { files, notices: Vec::new() }))
                });
            }
            _ => {}
        }
    }

    fn download(&mut self, context: &egui::Context, address: String) {
        let Some(path) = rfd::FileDialog::new().add_filter("MKV", &["mkv"]).set_file_name("video.mkv").save_file() else {
            self.dialog = Some(Dialog::Download(address));
            return;
        };
        self.start_task(context, tr("Saving the stream...", "Đang lưu luồng phát..."), move |control| {
            merge::download(&address, &path, control)?;
            Ok(Outcome::Open(path))
        });
        if let Some(task) = &mut self.task {
            task.endless = true;
        }
    }

    fn recycle(&mut self, context: &egui::Context, project: bool) {
        let Some(opened) = self.opened.take() else { return };
        let path = opened.document.media().path.clone();
        drop(opened);
        // ffmpeg đang đọc file này cần một chút thời gian để dừng hẳn.
        let deadline = Instant::now() + Duration::from_secs(3);
        let result = loop {
            let result = fc_engine::platform::recycle(&path);
            if result.is_ok() || Instant::now() > deadline {
                break result;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        match result {
            Ok(()) => {
                let beside = project_path(&path);
                if project && beside.is_file() {
                    let _ = fc_engine::platform::recycle(&beside);
                }
                self.close_file();
                self.open_current(context);
                self.tell(format!("{} {}", file_name(&path), tr("is in the Recycle Bin.", "đã nằm trong Thùng rác.")));
            }
            Err(error) => {
                self.open_current(context);
                self.fail(&error.context(file_name(&path)));
            }
        }
    }

    // ---- Xuất ----

    fn export_dialog(&mut self, ui: &mut egui::Ui) -> Press {
        let Some(opened) = &mut self.opened else { return Press::Cancel };
        let document = &mut opened.document;
        let options = &mut self.preferences.export;
        ui.heading(tr("Export", "Xuất"));
        let chosen: Vec<(usize, Segment)> = document.segments.iter().cloned().enumerate().filter(|(_, s)| s.selected && s.end.is_some()).collect();
        let whole = !document.segments.iter().any(|s| s.end.is_some());
        let height = (ui.ctx().screen_rect().height() - 170.0).max(160.0);
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
            ui.label(if whole {
                tr("No segment: the whole file is written with the tracks and tags you chose.", "Chưa có đoạn nào: cả file được ghi lại với các track và thẻ đã chọn.").to_owned()
            } else {
                format!("{} {}  ·  {}", chosen.len(), tr("segments", "đoạn"), time::clock(document.selected_length()))
            });
            ui.separator();

            let project = document.project();
            let (container, left_out) = export::container(&project, options);
            labeled(ui, tr("File type", "Kiểu file"), |ui| {
                let automatic = format!("{} ({container})", tr("Same as the original", "Như file gốc"));
                let shown = if options.container.is_empty() { automatic } else { options.container.to_uppercase() };
                egui::ComboBox::from_id_salt("container").selected_text(shown).height(320.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut options.container, String::new(), tr("Same as the original", "Như file gốc"));
                    for name in CONTAINERS {
                        ui.selectable_value(&mut options.container, name.into(), name.to_uppercase());
                    }
                });
            });
            if !left_out.is_empty() {
                ui.colored_label(FAILURE, format!("{} {}: {}", container.to_uppercase(), tr("cannot hold these tracks, they will be left out", "không chứa được các track này nên sẽ bỏ qua"), left_out.join(", ")));
            }

            if !whole {
                labeled(ui, tr("Result", "Kết quả"), |ui| {
                    let names = [
                        (OutputMode::Separate, tr("One file per segment", "Mỗi đoạn một file")),
                        (OutputMode::Merge, tr("One file with every segment", "Ghép các đoạn thành một file")),
                        (OutputMode::Both, tr("Both", "Cả hai")),
                        (OutputMode::Chapters, tr("Whole file, segments become chapters", "Cả file, mỗi đoạn thành một chương")),
                    ];
                    let shown = names.iter().find(|(m, _)| *m == options.output).map_or("", |(_, n)| n);
                    egui::ComboBox::from_id_salt("output").width(280.0).selected_text(shown).show_ui(ui, |ui| {
                        for (mode, name) in names {
                            ui.selectable_value(&mut options.output, mode, name);
                        }
                    });
                });
                if options.output != OutputMode::Chapters && document.sources[0].media.video().is_some() {
                    ui.add_space(4.0);
                    ui.strong(tr("Where the picture is cut", "Cách cắt hình"));
                    ui.radio_value(&mut options.cut, CutMode::Keyframe, tr("From the keyframe before (recommended)", "Từ keyframe liền trước (nên dùng)"))
                        .on_hover_text(tr("Always plays well, but may start a little early.", "Luôn phát tốt, nhưng có thể bắt đầu sớm hơn một chút."));
                    ui.radio_value(&mut options.cut, CutMode::Normal, tr("Exact sound, picture from the next keyframe", "Tiếng đúng chỗ, hình có từ keyframe kế tiếp"))
                        .on_hover_text(tr("There may be no picture for a moment at the start.", "Lúc đầu có thể chưa có hình trong giây lát."));
                    let smart = document.sources[0].media.video().is_some_and(can_cut_smart);
                    ui.add_enabled(smart, egui::RadioButton::new(options.cut == CutMode::Smart, tr("Exact picture: re-encode only the first moment (experimental)", "Hình đúng chỗ: chỉ mã hoá lại phần đầu (thử nghiệm)")))
                        .on_disabled_hover_text(tr("Not available for this codec", "Chưa hỗ trợ codec này"))
                        .clicked()
                        .then(|| options.cut = CutMode::Smart);
                    if let Some((_, first)) = chosen.first().filter(|_| options.cut == CutMode::Keyframe && document.keyframes_ready) {
                        if let Some(key) = keyframes::before(&document.keyframes, first.start).filter(|k| first.start - k > 0.02) {
                            ui.weak(format!("{} {:.2} s ({})", tr("The first segment will start earlier by", "Đoạn đầu sẽ bắt đầu sớm hơn"), first.start - key, time::clock(key)));
                        }
                    }
                }
            }
            ui.separator();

            labeled(ui, tr("Folder", "Thư mục"), |ui| {
                let shown = if options.folder.as_os_str().is_empty() { tr("Beside the original", "Cùng chỗ với file gốc").to_owned() } else { options.folder.display().to_string() };
                if ui.button(tr("Choose...", "Chọn...")).clicked() {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        options.folder = folder;
                    }
                }
                if !options.folder.as_os_str().is_empty() && ui.small_button("×").clicked() {
                    options.folder.clear();
                }
                ui.add(egui::Label::new(shown).truncate());
            });
            if !whole && options.output != OutputMode::Chapters {
                let merged = options.output == OutputMode::Merge && chosen.len() > 1;
                let text = if merged { &mut options.merged_template } else { &mut options.template };
                labeled(ui, tr("File name", "Tên file"), |ui| {
                    if ui.small_button("↺").on_hover_text(tr("Back to the default", "Về mặc định")).clicked() {
                        *text = if merged { template::MERGED } else { template::SEGMENT }.into();
                    }
                    ui.add(egui::TextEdit::singleline(text).desired_width(ui.available_width()));
                });
                let source = &document.sources[0].media.path;
                let width = document.segments.len().max(1).to_string().len();
                let segment = chosen.first().filter(|_| !merged).map(|(i, s)| (s, i + 1, 1, width));
                match template::expand(text, &Values { source, extension: &container, segment }) {
                    Some(name) => ui.weak(format!("→ {}", name.display())),
                    None => ui.colored_label(FAILURE, tr("This name cannot be used.", "Tên này không dùng được.")),
                };
                ui.collapsing(tr("What can be written in the name", "Các biến dùng được trong tên"), |ui| {
                    egui::Grid::new("variables").num_columns(2).show(ui, |ui| {
                        for (name, english, vietnamese) in template::VARIABLES {
                            ui.monospace(format!("${{{name}}}"));
                            ui.label(tr(english, vietnamese));
                            ui.end_row();
                        }
                    });
                });
            }

            ui.add_space(4.0);
            ui.checkbox(&mut options.keep_metadata, tr("Keep the tags of the file", "Giữ thẻ của file (tên, ngày quay...)"));
            ui.checkbox(&mut options.keep_chapters, tr("Keep the chapters", "Giữ các chương"));
            if matches!(options.output, OutputMode::Merge | OutputMode::Both) {
                ui.checkbox(&mut options.segment_chapters, tr("Each merged segment becomes a chapter", "Mỗi đoạn trong file ghép thành một chương"));
            }
            ui.checkbox(&mut options.keep_times, tr("Keep the file dates of the original", "Giữ ngày giờ của file gốc"));
            ui.checkbox(&mut options.overwrite, tr("Overwrite files with the same name", "Ghi đè file cùng tên")).on_hover_text(tr("The original is never overwritten.", "File gốc không bao giờ bị ghi đè."));

            ui.collapsing(tr("Picture without re-encoding", "Sửa hình không mã hoá lại"), |ui| {
                let changes = &mut document.changes;
                let codec = document.sources[0].media.video().map(|v| v.codec.clone()).unwrap_or_default();
                labeled(ui, tr("Crop: left, top, right, bottom", "Cắt mép: trái, trên, phải, dưới"), |ui| {
                    ui.add_enabled_ui(["h264", "hevc"].contains(&codec.as_str()), |ui| {
                        for side in &mut changes.crop {
                            ui.add(egui::DragValue::new(side).range(0..=2000).speed(2));
                        }
                    })
                    .response
                    .on_disabled_hover_text("H.264, H.265");
                });
                labeled(ui, tr("Shape (width : height)", "Tỉ lệ khung hình (ngang : dọc)"), |ui| {
                    let mut on = changes.aspect.is_some();
                    if ui.checkbox(&mut on, "").changed() {
                        changes.aspect = on.then_some((16, 9));
                    }
                    if let Some((w, h)) = &mut changes.aspect {
                        ui.add(egui::DragValue::new(w).range(1..=10_000));
                        ui.label(":");
                        ui.add(egui::DragValue::new(h).range(1..=10_000));
                    }
                });
                labeled(ui, tr("Frames per second", "Số hình mỗi giây"), |ui| {
                    let mut on = changes.fps.is_some();
                    if ui.checkbox(&mut on, "").changed() {
                        changes.fps = on.then_some(30.0);
                    }
                    if let Some(fps) = &mut changes.fps {
                        ui.add(egui::DragValue::new(fps).range(1.0..=240.0).speed(0.1).max_decimals(3));
                        ui.weak(tr("changes the speed, without sound", "đổi tốc độ phát, không có tiếng"));
                    }
                });
                ui.checkbox(&mut changes.only_keyframes, tr("Keep only the keyframes (time lapse, without sound)", "Chỉ giữ keyframe (tua nhanh, không có tiếng)"));
            });
            ui.collapsing(tr("More", "Thêm"), |ui| {
                ui.checkbox(&mut options.fast_start, tr("Plays before it is fully downloaded (MP4, MOV)", "Phát được ngay khi chưa tải xong (MP4, MOV)"));
                ui.checkbox(&mut options.all_tags, tr("Keep the private tags of cameras (MP4, MOV)", "Giữ thẻ riêng của máy quay (MP4, MOV)"));
                ui.checkbox(&mut options.experimental, tr("Allow experimental codecs", "Cho phép codec thử nghiệm"));
                labeled(ui, tr("Times below zero", "Giờ nhỏ hơn 0"), |ui| {
                    egui::ComboBox::from_id_salt("negative").selected_text(&options.avoid_negative).show_ui(ui, |ui| {
                        for name in ["auto", "make_zero", "make_non_negative", "disabled"] {
                            ui.selectable_value(&mut options.avoid_negative, name.into(), name);
                        }
                    });
                });
            });
        });
        let ready = whole || !chosen.is_empty();
        if !ready {
            ui.colored_label(FAILURE, tr("Tick at least one segment.", "Hãy đánh dấu ít nhất một đoạn."));
        }
        let press = buttons(ui, tr("Export", "Xuất"), ready);
        // E lần nữa hoặc Enter là xuất luôn, như LosslessCut.
        if ready && !ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { Press::Accept } else { press }
    }
}

/// Chỉ giữ phần nằm trong `from..to`.
fn clipped(list: Vec<Segment>, from: f64, to: f64) -> Vec<Segment> {
    list.into_iter()
        .filter_map(|mut s| {
            let end = s.end?.min(to);
            s.start = s.start.max(from);
            s.end = Some(end);
            (end - s.start > 0.01).then_some(s)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_stay_in_the_scope() {
        let list = vec![Segment::new(0.0, 5.0), Segment::new(6.0, 9.0), Segment::new(20.0, 30.0)];
        let ranges: Vec<_> = clipped(list, 4.0, 8.0).iter().filter_map(Segment::range).collect();
        assert_eq!(ranges, [(4.0, 5.0), (6.0, 8.0)]);
    }
}
