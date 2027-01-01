//! Mặt phẳng vẽ ảnh: phóng to, kéo, xoay và lật mà không đụng tới điểm ảnh gốc.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Mesh, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, pos2, vec2};
use fc_capture::effects;
use image::{RgbaImage, imageops};
use serde::{Deserialize, Serialize};

const TILE: u32 = 2048;
const OPTIONS: TextureOptions = TextureOptions {
    magnification: egui::TextureFilter::Nearest,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(egui::TextureFilter::Linear),
};
pub const ZOOM: (f32, f32) = (0.01, 64.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Fit {
    /// Ảnh lớn thì thu vừa cửa sổ, ảnh nhỏ giữ nguyên.
    #[default]
    Shrink,
    Window,
    Width,
    Free,
}

/// Lật ngang trước, rồi xoay phải từng góc vuông.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn {
    quarters: u8,
    mirror: bool,
}

impl Turn {
    pub fn right(self) -> Turn {
        Turn { quarters: (self.quarters + 1) % 4, ..self }
    }

    pub fn left(self) -> Turn {
        Turn { quarters: (self.quarters + 3) % 4, ..self }
    }

    pub fn flip_horizontal(self) -> Turn {
        Turn { quarters: (4 - self.quarters) % 4, mirror: !self.mirror }
    }

    pub fn flip_vertical(self) -> Turn {
        self.flip_horizontal().right().right()
    }

    pub fn is_none(self) -> bool {
        self == Turn::default()
    }

    /// Một điểm của ảnh gốc (0..1) hiện ở đâu.
    fn place(self, x: f32, y: f32) -> Vec2 {
        let mut at = vec2(if self.mirror { 1.0 - x } else { x }, y);
        for _ in 0..self.quarters {
            at = vec2(1.0 - at.y, at.x);
        }
        at
    }

    pub fn size(self, size: Vec2) -> Vec2 {
        if self.quarters % 2 == 1 { vec2(size.y, size.x) } else { size }
    }

    pub fn apply(self, image: &RgbaImage) -> RgbaImage {
        let mut image = if self.mirror { imageops::flip_horizontal(image) } else { image.clone() };
        for _ in 0..self.quarters {
            image = imageops::rotate90(&image);
        }
        image
    }
}

struct Texture {
    source: Arc<RgbaImage>,
    /// Mỗi mảnh: vị trí trong ảnh tính theo phần (0..1).
    tiles: Vec<(Rect, TextureHandle)>,
}

fn color_image(image: &RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw())
}

impl Texture {
    fn of(context: &egui::Context, image: &Arc<RgbaImage>, old: Option<Texture>) -> Texture {
        // Phim và ảnh động đổi ảnh liên tục nhưng giữ cỡ: dùng lại texture cũ.
        let mut old = old.filter(|o| o.source.dimensions() == image.dimensions()).map(|o| o.tiles.into_iter());
        let (width, height) = image.dimensions();
        let mut tiles = Vec::new();
        for y in (0..height).step_by(TILE as usize) {
            for x in (0..width).step_by(TILE as usize) {
                let (w, h) = (TILE.min(width - x), TILE.min(height - y));
                let part = if (w, h) == (width, height) { None } else { Some(effects::crop(image, x, y, w, h)) };
                let colors = color_image(part.as_ref().unwrap_or(image));
                let place = Rect::from_min_max(pos2(x as f32 / width as f32, y as f32 / height as f32), pos2((x + w) as f32 / width as f32, (y + h) as f32 / height as f32));
                let texture = match old.as_mut().and_then(Iterator::next) {
                    Some((_, mut texture)) => {
                        texture.set(colors, OPTIONS);
                        texture
                    }
                    None => context.load_texture("view", colors, OPTIONS),
                };
                tiles.push((place, texture));
            }
        }
        Texture { source: Arc::clone(image), tiles }
    }

    fn draw(&self, painter: &egui::Painter, rect: Rect, turn: Turn) {
        for (place, texture) in &self.tiles {
            let mut mesh = Mesh::with_texture(texture.id());
            for (corner, uv) in [(place.left_top(), pos2(0.0, 0.0)), (place.right_top(), pos2(1.0, 0.0)), (place.right_bottom(), pos2(1.0, 1.0)), (place.left_bottom(), pos2(0.0, 1.0))] {
                mesh.vertices.push(egui::epaint::Vertex { pos: rect.min + turn.place(corner.x, corner.y) * rect.size(), uv, color: Color32::WHITE });
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(mesh);
        }
    }
}

/// Điều khung vẽ nhờ bên ngoài làm sau mỗi khung hình.
#[derive(Default)]
pub struct Outcome {
    /// Cần ảnh thu về đúng cỡ này.
    pub small: Option<[u32; 2]>,
    /// Điểm ảnh màn hình trên mỗi đơn vị của trang; trang vector nên được vẽ lại ở mức này.
    pub scale: f32,
    /// Con lăn khi ảnh đã nằm gọn hoặc đã cuộn hết: 1 là tới, -1 là lui.
    pub step: i32,
    pub double_clicked: bool,
    /// Điểm ảnh đang chỉ vào.
    pub pointer: Option<(u32, u32)>,
}

pub struct Canvas {
    pub fit: Fit,
    /// Điểm ảnh màn hình trên mỗi điểm ảnh của hình.
    pub zoom: f32,
    pub turn: Turn,
    /// Vùng chọn, theo điểm ảnh của hình đang hiện.
    pub selection: Option<Rect>,
    pub selecting: bool,
    /// Điểm của hình nằm giữa khung nhìn.
    center: Vec2,
    texture: Option<Texture>,
    small: Option<Texture>,
    small_of: Option<Arc<RgbaImage>>,
    asked: Option<(usize, [u32; 2])>,
    settled: Option<(f32, Instant)>,
    wheel: f32,
    drag: Option<Pos2>,
    /// Cỡ hình và cỡ khung nhìn ở lần vẽ trước, theo điểm ảnh màn hình.
    shown: (Vec2, Vec2),
}

impl Default for Canvas {
    fn default() -> Canvas {
        Canvas {
            fit: Fit::default(),
            zoom: 1.0,
            turn: Turn::default(),
            selection: None,
            selecting: false,
            center: Vec2::ZERO,
            texture: None,
            small: None,
            small_of: None,
            asked: None,
            settled: None,
            wheel: 0.0,
            drag: None,
            shown: (Vec2::ZERO, Vec2::ZERO),
        }
    }
}

const QUIET: Duration = Duration::from_millis(90);

impl Canvas {
    /// Sang file khác: bỏ vùng chọn, xoay lật; giữ cách thu phóng.
    pub fn reset(&mut self) {
        let fit = if self.fit == Fit::Free { Fit::default() } else { self.fit };
        *self = Canvas { fit, selecting: self.selecting, texture: self.texture.take(), ..Default::default() };
    }

    pub fn set_small(&mut self, context: &egui::Context, source: &Arc<RgbaImage>, image: &Arc<RgbaImage>) {
        self.small = Some(Texture::of(context, image, self.small.take()));
        self.small_of = Some(Arc::clone(source));
    }

    pub fn zoom_by(&mut self, factor: f32) {
        self.fit = Fit::Free;
        self.zoom = (self.zoom * factor).clamp(ZOOM.0, ZOOM.1);
    }

    pub fn actual_size(&mut self) {
        self.fit = Fit::Free;
        self.zoom = 1.0;
    }

    /// Trang mới bắt đầu từ đầu trang, hoặc từ cuối khi lật ngược lại.
    pub fn go_to_edge(&mut self, bottom: bool) {
        self.center.y = if bottom { f32::INFINITY } else { f32::NEG_INFINITY };
    }

    /// Hình có lớn hơn khung nhìn theo chiều này không.
    pub fn overflows(&self) -> [bool; 2] {
        [self.shown.0.x > self.shown.1.x + 1.0, self.shown.0.y > self.shown.1.y + 1.0]
    }

    /// Kéo khung nhìn đi một đoạn, tính theo phần của khung. Trả `false` nếu đã tới mép.
    pub fn pan(&mut self, by: Vec2) -> bool {
        let before = self.center;
        self.center += by * self.shown.1 / self.zoom;
        self.clamp();
        (self.center - before).length() > 0.5 / self.zoom
    }

    fn clamp(&mut self) {
        let (size, view) = (self.shown.0 / self.zoom, self.shown.1 / self.zoom);
        for axis in 0..2 {
            let half = view[axis] / 2.0;
            self.center[axis] = if size[axis] <= view[axis] { size[axis] / 2.0 } else { self.center[axis].clamp(half, size[axis] - half) };
        }
    }

    /// `units`: cỡ của hình ở mức 100%. `still`: hình đứng yên, đáng thu nhỏ bằng bộ lọc đẹp.
    pub fn show(&mut self, ui: &mut egui::Ui, image: &Arc<RgbaImage>, units: Vec2, still: bool) -> Outcome {
        let mut outcome = Outcome::default();
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let density = ui.ctx().pixels_per_point();
        let size = self.turn.size(units);
        let view = area.size() * density;
        if view.x < 2.0 || view.y < 2.0 || size.x < 1.0 || size.y < 1.0 {
            return outcome;
        }
        let whole = (view.x / size.x).min(view.y / size.y);
        match self.fit {
            Fit::Shrink => self.zoom = whole.min(1.0),
            Fit::Window => self.zoom = whole,
            Fit::Width => self.zoom = view.x / size.x,
            Fit::Free => {}
        }
        self.shown = (size * self.zoom, view);
        self.clamp();
        self.wheel(ui, &response, area, &mut outcome);
        self.shown = (size * self.zoom, view);
        self.drag(ui, &response, area, density);
        self.clamp();

        // Mép hình rơi đúng vào điểm ảnh màn hình thì không bị nhoè.
        let corner = (area.center().to_vec2() * density - self.center * self.zoom).round();
        let rect = Rect::from_min_size((corner / density).to_pos2(), (size * self.zoom).round().max(vec2(1.0, 1.0)) / density);
        if self.texture.as_ref().is_none_or(|t| !Arc::ptr_eq(&t.source, image)) {
            self.texture = Some(Texture::of(ui.ctx(), image, self.texture.take()));
        }
        let painter = ui.painter_at(area);
        // Ảnh đặc thì khỏi vẽ nền ca rô phía sau.
        checkerboard(&painter, rect.intersect(area), rect.min);

        let wanted = units * self.zoom;
        let wanted = [(wanted.x.round() as u32).max(1), (wanted.y.round() as u32).max(1)];
        let shrinks = wanted[0] < image.width() && wanted[1] < image.height();
        let ready = self.small.as_ref().filter(|s| shrinks && still && s.source.dimensions() == (wanted[0], wanted[1]));
        match ready.filter(|_| self.small_of.as_ref().is_some_and(|s| Arc::ptr_eq(s, image))) {
            Some(small) => small.draw(&painter, rect, self.turn),
            None => {
                if let Some(texture) = &self.texture {
                    texture.draw(&painter, rect, self.turn);
                }
                if still && shrinks {
                    outcome.small = self.when_settled(ui.ctx(), image, wanted);
                }
            }
        }
        outcome.scale = self.zoom;
        outcome.double_clicked = response.double_clicked();
        if let Some(pointer) = response.hover_pos() {
            let at = (pointer - rect.min) / rect.size() * size;
            if at.x >= 0.0 && at.y >= 0.0 && at.x < size.x && at.y < size.y {
                outcome.pointer = Some((at.x as u32, at.y as u32));
            }
        }
        if let Some(selection) = self.selection {
            let to_screen = |p: Pos2| rect.min + p.to_vec2() * self.zoom / density;
            let frame = Rect::from_min_max(to_screen(selection.min), to_screen(selection.max));
            painter.rect_stroke(frame, 0.0, Stroke::new(3.0, Color32::from_black_alpha(140)), StrokeKind::Middle);
            painter.rect_stroke(frame, 0.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Middle);
        }
        outcome
    }

    /// Đợi ngừng thu phóng một chút rồi mới nhờ làm ảnh nhỏ, và chỉ nhờ một lần cho mỗi cỡ.
    fn when_settled(&mut self, context: &egui::Context, image: &Arc<RgbaImage>, wanted: [u32; 2]) -> Option<[u32; 2]> {
        let key = (Arc::as_ptr(image) as usize, wanted);
        if self.asked == Some(key) {
            return None;
        }
        let (zoom, since) = *self.settled.get_or_insert((self.zoom, Instant::now()));
        if zoom != self.zoom {
            self.settled = None;
            context.request_repaint_after(QUIET);
            return None;
        }
        if since.elapsed() < QUIET && self.fit == Fit::Free {
            context.request_repaint_after(QUIET - since.elapsed());
            return None;
        }
        self.asked = Some(key);
        Some(wanted)
    }

    fn wheel(&mut self, ui: &egui::Ui, response: &egui::Response, area: Rect, outcome: &mut Outcome) {
        let Some(pointer) = response.hover_pos() else { return };
        let (factor, scroll, smooth, density) = ui.input(|i| (i.zoom_delta(), i.raw_scroll_delta, i.smooth_scroll_delta, i.pixels_per_point));
        if factor != 1.0 {
            // Giữ nguyên điểm đang chỉ vào.
            let offset = (pointer - area.center()) * density;
            let under = self.center + offset / self.zoom;
            self.zoom_by(factor);
            self.center = under - offset / self.zoom;
            return;
        }
        let [wide, tall] = self.overflows();
        if wide && scroll.x != 0.0 {
            self.center.x -= smooth.x * density / self.zoom;
        }
        if tall {
            let before = self.center.y;
            self.center.y -= smooth.y * density / self.zoom;
            self.clamp();
            if self.center.y != before || scroll.y == 0.0 {
                self.wheel = 0.0;
                return;
            }
        }
        self.wheel += scroll.y;
        // Một nấc con lăn là 40-50 đơn vị; bàn di chuột gửi nhiều mẩu nhỏ.
        if self.wheel.abs() >= 40.0 {
            outcome.step = if self.wheel > 0.0 { -1 } else { 1 };
            self.wheel = 0.0;
        }
    }

    fn drag(&mut self, ui: &egui::Ui, response: &egui::Response, area: Rect, density: f32) {
        let size = self.shown.0 / self.zoom;
        let to_image = |p: Pos2| {
            let at = self.center + (p - area.center()) * density / self.zoom;
            pos2(at.x.clamp(0.0, size.x).round(), at.y.clamp(0.0, size.y).round())
        };
        let choosing = self.selecting || ui.input(|i| i.modifiers.shift);
        if response.drag_started_by(egui::PointerButton::Primary) && choosing {
            self.drag = ui.input(|i| i.pointer.press_origin()).map(to_image);
        }
        if let (Some(start), Some(now)) = (self.drag, response.interact_pointer_pos()) {
            let chosen = Rect::from_two_pos(start, to_image(now));
            self.selection = Some(chosen).filter(|r| r.width() >= 1.0 && r.height() >= 1.0);
        } else if response.dragged() {
            self.center -= response.drag_delta() * density / self.zoom;
        }
        if response.drag_stopped() {
            self.drag = None;
        } else if response.clicked() {
            self.selection = None;
        }
        if self.selecting {
            response.clone().on_hover_cursor(egui::CursorIcon::Crosshair);
        } else if response.dragged() && self.overflows().contains(&true) {
            response.clone().on_hover_cursor(egui::CursorIcon::Grabbing);
        }
    }
}

fn checkerboard(painter: &egui::Painter, rect: Rect, origin: Pos2) {
    const CELL: f32 = 8.0;
    if rect.is_negative() {
        return;
    }
    painter.rect_filled(rect, 0.0, Color32::from_gray(255));
    let mut mesh = Mesh::default();
    let (left, top) = (((rect.left() - origin.x) / CELL).floor() as i32, ((rect.top() - origin.y) / CELL).floor() as i32);
    let (right, bottom) = (((rect.right() - origin.x) / CELL).ceil() as i32, ((rect.bottom() - origin.y) / CELL).ceil() as i32);
    for y in top..bottom {
        for x in (left..right).filter(|x| (x + y).rem_euclid(2) == 1) {
            let cell = Rect::from_min_size(origin + vec2(x as f32, y as f32) * CELL, Vec2::splat(CELL)).intersect(rect);
            mesh.add_colored_rect(cell, Color32::from_gray(222));
        }
    }
    painter.add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// Vẽ xoay trên màn hình và xoay thật khi lưu phải ra cùng một hình.
    #[test]
    fn turning_on_screen_matches_the_saved_picture() {
        let image = RgbaImage::from_fn(3, 2, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        let mut turns = vec![Turn::default()];
        for _ in 0..3 {
            turns.push(turns.last().unwrap().right());
        }
        turns.extend(turns.clone().iter().map(|t| t.flip_horizontal()));
        for turn in turns {
            let saved = turn.apply(&image);
            assert_eq!(turn.size(vec2(3.0, 2.0)), vec2(saved.width() as f32, saved.height() as f32));
            for (x, y, pixel) in image.enumerate_pixels() {
                let at = turn.place((x as f32 + 0.5) / 3.0, (y as f32 + 0.5) / 2.0) * turn.size(vec2(3.0, 2.0));
                assert_eq!(saved.get_pixel(at.x as u32, at.y as u32), pixel, "{turn:?}");
            }
        }
        let turn = Turn::default().right();
        assert_eq!(turn.flip_horizontal().apply(&image), imageops::flip_horizontal(&turn.apply(&image)));
        assert_eq!(turn.flip_vertical().apply(&image), imageops::flip_vertical(&turn.apply(&image)));
        assert!(turn.left().is_none());
    }
}
