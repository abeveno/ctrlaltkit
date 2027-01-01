//! Trang giới thiệu: phiên bản đang dùng, cập nhật, trang dự án, giấy phép.

use eframe::egui::{self, RichText};
use fc_model::lang::tr;
use fc_tools::update::Version;

use super::{logo, show_in_folder, update};

const PROJECT: &str = "https://github.com/abeveno/ctrlaltkit";

pub fn show(ui: &mut egui::Ui, update: &mut update::Notice, check: &mut bool) {
    ui.add_space(18.0);
    logo(ui, 56.0);
    ui.add_space(10.0);
    let kind = if fc_model::settings::is_portable() { tr("portable version", "bản portable") } else { "" };
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Version {}", "Phiên bản {}").replace("{}", &Version::current().to_string())).size(20.0).strong());
        ui.weak(kind);
    });
    ui.label(tr("Convert, capture, record, view and manage files from the right-click menu.", "Chuyển đổi, chụp, quay, xem và quản lý file ngay từ menu chuột phải."));
    ui.add_space(14.0);
    egui::Frame::group(ui.style()).inner_margin(14.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        update.settings(ui, check);
    });
    ui.add_space(14.0);
    ui.horizontal_wrapped(|ui| {
        ui.hyperlink_to(tr("What is new", "Có gì mới"), Version::current().page());
        ui.weak("·");
        ui.hyperlink_to(tr("Project page", "Trang dự án"), PROJECT);
        ui.weak("·");
        ui.hyperlink_to(tr("Report a problem", "Báo lỗi"), format!("{PROJECT}/issues"));
        ui.weak("·");
        ui.hyperlink_to(tr("Privacy", "Quyền riêng tư"), format!("{PROJECT}/blob/main/PRIVACY.md"));
        ui.weak("·");
        if ui.link(tr("Settings folder", "Thư mục thiết lập")).clicked() {
            if let Some(path) = fc_model::settings::user_settings_path() {
                show_in_folder(&path);
            }
        }
    });
    ui.add_space(10.0);
    ui.weak(tr("Free software under the GPL v3 license.", "Phần mềm tự do theo giấy phép GPL v3."));
    ui.horizontal_wrapped(|ui| {
        ui.weak(tr("Started as a Rust version of", "Khởi đầu là bản Rust của"));
        ui.hyperlink_to("Tichau/FileConverter", "https://github.com/Tichau/FileConverter");
    });
}
