//! Màn hình tiến độ.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui;
use fc_engine::{Engine, Job, JobError, Phase, State, Status, platform};
use fc_model::Settings;
use fc_model::lang::tr;
use fc_tools::output::readable_size;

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
    /// Dung lượng trước và sau của từng file; `None` là chưa đo.
    sizes: Vec<(u64, Option<u64>)>,
    /// Phần trăm đang ghi trên tiêu đề cửa sổ.
    titled: Option<u32>,
}

impl Convert {
    pub fn start(context: &egui::Context, settings: &Settings, jobs: Vec<Arc<Job>>) -> Self {
        // File gốc có thể bị dời đi sau khi chuyển xong.
        let sizes = jobs.iter().map(|j| (size(&j.input), None)).collect();
        let (outcome, worker) = Self::launch(context, settings, jobs.clone());
        Convert { jobs, outcome, worker: Some(worker), concluded: false, close_at: None, sizes, titled: None }
    }

    fn launch(context: &egui::Context, settings: &Settings, jobs: Vec<Arc<Job>>) -> (Arc<AtomicU8>, JoinHandle<()>) {
        let outcome = Arc::new(AtomicU8::new(RUNNING));
        let repaint = context.clone();
        let engine = Engine::new(crate::engine_options(settings), move || repaint.request_repaint());
        let (finished, repaint) = (Arc::clone(&outcome), context.clone());
        let worker = engine.start(jobs, move |success| {
            finished.store(if success { SUCCEEDED } else { FAILED }, Ordering::Release);
            repaint.request_repaint();
        });
        (outcome, worker)
    }

    /// Làm lại các file bị lỗi hoặc bị huỷ; những file đã xong được giữ nguyên.
    fn retry(&mut self, context: &egui::Context, settings: &Settings) {
        let mut again = Vec::new();
        for job in self.jobs.iter_mut().filter(|j| can_retry(&j.status())) {
            *job = Job::into_folder(job.input.clone(), Arc::clone(&job.preset), job.output_folder.clone());
            again.push(Arc::clone(job));
        }
        let (outcome, worker) = Self::launch(context, settings, again);
        (self.outcome, self.worker, self.concluded) = (outcome, Some(worker), false);
    }

    /// Tiến độ trên tiêu đề, để thấy được ở thanh tác vụ khi cửa sổ đang thu nhỏ.
    fn title(&mut self, context: &egui::Context, percent: Option<u32>) {
        if self.titled != percent {
            self.titled = percent;
            let title = percent.map_or_else(|| "Ctrl-Alt-Kit".to_owned(), |p| format!("{p}% - Ctrl-Alt-Kit"));
            context.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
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
            if !context.input(|i| i.focused) {
                context.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
            }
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

        let progress: f32 = statuses.iter().map(|s| if matches!(s.state, State::Done | State::Failed) { 1.0 } else { s.progress }).sum();
        self.title(context, (outcome == RUNNING).then(|| (progress / statuses.len().max(1) as f32 * 100.0) as u32));
        for (sizes, status) in self.sizes.iter_mut().zip(&statuses) {
            if status.state == State::Done && sizes.1.is_none() {
                sizes.1 = Some(status.outputs.iter().map(|o| size(o)).sum());
            }
        }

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
            egui::TopBottomPanel::bottom("result").show(context, |ui| self.result(ui, settings, &statuses, outcome == SUCCEEDED));
        }
        egui::CentralPanel::default().show(context, |ui| {
            let row = ui.spacing().interact_size.y * 2.0 + 14.0;
            egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, row, self.jobs.len(), |ui, rows| {
                for index in rows {
                    job_row(ui, &self.jobs[index], &statuses[index], self.sizes[index], row);
                }
            });
        });
        next
    }

    fn result(&mut self, ui: &mut egui::Ui, settings: &Settings, statuses: &[Status], succeeded: bool) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if succeeded {
                ui.colored_label(SUCCESS, t(T::AllDone));
            } else {
                let failed = statuses.iter().filter(|s| s.state == State::Failed).count();
                ui.colored_label(FAILURE, format!("{} ({failed}/{})", t(T::SomeFailed), statuses.len()));
                if statuses.iter().any(can_retry) && ui.button(tr("Try again", "Thử lại")).clicked() {
                    self.retry(ui.ctx(), settings);
                }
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

fn size(path: &std::path::Path) -> u64 {
    path.metadata().map_or(0, |m| m.len())
}

/// Đã ra kết quả mà chỉ hỏng ở bước dọn file gốc thì làm lại chỉ tạo thêm một bản nữa.
fn can_retry(status: &Status) -> bool {
    status.state == State::Failed && !matches!(status.error, Some(JobError::PostAction(_)))
}

/// "12.3 MB → 3.1 MB (-75%)".
fn size_change((before, after): (u64, Option<u64>)) -> String {
    let Some(after) = after.filter(|_| before > 0) else { return String::new() };
    let percent = (after as f64 / before as f64 - 1.0) * 100.0;
    format!("{} → {} ({percent:+.0}%)", readable_size(before), readable_size(after))
}

fn job_row(ui: &mut egui::Ui, job: &Job, status: &Status, sizes: (u64, Option<u64>), height: f32) {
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
                            if ui.button(tr("Open", "Mở")).clicked() {
                                super::tools::open(output);
                            }
                        }
                    }
                    State::Failed => {
                        if ui.button(tr("Copy the error", "Chép lỗi")).clicked() {
                            let message = status.error.as_ref().map(i18n::error).unwrap_or_default();
                            ui.ctx().copy_text(format!("{}\n{}\n{message}", job.input.display(), job.preset.full_name()));
                        }
                    }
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
                ui.colored_label(SUCCESS, format!("{}  {elapsed:.1}s    {}", t(T::Done), size_change(sizes)));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_compared() {
        assert_eq!(size_change((2_097_152, Some(524_288))), "2.0 MB → 512 KB (-75%)");
        assert_eq!(size_change((1024, Some(2048))), "1.0 KB → 2.0 KB (+100%)");
        assert_eq!(size_change((0, Some(5))), "");
        assert_eq!(size_change((5, None)), "");
    }
}
