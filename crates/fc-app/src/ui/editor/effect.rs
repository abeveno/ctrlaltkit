//! Hộp thoại hiệu ứng: chỉnh tham số và xem trước ngay trên ảnh, tính ở luồng nền.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Slider};
use fc_capture::annotate::{Color, Style};
use fc_capture::effects::{self, Adjust, Edges};
use fc_capture::tr;
use image::RgbaImage;

use crate::ui::primary_button;

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Resize { width: u32, height: u32, keep_ratio: bool },
    Rotate { degrees: f32, background: Color },
    Canvas { left: i32, top: i32, right: i32, bottom: i32, color: Color },
    Adjust(Adjust),
    Blur(f32),
    Sharpen(f32),
    Pixelate(u32),
    Oil(i64),
    Shadow { size: f32, background: Color },
    Torn { edges: Edges, size: f32, background: Color },
    Fade { edges: Edges, size: f32, background: Color },
    Frame { size: u32, color: Color, bevel: bool },
    Reflection { percent: f32, background: Color },
    Spotlight { area: [f32; 4], ellipse: bool, darkness: f32, softness: f32 },
    ReduceColors(usize),
    Caption { text: String, style: Style, background: Color, top: bool },
    Watermark { text: String, style: Style, picture: Option<Arc<RgbaImage>>, position: usize, opacity: f32 },
    Transparent { color: Color, tolerance: i32 },
}

const WHITE: Color = [255; 4];

impl Effect {
    pub fn title(&self) -> &'static str {
        match self {
            Effect::Resize { .. } => tr("Resize", "Đổi kích thước"),
            Effect::Rotate { .. } => tr("Rotate by any angle", "Xoay góc bất kỳ"),
            Effect::Canvas { .. } => tr("Canvas size", "Mở rộng khung"),
            Effect::Adjust(_) => tr("Adjust colors", "Chỉnh màu"),
            Effect::Blur(_) => tr("Blur", "Làm mờ"),
            Effect::Sharpen(_) => tr("Sharpen", "Làm nét"),
            Effect::Pixelate(_) => tr("Pixelate", "Ô vuông"),
            Effect::Oil(_) => tr("Oil painting", "Tranh sơn dầu"),
            Effect::Shadow { .. } => tr("Drop shadow", "Đổ bóng"),
            Effect::Torn { .. } => tr("Torn edges", "Mép giấy xé"),
            Effect::Fade { .. } => tr("Fade edges", "Mép mờ dần"),
            Effect::Frame { .. } => tr("Frame", "Khung viền"),
            Effect::Reflection { .. } => tr("Reflection", "Bóng phản chiếu"),
            Effect::Spotlight { .. } => tr("Spotlight", "Làm nổi vùng"),
            Effect::ReduceColors(_) => tr("Reduce colors", "Giảm số màu"),
            Effect::Caption { .. } => tr("Caption", "Dòng chú thích"),
            Effect::Watermark { .. } => tr("Watermark", "Đóng dấu"),
            Effect::Transparent { .. } => tr("Transparent color", "Làm trong suốt một màu"),
        }
    }

    pub fn apply(&self, image: &RgbaImage) -> RgbaImage {
        match self {
            Effect::Resize { width, height, .. } => effects::resize(image, *width, *height),
            Effect::Rotate { degrees, background } => effects::rotate(image, *degrees, *background),
            Effect::Canvas { left, top, right, bottom, color } => effects::expand(image, [*left, *top, *right, *bottom], *color),
            Effect::Adjust(adjust) => effects::adjust(image, *adjust),
            Effect::Blur(strength) => effects::blur(image, *strength),
            Effect::Sharpen(amount) => effects::sharpen(image, *amount),
            Effect::Pixelate(size) => effects::pixelate(image, *size),
            Effect::Oil(radius) => effects::oil_painting(image, *radius),
            Effect::Shadow { size, background } => effects::drop_shadow(image, *size, *background),
            Effect::Torn { edges, size, background } => effects::torn_edges(image, *edges, *size, *background),
            Effect::Fade { edges, size, background } => effects::fade_edges(image, *edges, *size, *background),
            Effect::Frame { size, color, bevel } => effects::frame(image, *size, *color, *bevel),
            Effect::Reflection { percent, background } => effects::reflection(image, *percent, *background),
            Effect::Spotlight { area, ellipse, darkness, softness } => effects::spotlight(image, *area, *ellipse, *darkness, *softness),
            Effect::ReduceColors(count) => effects::reduce_colors(image, *count),
            Effect::Caption { text, style, background, top } => effects::caption(image, text, style, *background, *top),
            Effect::Watermark { text, style, picture, position, opacity } => match picture {
                Some(picture) => effects::watermark(image, picture, *position, *opacity),
                None if text.trim().is_empty() => image.clone(),
                None => {
                    let mut label = fc_capture::annotate::Object::new(fc_capture::annotate::Kind::Text, [2.0, 2.0], style.clone());
                    label.text = text.clone();
                    label.fit_text();
                    let mark = fc_capture::annotate::layer(label.b[0].ceil() as u32 + 4, label.b[1].ceil() as u32 + 4, &[label]);
                    effects::watermark(image, &mark, *position, *opacity)
                }
            },
            Effect::Transparent { color, tolerance } => {
                let mut output = image.clone();
                for p in output.pixels_mut() {
                    if (0..3).all(|i| (p[i] as i32 - color[i] as i32).abs() <= *tolerance) {
                        p[3] = 0;
                    }
                }
                output
            }
        }
    }

    fn edit(&mut self, ui: &mut egui::Ui, original: (u32, u32)) {
        let slider = |ui: &mut egui::Ui, text: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>| {
            ui.add(Slider::new(value, range).text(text));
        };
        match self {
            Effect::Resize { width, height, keep_ratio } => {
                let ratio = original.1 as f32 / original.0 as f32;
                ui.horizontal(|ui| {
                    ui.label(tr("Width", "Rộng"));
                    if ui.add(egui::DragValue::new(width).range(1..=20000)).changed() && *keep_ratio {
                        *height = ((*width as f32 * ratio).round() as u32).max(1);
                    }
                    ui.label(tr("Height", "Cao"));
                    if ui.add(egui::DragValue::new(height).range(1..=20000)).changed() && *keep_ratio {
                        *width = ((*height as f32 / ratio).round() as u32).max(1);
                    }
                });
                ui.checkbox(keep_ratio, tr("Keep the proportions", "Giữ tỉ lệ"));
                ui.horizontal(|ui| {
                    for percent in [25, 50, 75, 150, 200] {
                        if ui.button(format!("{percent}%")).clicked() {
                            (*width, *height) = ((original.0 * percent / 100).max(1), (original.1 * percent / 100).max(1));
                        }
                    }
                });
            }
            Effect::Rotate { degrees, background } => {
                slider(ui, "°", degrees, -180.0..=180.0);
                color(ui, tr("Background", "Màu nền"), background);
            }
            Effect::Canvas { left, top, right, bottom, color: fill } => {
                for (name, value) in [(tr("Left", "Trái"), left), (tr("Top", "Trên"), top), (tr("Right", "Phải"), right), (tr("Bottom", "Dưới"), bottom)] {
                    ui.add(Slider::new(value, -500..=500).text(name));
                }
                color(ui, tr("Color", "Màu"), fill);
            }
            Effect::Adjust(a) => {
                slider(ui, tr("Brightness", "Độ sáng"), &mut a.brightness, -100.0..=100.0);
                slider(ui, tr("Contrast", "Tương phản"), &mut a.contrast, -100.0..=100.0);
                slider(ui, "Gamma", &mut a.gamma, -100.0..=100.0);
                slider(ui, tr("Saturation", "Độ đậm màu"), &mut a.saturation, -100.0..=100.0);
                slider(ui, tr("Hue", "Sắc màu"), &mut a.hue, -180.0..=180.0);
                slider(ui, tr("Red", "Đỏ"), &mut a.red, -100.0..=100.0);
                slider(ui, tr("Green", "Lục"), &mut a.green, -100.0..=100.0);
                slider(ui, tr("Blue", "Lam"), &mut a.blue, -100.0..=100.0);
            }
            Effect::Blur(value) => slider(ui, tr("Strength", "Cường độ"), value, 0.5..=40.0),
            Effect::Sharpen(value) => slider(ui, tr("Strength", "Cường độ"), value, 0.1..=4.0),
            Effect::Pixelate(value) => drop(ui.add(Slider::new(value, 2..=64).text(tr("Size", "Cỡ")))),
            Effect::Oil(value) => drop(ui.add(Slider::new(value, 1..=6).text(tr("Brush", "Cỡ cọ")))),
            Effect::Shadow { size, background } => {
                slider(ui, tr("Size", "Cỡ"), size, 2.0..=60.0);
                color(ui, tr("Background", "Màu nền"), background);
            }
            Effect::Torn { edges, size, background } | Effect::Fade { edges, size, background } => {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut edges.top, tr("Top", "Trên"));
                    ui.checkbox(&mut edges.right, tr("Right", "Phải"));
                    ui.checkbox(&mut edges.bottom, tr("Bottom", "Dưới"));
                    ui.checkbox(&mut edges.left, tr("Left", "Trái"));
                });
                slider(ui, tr("Size", "Cỡ"), size, 2.0..=100.0);
                color(ui, tr("Background", "Màu nền"), background);
            }
            Effect::Frame { size, color: fill, bevel } => {
                ui.add(Slider::new(size, 1..=100).text(tr("Width", "Bề dày")));
                color(ui, tr("Color", "Màu"), fill);
                ui.checkbox(bevel, tr("Raised look", "Nổi khối"));
            }
            Effect::Reflection { percent, background } => {
                slider(ui, tr("Height (%)", "Chiều cao (%)"), percent, 5.0..=100.0);
                color(ui, tr("Background", "Màu nền"), background);
            }
            Effect::Spotlight { ellipse, darkness, softness, .. } => {
                ui.checkbox(ellipse, tr("Oval", "Hình bầu dục"));
                slider(ui, tr("Darkness", "Độ tối"), darkness, 0.1..=0.95);
                slider(ui, tr("Soft edge", "Mép mềm"), softness, 0.0..=80.0);
            }
            Effect::ReduceColors(count) => drop(ui.add(Slider::new(count, 2..=256).logarithmic(true).text(tr("Colors", "Số màu")))),
            Effect::Caption { text, style, background, top } => {
                ui.text_edit_multiline(text);
                slider(ui, tr("Text size", "Cỡ chữ"), &mut style.size, 8.0..=120.0);
                color(ui, tr("Text color", "Màu chữ"), &mut style.color);
                color(ui, tr("Background", "Màu nền"), background);
                ui.checkbox(top, tr("Above the picture", "Đặt phía trên ảnh"));
            }
            Effect::Watermark { text, style, picture, position, opacity } => {
                ui.horizontal(|ui| {
                    if ui.button(tr("Use a picture...", "Dùng ảnh...")).clicked() {
                        if let Some(path) = super::picture_dialog().pick_file() {
                            *picture = fc_capture::output::open(&path).ok().map(Arc::new);
                        }
                    }
                    if picture.is_some() && ui.button(tr("Use text", "Dùng chữ")).clicked() {
                        *picture = None;
                    }
                });
                if picture.is_none() {
                    ui.text_edit_singleline(text);
                    slider(ui, tr("Text size", "Cỡ chữ"), &mut style.size, 8.0..=200.0);
                    color(ui, tr("Text color", "Màu chữ"), &mut style.color);
                }
                let mut percent = *opacity * 100.0;
                slider(ui, tr("Opacity (%)", "Độ đậm (%)"), &mut percent, 5.0..=100.0);
                *opacity = percent / 100.0;
                ui.label(tr("Position", "Vị trí"));
                egui::Grid::new("position").spacing([4.0, 4.0]).show(ui, |ui| {
                    for index in 0..9 {
                        ui.radio_value(position, index, "");
                        if index % 3 == 2 {
                            ui.end_row();
                        }
                    }
                });
            }
            Effect::Transparent { color: chosen, tolerance } => {
                color(ui, tr("Color to remove", "Màu cần bỏ"), chosen);
                ui.add(Slider::new(tolerance, 0..=120).text(tr("Tolerance", "Dung sai")));
            }
        }
    }

    /// Các giá trị mở đầu của từng hiệu ứng, kèm tên cho menu.
    pub fn starting_points(image: &RgbaImage, area: Option<[f32; 4]>, style: &Style) -> Vec<Effect> {
        let (width, height) = image.dimensions();
        let whole = [width as f32 * 0.25, height as f32 * 0.25, width as f32 * 0.75, height as f32 * 0.75];
        let edges = Edges { top: false, left: false, ..Edges::ALL };
        vec![
            Effect::Adjust(Adjust::NONE),
            Effect::Blur(3.0),
            Effect::Sharpen(1.0),
            Effect::Pixelate(10),
            Effect::Oil(3),
            Effect::ReduceColors(16),
            Effect::Transparent { color: image.get_pixel(0, 0).0, tolerance: 10 },
            Effect::Spotlight { area: area.unwrap_or(whole), ellipse: false, darkness: 0.55, softness: 12.0 },
            Effect::Shadow { size: 14.0, background: WHITE },
            Effect::Torn { edges, size: 16.0, background: WHITE },
            Effect::Fade { edges: Edges::ALL, size: 24.0, background: WHITE },
            Effect::Frame { size: 6, color: [0x2f, 0x7f, 0xd6, 255], bevel: false },
            Effect::Reflection { percent: 30.0, background: WHITE },
            Effect::Caption { text: String::new(), style: Style { color: [30, 30, 30, 255], size: 22.0, ..style.clone() }, background: WHITE, top: false },
            Effect::Watermark { text: String::new(), style: Style { color: WHITE, outline: true, size: 28.0, ..style.clone() }, picture: None, position: 8, opacity: 0.6 },
        ]
    }
}

pub fn color(ui: &mut egui::Ui, text: &str, color: &mut Color) -> bool {
    ui.horizontal(|ui| {
        let changed = ui.color_edit_button_srgba_unmultiplied(color).changed();
        ui.label(text);
        changed
    })
    .inner
}

pub struct Dialog {
    effect: Effect,
    original: Arc<RgbaImage>,
    /// Ảnh kết quả và tham số đã tạo ra nó.
    preview: Option<(Effect, Arc<RgbaImage>)>,
    running: Option<Receiver<(Effect, RgbaImage)>>,
    accept: bool,
}

pub enum Answer {
    Open,
    Cancel,
    Apply(Arc<RgbaImage>),
}

impl Dialog {
    pub fn new(effect: Effect, original: Arc<RgbaImage>) -> Dialog {
        Dialog { effect, original, preview: None, running: None, accept: false }
    }

    pub fn image(&self) -> &Arc<RgbaImage> {
        self.preview.as_ref().map_or(&self.original, |(_, image)| image)
    }

    pub fn show(&mut self, context: &egui::Context) -> Answer {
        let mut answer = Answer::Open;
        let current = self.preview.as_ref().is_some_and(|(effect, _)| *effect == self.effect);
        egui::Window::new(self.effect.title()).collapsible(false).resizable(false).anchor(egui::Align2::RIGHT_TOP, [-16.0, 96.0]).show(context, |ui| {
            ui.spacing_mut().slider_width = 200.0;
            ui.add_enabled_ui(!self.accept, |ui| self.effect.edit(ui, self.original.dimensions()));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.accept, primary_button(tr("Apply", "Áp dụng"))).clicked() || (!self.accept && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.ctrl)) {
                    self.accept = true;
                }
                if ui.button(tr("Cancel", "Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Answer::Cancel;
                }
                if !current {
                    ui.spinner();
                }
            });
        });
        if let Some(result) = self.running.as_ref().and_then(|r| r.try_recv().ok()) {
            self.preview = Some((result.0, Arc::new(result.1)));
            self.running = None;
        }
        let current = self.preview.as_ref().is_some_and(|(effect, _)| *effect == self.effect);
        if !current && self.running.is_none() {
            let (sender, receiver) = channel();
            let (effect, image, context) = (self.effect.clone(), Arc::clone(&self.original), context.clone());
            std::thread::spawn(move || {
                let result = effect.apply(&image);
                let _ = sender.send((effect, result));
                context.request_repaint();
            });
            self.running = Some(receiver);
        }
        if self.accept && current && matches!(answer, Answer::Open) {
            answer = Answer::Apply(Arc::clone(self.image()));
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effect_runs_with_its_starting_values() {
        let image = RgbaImage::from_fn(60, 40, |x, y| image::Rgba([x as u8 * 4, y as u8 * 6, 90, 255]));
        for mut effect in Effect::starting_points(&image, Some([5.0, 5.0, 30.0, 30.0]), &Style::default()) {
            if let Effect::Caption { text, .. } | Effect::Watermark { text, .. } = &mut effect {
                *text = "Tiếng Việt".into();
            }
            let result = effect.apply(&image);
            let unchanged = matches!(effect, Effect::Adjust(_));
            assert_eq!(result == image, unchanged, "{}", effect.title());
        }
    }
}
