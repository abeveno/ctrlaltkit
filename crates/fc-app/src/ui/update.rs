//! Dòng báo có bản mới, cập nhật một chạm, và phần kiểm tra trong cài đặt.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use fc_capture::tr;
use fc_tools::Control;
use fc_tools::update::{self, Copy, Version};

use super::{FAILURE, SUCCESS, primary_button};

#[derive(Default)]
pub struct Notice {
    started: bool,
    quiet: Option<Receiver<Option<Version>>>,
    news: Option<Version>,
    /// Người dùng tự bấm kiểm tra.
    asked: Option<Receiver<Result<Version, String>>>,
    answer: Option<Result<Version, String>>,
    /// Đã tự hỏi khi mở trang giới thiệu.
    looked: bool,
    /// Đang tải và cài.
    work: Option<Work>,
    error: Option<String>,
    /// Vừa cập nhật xong và mở lại.
    updated: bool,
}

struct Work {
    version: Version,
    control: Arc<Control>,
    done: Receiver<Result<(), String>>,
}

fn background<T: Send + 'static>(context: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (sender, receiver) = channel();
    let context = context.clone();
    std::thread::spawn(move || {
        let _ = sender.send(work());
        context.request_repaint();
    });
    receiver
}

fn downloads() -> std::path::PathBuf {
    std::env::temp_dir().join("ctrlaltkit-update")
}

fn available(version: Version) -> String {
    tr("Version {} is available.", "Đã có bản {}.").replace("{}", &version.to_string())
}

impl Notice {
    pub fn just_updated() -> Notice {
        // Bộ cài vừa chạy xong có thể còn giữ file của nó một lúc.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(10));
            let _ = std::fs::remove_dir_all(downloads());
        });
        Notice { updated: true, ..Notice::default() }
    }

    /// Hỏi trong nền một lần khi mở cửa sổ, rồi nhận kết quả.
    pub fn advance(&mut self, context: &egui::Context, enabled: bool) {
        if !self.started && enabled {
            self.started = true;
            self.quiet = Some(background(context, update::news));
        }
        if let Some(news) = self.quiet.as_ref().and_then(|r| r.try_recv().ok()) {
            (self.quiet, self.news) = (None, news);
        }
        if let Some(answer) = self.asked.as_ref().and_then(|r| r.try_recv().ok()) {
            (self.asked, self.answer) = (None, Some(answer));
        }
        if !enabled {
            self.news = None;
        }
        if let Some(result) = self.work.as_ref().and_then(|w| w.done.try_recv().ok()) {
            let canceled = self.work.take().is_some_and(|w| w.control.is_canceled());
            match result {
                // Bộ cài hoặc bản mới đang đợi cửa sổ này đóng.
                Ok(()) => context.send_viewport_cmd(egui::ViewportCommand::Close),
                Err(error) => self.error = (!canceled).then_some(error),
            }
        }
    }

    fn start(&mut self, context: &egui::Context, version: Version, copy: Copy) {
        let control = Arc::new(Control::default());
        let shared = Arc::clone(&control);
        self.error = None;
        self.work = Some(Work { version, control, done: background(context, move || install(version, copy, &shared).map_err(|e| format!("{e:#}"))) });
    }

    /// Nút cập nhật, hoặc tiến độ khi đang làm.
    fn action(&mut self, ui: &mut egui::Ui, version: Version) {
        if let Some(work) = &self.work {
            if ui.button(tr("Cancel", "Huỷ")).clicked() {
                work.control.cancel();
            }
            let progress = work.control.progress() as f32;
            ui.add(egui::ProgressBar::new(progress).desired_width(160.0).text(format!("{} {:.0}%", work.version, progress * 100.0)));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            return;
        }
        match Copy::current() {
            Some(copy) => {
                let hint = tr(
                    "Downloads it from GitHub, checks it, installs it and opens Ctrl-Alt-Kit again. Your settings stay.",
                    "Tải từ GitHub, kiểm tra, cài rồi mở lại Ctrl-Alt-Kit. Thiết lập của bạn được giữ nguyên.",
                );
                if ui.add(primary_button(tr("Update now", "Cập nhật ngay"))).on_hover_text(hint).clicked() {
                    self.start(ui.ctx(), version, copy);
                }
                ui.hyperlink_to(tr("What is new", "Có gì mới"), version.page());
            }
            None => {
                if ui.add(primary_button(tr("Download page", "Trang tải về"))).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(version.page()));
                }
            }
        }
    }

    /// Dải báo ở đáy cửa sổ; không có gì mới thì không chiếm chỗ.
    pub fn show(&mut self, context: &egui::Context) {
        let version = self.work.as_ref().map(|w| w.version).or(self.news);
        if version.is_none() && !self.updated {
            return;
        }
        egui::TopBottomPanel::bottom("update").show(context, |ui| {
            ui.add_space(6.0);
            if let Some(error) = &self.error {
                ui.add(egui::Label::new(egui::RichText::new(error).color(FAILURE)).wrap());
            }
            ui.horizontal(|ui| {
                let Some(version) = version else {
                    ui.colored_label(SUCCESS, format!("{} {}.", tr("Updated to version", "Đã cập nhật lên bản"), Version::current()));
                    ui.hyperlink_to(tr("What is new", "Có gì mới"), Version::current().page());
                    return;
                };
                ui.colored_label(SUCCESS, available(version));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.work.is_none() && ui.button(tr("Skip this version", "Bỏ qua bản này")).clicked() {
                        update::skip(version);
                        self.news = None;
                    }
                    self.action(ui, version);
                });
            });
            ui.add_space(6.0);
        });
    }

    /// Phần cập nhật của trang giới thiệu. Mở trang là hỏi luôn một lần, trừ khi người dùng đã tắt việc hỏi.
    pub fn settings(&mut self, ui: &mut egui::Ui, enabled: &mut bool) {
        if *enabled && !self.looked && self.asked.is_none() && self.work.is_none() {
            self.looked = true;
            self.ask(ui.ctx());
        }
        self.status(ui);
        ui.add_space(6.0);
        ui.checkbox(enabled, tr("Tell me when there is a new version", "Báo cho tôi khi có bản mới"))
            .on_hover_text(tr("Asks github.com once a day and when you open this page. Nothing about you or your files is sent.", "Hỏi github.com mỗi ngày một lần và khi bạn mở trang này. Không gửi thông tin nào về bạn hay file của bạn."));
    }

    fn ask(&mut self, context: &egui::Context) {
        self.answer = None;
        self.asked = Some(background(context, || update::check().map_err(|e| format!("{e:#}"))));
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // Lần hỏi trong nền đã biết có bản mới thì không bắt người dùng bấm kiểm tra nữa.
            match self.answer.clone().or(self.news.filter(|_| self.asked.is_none()).map(Ok)) {
                Some(Ok(version)) if version > Version::current() => {
                    ui.colored_label(SUCCESS, available(version));
                    self.action(ui, version);
                }
                Some(Ok(_)) => {
                    ui.colored_label(SUCCESS, "✔");
                    ui.label(tr("You have the latest version.", "Bạn đang dùng bản mới nhất."));
                }
                Some(Err(error)) => {
                    ui.colored_label(FAILURE, format!("{} {error}", tr("Cannot check:", "Không kiểm tra được:")));
                }
                None if self.asked.is_some() => {
                    ui.spinner();
                    ui.label(tr("Looking for a new version...", "Đang tìm bản mới..."));
                }
                None => {}
            }
            if self.asked.is_none() && self.work.is_none() && ui.button(tr("Check now", "Kiểm tra ngay")).clicked() {
                self.ask(ui.ctx());
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error);
        }
    }
}

#[cfg(not(windows))]
fn install(version: Version, _copy: Copy, _control: &Control) -> anyhow::Result<()> {
    anyhow::bail!("{}", version.page())
}

/// Tải, kiểm tra rồi thay bản đang chạy. Xong thì cửa sổ này phải đóng.
#[cfg(windows)]
fn install(version: Version, copy: Copy, control: &Control) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe()?;
    let folder = exe.parent().context("no program folder")?;
    let file = update::fetch(version, copy, &downloads(), control)?;
    control.check()?;
    if copy == Copy::Installed {
        // /D phải đứng cuối và không có dấu nháy, kể cả khi đường dẫn có dấu cách. Bộ cài tự đợi cửa sổ này đóng rồi mở lại ứng dụng.
        std::process::Command::new(&file).args(["/S", "/UPDATE"]).raw_arg(format!("/D={}", folder.display())).spawn().context("cannot start the installer")?;
        return Ok(());
    }
    // Chương trình nền đang chạy từ chính thư mục này thì mở lại bằng bản mới.
    let resident = crate::capture::panel_is_ours() && crate::capture::exit_panel();
    let service = crate::service::exit();
    let result = update::replace_portable(&file, folder);
    if resident {
        let _ = crate::launch::launch(["--capture", "--background"]);
    }
    if service {
        let _ = crate::launch::launch(["--service"]);
    }
    result?;
    let _ = std::fs::remove_file(&file);
    crate::launch::launch(["--updated"])
}
