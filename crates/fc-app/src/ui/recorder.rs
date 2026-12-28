//! Cửa sổ mở đầu của bộ quay màn hình: vùng quay, âm thanh, hiệu ứng rồi bấm Quay.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Slider};
use fc_capture::config::{Config, RecordArea, Recorder, ShownKeys};
use fc_capture::{record, tr};

use super::{FAILURE, fonts, primary_button, show_in_folder};
use crate::capture::launch;

pub fn run() -> ExitCode {
    super::open_window(tr("Screen recorder", "Quay màn hình"), [560.0, 620.0], |context| Box::new(Window::new(context)))
}

struct Devices {
    microphones: Vec<(String, String)>,
    webcams: Vec<String>,
}

struct Window {
    recorder: Recorder,
    start_at: String,
    delayed: bool,
    devices: Option<Devices>,
    loading: Receiver<Devices>,
    unfinished: Vec<PathBuf>,
    recovering: Option<Receiver<Result<PathBuf, String>>>,
    recovered: Option<PathBuf>,
    error: Option<String>,
    fonts: fonts::Fonts,
}

/// Tên webcam mà ffmpeg (DirectShow) nhìn thấy.
fn webcams() -> Vec<String> {
    let Some(ffmpeg) = fc_engine::ffmpeg::locate() else { return Vec::new() };
    let output = record::ffmpeg_command(&ffmpeg).args(["-list_devices", "true", "-f", "dshow", "-i", "dummy"]).output();
    let Ok(output) = output else { return Vec::new() };
    parse_webcams(&String::from_utf8_lossy(&output.stderr))
}

fn parse_webcams(log: &str) -> Vec<String> {
    log.lines()
        .filter(|line| line.trim_end().ends_with("(video)"))
        .filter_map(|line| Some(line[line.find('"')? + 1..line.rfind('"')?].to_owned()))
        .collect()
}

impl Window {
    fn new(context: &egui::Context) -> Window {
        let (sender, loading) = channel();
        let wake = context.clone();
        std::thread::spawn(move || {
            let _ = sender.send(Devices { microphones: record::audio::microphones(), webcams: webcams() });
            wake.request_repaint();
        });
        Window {
            recorder: Config::load().recorder,
            start_at: String::new(),
            delayed: false,
            devices: None,
            loading,
            unfinished: record::unfinished(),
            recovering: None,
            recovered: None,
            error: None,
            fonts: fonts::Fonts::install(context),
        }
    }

    fn store(&self) {
        let recorder = self.recorder.clone();
        Config::update(|c| c.recorder = Recorder { last_area: c.recorder.last_area, ..recorder });
    }

    fn start(&mut self, context: &egui::Context) {
        self.store();
        let mut arguments = vec!["--record".to_owned()];
        if self.delayed {
            arguments.extend(["--start-at".to_owned(), self.start_at.trim().to_owned()]);
        }
        match launch(&arguments) {
            Ok(()) => context.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    fn recovery(&mut self, ui: &mut egui::Ui) {
        if let Some(result) = self.recovering.as_ref().and_then(|r| r.try_recv().ok()) {
            self.recovering = None;
            self.unfinished = record::unfinished();
            match result {
                Ok(path) => self.recovered = Some(path),
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(path) = &self.recovered {
            ui.horizontal(|ui| {
                ui.label(format!("{} {}", tr("Recovered:", "Đã khôi phục:"), super::file_name(path)));
                if ui.button(tr("Show in folder", "Mở thư mục")).clicked() {
                    show_in_folder(path);
                }
            });
        }
        let Some(session) = self.unfinished.first().cloned() else { return };
        ui.group(|ui| {
            ui.strong(tr("A recording was interrupted", "Có một bản quay bị ngắt giữa chừng"));
            ui.horizontal(|ui| {
                if self.recovering.is_some() {
                    ui.spinner();
                    return;
                }
                if ui.button(tr("Recover", "Khôi phục")).clicked() {
                    let (sender, receiver) = channel();
                    let context = ui.ctx().clone();
                    let session = session.clone();
                    std::thread::spawn(move || {
                        let _ = sender.send(record::recover(&session).map_err(|e| format!("{e:#}")));
                        context.request_repaint();
                    });
                    self.recovering = Some(receiver);
                }
                // Xoá là mất hẳn, nên phải bấm hai lần trong ba giây.
                let (id, now) = (ui.id().with(&session), ui.input(|i| i.time));
                let sure = ui.data(|d| d.get_temp::<f64>(id)).is_some_and(|at| now - at < 3.0);
                if ui.button(if sure { tr("Click again to delete", "Bấm lần nữa để xoá") } else { tr("Delete it", "Xoá bỏ") }).clicked() {
                    if sure {
                        record::discard(&session);
                        self.unfinished = record::unfinished();
                    } else {
                        ui.data_mut(|d| d.insert_temp(id, now));
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(3050));
                    }
                }
            });
        });
        ui.add_space(6.0);
    }

    fn options(&mut self, ui: &mut egui::Ui) {
        let recorder = &mut self.recorder;
        let video = recorder.area != RecordArea::AudioOnly;
        ui.strong(tr("Area", "Vùng quay"));
        ui.horizontal_wrapped(|ui| {
            for area in RecordArea::ALL {
                ui.radio_value(&mut recorder.area, area, area.name());
            }
        });
        if matches!(recorder.area, RecordArea::Fixed | RecordArea::FollowMouse) {
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut recorder.width).range(64..=7680).suffix(" px"));
                ui.label("x");
                ui.add(egui::DragValue::new(&mut recorder.height).range(64..=4320).suffix(" px"));
                for (w, h) in [(1280, 720), (1920, 1080), (1080, 1080), (1080, 1920)] {
                    if ui.small_button(format!("{w}x{h}")).clicked() {
                        (recorder.width, recorder.height) = (w, h);
                    }
                }
            });
        }
        ui.separator();

        ui.strong(tr("Sound", "Âm thanh"));
        ui.horizontal(|ui| {
            ui.checkbox(&mut recorder.speakers, tr("Computer sound", "Tiếng của máy"));
            ui.add_enabled(recorder.speakers, Slider::new(&mut recorder.speaker_volume, 0.0..=3.0).custom_formatter(percent));
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut recorder.microphone, tr("Microphone", "Micro"));
            ui.add_enabled(recorder.microphone, Slider::new(&mut recorder.microphone_volume, 0.0..=3.0).custom_formatter(percent));
        });
        if recorder.microphone {
            let list = self.devices.as_ref().map_or(&[][..], |d| &d.microphones);
            let default = tr("Windows default microphone", "Micro mặc định của Windows");
            let current = list.iter().find(|(id, _)| *id == recorder.microphone_id).map_or(default, |(_, name)| name.as_str());
            egui::ComboBox::from_id_salt("microphone").width(360.0).selected_text(current).show_ui(ui, |ui| {
                ui.selectable_value(&mut recorder.microphone_id, String::new(), default);
                for (id, name) in list {
                    ui.selectable_value(&mut recorder.microphone_id, id.clone(), name);
                }
            });
        }
        ui.separator();

        if video {
            ui.strong(tr("Mouse and webcam", "Chuột và webcam"));
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut recorder.cursor, tr("Show the pointer", "Hiện con trỏ"));
                ui.checkbox(&mut recorder.highlight_cursor, tr("Highlight the pointer", "Làm nổi con trỏ"));
                ui.checkbox(&mut recorder.highlight_clicks, tr("Highlight clicks", "Làm nổi cú bấm"));
                ui.checkbox(&mut recorder.click_sound, tr("Click sound", "Tiếng bấm chuột"));
            });
            ui.horizontal(|ui| {
                ui.label(tr("Show pressed keys", "Hiện phím bấm"));
                for keys in ShownKeys::ALL {
                    ui.radio_value(&mut recorder.keys, keys, keys.name());
                }
            });
            if recorder.keys == ShownKeys::All {
                ui.colored_label(FAILURE, tr("Passwords you type are shown too.", "Mật khẩu bạn gõ cũng sẽ hiện ra."));
            }
            ui.horizontal(|ui| {
                ui.checkbox(&mut recorder.webcam, "Webcam");
                if !recorder.webcam {
                    return;
                }
                let list = self.devices.as_ref().map_or(&[][..], |d| &d.webcams);
                if recorder.webcam_name.is_empty() {
                    recorder.webcam_name = list.first().cloned().unwrap_or_default();
                }
                egui::ComboBox::from_id_salt("webcam").width(170.0).selected_text(&recorder.webcam_name).show_ui(ui, |ui| {
                    for name in list {
                        ui.selectable_value(&mut recorder.webcam_name, name.clone(), name);
                    }
                });
                let corners = [tr("Top left", "Trên trái"), tr("Top right", "Trên phải"), tr("Bottom left", "Dưới trái"), tr("Bottom right", "Dưới phải")];
                egui::ComboBox::from_id_salt("corner").width(100.0).selected_text(corners[recorder.webcam_corner.min(3)]).show_ui(ui, |ui| {
                    for (index, name) in corners.into_iter().enumerate() {
                        ui.selectable_value(&mut recorder.webcam_corner, index, name);
                    }
                });
                ui.add(egui::DragValue::new(&mut recorder.webcam_size).range(8..=50).suffix("%"));
            });
            ui.separator();

            ui.strong("Video");
            ui.horizontal(|ui| {
                for fps in [15, 24, 30, 60] {
                    ui.radio_value(&mut recorder.fps, fps, format!("{fps} fps"));
                }
            });
            ui.horizontal(|ui| {
                for (value, name) in [(1, tr("Small file", "File nhỏ")), (2, tr("Balanced", "Cân bằng")), (3, tr("High quality", "Chất lượng cao"))] {
                    ui.radio_value(&mut recorder.quality, value, name);
                }
                ui.checkbox(&mut recorder.hardware, tr("Use the graphics card", "Dùng card đồ hoạ"));
            });
            ui.separator();
        }

        ui.strong(tr("Start and stop", "Bắt đầu và dừng"));
        ui.horizontal(|ui| {
            ui.label(tr("Countdown", "Đếm ngược"));
            ui.add(egui::DragValue::new(&mut recorder.countdown).range(0..=60).suffix(" s"));
            let mut minutes = recorder.stop_after as f32 / 60.0;
            ui.label(tr("Stop after", "Tự dừng sau"));
            if ui.add(egui::DragValue::new(&mut minutes).range(0.0..=1440.0).speed(0.5).suffix(tr(" min", " phút"))).on_hover_text(tr("0: no limit", "0: không giới hạn")).changed() {
                recorder.stop_after = (minutes * 60.0).round() as u32;
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.delayed, tr("Start at", "Bắt đầu lúc"));
            ui.add_enabled(self.delayed, egui::TextEdit::singleline(&mut self.start_at).desired_width(60.0).hint_text("HH:MM"));
        });
        ui.checkbox(&mut recorder.edit_when_done, tr("Open the video editor when done", "Mở trình cắt video khi quay xong"));
        ui.weak(format!(
            "{} {}   ·   {} {}   ·   {} {}",
            tr("Stop:", "Dừng:"), recorder.stop_key.text(),
            tr("Pause:", "Tạm dừng:"), recorder.pause_key.text(),
            tr("Zoom:", "Phóng to:"), recorder.zoom_key.text(),
        ));
    }
}

fn percent(value: f64, _: std::ops::RangeInclusive<usize>) -> String {
    format!("{:.0}%", value * 100.0)
}

fn valid_time(text: &str) -> bool {
    text.trim().split_once(':').is_some_and(|(h, m)| h.parse::<u8>().is_ok_and(|h| h < 24) && m.len() == 2 && m.parse::<u8>().is_ok_and(|m| m < 60))
}

impl eframe::App for Window {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        if let Ok(devices) = self.loading.try_recv() {
            self.fonts.ensure(context, devices.microphones.iter().map(|(_, n)| n.clone()).chain(devices.webcams.iter().cloned()));
            self.devices = Some(devices);
        }
        egui::TopBottomPanel::bottom("actions").show(context, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let sound = self.recorder.area != RecordArea::AudioOnly || self.recorder.speakers || self.recorder.microphone;
                let ready = sound && (!self.delayed || valid_time(&self.start_at)) && !record::is_recording();
                if ui.add_enabled(ready, primary_button(tr("Record", "Quay")).min_size([110.0, 32.0].into())).clicked() {
                    self.start(context);
                }
                if ui.button(tr("Open the video editor", "Mở trình cắt video")).clicked() {
                    let dialog = rfd::FileDialog::new().add_filter("Video", &["mp4", "mkv", "webm", "mov", "avi", "wmv", "m4v"]);
                    if let Some(path) = dialog.set_directory(Config::load().video_folder()).pick_file() {
                        let _ = launch([std::path::Path::new("--edit-video"), &path]);
                    }
                }
                if let Some(error) = &self.error {
                    ui.colored_label(FAILURE, error);
                }
            });
            ui.add_space(8.0);
        });
        egui::CentralPanel::default().show(context, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                self.recovery(ui);
                self.options(ui);
            });
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.store();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webcam_names() {
        let log = "[dshow @ 1] \"FHD Camera\" (video)\r\n[dshow @ 1]   Alternative name \"@device_pnp\"\n[dshow @ 1] \"Mic\" (audio)\n";
        assert_eq!(parse_webcams(log), ["FHD Camera"]);
    }

    #[test]
    fn times() {
        assert!(valid_time("7:05") && valid_time(" 23:59"));
        assert!(!valid_time("24:00") && !valid_time("7:5") && !valid_time("x") && !valid_time(""));
    }
}
