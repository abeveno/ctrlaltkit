//! Tô lên ảnh để chọn vùng cần xoá.

use eframe::egui::{self, Color32, Pos2, Rect, Sense, vec2};
use fc_capture::tr;
use fc_tools::retouch::{Stroke, draw_mask, parse_mask};

pub struct Painter {
    boxes: bool,
    /// Bán kính cọ, tính theo phần của chiều ngang ảnh.
    radius: f32,
    current: Option<Stroke>,
    /// Lớp tô đang hiện và các nét đã vẽ vào đó.
    layer: Option<(Vec<Stroke>, egui::TextureHandle)>,
}

impl Default for Painter {
    fn default() -> Painter {
        Painter { boxes: false, radius: 0.03, current: None, layer: None }
    }
}

impl Painter {
    /// `value` giữ mọi nét đã tô, mỗi nét một dòng.
    pub fn show(&mut self, ui: &mut egui::Ui, texture: &egui::TextureHandle, value: &mut String) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.boxes, false, tr("Brush", "Cọ"));
            ui.selectable_value(&mut self.boxes, true, tr("Rectangle", "Khung"));
            if !self.boxes {
                ui.spacing_mut().slider_width = 150.0;
                ui.add(egui::Slider::new(&mut self.radius, 0.004..=0.15).logarithmic(true).show_value(false).text(tr("Size", "Cỡ cọ")));
            }
            let undo = ui.add_enabled(!value.is_empty(), egui::Button::new(tr("Undo", "Hoàn tác"))).clicked();
            if undo || !value.is_empty() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Z)) {
                *value = value.lines().rev().skip(1).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            }
            if ui.add_enabled(!value.is_empty(), egui::Button::new(tr("Clear", "Xoá hết nét tô"))).clicked() {
                value.clear();
            }
        });
        ui.add_space(4.0);
        let room = ui.available_rect_before_wrap().shrink(4.0);
        let size = texture.size_vec2();
        let area = Rect::from_center_size(room.center(), size * (room.width() / size.x).min(room.height() / size.y));
        let response = ui.allocate_rect(area, Sense::drag());
        let painter = ui.painter_at(area);
        painter.image(texture.id(), area, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);

        let place = |p: Pos2| (((p.x - area.left()) / area.width()).clamp(0.0, 1.0), ((p.y - area.top()) / area.height()).clamp(0.0, 1.0));
        // Nét bắt đầu ngay chỗ bấm xuống, không đợi chuột đi đủ xa mới coi là kéo.
        let pressed = response.contains_pointer() && ui.input(|i| i.pointer.primary_pressed());
        if let Some(pointer) = ui.input(|i| i.pointer.latest_pos()) {
            let point = place(pointer);
            match &mut self.current {
                None if pressed => {
                    self.current = Some(if self.boxes { Stroke::Box { from: point, to: point } } else { Stroke::Brush { radius: self.radius, points: vec![point] } });
                }
                Some(Stroke::Box { to, .. }) => *to = point,
                Some(Stroke::Brush { points, .. }) => {
                    if points.last().is_none_or(|l| (vec2(l.0 - point.0, l.1 - point.1) * area.size()).length() > 1.5) {
                        points.push(point);
                    }
                }
                None => {}
            }
            if !self.boxes && self.current.is_none() && area.contains(pointer) {
                painter.circle_stroke(pointer, self.radius * area.width(), egui::Stroke::new(1.5, Color32::WHITE));
            }
        }
        if self.current.is_some() && !ui.input(|i| i.pointer.primary_down()) {
            let stroke = self.current.take().expect("vừa kiểm tra");
            // Bấm một cái ở chế độ khung thì không tính.
            let empty = matches!(&stroke, Stroke::Box { from, to } if (from.0 - to.0).abs() < 0.003 || (from.1 - to.1).abs() < 0.003);
            if !empty {
                if !value.is_empty() {
                    value.push('\n');
                }
                value.push_str(&stroke.to_string());
            }
        }
        // Vẽ mọi nét vào một ảnh rồi mới phủ lên, để chỗ các nét chồng nhau không đậm hơn.
        let mut strokes = parse_mask(value).unwrap_or_default();
        strokes.extend(self.current.clone());
        if strokes.is_empty() {
            return;
        }
        if self.layer.as_ref().is_none_or(|(drawn, _)| *drawn != strokes) {
            let scale = (700.0 / size.x.max(size.y)).min(1.0);
            let mask = draw_mask(&strokes, (size.x * scale).max(1.0) as u32, (size.y * scale).max(1.0) as u32);
            let color = Color32::from_rgba_unmultiplied(0xed, 0x21, 0x25, 130);
            let pixels = mask.pixels().map(|p| if p[0] > 0 { color } else { Color32::TRANSPARENT }).collect();
            let image = egui::ColorImage { size: [mask.width() as usize, mask.height() as usize], pixels };
            self.layer = Some((strokes, ui.ctx().load_texture("mask", image, Default::default())));
        }
        if let Some((_, layer)) = &self.layer {
            painter.image(layer.id(), area, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
    }
}
