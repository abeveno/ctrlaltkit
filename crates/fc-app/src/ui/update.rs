//! Dòng báo có bản mới, và phần kiểm tra trong cài đặt.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use fc_capture::tr;
use fc_tools::update::{self, Version};

use super::{FAILURE, SUCCESS, primary_button};

#[derive(Default)]
pub struct Notice {
    started: bool,
    quiet: Option<Receiver<Option<Version>>>,
    news: Option<Version>,
    /// Người dùng tự bấm kiểm tra.
    asked: Option<Receiver<Result<Version, String>>>,
    answer: Option<Result<Version, String>>,
}

impl Notice {
    /// Hỏi trong nền một lần khi mở cửa sổ, rồi nhận kết quả.
    pub fn advance(&mut self, context: &egui::Context, enabled: bool) {
        if !self.started && enabled {
            self.started = true;
            let (sender, receiver) = channel();
            let context = context.clone();
            std::thread::spawn(move || {
                let _ = sender.send(update::news());
                context.request_repaint();
            });
            self.quiet = Some(receiver);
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
    }

    /// Dải báo ở đáy cửa sổ; không có gì mới thì không chiếm chỗ.
    pub fn show(&mut self, context: &egui::Context) {
        let Some(version) = self.news else { return };
        egui::TopBottomPanel::bottom("update").show(context, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.colored_label(SUCCESS, tr("Version {} is available.", "Đã có bản {}.").replace("{}", &version.to_string()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Skip this version", "Bỏ qua bản này")).clicked() {
                        update::skip(version);
                        self.news = None;
                    }
                    if ui.add(primary_button(tr("Download page", "Trang tải về"))).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(version.page()));
                    }
                });
            });
            ui.add_space(6.0);
        });
    }

    pub fn settings(&mut self, ui: &mut egui::Ui, enabled: &mut bool) {
        ui.checkbox(enabled, tr("Tell me when there is a new version", "Báo cho tôi khi có bản mới"))
            .on_hover_text(tr("Asks github.com at most once a day. Nothing about you or your files is sent.", "Hỏi github.com nhiều nhất mỗi ngày một lần. Không gửi thông tin nào về bạn hay file của bạn."));
        ui.horizontal(|ui| {
            if ui.add_enabled(self.asked.is_none(), egui::Button::new(tr("Check now", "Kiểm tra ngay"))).clicked() {
                let (sender, receiver) = channel();
                let context = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = sender.send(update::check().map_err(|e| format!("{e:#}")));
                    context.request_repaint();
                });
                (self.asked, self.answer) = (Some(receiver), None);
            }
            if self.asked.is_some() {
                ui.spinner();
            }
            match &self.answer {
                Some(Ok(version)) if *version > Version::current() => {
                    ui.colored_label(SUCCESS, tr("Version {} is available.", "Đã có bản {}.").replace("{}", &version.to_string()));
                    ui.hyperlink_to(tr("Download page", "Trang tải về"), version.page());
                }
                Some(Ok(_)) => {
                    ui.label(tr("You have the latest version.", "Bạn đang dùng bản mới nhất."));
                }
                Some(Err(error)) => {
                    ui.colored_label(FAILURE, format!("{} {error}", tr("Cannot check:", "Không kiểm tra được:")));
                }
                None => {}
            }
        });
    }
}
