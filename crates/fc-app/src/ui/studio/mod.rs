//! Cửa sổ dịch phụ đề và lồng tiếng một file: chọn cách làm, nghe và dịch, duyệt lời thoại, rồi xuất.

mod clip;
mod review;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui::{self, RichText, vec2};
use fc_capture::tr;
use fc_model::tools::Tool;
use fc_tools::components;
use fc_tools::dub::{self, Project, Work, languages, speech};
use fc_tools::{Control, Field, Report, Values};

use super::components::Download;
use super::tools::{Pace, edit, finished, recall, remember, show_report, work};
use super::{ACCENT, FAILURE, file_name, fonts, primary_button};
use clip::Clip;

pub fn run(tool: &'static Tool, file: PathBuf, given: Vec<(String, String)>) -> ExitCode {
    super::open_window(&format!("{} - Ctrl-Alt-Kit", tool.title()), [1080.0, 720.0], move |context| {
        let mut fonts = fonts::Fonts::install(context);
        fonts.ensure(context, std::iter::once(file.to_string_lossy().into_owned()));
        let (id, files) = (tool.id, vec![file.clone()]);
        let loading = work(context, move || fc_tools::fields(id, &files));
        let earlier = dub::unfinished(tool.id, &file);
        Box::new(Studio {
            tool,
            file,
            given,
            fields: Vec::new(),
            values: Values::default(),
            stage: Stage::Loading(Some(loading)),
            earlier,
            work: None,
            project: Project::default(),
            saved: Project::default(),
            checked: Instant::now(),
            view: review::View::default(),
            translating: None,
            speaking: None,
            asked: Default::default(),
            clip: None,
            download: None,
            error: None,
            fonts,
        })
    })
}

/// Một việc chạy nền có tiến độ.
struct Task<T> {
    control: Arc<Control>,
    thread: Option<JoinHandle<Result<T>>>,
    pace: Pace,
}

impl<T: Send + 'static> Task<T> {
    fn start(context: &egui::Context, job: impl FnOnce(&Control) -> Result<T> + Send + 'static) -> Task<T> {
        let control = Arc::new(Control::default());
        let shared = Arc::clone(&control);
        Task { control, thread: Some(work(context, move || job(&shared))), pace: Pace::default() }
    }

    fn poll(&mut self, context: &egui::Context) -> Option<Result<T>> {
        let result = finished(&mut self.thread);
        if result.is_none() {
            context.request_repaint_after(Duration::from_millis(100));
        }
        result
    }

    /// Huỷ và chờ dọn xong file dở dang.
    fn stop(&mut self) {
        self.control.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, title: &str, hint: &str) {
        let canceling = self.control.is_canceled();
        let progress = self.control.progress();
        let left = self.pace.left(progress);
        ui.add_space(ui.available_height() * 0.35);
        ui.vertical_centered(|ui| {
            ui.label(if canceling { tr("Canceling...", "Đang huỷ...") } else { title });
            ui.add_space(4.0);
            if progress > 0.0 {
                ui.add(egui::ProgressBar::new(progress).desired_width(ui.available_width() * 0.7).fill(ACCENT).text(format!("{:.0}%", progress * 100.0)));
            } else {
                ui.spinner();
            }
            if let Some(left) = left.filter(|_| !canceling) {
                ui.weak(left);
            }
            ui.add_space(12.0);
            ui.weak(hint);
        });
    }
}

type Translations = Arc<Mutex<Vec<(usize, String)>>>;

enum Stage {
    Loading(Option<JoinHandle<Result<Vec<Field>>>>),
    Setup,
    /// `true`: xong thì mở lại việc làm dở thay vì làm từ đầu.
    Missing(Download, bool),
    Analyzing(Task<(Arc<Work>, Project)>),
    Review,
    Exporting(Task<Report>),
    Done { report: Report, text: String },
    Broken(String),
}

struct Studio {
    tool: &'static Tool,
    file: PathBuf,
    given: Vec<(String, String)>,
    fields: Vec<Field>,
    values: Values,
    stage: Stage,
    /// Việc làm dở lần trước với chính file này.
    earlier: Option<Project>,
    work: Option<Arc<Work>>,
    project: Project,
    /// Bản đã ghi ra đĩa.
    saved: Project,
    checked: Instant,
    view: review::View,
    translating: Option<(Task<()>, Translations)>,
    speaking: Option<(usize, Task<Option<speech::Spoken>>)>,
    /// Lời và giọng của câu đang đọc thử.
    asked: (String, String, bool),
    clip: Option<Clip>,
    /// Tải thêm phần bắt chước giọng ngay trong lúc duyệt.
    download: Option<Download>,
    error: Option<String>,
    fonts: fonts::Fonts,
}

enum Press {
    Run,
    Resume,
    Download,
    Cancel,
    Export,
    TranslateAll,
    Back,
    Close,
}

impl Studio {
    fn begin(&mut self, context: &egui::Context, resume: bool) {
        self.error = None;
        let values = match &self.earlier {
            Some(earlier) if resume => Values(earlier.values.clone()),
            _ => {
                remember(self.tool.id, &self.fields, &self.values);
                self.values.clone()
            }
        };
        let missing = components::missing_for(self.tool.id, &values);
        if !missing.is_empty() {
            self.stage = Stage::Missing(Download::new(missing), resume);
            return;
        }
        let (id, file) = (self.tool.id, self.file.clone());
        // Khoá cũ phải nhả ra trước thì mới mở lại được.
        self.work = None;
        self.stage = Stage::Analyzing(Task::start(context, move |control| {
            let work = Work::open(id, &file)?;
            let project = match work.load().filter(|p| resume && !p.lines.is_empty()) {
                Some(project) => project,
                None => dub::analyze(id, &file, &values, &work, (0.0, 1.0), control)?,
            };
            Ok((Arc::new(work), project))
        }));
    }

    fn open_review(&mut self, context: &egui::Context, work: Arc<Work>, project: Project) {
        let texts = project.lines.iter().flat_map(|l| [l.text.clone(), l.translated.clone()]).chain(project.people.iter().map(|p| p.name.clone()));
        self.fonts.ensure(context, texts);
        self.values = Values(project.values.clone());
        self.saved = project.clone();
        self.project = project;
        self.work = Some(work);
        self.view = review::View::default();
        self.stage = Stage::Review;
    }

    fn save(&mut self) {
        if let Some(work) = self.work.as_ref().filter(|_| self.project != self.saved) {
            match work.save(&self.project) {
                Ok(()) => self.saved = self.project.clone(),
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
    }

    /// Dịch các dòng này; dòng nào xong thì hiện ngay.
    fn translate(&mut self, context: &egui::Context, wanted: Vec<usize>) {
        let Some(target) = languages::find(&self.project.target).filter(|_| !wanted.is_empty() && self.translating.is_none()) else { return };
        self.error = None;
        let found = Translations::default();
        let (shared, project, repaint) = (Arc::clone(&found), self.project.clone(), context.clone());
        let task = Task::start(context, move |control| {
            let mut write = |index: usize, text: &str| {
                shared.lock().unwrap_or_else(PoisonError::into_inner).push((index, text.to_owned()));
                repaint.request_repaint();
            };
            dub::translate(&project, target, &wanted, &mut write, (0.0, 1.0), control).map(drop)
        });
        self.translating = Some((task, found));
    }

    fn translate_all(&mut self, context: &egui::Context) {
        let wanted = self.project.lines.iter().enumerate().filter(|(_, l)| !l.edited).map(|(i, _)| i).collect();
        self.translate(context, wanted);
    }

    /// Đọc một câu rồi phát.
    fn speak(&mut self, context: &egui::Context, index: usize) {
        let Some(work) = self.work.clone().filter(|_| self.speaking.is_none()) else { return };
        self.error = None;
        self.clip = None;
        let project = self.project.clone();
        self.asked = review::voicing(&project, &project.lines[index]);
        self.speaking = Some((index, Task::start(context, move |control| Ok(speech::speak(&project, &work, &[index], (0.0, 1.0), control)?.pop().flatten()))));
    }

    fn play(&mut self, context: &egui::Context, index: usize) {
        let line = &self.project.lines[index];
        self.clip = Some(Clip::play(context, &self.file, line.start, line.end - line.start, 1.0));
    }

    fn export(&mut self, context: &egui::Context) {
        let Some(work) = self.work.clone() else { return };
        self.save();
        self.error = None;
        self.clip = None;
        let (id, project) = (self.tool.id, self.project.clone());
        self.stage = Stage::Exporting(Task::start(context, move |control| dub::export(id, &project, &work, (0.0, 1.0), control)));
    }

    fn advance(&mut self, context: &egui::Context) {
        match &mut self.stage {
            Stage::Loading(thread) => match finished(thread) {
                Some(Ok(fields)) => {
                    self.values = Values::defaults(&fields);
                    recall(self.tool.id, &fields, &mut self.values);
                    self.error = crate::set_values(&fields, &mut self.values, std::mem::take(&mut self.given)).err().map(|e| format!("{e:#}"));
                    self.fonts.ensure(context, languages::TARGETS.iter().map(|t| t.label()));
                    self.fields = fields;
                    self.stage = Stage::Setup;
                }
                Some(Err(error)) => self.stage = Stage::Broken(format!("{error:#}")),
                None => {}
            },
            Stage::Missing(download, resume) => {
                let resume = *resume;
                if download.poll(context) {
                    self.begin(context, resume);
                }
            }
            Stage::Analyzing(task) => match task.poll(context) {
                Some(Ok((work, project))) => {
                    self.open_review(context, work, project);
                    context.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
                }
                Some(Err(error)) => {
                    self.error = (!task.control.is_canceled()).then(|| format!("{error:#}"));
                    self.earlier = dub::unfinished(self.tool.id, &self.file);
                    self.stage = Stage::Setup;
                }
                None => {}
            },
            Stage::Exporting(task) => match task.poll(context) {
                Some(Ok(report)) => {
                    let text = report.text.clone();
                    self.stage = Stage::Done { report, text };
                    context.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
                }
                Some(Err(error)) => {
                    self.error = (!task.control.is_canceled()).then(|| format!("{error:#}"));
                    self.stage = Stage::Review;
                }
                None => {}
            },
            _ => {}
        }
        self.advance_review(context);
        if self.checked.elapsed() > Duration::from_secs(3) {
            self.checked = Instant::now();
            self.save();
        }
    }

    fn advance_review(&mut self, context: &egui::Context) {
        if let Some((task, found)) = &mut self.translating {
            let result = task.poll(context);
            let ready = std::mem::take(&mut *found.lock().unwrap_or_else(PoisonError::into_inner));
            self.fonts.ensure(context, ready.iter().map(|(_, text)| text.clone()));
            for (index, text) in ready {
                if let Some(line) = self.project.lines.get_mut(index) {
                    (line.translated, line.edited) = (text, false);
                }
            }
            if let Some(result) = result {
                self.error = result.err().filter(|_| !task.control.is_canceled()).map(|e| format!("{e:#}"));
                self.translating = None;
            }
        }
        if let Some((_, task)) = &mut self.speaking {
            if let Some(result) = task.poll(context) {
                match result {
                    Ok(Some(spoken)) => {
                        // Lời và giọng có thể vừa bị đổi trong lúc đọc; khi đó số đo này không còn đúng cho câu mới.
                        self.view.heard.insert(self.asked.clone(), spoken.seconds());
                        self.clip = Some(Clip::play(context, &spoken.path, 0.0, spoken.seconds(), 1.0));
                    }
                    Ok(None) => {}
                    Err(error) if !task.control.is_canceled() => self.error = Some(format!("{error:#}")),
                    Err(_) => {}
                }
                self.speaking = None;
            }
        }
        if self.download.as_mut().is_some_and(|d| d.poll(context)) {
            self.download = None;
        }
    }

    fn footer(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let mut press = None;
        let mut button = |ui: &mut egui::Ui, strong: bool, enabled: bool, text: &str, action: Press| {
            let button = if strong { primary_button(text) } else { egui::Button::new(text) };
            if ui.add_enabled(enabled, button).clicked() {
                press = Some(action);
            }
        };
        ui.add_space(6.0);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| match &self.stage {
            Stage::Setup => {
                button(ui, true, true, tr("Start", "Bắt đầu"), Press::Run);
                button(ui, false, true, tr("Close", "Đóng"), Press::Close);
            }
            Stage::Missing(download, _) if download.is_running() => download.cancel_button(ui),
            Stage::Missing(..) => {
                button(ui, true, true, tr("Download", "Tải về"), Press::Download);
                button(ui, false, true, tr("Back", "Quay lại"), Press::Back);
            }
            Stage::Analyzing(Task { control, .. }) | Stage::Exporting(Task { control, .. }) => button(ui, false, !control.is_canceled(), tr("Cancel", "Huỷ"), Press::Cancel),
            Stage::Review => {
                let free = self.translating.is_none() && self.speaking.is_none();
                let text = match (self.tool.id, fc_tools::dub::is_subtitles(&self.file)) {
                    ("dub", _) => tr("Make the file", "Xuất file"),
                    _ => tr("Write the subtitles", "Ghi phụ đề"),
                };
                button(ui, true, free && !self.project.lines.is_empty(), text, Press::Export);
                button(ui, false, true, tr("Close", "Đóng"), Press::Close);
                match &self.translating {
                    Some((task, _)) => {
                        button(ui, false, !task.control.is_canceled(), tr("Stop translating", "Dừng dịch"), Press::Cancel);
                        ui.add(egui::ProgressBar::new(task.control.progress()).desired_width(160.0).fill(ACCENT));
                    }
                    None => button(ui, false, free, tr("Translate again", "Dịch lại"), Press::TranslateAll),
                }
                review::summary(ui, &self.project, &self.view);
            }
            Stage::Done { .. } => {
                button(ui, true, true, tr("Close", "Đóng"), Press::Close);
                button(ui, false, true, tr("Back to the lines", "Quay lại lời thoại"), Press::Back);
            }
            _ => button(ui, false, true, tr("Close", "Đóng"), Press::Close),
        });
        ui.add_space(6.0);
        press
    }

    fn act(&mut self, context: &egui::Context, press: Press) {
        match press {
            Press::Run => self.begin(context, false),
            Press::Resume => self.begin(context, true),
            Press::Download => {
                if let Stage::Missing(download, _) = &mut self.stage {
                    download.start(context);
                }
            }
            Press::Cancel => match (&self.stage, &self.translating) {
                (Stage::Analyzing(task), _) => task.control.cancel(),
                (Stage::Exporting(task), _) => task.control.cancel(),
                (_, Some((task, _))) => task.control.cancel(),
                _ => {}
            },
            Press::Export => self.export(context),
            Press::TranslateAll => self.translate_all(context),
            Press::Back => self.stage = if matches!(self.stage, Stage::Done { .. }) { Stage::Review } else { Stage::Setup },
            Press::Close => context.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    fn setup(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let mut press = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(4.0);
            if let Some(earlier) = &self.earlier {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    let target = languages::find(&earlier.target).map_or_else(String::new, |t| t.label());
                    ui.label(RichText::new(tr("You already started on this file.", "File này đã làm dở lần trước.")).strong());
                    ui.label(format!("{} {}, {target}", tr("Lines:", "Số câu:"), earlier.lines.len()));
                    ui.horizontal(|ui| {
                        if ui.add(primary_button(tr("Continue", "Làm tiếp"))).clicked() {
                            press = Some(Press::Resume);
                        }
                        ui.weak(tr("Starting again replaces that work.", "Bắt đầu lại thì bản đó bị thay."));
                    });
                });
                ui.add_space(10.0);
            }
            for field in self.fields.iter().filter(|f| f.is_visible(&self.values)).cloned().collect::<Vec<_>>() {
                let value = self.values.0.entry(field.key.to_owned()).or_default();
                ui.push_id(field.key, |ui| edit(ui, &field, value));
                if field.key == "notes" {
                    ui.weak(tr("For example: Celia and Thom are a couple; keep the name Barley.", "Ví dụ: Celia và Thom là người yêu; giữ nguyên tên Barley."));
                }
                ui.add_space(8.0);
            }
        });
        press
    }
}

fn header(ui: &mut egui::Ui, title: &str, file: &Path, error: &mut Option<String>) {
    ui.add_space(6.0);
    ui.heading(title);
    ui.add(egui::Label::new(RichText::new(file_name(file)).weak()).truncate()).on_hover_text(file.display().to_string());
    let mut hide = false;
    if let Some(error) = error {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(FAILURE, error.as_str());
            hide = ui.small_button("×").clicked();
        });
    }
    if hide {
        *error = None;
    }
    ui.add_space(4.0);
}

impl eframe::App for Studio {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.advance(context);
        egui::TopBottomPanel::top("title").show(context, |ui| header(ui, self.tool.title(), &self.file, &mut self.error));
        let mut press = egui::TopBottomPanel::bottom("actions").show(context, |ui| self.footer(ui)).inner;
        let dubbing = self.tool.id == "dub";
        if matches!(self.stage, Stage::Review) {
            self.show_review(context);
        } else {
            egui::CentralPanel::default().show(context, |ui| match &mut self.stage {
                Stage::Loading(_) => drop(ui.centered_and_justified(|ui| ui.spinner())),
                Stage::Setup => press = press.take().or(self.setup(ui)),
                Stage::Missing(download, _) => download.show(ui, tr("This tool needs", "Công cụ này cần")),
                Stage::Analyzing(task) => task.show(
                    ui,
                    if dub::is_subtitles(&self.file) { tr("Translating...", "Đang dịch...") } else if dubbing { tr("Listening, telling the speakers apart and translating...", "Đang nghe, nhận ra người nói và dịch...") } else { tr("Listening and translating...", "Đang nghe và dịch...") },
                    tr("Next you can check and change every line before the file is made.", "Sau bước này bạn được xem và sửa từng câu trước khi xuất."),
                ),
                Stage::Exporting(task) => task.show(ui, tr("Making the file...", "Đang xuất file..."), if dubbing { tr("Lines already read are kept, so making it again is quicker.", "Câu nào đọc rồi được giữ lại, nên lần xuất sau nhanh hơn.") } else { "" }),
                Stage::Done { report, text } => show_report(ui, report, text),
                Stage::Broken(error) => drop(ui.colored_label(FAILURE, error.as_str())),
                Stage::Review => {}
            });
        }
        if let Some(press) = press {
            self.act(context, press);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.clip = None;
        match &mut self.stage {
            Stage::Analyzing(task) => task.stop(),
            Stage::Exporting(task) => task.stop(),
            _ => {}
        }
        if let Some((task, _)) = &mut self.translating {
            task.stop();
        }
        if let Some((_, task)) = &mut self.speaking {
            task.stop();
        }
        self.save();
    }
}
