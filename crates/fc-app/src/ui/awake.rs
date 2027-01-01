//! Trang giữ máy thức, trong màn hình cài đặt.

use std::time::{Duration, Instant, UNIX_EPOCH};

use eframe::egui::{self, RichText};
use fc_keys::{Config, Mode};
use fc_model::lang::tr;

use super::{FAILURE, SUCCESS};
use crate::{capture, service};

pub struct Panel {
    config: Config,
    checked: Option<Instant>,
    running: bool,
    hours: u64,
    minutes: u64,
    clock: (u16, u16),
    error: Option<String>,
}

impl Default for Panel {
    fn default() -> Panel {
        Panel { config: Config::default(), checked: None, running: false, hours: 3, minutes: 0, clock: (18, 0), error: None }
    }
}

impl Panel {
    fn change(&mut self, change: impl FnOnce(&mut Config)) {
        self.error = service::change(change).err().map(|e| format!("{e:#}"));
        self.checked = None;
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        if self.checked.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) {
            self.config = Config::load();
            self.running = service::is_running();
            self.checked = Some(Instant::now());
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let (awake, on) = (self.config.awake, self.config.awake.is_on());
        ui.add_space(6.0);
        ui.label(tr("Keep the computer from going to sleep while it downloads, converts or presents something, without touching the Windows settings.", "Không để máy tự ngủ khi đang tải, chuyển đổi hay trình chiếu, mà không đụng tới cài đặt của Windows."));
        ui.add_space(10.0);
        egui::Frame::group(ui.style()).inner_margin(14.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if on && self.running { ui.colored_label(SUCCESS, "●") } else if on { ui.colored_label(FAILURE, "●") } else { ui.weak("●") };
                ui.label(RichText::new(service::awake_text(&self.config)).size(17.0));
                if on && !self.running && ui.button(tr("Start it", "Chạy")).clicked() {
                    self.change(|_| {});
                }
            });
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.selectable_label(!on, tr("Off", "Tắt")).clicked() {
                self.change(|c| c.awake.mode = Mode::Off);
            }
            if ui.selectable_label(on && awake.mode == Mode::Always, tr("Until I turn it off", "Tới khi tôi tắt")).clicked() {
                self.change(|c| c.awake.mode = Mode::Always);
            }
        });
        ui.add_space(4.0);
        egui::Grid::new("awake").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
            ui.label(tr("For", "Trong"));
            ui.horizontal(|ui| {
                for minutes in service::TIMES {
                    if ui.button(service::duration(minutes)).clicked() {
                        self.change(|c| c.awake.stay_for(minutes));
                    }
                }
            });
            ui.end_row();
            ui.label("");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut self.hours).range(0..=99).suffix(tr(" h", " giờ")));
                ui.add(egui::DragValue::new(&mut self.minutes).range(0..=59).suffix(tr(" min", " phút")));
                let total = self.hours * 60 + self.minutes;
                if ui.add_enabled(total > 0, egui::Button::new(tr("Start", "Bắt đầu"))).clicked() {
                    self.change(|c| c.awake.stay_for(total));
                }
            });
            ui.end_row();
            ui.label(tr("Until", "Tới lúc"));
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut self.clock.0).range(0..=23).custom_formatter(|v, _| format!("{v:02}")));
                ui.label(":");
                ui.add(egui::DragValue::new(&mut self.clock.1).range(0..=59).custom_formatter(|v, _| format!("{v:02}")));
                if ui.button(tr("Start", "Bắt đầu")).clicked() {
                    let end = capture::next_time(self.clock.0, self.clock.1).duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
                    self.change(|c| (c.awake.mode, c.awake.until) = (Mode::Until, end));
                }
            });
            ui.end_row();
        });
        ui.add_space(6.0);
        let mut screen = awake.screen;
        if ui.checkbox(&mut screen, tr("Keep the screen on too", "Giữ cả màn hình sáng")).changed() {
            self.change(|c| c.awake.screen = screen);
        }
        if let Some(error) = &self.error {
            ui.colored_label(FAILURE, error);
        }
        ui.add_space(12.0);
        ui.weak(tr("Closing the lid, pressing the power button or choosing Sleep still works. You can also switch this in the menu of the icon next to the clock.", "Gập máy, bấm nút nguồn hay chọn Ngủ thì máy vẫn ngủ. Có thể bật tắt ở menu của biểu tượng cạnh đồng hồ."));
    }
}
