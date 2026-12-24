//! Màn hình tiến độ.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui;
use fc_engine::{Engine, Job, Phase, State, Status, platform};
use fc_model::Settings;

use super::{FAILURE, Next, SUCCESS, file_name, settings_button, show_in_folder, title_bar};
use crate::i18n::{self, T, t};

const RUNNING: u8 = 0;
const SUCCEEDED: u8 = 1;
const FAILED: u8 = 2;

pub struct Convert {
    jobs: Vec<Arc<Job>>,
    outcome: Arc<AtomicU8>,
    worker: Option<JoinHandle<()>>,
    /// Đã xử lý thời điểm kết thúc (clipboard, đếm ngược) hay chưa.
    concluded: bool,
    close_at: Option<Instant>,
}

impl Convert {
    pub fn start(context: &egui::Context, settings: &Settings, jobs: Vec<Arc<Job>>) -> Self {
        let outcome = Arc::new(AtomicU8::new(RUNNING));
        let repaint = context.clone();
        let engine = Engine::new(crate::engine_options(settings), move || repaint.request_repaint());
        let (finished, repaint) = (Arc::clone(&outcome), context.clone());
        let worker = engine.start(jobs.clone(), move |success| {
            finished.store(if success { SUCCEEDED } else { FAILED }, Ordering::Release);
            repaint.request_repaint();
        });
        Convert { jobs, outcome, worker: Some(worker), concluded: false, close_at: None }
    }

    /// Dừng và chờ dọn các file dở dang trước khi thoát.
    pub fn stop(&mut self) {
        for job in &self.jobs {
            job.cancel();
        }
        if let Some(worker) = self.worker.take() {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    fn conclude(&mut self, settings: &Settings, succeeded: bool) {
        self.concluded = true;
        if settings.copy_to_clipboard {
            let outputs: Vec<_> = self.jobs.iter().flat_map(|j| j.status().outputs).collect();
            let _ = platform::copy_files_to_clipboard(&outputs);
        }
        if succeeded && settings.exit_when_finished {
            self.close_at = Some(Instant::now() + Duration::from_secs_f32(settings.exit_delay));
        }
    }

    pub fn show(&mut self, context: &egui::Context, settings: &Settings) -> Next {
        let outcome = self.outcome.load(Ordering::Acquire);
        if outcome == RUNNING {
            context.request_repaint_after(Duration::from_millis(100));
        } else if !self.concluded {
            self.conclude(settings, outcome == SUCCEEDED);
        }

        let mut next = Next::Stay;
        if let Some(close_at) = self.close_at {
            if Instant::now() >= close_at {
                return Next::Close;
            }
            context.request_repaint_after(Duration::from_millis(200));
        }

        let statuses: Vec<Status> = self.jobs.iter().map(|j| j.status()).collect();
        let finished = statuses.iter().filter(|s| matches!(s.state, State::Done | State::Failed)).count();

        egui::TopBottomPanel::top("title").show(context, |ui| {
            title_bar(ui, t(T::FilesToConvert), |ui| {
                if outcome == RUNNING {
                    if ui.button(t(T::CancelAll)).clicked() {
                        self.jobs.iter().for_each(|j| j.cancel());
                    }
                } else {
                    if ui.button(t(T::Close)).clicked() {
                        next = Next::Close;
                    }
                    if settings_button(ui) {
                        next = Next::Settings;
                    }
                    if ui.button(t(T::ConvertMore)).clicked() {
                        next = Next::Home;
                    }
                }
                ui.label(format!("{finished}/{}", statuses.len()));
            });
        });
        if outcome != RUNNING {
            egui::TopBottomPanel::bottom("result").show(context, |ui| self.result(ui, outcome == SUCCEEDED));
        }
        egui::CentralPanel::default().show(context, |ui| {
            let row = ui.spacing().interact_size.y * 2.0 + 14.0;
            egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, row, self.jobs.len(), |ui, rows| {
                for index in rows {
                    job_row(ui, &self.jobs[index], &statuses[index], row);
                }
            });
        });
        next
    }

    fn result(&mut self, ui: &mut egui::Ui, succeeded: bool) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if succeeded {
                ui.colored_label(SUCCESS, t(T::AllDone));
            } else {
                ui.colored_label(FAILURE, t(T::SomeFailed));
            }
            if let Some(close_at) = self.close_at {
                let seconds = close_at.saturating_duration_since(Instant::now()).as_secs_f32().ceil();
                ui.label(format!("{} {seconds}s", t(T::ClosingIn)));
                if ui.button(t(T::KeepOpen)).clicked() {
                    self.close_at = None;
                }
            }
        });
        ui.add_space(6.0);
    }
}

fn job_row(ui: &mut egui::Ui, job: &Job, status: &Status, height: f32) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(egui::vec2(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_min_height(height);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match status.state {
                    State::Queued | State::Running => {
                        if ui.add_enabled(!job.is_canceled(), egui::Button::new(t(T::Cancel))).clicked() {
                            job.cancel();
                        }
                    }
                    State::Done => {
                        if let Some(output) = status.outputs.first() {
                            if ui.button(t(T::ShowInFolder)).clicked() {
                                show_in_folder(output);
                            }
                        }
                    }
                    State::Failed => {}
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let mut name = file_name(&job.input);
                    if let Some(output) = status.outputs.first() {
                        name = format!("{name}  →  {}", file_name(output));
                        if status.outputs.len() > 1 {
                            name.push_str(&format!(" (+{})", status.outputs.len() - 1));
                        }
                    }
                    ui.add(egui::Label::new(egui::RichText::new(name).strong()).truncate())
                        .on_hover_text(job.input.display().to_string());
                });
            });
        });
        match status.state {
            State::Queued => {
                ui.weak(t(T::InQueue));
            }
            State::Running => {
                let phase = t(if status.phase == Phase::Reading { T::Reading } else { T::Converting });
                let mut text = format!("{phase}  {:.0}%", status.progress * 100.0);
                if let Some(remaining) = remaining(status) {
                    text.push_str(&format!("  ({} {})", duration(remaining), t(T::Remaining)));
                }
                ui.add(egui::ProgressBar::new(status.progress).desired_height(18.0).text(text));
            }
            State::Done => {
                let elapsed = status.started.zip(status.finished).map_or(0.0, |(a, b)| (b - a).as_secs_f32());
                ui.colored_label(SUCCESS, format!("{}  {elapsed:.1}s", t(T::Done)));
            }
            State::Failed => {
                let message = status.error.as_ref().map(i18n::error).unwrap_or_default();
                let text = format!("{}: {message}", t(T::Failed));
                ui.add(egui::Label::new(egui::RichText::new(&text).color(FAILURE)).truncate()).on_hover_text(text);
            }
        }
    });
}

/// Ước lượng thời gian còn lại; bỏ qua giai đoạn đầu vì chưa đáng tin.
fn remaining(status: &Status) -> Option<f32> {
    let elapsed = status.started?.elapsed().as_secs_f32();
    (elapsed > 2.0 && status.progress > 0.02).then(|| elapsed / status.progress * (1.0 - status.progress))
}

fn duration(seconds: f32) -> String {
    let seconds = seconds.ceil() as u64;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds % 3600 / 60),
    }
}
