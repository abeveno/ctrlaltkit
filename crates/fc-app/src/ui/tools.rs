//! Cửa sổ chung cho mọi công cụ: các ô nhập, tiến độ, rồi kết quả.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread::JoinHandle;

use anyhow::Result;
use eframe::egui::{self, RichText, vec2};
use fc_capture::{effects, tr};
use fc_model::tools::{Selection, Tool};
use fc_model::{Recipe, Settings};
use fc_tools::components::{self, Component};
use fc_tools::{Control, Field, Input, Report, Values, recipe};
use image::RgbaImage;

use super::components::Job;
use super::mask::Painter;
use super::{ACCENT, FAILURE, SUCCESS, file_name, fonts, primary_button, show_in_folder};

/// Việc mà cửa sổ này làm.
#[derive(Clone)]
enum Task {
    Tool(&'static Tool),
    Recipe(Recipe),
}

impl Task {
    /// Rỗng khi là quy trình.
    fn id(&self) -> &'static str {
        if let Task::Tool(tool) = self { tool.id } else { "" }
    }

    fn title(&self) -> &str {
        match self {
            Task::Tool(tool) => tool.title(),
            Task::Recipe(recipe) => recipe.title(),
        }
    }

    /// Mở file để biết có những ô nào.
    fn load(&self, context: &egui::Context, files: &[PathBuf]) -> Stage {
        let (task, files) = (self.clone(), files.to_owned());
        Stage::Loading(Some(work(context, move || match task {
            Task::Tool(tool) => fc_tools::fields(tool.id, &files),
            Task::Recipe(recipe) => recipe::questions(&recipe),
        })))
    }

    /// Thành phần chưa tải mà không có nó thì không mở được, hoặc không chạy được với các lựa chọn này.
    fn missing(&self, values: Option<&Values>) -> Option<Stage> {
        let component = match (self, values) {
            (Task::Tool(tool), None) => components::needed_by(tool.id),
            (Task::Tool(tool), Some(values)) => components::needed_for(tool.id, values),
            (Task::Recipe(recipe), _) => recipe::missing_component(recipe),
        };
        let component = component.filter(|c| components::state(c) != components::State::Ready)?;
        Some(Stage::Missing { component, size: components::missing_size(component), job: None, error: None })
    }
}

pub fn run(id: &str, files: Vec<PathBuf>, given: Vec<(String, String)>) -> ExitCode {
    let Some(tool) = fc_model::tools::find(id) else { return ExitCode::from(2) };
    let size = if is_painted(id) { [1100.0, 740.0] } else if has_preview(id) { [940.0, 640.0] } else { [600.0, 560.0] };
    open_task(Task::Tool(tool), size, files, given)
}

pub fn run_recipe(recipe: Recipe, files: Vec<PathBuf>) -> ExitCode {
    open_task(Task::Recipe(recipe), [640.0, 520.0], files, Vec::new())
}

fn open_task(task: Task, size: [f32; 2], files: Vec<PathBuf>, given: Vec<(String, String)>) -> ExitCode {
    let title = window_title(&task);
    super::open_window(&title, size, move |context| {
        let mut fonts = fonts::Fonts::install(context);
        fonts.ensure(context, files.iter().map(|f| f.to_string_lossy().into_owned()).chain([task.title().to_owned()]));
        let stage = task.missing(None).unwrap_or_else(|| task.load(context, &files));
        let preview = has_preview(task.id()).then(|| Preview::start(context, task.id(), &files[0]));
        let pinned = Settings::load().is_ok_and(|s| s.pinned.iter().any(|p| p == task.id()));
        Box::new(Window { task, files, given, fields: Vec::new(), values: Values::default(), stage, preview, pinned, fonts })
    })
}

fn window_title(task: &Task) -> String {
    format!("{} - Ctrl-Alt-Kit", task.title())
}

/// Tô thẳng lên ảnh, nên ảnh cần thật to.
fn is_painted(id: &str) -> bool {
    id == "erase-object"
}

fn has_preview(id: &str) -> bool {
    matches!(id, "crop-ratio" | "add-logo" | "burn-subtitles") || is_painted(id)
}

pub fn work<T: Send + 'static>(context: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    let context = context.clone();
    std::thread::spawn(move || {
        let result = work();
        context.request_repaint();
        result
    })
}

/// Lấy kết quả nếu luồng đã xong.
pub fn finished<T>(thread: &mut Option<JoinHandle<Result<T>>>) -> Option<Result<T>> {
    thread.as_ref().filter(|t| t.is_finished())?;
    Some(thread.take()?.join().unwrap_or_else(|_| Err(anyhow::anyhow!(tr("The task stopped unexpectedly.", "Việc bị dừng đột ngột.")))))
}

enum Stage {
    Loading(Option<JoinHandle<Result<Vec<Field>>>>),
    Form { error: Option<String> },
    Running { control: Arc<Control>, thread: Option<JoinHandle<Result<Report>>>, canceling: bool, pace: Pace },
    Done { report: Report, text: String },
    /// Chưa có mô hình mà công cụ cần.
    Missing { component: &'static Component, size: u64, job: Option<Job>, error: Option<String> },
    /// Không mở được file để biết có những ô nào.
    Broken(String),
}

/// Đoán thời gian còn lại của việc dài.
#[derive(Default)]
struct Pace {
    /// Lúc tiến độ bắt đầu nhích. Việc làm tiếp từ lần trước bắt đầu từ giữa chừng nên không tính từ 0.
    from: Option<(std::time::Instant, f32)>,
}

impl Pace {
    fn left(&mut self, progress: f32) -> Option<String> {
        if progress < 0.03 {
            return None;
        }
        let (start, first) = *self.from.get_or_insert((std::time::Instant::now(), progress));
        let elapsed = start.elapsed().as_secs_f32();
        if elapsed < 20.0 || progress - first < 0.005 {
            return None;
        }
        let minutes = (elapsed * (1.0 - progress) / (progress - first) / 60.0).ceil() as u32;
        (minutes > 1).then(|| {
            let time = if minutes >= 60 { format!("{} {} {}", minutes / 60, tr("h", "giờ"), minutes % 60) } else { minutes.to_string() };
            format!("{} {time} {}", tr("About", "Còn khoảng"), tr("min left", "phút"))
        })
    }
}

struct Window {
    task: Task,
    files: Vec<PathBuf>,
    /// Giá trị đưa vào từ dòng lệnh, đè lên giá trị đã nhớ.
    given: Vec<(String, String)>,
    fields: Vec<Field>,
    values: Values,
    stage: Stage,
    preview: Option<Preview>,
    /// Công cụ này đang đứng đầu menu chuột phải.
    pinned: bool,
    fonts: fonts::Fonts,
}

impl Window {
    fn start(&mut self, context: &egui::Context) {
        match &mut self.task {
            Task::Tool(tool) => remember(tool.id, &self.fields, &self.values),
            Task::Recipe(recipe) if !self.fields.is_empty() => {
                recipe::answer(recipe, &self.values);
                // File vừa chọn được ghi vào quy trình để lần sau khỏi hỏi. Không ghi được thì lần này vẫn chạy.
                let _ = Settings::change(|s| {
                    if let Some(saved) = s.recipes.iter_mut().find(|r| r.name == recipe.name) {
                        recipe::answer(saved, &self.values);
                    }
                });
            }
            Task::Recipe(_) => {}
        }
        if let Some(missing) = self.task.missing(Some(&self.values)) {
            self.stage = missing;
            return;
        }
        let control = Arc::new(Control::default());
        let (shared, task, files, values) = (Arc::clone(&control), self.task.clone(), self.files.clone(), self.values.clone());
        let thread = work(context, move || match task {
            Task::Tool(tool) => fc_tools::run(tool.id, &files, &values, &shared),
            Task::Recipe(recipe) => recipe::run(&recipe, &files, &shared),
        });
        self.stage = Stage::Running { control, thread: Some(thread), canceling: false, pace: Pace::default() };
    }

    /// Công cụ đọc bằng giọng của Windows dễ bị nhầm với audiobook giọng AI: file nào làm được cả hai thì mời đổi sang.
    fn ai_voice(&self) -> Option<&'static Tool> {
        let tool = fc_model::tools::find("audiobook").filter(|_| self.task.id() == "read-aloud")?;
        tool.accepts(&Selection::of(&self.files)).then_some(tool)
    }

    /// Đổi sang công cụ khác cho cùng những file này, ngay trong cửa sổ.
    fn switch_to(&mut self, context: &egui::Context, tool: &'static Tool) {
        self.task = Task::Tool(tool);
        self.fields.clear();
        self.stage = self.task.load(context, &self.files);
        self.pinned = Settings::load().is_ok_and(|s| s.pinned.iter().any(|p| p == tool.id));
        context.send_viewport_cmd(egui::ViewportCommand::Title(window_title(&self.task)));
    }

    fn advance(&mut self, context: &egui::Context) {
        match &mut self.stage {
            Stage::Loading(thread) => match finished(thread) {
                Some(Ok(fields)) => {
                    self.values = Values::defaults(&fields);
                    recall(self.task.id(), &fields, &mut self.values);
                    let error = crate::set_values(&fields, &mut self.values, std::mem::take(&mut self.given)).err().map(|e| format!("{e:#}"));
                    self.fonts.ensure(context, fields.iter().filter_map(|f| if let Input::Many(options) = &f.input { Some(options.concat()) } else { None }));
                    self.fields = fields;
                    self.stage = Stage::Form { error };
                    // Không có gì để chọn thì làm luôn.
                    if self.fields.is_empty() {
                        self.start(context);
                    }
                }
                Some(Err(error)) => self.stage = Stage::Broken(format!("{error:#}")),
                None => {}
            },
            Stage::Missing { size, job, error, component } => match job.as_mut().and_then(|j| j.poll(context)) {
                Some(Ok(())) if components::state(component) == components::State::Ready => self.stage = self.task.load(context, &self.files),
                Some(result) => {
                    *job = None;
                    *error = result.err();
                    *size = components::missing_size(component);
                }
                None => {}
            },
            Stage::Running { control, thread, .. } => match finished(thread) {
                Some(Ok(report)) => {
                    self.fonts.ensure(context, std::iter::once(report.text.clone()));
                    let text = report.text.clone();
                    self.stage = Stage::Done { report, text };
                    context.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
                }
                Some(Err(_)) if control.is_canceled() && !self.fields.is_empty() => self.stage = Stage::Form { error: None },
                Some(Err(error)) if self.fields.is_empty() => self.stage = Stage::Broken(format!("{error:#}")),
                Some(Err(error)) => self.stage = Stage::Form { error: Some(format!("{error:#}")) },
                None => context.request_repaint_after(std::time::Duration::from_millis(100)),
            },
            _ => {}
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.heading(self.task.title());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.pin_button(ui));
        });
        if let Task::Recipe(recipe) = &self.task {
            let steps: Vec<_> = recipe.steps.iter().map(|s| s.tool().map_or(s.tool.as_str(), |t| t.title())).collect();
            ui.label(steps.join("  >  "));
        }
        let names: Vec<String> = self.files.iter().take(30).map(|f| file_name(f)).collect();
        let summary = if self.files.len() == 1 { names[0].clone() } else { format!("{} {}: {}", self.files.len(), tr("items", "mục"), names.join(", ")) };
        let all = self.files.iter().take(30).map(|f| f.display().to_string()).collect::<Vec<_>>().join("\n");
        ui.add(egui::Label::new(RichText::new(summary).weak()).truncate()).on_hover_text(all);
        ui.add_space(4.0);
    }

    fn pin_button(&mut self, ui: &mut egui::Ui) {
        let id = self.task.id();
        if id.is_empty() {
            return;
        }
        let text = if self.pinned { tr("Unpin", "Bỏ ghim") } else { tr("Pin", "Ghim") };
        let hint = tr("Pinned tools come first in the right-click menu.", "Công cụ đã ghim đứng đầu menu chuột phải.");
        if ui.button(text).on_hover_text(hint).clicked() && Settings::change(|s| s.pin(id, !self.pinned)).is_ok() {
            self.pinned = !self.pinned;
        }
    }

    fn footer(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        enum Press {
            Download,
            Run,
            Cancel,
            Back,
            Close,
        }
        let mut press = None;
        ui.add_space(6.0);
        // Bó trong đúng một hàng, nếu không bố cục này chiếm hết chiều cao cửa sổ.
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            match &self.stage {
                Stage::Form { .. } => {
                    if ui.add(primary_button(tr("Run", "Thực hiện"))).clicked() {
                        press = Some(Press::Run);
                    }
                    if ui.button(tr("Close", "Đóng")).clicked() {
                        press = Some(Press::Close);
                    }
                }
                Stage::Running { canceling, .. } => {
                    if ui.add_enabled(!canceling, egui::Button::new(tr("Cancel", "Huỷ"))).clicked() {
                        press = Some(Press::Cancel);
                    }
                }
                Stage::Done { .. } => {
                    if ui.add(primary_button(tr("Close", "Đóng"))).clicked() {
                        press = Some(Press::Close);
                    }
                    if !self.fields.is_empty() && ui.button(tr("Back", "Quay lại")).clicked() {
                        press = Some(Press::Back);
                    }
                }
                Stage::Missing { job: Some(job), .. } => job.cancel_button(ui),
                Stage::Missing { .. } => {
                    if ui.add(primary_button(tr("Download", "Tải về"))).clicked() {
                        press = Some(Press::Download);
                    }
                    if ui.button(tr("Close", "Đóng")).clicked() {
                        press = Some(Press::Close);
                    }
                }
                _ => {
                    if ui.button(tr("Close", "Đóng")).clicked() {
                        press = Some(Press::Close);
                    }
                }
            }
        });
        ui.add_space(6.0);
        // Enter chạy luôn, trừ khi đang gõ trong ô nhiều dòng; Esc đóng khi không có việc dở.
        let typing = context.memory(|m| m.focused().is_some());
        if matches!(self.stage, Stage::Form { .. }) && !typing && context.input(|i| i.key_pressed(egui::Key::Enter)) {
            press = Some(Press::Run);
        }
        if !matches!(self.stage, Stage::Running { .. } | Stage::Missing { job: Some(_), .. }) && !typing && context.input(|i| i.key_pressed(egui::Key::Escape)) {
            press = Some(Press::Close);
        }
        match press {
            Some(Press::Run) => self.start(context),
            Some(Press::Download) => {
                if let Stage::Missing { component, job, error, .. } = &mut self.stage {
                    *error = None;
                    *job = Some(Job::start(context, component));
                }
            }
            Some(Press::Close) => context.send_viewport_cmd(egui::ViewportCommand::Close),
            Some(Press::Back) => self.stage = Stage::Form { error: None },
            Some(Press::Cancel) => {
                if let Stage::Running { control, canceling, .. } = &mut self.stage {
                    control.cancel();
                    *canceling = true;
                }
            }
            None => {}
        }
    }
}

impl eframe::App for Window {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.advance(context);
        egui::TopBottomPanel::top("tool").show(context, |ui| self.header(ui));
        egui::TopBottomPanel::bottom("actions").show(context, |ui| self.footer(context, ui));
        if matches!(self.stage, Stage::Form { .. }) {
            if let Some(preview) = &mut self.preview {
                if is_painted(self.task.id()) {
                    preview.update(context, self.task.id(), &Values::default());
                    let mask = self.values.0.entry("mask".into()).or_default();
                    egui::SidePanel::right("preview").exact_width(context.screen_rect().width() * 0.78).resizable(false).show(context, |ui| preview.paint(ui, mask));
                } else {
                    preview.update(context, self.task.id(), &self.values);
                    egui::SidePanel::right("preview").exact_width(context.screen_rect().width() * 0.52).resizable(false).show(context, |ui| preview.show(ui));
                }
            }
        }
        let ai_voice = self.ai_voice();
        let mut switch = false;
        egui::CentralPanel::default().show(context, |ui| match &mut self.stage {
            Stage::Loading(_) => {
                ui.centered_and_justified(|ui| ui.spinner());
            }
            Stage::Missing { component, size, job, error } => {
                ui.add_space(12.0);
                let needs = if matches!(self.task, Task::Recipe(_)) { tr("This recipe needs the component", "Quy trình này cần thành phần") } else { tr("This tool needs the component", "Công cụ này cần thành phần") };
                ui.label(RichText::new(format!("{needs} \"{}\"", component.name())).strong());
                ui.label(format!("{} {}.", tr("It has not been downloaded yet. Size:", "Máy chưa có phần này. Dung lượng cần tải:"), fc_tools::output::readable_size(*size)));
                ui.label(tr(
                    "It runs on this computer; your files are not sent anywhere. You can remove it in Settings > Components.",
                    "Nó chạy ngay trên máy này, không gửi file đi đâu. Khi không cần nữa, xoá trong Cài đặt > Thành phần.",
                ));
                ui.hyperlink_to(tr("Where it comes from", "Xem nguồn"), component.page);
                ui.add_space(8.0);
                if let Some(job) = job {
                    job.show(ui, ui.available_width());
                }
                if let Some(error) = error {
                    ui.colored_label(FAILURE, error.as_str());
                }
            }
            Stage::Broken(error) => {
                ui.add_space(8.0);
                ui.colored_label(FAILURE, error.as_str());
            }
            Stage::Form { error } => {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.add_space(4.0);
                    if let Some(error) = error {
                        ui.colored_label(FAILURE, error.as_str());
                        ui.add_space(6.0);
                    }
                    if ai_voice.is_some() {
                        ui.horizontal_wrapped(|ui| {
                            ui.weak(tr("These voices come with Windows. AI voices sound more natural.", "Đây là giọng có sẵn của Windows. Giọng AI nghe tự nhiên hơn."));
                            switch = ui.button(tr("Use an AI voice", "Dùng giọng AI")).clicked();
                        });
                        ui.add_space(8.0);
                    }
                    for field in &self.fields {
                        if field.is_visible(&self.values) {
                            let value = self.values.0.entry(field.key.to_owned()).or_default();
                            ui.push_id(field.key, |ui| edit(ui, field, value));
                            ui.add_space(8.0);
                        }
                    }
                });
            }
            Stage::Running { control, canceling, pace, .. } => {
                let progress = control.progress();
                let left = pace.left(progress);
                ui.add_space(ui.available_height() * 0.35);
                ui.vertical_centered(|ui| {
                    ui.label(if *canceling { tr("Canceling...", "Đang huỷ...") } else { tr("Working...", "Đang làm...") });
                    ui.add_space(4.0);
                    if progress > 0.0 {
                        ui.add(egui::ProgressBar::new(progress).desired_width(ui.available_width() * 0.8).fill(ACCENT).text(format!("{:.0}%", progress * 100.0)));
                    } else {
                        ui.spinner();
                    }
                    if let Some(left) = left.filter(|_| !*canceling) {
                        ui.weak(left);
                    }
                    if self.task.id() == "audiobook" {
                        ui.add_space(12.0);
                        ui.weak(tr(
                            "You can stop at any time. The part already read is kept for 14 days; run the tool again with the same voice to continue.",
                            "Dừng lúc nào cũng được. Phần đã đọc được giữ 14 ngày; chạy lại với cùng giọng đọc là làm tiếp.",
                        ));
                    }
                });
            }
            Stage::Done { report, text } => show_report(ui, report, text),
        });
        if let Some(tool) = ai_voice.filter(|_| switch) {
            self.switch_to(context, tool);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Stage::Running { control, thread, .. } = &mut self.stage {
            control.cancel();
            // Chờ dọn xong file dở dang.
            if let Some(thread) = thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// Vẽ một ô nhập.
pub fn edit(ui: &mut egui::Ui, field: &Field, value: &mut String) {
    if field.input == Input::Switch {
        let mut on = value == "true";
        if ui.checkbox(&mut on, field.label).changed() {
            *value = on.to_string();
        }
        return;
    }
    ui.label(RichText::new(field.label).strong());
    let width = ui.available_width().min(460.0);
    match &field.input {
        Input::Choice(options) => {
            if options.len() > 1 && options.iter().all(|(_, label)| label.chars().count() <= 6) {
                ui.horizontal_wrapped(|ui| {
                    for (key, label) in options {
                        let button = if value == key { primary_button(label) } else { egui::Button::new(label.as_str()) };
                        if ui.add(button.min_size(vec2(52.0, 0.0))).clicked() {
                            value.clone_from(key);
                        }
                    }
                });
            } else if options.len() <= 5 {
                for (key, label) in options {
                    if ui.radio(value == key, label).clicked() {
                        value.clone_from(key);
                    }
                }
            } else {
                let current = options.iter().find(|(key, _)| key == value).map_or("", |(_, label)| label.as_str());
                egui::ComboBox::from_id_salt("choice").width(width).height(320.0).selected_text(current).show_ui(ui, |ui| {
                    for (key, label) in options {
                        ui.selectable_value(value, key.clone(), label);
                    }
                });
            }
        }
        Input::Many(options) => {
            let mut chosen: Vec<&String> = options.iter().filter(|o| value.lines().any(|v| v == **o)).collect();
            let mut changed = false;
            egui::ScrollArea::vertical().max_height(170.0).auto_shrink([false, true]).show(ui, |ui| {
                if options.is_empty() {
                    ui.weak(tr("(none)", "(không có)"));
                }
                for option in options {
                    let mut on = chosen.contains(&option);
                    if ui.checkbox(&mut on, option).changed() {
                        changed = true;
                        if on { chosen.push(option) } else { chosen.retain(|c| *c != option) }
                    }
                }
            });
            if changed {
                *value = options.iter().filter(|o| chosen.contains(o)).cloned().collect::<Vec<_>>().join("\n");
            }
        }
        Input::Number { min, max, step, unit } => {
            let mut number = value.trim().parse::<f64>().unwrap_or(*min);
            let suffix = if *unit == "x" || *unit == "%" || unit.is_empty() { (*unit).to_owned() } else { format!(" {unit}") };
            let decimals = if step.fract() == 0.0 { 0 } else { 1 };
            let changed = if *max - *min <= 100.0 {
                ui.spacing_mut().slider_width = 220.0;
                ui.add(egui::Slider::new(&mut number, *min..=*max).step_by(*step).suffix(suffix).max_decimals(decimals)).changed()
            } else {
                ui.add(egui::DragValue::new(&mut number).range(*min..=*max).speed(*step).suffix(suffix).max_decimals(decimals)).changed()
            };
            if changed {
                *value = number.to_string();
            }
        }
        Input::Text(hint) => drop(ui.add(egui::TextEdit::singleline(value).hint_text(*hint).desired_width(width))),
        Input::Password => drop(ui.add(egui::TextEdit::singleline(value).password(true).desired_width(width.min(280.0)))),
        Input::Lines => drop(ui.add(egui::TextEdit::multiline(value).desired_width(width).desired_rows(5))),
        Input::File(_) | Input::Folder => {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(value).desired_width((width - 110.0).max(120.0)));
                if ui.button(tr("Choose...", "Chọn...")).clicked() {
                    let mut dialog = rfd::FileDialog::new();
                    if let Some(folder) = Path::new(value.as_str()).parent().filter(|p| p.is_dir()) {
                        dialog = dialog.set_directory(folder);
                    }
                    let picked = match &field.input {
                        Input::File(extensions) => dialog.add_filter(tr("Files", "File"), extensions).pick_file(),
                        _ => dialog.pick_folder(),
                    };
                    if let Some(path) = picked {
                        *value = path.display().to_string();
                    }
                }
            });
        }
        Input::Grid => {
            egui::Grid::new("grid").spacing([4.0, 4.0]).show(ui, |ui| {
                for index in 0..9 {
                    let chosen = value.parse() == Ok(index);
                    let (rect, response) = ui.allocate_exact_size(vec2(38.0, 26.0), egui::Sense::click());
                    let visuals = ui.style().interact_selectable(&response, chosen);
                    ui.painter().rect(rect, 3.0, if chosen { ACCENT } else { visuals.weak_bg_fill }, visuals.bg_stroke, egui::StrokeKind::Inside);
                    ui.painter().circle_filled(rect.center(), 3.0, if chosen { egui::Color32::WHITE } else { ui.visuals().weak_text_color() });
                    if response.clicked() {
                        *value = index.to_string();
                    }
                    if index % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
        }
        Input::Mask => {
            ui.label(tr("Paint with the brush or draw a rectangle on the picture. Cover the whole thing, its shadow too.", "Dùng cọ hoặc kéo khung ngay trên ảnh. Tô kín cả vật và bóng của nó."));
        }
        Input::Switch => {}
    }
}

fn show_report(ui: &mut egui::Ui, report: &Report, text: &mut String) {
    ui.add_space(4.0);
    if report.errors.is_empty() {
        ui.colored_label(SUCCESS, RichText::new(tr("Done", "Xong")).strong().size(17.0));
    } else {
        egui::ScrollArea::vertical().id_salt("errors").max_height(130.0).auto_shrink([false, true]).show(ui, |ui| {
            report.errors.iter().for_each(|e| drop(ui.colored_label(FAILURE, e)));
        });
    }
    egui::ScrollArea::vertical().id_salt("notes").max_height(150.0).auto_shrink([false, true]).show(ui, |ui| {
        report.notes.iter().for_each(|n| drop(ui.label(n)));
    });
    if !report.files.is_empty() {
        ui.add_space(4.0);
        let height = if text.is_empty() { ui.available_height() - 8.0 } else { 90.0 };
        egui::ScrollArea::vertical().id_salt("files").max_height(height).auto_shrink([false, true]).show_rows(ui, 26.0, report.files.len(), |ui, rows| {
            for path in &report.files[rows] {
                ui.horizontal(|ui| {
                    if ui.button(tr("Open", "Mở")).clicked() {
                        open(path);
                    }
                    if ui.button(tr("Show in folder", "Mở thư mục")).clicked() {
                        show_in_folder(path);
                    }
                    ui.add(egui::Label::new(file_name(path)).truncate()).on_hover_text(path.display().to_string());
                });
            }
        });
    }
    if text.is_empty() {
        return;
    }
    ui.add_space(4.0);
    if ui.button(tr("Copy the text", "Chép chữ")).clicked() {
        ui.ctx().copy_text(text.clone());
    }
    egui::ScrollArea::both().id_salt("text").auto_shrink(false).show(ui, |ui| {
        // Sửa được để bôi chọn và chỉnh trước khi chép; file đã lưu không đổi theo.
        ui.add(egui::TextEdit::multiline(text).code_editor().desired_width(f32::INFINITY).desired_rows(8));
    });
}

#[cfg(not(windows))]
pub fn open(path: &Path) {
    let _ = std::process::Command::new("/usr/bin/open").arg(path).spawn();
}

#[cfg(windows)]
pub fn open(path: &Path) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, w};
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL) };
}

/// Ảnh đầu tiên sau khi áp dụng các ô đang chọn, tính trên bản thu nhỏ ở luồng riêng.
struct Preview {
    source: Option<JoinHandle<Result<RgbaImage>>>,
    image: Option<Arc<RgbaImage>>,
    drawing: Option<JoinHandle<Result<Option<RgbaImage>>>>,
    drawn: Option<Values>,
    texture: Option<egui::TextureHandle>,
    error: Option<String>,
    painter: Painter,
}

impl Preview {
    fn start(context: &egui::Context, id: &'static str, file: &Path) -> Preview {
        let file = file.to_owned();
        let source = work(context, move || {
            let _com = fc_engine::platform::ComGuard::multithreaded();
            let image = if id == "burn-subtitles" { fc_tools::captions::frame(&file)? } else { fc_tools::picture::decode(&file)?.image.into_rgba8() };
            let scale = 1400.0 / image.width().max(image.height()) as f32;
            Ok(if scale < 1.0 { effects::resize(&image, ((image.width() as f32 * scale) as u32).max(1), ((image.height() as f32 * scale) as u32).max(1)) } else { image })
        });
        Preview { source: Some(source), image: None, drawing: None, drawn: None, texture: None, error: None, painter: Painter::default() }
    }

    fn update(&mut self, context: &egui::Context, id: &'static str, values: &Values) {
        match finished(&mut self.source) {
            Some(Ok(image)) => self.image = Some(Arc::new(image)),
            Some(Err(error)) => self.error = Some(format!("{error:#}")),
            None => {}
        }
        if let Some(Ok(result)) = finished(&mut self.drawing) {
            // Chưa chọn logo thì xem ảnh gốc.
            let picture = result.as_ref().or(self.image.as_deref());
            self.texture = picture.map(|picture| {
                let picture = egui::ColorImage::from_rgba_unmultiplied([picture.width() as usize, picture.height() as usize], picture.as_raw());
                context.load_texture("preview", picture, egui::TextureOptions::LINEAR)
            });
        }
        if let Some(image) = self.image.as_ref().filter(|_| self.drawing.is_none() && self.drawn.as_ref() != Some(values)) {
            let (image, values) = (Arc::clone(image), values.clone());
            self.drawn = Some(values.clone());
            self.drawing = Some(work(context, move || Ok(fc_tools::picture::preview(id, &image, &values))));
        }
    }

    fn paint(&mut self, ui: &mut egui::Ui, mask: &mut String) {
        match &self.texture {
            Some(texture) => self.painter.show(ui, texture, mask),
            None => self.show(ui),
        }
    }

    fn show(&self, ui: &mut egui::Ui) {
        ui.centered_and_justified(|ui| {
            if let Some(error) = &self.error {
                ui.colored_label(FAILURE, error);
            } else if let Some(texture) = &self.texture {
                ui.add(egui::Image::new(texture).max_size(ui.available_size() - vec2(16.0, 16.0)));
            } else {
                ui.spinner();
            }
        });
    }
}

type Memory = BTreeMap<String, BTreeMap<String, String>>;

fn memory_path() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Tools.json"))
}

fn read_memory() -> Memory {
    memory_path().and_then(|p| std::fs::read(p).ok()).and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

/// Đặt lại các giá trị dùng lần trước; giá trị không còn hợp lệ thì bỏ qua.
fn recall(id: &str, fields: &[Field], values: &mut Values) {
    for (key, value) in read_memory().remove(id).unwrap_or_default() {
        if fields.iter().any(|f| f.key == key && !f.transient) {
            let _ = values.set(fields, &key, &value);
        }
    }
}

fn remember(id: &str, fields: &[Field], values: &Values) {
    keep(id, fields.iter().filter(|f| !f.transient).map(|f| (f.key.to_owned(), values.text(f.key).to_owned())).collect());
}

/// Preset dùng lần trước cho loại file này.
pub fn last_preset(extension: &str) -> Option<String> {
    read_memory().remove("conversion")?.remove(extension)
}

pub fn remember_preset(extension: &str, name: &str) {
    let mut kept = read_memory().remove("conversion").unwrap_or_default();
    kept.insert(extension.to_owned(), name.to_owned());
    keep("conversion", kept);
}

fn keep(id: &str, kept: BTreeMap<String, String>) {
    let mut memory = read_memory();
    if kept.is_empty() || memory.get(id) == Some(&kept) {
        return;
    }
    memory.insert(id.to_owned(), kept);
    let Some(path) = memory_path() else { return };
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let write = || -> Result<()> {
        path.parent().map(std::fs::create_dir_all).transpose()?;
        std::fs::write(&temporary, serde_json::to_vec_pretty(&memory)?)?;
        std::fs::rename(&temporary, &path)?;
        Ok(())
    };
    // Không nhớ được lựa chọn thì vẫn làm việc bình thường.
    let _ = write();
}
