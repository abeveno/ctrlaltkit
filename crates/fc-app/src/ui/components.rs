//! Tải và xoá các thành phần (mô hình AI). Dùng trong trang Cài đặt và trong cửa sổ công cụ khi thiếu mô hình.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::Result;
use eframe::egui::{self, RichText};
use fc_capture::tr;
use fc_tools::Control;
use fc_tools::components::{self, Component, State};
use fc_tools::output::readable_size;

use super::{ACCENT, FAILURE, SUCCESS, primary_button};

/// Từ điển bộ gõ đang mở trong chương trình nền thì Windows không cho xoá hay thay.
fn release(component: &Component) {
    #[cfg(windows)]
    if component.id.starts_with("typing-") {
        crate::service::release_dictionary();
    }
    #[cfg(not(windows))]
    let _ = component;
}

/// Một lượt tải chạy nền.
pub struct Job {
    pub component: &'static Component,
    size: u64,
    control: Arc<Control>,
    thread: Option<JoinHandle<Result<()>>>,
}

impl Job {
    pub fn start(context: &egui::Context, component: &'static Component) -> Job {
        let control = Arc::new(Control::default());
        let shared = Arc::clone(&control);
        let thread = super::tools::work(context, move || {
            release(component);
            components::install(component, &shared)
        });
        Job { component, size: components::missing_size(component), control, thread: Some(thread) }
    }

    /// `Some` khi đã xong; huỷ thì không coi là lỗi.
    pub fn poll(&mut self, context: &egui::Context) -> Option<Result<(), String>> {
        let Some(result) = super::tools::finished(&mut self.thread) else {
            context.request_repaint_after(Duration::from_millis(200));
            return None;
        };
        Some(result.or_else(|e| if self.control.is_canceled() { Ok(()) } else { Err(format!("{e:#}")) }))
    }

    pub fn show(&self, ui: &mut egui::Ui, width: f32) {
        let progress = self.control.progress();
        let text = if self.control.is_canceled() {
            tr("Canceling...", "Đang huỷ...").to_owned()
        } else if progress >= 1.0 {
            tr("Checking...", "Đang kiểm tra...").to_owned()
        } else {
            format!("{} / {}", readable_size((self.size as f64 * progress as f64) as u64), readable_size(self.size))
        };
        ui.add(egui::ProgressBar::new(progress).desired_width(width).fill(ACCENT).text(text));
    }

    pub fn cancel_button(&self, ui: &mut egui::Ui) {
        if ui.add_enabled(!self.control.is_canceled(), egui::Button::new(tr("Cancel", "Huỷ"))).clicked() {
            self.control.cancel();
        }
    }
}

/// Tải lần lượt mọi thành phần mà một việc đang cần.
pub struct Download {
    components: Vec<&'static Component>,
    size: u64,
    job: Option<Job>,
    error: Option<String>,
    stopped: bool,
}

impl Download {
    pub fn new(components: Vec<&'static Component>) -> Download {
        Download { size: components::total_missing_size(&components), components, job: None, error: None, stopped: false }
    }

    pub fn is_running(&self) -> bool {
        self.job.is_some()
    }

    pub fn start(&mut self, context: &egui::Context) {
        self.error = None;
        self.stopped = false;
        self.job = self.components.first().map(|c| Job::start(context, c));
    }

    /// `true` khi đã có đủ.
    pub fn poll(&mut self, context: &egui::Context) -> bool {
        if let Some(job) = &mut self.job {
            let Some(result) = job.poll(context) else { return false };
            self.stopped = job.control.is_canceled();
            self.job = None;
            self.error = result.err();
            self.components.retain(|c| components::state(c) != State::Ready);
            self.size = components::total_missing_size(&self.components);
            if self.error.is_none() && !self.stopped {
                self.start(context);
            }
        }
        self.components.is_empty()
    }

    /// `needs` là câu mở đầu, ví dụ "Công cụ này cần".
    pub fn show(&self, ui: &mut egui::Ui, needs: &str) {
        ui.add_space(12.0);
        let one = self.components.len() == 1;
        ui.label(RichText::new(needs).strong());
        for component in &self.components {
            ui.horizontal(|ui| {
                ui.label(format!("•  {}", component.name())).on_hover_text(component.purpose());
                ui.weak(readable_size(components::missing_size(component)));
                ui.hyperlink_to(tr("Where it comes from", "Xem nguồn"), component.page);
            });
        }
        let size = if one { tr("It has not been downloaded yet. Size:", "Máy chưa có phần này. Dung lượng cần tải:") } else { tr("They have not been downloaded yet. Total size:", "Máy chưa có các phần này. Tổng dung lượng cần tải:") };
        ui.label(format!("{size} {}.", readable_size(self.size)));
        ui.label(tr(
            "It runs on this computer; your files are not sent anywhere. You can remove it in Settings > Components.",
            "Nó chạy ngay trên máy này, không gửi file đi đâu. Khi không cần nữa, xoá trong Cài đặt > Thành phần.",
        ));
        ui.add_space(8.0);
        if let Some(job) = &self.job {
            ui.label(job.component.name());
            job.show(ui, ui.available_width());
        }
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error.as_str());
        }
    }

    pub fn cancel_button(&self, ui: &mut egui::Ui) {
        if let Some(job) = &self.job {
            job.cancel_button(ui);
        }
    }
}

struct Row {
    component: &'static Component,
    state: State,
    disk: u64,
    missing: u64,
}

/// Trang liệt kê. Nằm ngoài màn hình cài đặt để vẫn tải tiếp khi người dùng quay về màn hình chính.
#[derive(Default)]
pub struct Panel {
    rows: Vec<Row>,
    total: u64,
    leftover: u64,
    job: Option<Job>,
    waiting: VecDeque<&'static Component>,
    errors: HashMap<&'static str, String>,
    /// Vừa bấm Xoá, chờ bấm lần nữa.
    confirming: Option<&'static str>,
}

enum Press {
    Install(&'static Component),
    Unqueue(&'static Component),
    AskRemove(&'static Component),
    KeepIt,
    Remove(&'static Component),
    CleanUp,
}

impl Panel {
    /// Đọc lại ổ đĩa: cửa sổ khác có thể vừa tải hoặc xoá.
    pub fn refresh(&mut self) {
        self.rows = components::offered()
            .into_iter()
            .map(|c| Row { component: c, state: components::state(c), disk: components::disk_size(c), missing: components::missing_size(c) })
            .collect();
        self.total = components::total_disk_size();
        self.leftover = components::leftover_size();
    }

    /// Gọi ở mọi màn hình để hàng đợi vẫn chạy.
    pub fn advance(&mut self, context: &egui::Context) {
        if let Some(job) = &mut self.job {
            let Some(result) = job.poll(context) else { return };
            let id = job.component.id;
            self.job = None;
            #[cfg(windows)]
            if id.starts_with("typing-") {
                let _ = crate::service::reload();
            }
            if let Err(error) = result {
                self.errors.insert(id, error);
            }
            self.refresh();
        }
        if let Some(next) = self.waiting.pop_front() {
            self.job = Some(Job::start(context, next));
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        if self.rows.is_empty() {
            self.refresh();
        }
        let mut press = None;
        ui.add_space(4.0);
        ui.label(tr(
            "Extra parts for the AI tools. Download what you need and remove it at any time; everything runs on this computer and no file is sent away.",
            "Phần tải thêm cho các công cụ AI. Cần cái nào tải cái đó, xoá lúc nào cũng được. Mọi thứ chạy ngay trên máy này, không gửi file đi đâu.",
        ));
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} {}", tr("Space used:", "Đang chiếm:"), readable_size(self.total))).strong());
            if self.total > 0 && ui.button(tr("Open the folder", "Mở thư mục")).clicked() {
                if let Ok(folder) = components::folder() {
                    super::tools::open(&folder);
                }
            }
            if self.leftover > 0 && self.job.is_none() && ui.button(format!("{} ({})", tr("Delete unfinished downloads", "Xoá phần tải dở"), readable_size(self.leftover))).clicked() {
                press = Some(Press::CleanUp);
            }
        });
        ui.add_space(6.0);
        let shared = self.rows.iter().filter(|r| r.component.shared && r.state != State::Missing);
        for row in self.rows.iter().filter(|r| !r.component.shared).chain(shared) {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.show_row(ui, row, &mut press);
            });
        }
        ui.weak(tr(
            "This list follows the language of the app. Speech models for other languages are offered when you choose that language in a tool.",
            "Danh sách này theo ngôn ngữ của ứng dụng. Cần chép lời tiếng khác thì chọn tiếng đó trong công cụ, ứng dụng sẽ mời tải.",
        ));
        let context = ui.ctx().clone();
        match press {
            Some(Press::Install(component)) => {
                self.errors.remove(component.id);
                self.waiting.push_back(component);
                context.request_repaint();
            }
            Some(Press::Unqueue(component)) => self.waiting.retain(|c| c.id != component.id),
            Some(Press::AskRemove(component)) => self.confirming = Some(component.id),
            Some(Press::KeepIt) => self.confirming = None,
            Some(Press::Remove(component)) => {
                self.confirming = None;
                self.errors.remove(component.id);
                release(component);
                if let Err(error) = components::remove(component) {
                    self.errors.insert(component.id, format!("{error:#}"));
                }
                self.refresh();
            }
            Some(Press::CleanUp) => {
                components::remove_leftovers();
                self.refresh();
            }
            None => {}
        }
    }

    fn show_row(&self, ui: &mut egui::Ui, row: &Row, press: &mut Option<Press>) {
        let component = row.component;
        let running = self.job.as_ref().filter(|j| j.component.id == component.id);
        ui.horizontal(|ui| {
            ui.label(RichText::new(component.name()).strong().size(15.0));
            match row.state {
                State::Ready => ui.colored_label(SUCCESS, format!("{} · {}", tr("Installed", "Đã tải"), readable_size(row.disk))),
                State::Outdated => ui.colored_label(FAILURE, tr("Needs an update", "Cần tải bản mới")),
                State::Missing => ui.weak(readable_size(row.missing)),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(job) = running {
                    job.cancel_button(ui);
                } else if self.waiting.iter().any(|c| c.id == component.id) {
                    if ui.button(tr("Do not download", "Bỏ")).clicked() {
                        *press = Some(Press::Unqueue(component));
                    }
                    ui.weak(tr("Waiting...", "Đang chờ..."));
                } else if component.shared {
                    ui.weak(tr("Removed along with the last part that needs it", "Tự xoá khi không còn phần nào cần tới"));
                } else if self.confirming == Some(component.id) {
                    if ui.button(tr("Keep", "Giữ lại")).clicked() {
                        *press = Some(Press::KeepIt);
                    }
                    if ui.button(RichText::new(tr("Remove", "Xoá hẳn")).color(FAILURE)).clicked() {
                        *press = Some(Press::Remove(component));
                    }
                } else {
                    if row.state != State::Missing && ui.button(tr("Remove...", "Xoá...")).clicked() {
                        *press = Some(Press::AskRemove(component));
                    }
                    if row.state != State::Ready && ui.add(primary_button(tr("Download", "Tải về"))).clicked() {
                        *press = Some(Press::Install(component));
                    }
                }
            });
        });
        // Câu mô tả ở vài ngôn ngữ dài hơn cửa sổ: cho xuống dòng, không thì cả trang bị đẩy rộng ra.
        ui.horizontal_wrapped(|ui| {
            ui.label(component.purpose());
            let licence = if component.licence.is_empty() { tr("the author states no licence", "tác giả không ghi giấy phép") } else { component.licence };
            ui.hyperlink_to(format!("{} ({licence})", tr("Source", "Nguồn")), component.page);
        });
        if let Some(job) = running {
            job.show(ui, ui.available_width());
        }
        if let Some(error) = self.errors.get(component.id) {
            ui.colored_label(FAILURE, error);
        }
    }
}
