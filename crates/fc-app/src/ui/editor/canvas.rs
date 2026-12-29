//! Khung vẽ: hiện ảnh, phóng to thu nhỏ, tạo và chỉnh các hình chú thích.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{self, Color32, CursorIcon, Key, Pos2, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, pos2, vec2};
use fc_capture::annotate::{self, Color, Kind, Object, Point, Style};
use fc_capture::{icons, tr};
use image::RgbaImage;

use crate::ui::ACCENT;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    Select,
    Area,
    Draw(Kind),
    Fill,
    PickColor,
}

pub const DRAWING: [Kind; 17] = [
    Kind::Arrow, Kind::Line, Kind::DoubleArrow, Kind::Rectangle, Kind::Rounded, Kind::Ellipse, Kind::Pencil, Kind::Polyline, Kind::Polygon,
    Kind::Bracket, Kind::Text, Kind::Callout, Kind::Step, Kind::Marker, Kind::Highlight, Kind::Blur, Kind::Pixelate,
];

pub fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Rectangle => tr("Rectangle", "Hình chữ nhật"),
        Kind::Rounded => tr("Rounded rectangle", "Chữ nhật bo góc"),
        Kind::Ellipse => tr("Ellipse", "Hình elip"),
        Kind::Line => tr("Line", "Đường thẳng"),
        Kind::Arrow => tr("Arrow", "Mũi tên"),
        Kind::DoubleArrow => tr("Double arrow", "Mũi tên hai đầu"),
        Kind::Pencil => tr("Pencil", "Bút chì"),
        Kind::Polyline => tr("Polyline (double-click to finish)", "Đường gấp khúc (bấm đúp để xong)"),
        Kind::Polygon => tr("Polygon (double-click to finish)", "Đa giác (bấm đúp để xong)"),
        Kind::Bracket => tr("Bracket", "Dấu ngoặc"),
        Kind::Marker => tr("Highlighter pen", "Bút dạ quang"),
        Kind::Highlight => tr("Highlight area", "Tô sáng vùng"),
        Kind::Text => tr("Text", "Chữ"),
        Kind::Callout => tr("Callout (drag from the target)", "Hộp thoại (kéo từ điểm cần chỉ)"),
        Kind::Step => tr("Step number", "Số thứ tự"),
        Kind::Blur => tr("Blur area", "Làm mờ vùng"),
        Kind::Pixelate => tr("Pixelate area", "Che ô vuông"),
        Kind::Image => tr("Picture", "Ảnh"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Handle {
    /// Dấu theo trục ngang và dọc: -1 cạnh trái/trên, 1 cạnh phải/dưới, 0 giữ nguyên.
    Edge(i8, i8),
    Start,
    End,
    Tail,
    Scale,
}

enum Drag {
    None,
    Create { index: usize, start: Point },
    Move { index: usize, start: Point, original: Object },
    Resize { index: usize, handle: Handle, original: Object },
    Area { start: Point },
}

struct Cached {
    object: Object,
    /// Các hình nằm dưới, chỉ giữ khi kết quả phụ thuộc vào chúng.
    under: Vec<Object>,
    texture: Option<(TextureHandle, [f32; 4])>,
}

/// Việc khung vẽ nhờ bên ngoài làm.
#[derive(Default)]
pub struct Outcome {
    pub fill_at: Option<Point>,
    pub picked: Option<Color>,
    pub pointer: Option<Point>,
}

pub struct Canvas {
    pub tool: Tool,
    pub style: Style,
    pub marker: Style,
    pub selected: Option<usize>,
    /// Vùng chọn: trái, trên, phải, dưới.
    pub area: Option<[f32; 4]>,
    /// Điểm ảnh màn hình trên mỗi điểm ảnh của hình.
    pub zoom: f32,
    fit: bool,
    drag: Drag,
    building: Option<usize>,
    editing: Option<usize>,
    focus_text: bool,
    base: Option<(Arc<RgbaImage>, Vec<Tile>)>,
    cache: Vec<Cached>,
    scroll_to: Option<Vec2>,
}

const TILE: u32 = 2048;

/// Một mảnh ảnh nền: vị trí trong ảnh và texture.
type Tile = (egui::Rect, TextureHandle);

const OPTIONS: TextureOptions = TextureOptions {
    magnification: egui::TextureFilter::Nearest,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(egui::TextureFilter::Linear),
};

fn color_image(image: &RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw())
}

fn upload(context: &egui::Context, name: &str, image: &RgbaImage) -> TextureHandle {
    context.load_texture(name, color_image(image), OPTIONS)
}

fn constrain(kind: Kind, start: Point, end: Point) -> Point {
    let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
    if kind.is_line() {
        let step = std::f32::consts::FRAC_PI_4;
        let angle = (dy.atan2(dx) / step).round() * step;
        let length = dx.hypot(dy);
        return [start[0] + angle.cos() * length, start[1] + angle.sin() * length];
    }
    let size = dx.abs().max(dy.abs());
    [start[0] + size * dx.signum(), start[1] + size * dy.signum()]
}

fn handles(object: &Object) -> Vec<(Handle, Point)> {
    let [l, t, r, b] = object.frame();
    match object.kind {
        kind if kind.is_line() => vec![(Handle::Start, object.a), (Handle::End, object.b)],
        Kind::Text | Kind::Step => vec![(Handle::Scale, [r, b])],
        Kind::Callout => {
            let mut list = vec![(Handle::Scale, [r, b])];
            list.extend(object.points.first().map(|p| (Handle::Tail, *p)));
            list
        }
        _ => {
            let at = |s: i8, low: f32, high: f32| match s {
                -1 => low,
                0 => (low + high) / 2.0,
                _ => high,
            };
            let mut list = Vec::with_capacity(8);
            for y in -1..=1 {
                for x in -1..=1 {
                    if (x, y) != (0, 0) {
                        list.push((Handle::Edge(x, y), [at(x, l, r), at(y, t, b)]));
                    }
                }
            }
            list
        }
    }
}

/// Kéo một nút điều khiển của `original` tới `to`.
fn resized(original: &Object, handle: Handle, to: Point, keep_ratio: bool) -> Object {
    let mut object = original.clone();
    let mut frame = original.frame();
    match handle {
        Handle::Start => object.a = if keep_ratio { constrain(object.kind, object.b, to) } else { to },
        Handle::End => object.b = if keep_ratio { constrain(object.kind, object.a, to) } else { to },
        Handle::Tail => object.points = vec![to],
        Handle::Scale => {
            let height = (frame[3] - frame[1]).max(1.0);
            object.style.size = (original.style.size * (to[1] - frame[1]) / height).clamp(6.0, 600.0);
            object.fit_text();
        }
        Handle::Edge(x, y) => {
            let (width, height) = (frame[2] - frame[0], frame[3] - frame[1]);
            match x {
                -1 => frame[0] = to[0],
                1 => frame[2] = to[0],
                _ => {}
            }
            match y {
                -1 => frame[1] = to[1],
                1 => frame[3] = to[1],
                _ => {}
            }
            // Ảnh chèn vào giữ tỉ lệ khi kéo góc; hình khác thì cần giữ Shift.
            if x != 0 && y != 0 && (keep_ratio != (original.kind == Kind::Image)) && width > 0.5 && height > 0.5 {
                let scale = ((frame[2] - frame[0]) / width).max((frame[3] - frame[1]) / height).max(0.02);
                if x < 0 { frame[0] = frame[2] - width * scale } else { frame[2] = frame[0] + width * scale }
                if y < 0 { frame[1] = frame[3] - height * scale } else { frame[3] = frame[1] + height * scale }
            }
            object.set_frame(frame);
        }
    }
    object
}

impl Canvas {
    pub fn new(style: Style, marker: Style) -> Canvas {
        Canvas {
            tool: Tool::Select,
            style,
            marker,
            selected: None,
            area: None,
            zoom: 1.0,
            fit: true,
            drag: Drag::None,
            building: None,
            editing: None,
            focus_text: false,
            base: None,
            cache: Vec::new(),
            scroll_to: None,
        }
    }

    /// Đang vẽ dở hoặc gõ chữ: chưa ghi vào lịch sử hoàn tác.
    pub fn busy(&self) -> bool {
        !matches!(self.drag, Drag::None) || self.building.is_some() || self.editing.is_some()
    }

    pub fn fit_window(&mut self) {
        self.fit = true;
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.fit = false;
        self.zoom = zoom.clamp(0.05, 32.0);
    }

    pub fn set_tool(&mut self, tool: Tool, objects: &mut Vec<Object>) {
        self.finish(objects);
        self.tool = tool;
        if tool != Tool::Select {
            self.selected = None;
        }
        if tool != Tool::Area {
            self.area = None;
        }
    }

    /// Bỏ mọi thao tác dở, gọi khi hoàn tác hoặc đổi ảnh.
    pub fn reset(&mut self) {
        self.drag = Drag::None;
        self.building = None;
        self.editing = None;
        self.selected = None;
        self.area = None;
    }

    /// Kết thúc hình đang vẽ hoặc chữ đang gõ.
    pub fn finish(&mut self, objects: &mut Vec<Object>) {
        if let Some(index) = self.building.take() {
            if let Some(object) = objects.get_mut(index) {
                object.points.pop();
                object.points.dedup();
                if object.points.len() < 2 {
                    objects.remove(index);
                }
            }
        }
        if let Some(index) = self.editing.take() {
            if objects.get(index).is_some_and(|o| o.text.trim().is_empty()) {
                objects.remove(index);
                self.selected = None;
            }
        }
    }

    /// Kiểu nét của công cụ hiện tại hoặc của hình đang chọn.
    pub fn current_style<'a>(&'a mut self, objects: &'a mut [Object]) -> (Option<Kind>, &'a mut Style) {
        if let Some(object) = self.selected.and_then(|i| objects.get_mut(i)) {
            return (Some(object.kind), &mut object.style);
        }
        match self.tool {
            Tool::Draw(kind @ (Kind::Marker | Kind::Highlight)) => (Some(kind), &mut self.marker),
            Tool::Draw(kind) => (Some(kind), &mut self.style),
            _ => (None, &mut self.style),
        }
    }

    fn create(&mut self, kind: Kind, at: Point, objects: &mut Vec<Object>) -> usize {
        let style = if matches!(kind, Kind::Marker | Kind::Highlight) { &self.marker } else { &self.style };
        let mut object = Object::new(kind, at, style.clone());
        if kind.has_points() {
            object.points.push(at);
        }
        if kind == Kind::Step {
            let next = objects.iter().filter(|o| o.kind == Kind::Step).filter_map(|o| o.text.parse::<u32>().ok()).max().unwrap_or(0) + 1;
            object.text = next.to_string();
            object.fit_text();
            let half = (object.b[0] - object.a[0]) / 2.0;
            object.translate(-half, -half);
        }
        objects.push(object);
        objects.len() - 1
    }

    pub fn insert(&mut self, object: Object, objects: &mut Vec<Object>) {
        self.set_tool(Tool::Select, objects);
        objects.push(object);
        self.selected = Some(objects.len() - 1);
    }

    fn textures(&mut self, context: &egui::Context, base: &Arc<RgbaImage>, objects: &[Object]) {
        if self.base.as_ref().is_none_or(|(old, _)| !Arc::ptr_eq(old, base)) {
            // Video đổi ảnh liên tục nhưng giữ kích thước: dùng lại texture cũ.
            let mut old = self.base.take().filter(|(o, _)| o.dimensions() == base.dimensions()).map(|(_, tiles)| tiles.into_iter());
            let mut tiles = Vec::new();
            for y in (0..base.height()).step_by(TILE as usize) {
                for x in (0..base.width()).step_by(TILE as usize) {
                    let (w, h) = (TILE.min(base.width() - x), TILE.min(base.height() - y));
                    let tile = if (w, h) == base.dimensions() { None } else { Some(fc_capture::effects::crop(base, x, y, w, h)) };
                    let tile = tile.as_ref().unwrap_or(base);
                    let rect = egui::Rect::from_min_size(pos2(x as f32, y as f32), vec2(w as f32, h as f32));
                    let texture = match old.as_mut().and_then(Iterator::next) {
                        Some((_, mut texture)) => {
                            texture.set(color_image(tile), OPTIONS);
                            texture
                        }
                        None => upload(context, "tile", tile),
                    };
                    tiles.push((rect, texture));
                }
            }
            self.base = Some((Arc::clone(base), tiles));
            self.cache.retain(|c| !c.object.kind.reads_background());
        }
        for (index, object) in objects.iter().enumerate() {
            let under = if object.kind.reads_background() { &objects[..index] } else { &[] };
            if self.cache.get(index).is_some_and(|c| c.object == *object && c.under == under) {
                continue;
            }
            let background = if under.is_empty() { Arc::clone(base) } else { Arc::new(annotate::flatten(base, under)) };
            let texture = object.patch(&background).map(|(x, y, patch)| {
                let size = [x as f32, y as f32, patch.width() as f32, patch.height() as f32];
                (upload(context, "object", &patch), size)
            });
            let cached = Cached { object: object.clone(), under: under.to_vec(), texture };
            if index < self.cache.len() { self.cache[index] = cached } else { self.cache.push(cached) }
        }
        self.cache.truncate(objects.len());
    }

    pub fn show(&mut self, ui: &mut egui::Ui, base: &Arc<RgbaImage>, objects: &mut Vec<Object>) -> Outcome {
        let mut outcome = Outcome::default();
        let context = ui.ctx().clone();
        let pixels = context.pixels_per_point();
        let available = ui.available_size();
        let size = vec2(base.width() as f32, base.height() as f32);
        if self.fit {
            // Ảnh chụp cuộn rất dài thì vừa theo bề ngang, để còn đọc được.
            let across = available.x * pixels / size.x;
            let down = available.y * pixels / size.y;
            let fit = if size.y > size.x * 3.0 { across } else { across.min(down) };
            self.zoom = (fit * 0.98).min(1.0);
            if self.zoom > 0.93 && size.x <= available.x * pixels && size.y <= available.y * pixels {
                self.zoom = 1.0;
            }
        }
        let hovered = ui.rect_contains_pointer(ui.available_rect_before_wrap());
        let mut anchor = None;
        if hovered {
            let factor = ui.input(|i| i.zoom_delta());
            if factor != 1.0 {
                anchor = ui.input(|i| i.pointer.hover_pos()).map(|p| (p, self.zoom));
                self.set_zoom(self.zoom * factor);
            }
        }

        let scale = self.zoom / pixels;
        let content = size * scale;
        let mut area = egui::ScrollArea::both().auto_shrink(false).drag_to_scroll(false).id_salt("canvas");
        if let Some(offset) = self.scroll_to.take() {
            area = area.scroll_offset(offset);
        }
        let viewport = ui.available_rect_before_wrap();
        let output = area.show(ui, |ui| {
            let (rect, response) = ui.allocate_exact_size(content.max(ui.available_size()), Sense::click_and_drag());
            let origin = rect.min + ((rect.size() - content) / 2.0).max(Vec2::ZERO);
            // Khớp lưới điểm ảnh để ảnh 100% không bị nhoè.
            let origin = pos2((origin.x * pixels).round() / pixels, (origin.y * pixels).round() / pixels);
            self.textures(&context, base, objects);
            self.paint(ui, origin, scale, base, objects);
            self.interact(ui, &response, origin, scale, base, objects, &mut outcome);
            self.paint_marks(ui, origin, scale, objects);
            self.text_box(ui, origin, scale, objects);
            origin
        });
        if let Some((pointer, old)) = anchor {
            // Giữ nguyên điểm dưới con trỏ khi phóng.
            let ratio = self.zoom / old;
            let local = pointer - viewport.min;
            self.scroll_to = Some(((output.state.offset + local) * ratio - local).max(Vec2::ZERO));
            context.request_repaint();
        }
        outcome
    }

    fn paint(&self, ui: &egui::Ui, origin: Pos2, scale: f32, base: &RgbaImage, objects: &[Object]) {
        let painter = ui.painter();
        let whole = egui::Rect::from_min_size(origin, vec2(base.width() as f32, base.height() as f32) * scale);
        checkerboard(painter, whole.intersect(ui.clip_rect()), origin);
        let uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        if let Some((_, tiles)) = &self.base {
            for (rect, texture) in tiles {
                let target = egui::Rect::from_min_size(origin + rect.min.to_vec2() * scale, rect.size() * scale);
                if target.intersects(ui.clip_rect()) {
                    painter.image(texture.id(), target, uv, Color32::WHITE);
                }
            }
        }
        for cached in &self.cache[..objects.len().min(self.cache.len())] {
            if let Some((texture, [x, y, w, h])) = &cached.texture {
                painter.image(texture.id(), egui::Rect::from_min_size(origin + vec2(*x, *y) * scale, vec2(*w, *h) * scale), uv, Color32::WHITE);
            }
        }
        painter.rect_stroke(whole, 0.0, Stroke::new(1.0, Color32::from_gray(128)), StrokeKind::Outside);
    }

    fn paint_marks(&self, ui: &egui::Ui, origin: Pos2, scale: f32, objects: &[Object]) {
        let painter = ui.painter();
        let at = |p: Point| origin + vec2(p[0], p[1]) * scale;
        if let Some(object) = self.selected.and_then(|i| objects.get(i)) {
            let [l, t, r, b] = object.frame();
            if !object.kind.is_line() {
                painter.rect_stroke(egui::Rect::from_min_max(at([l, t]), at([r, b])), 0.0, Stroke::new(1.0, ACCENT), StrokeKind::Outside);
            }
            for (_, p) in handles(object) {
                let square = egui::Rect::from_center_size(at(p), vec2(8.0, 8.0));
                painter.rect(square, 1.0, Color32::WHITE, Stroke::new(1.0, ACCENT), StrokeKind::Middle);
            }
        }
        if let Some([l, t, r, b]) = self.area {
            let rect = egui::Rect::from_min_max(at([l, t]), at([r, b]));
            painter.rect_stroke(rect, 0.0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
            let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
            painter.extend(egui::Shape::dashed_line(&corners, Stroke::new(1.0, Color32::WHITE), 5.0, 5.0));
            let text = format!("{:.0} x {:.0}", r - l, b - t);
            let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::WHITE);
            let label = egui::Rect::from_min_size(rect.left_top() - vec2(0.0, 22.0), galley.size() + vec2(10.0, 4.0));
            painter.rect_filled(label, 3.0, Color32::from_black_alpha(190));
            painter.galley(label.min + vec2(5.0, 2.0), galley, Color32::WHITE);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn interact(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        origin: Pos2,
        scale: f32,
        base: &RgbaImage,
        objects: &mut Vec<Object>,
        outcome: &mut Outcome,
    ) {
        let to_image = |p: Pos2| [(p.x - origin.x) / scale, (p.y - origin.y) / scale];
        let (pointer, press, shift) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.press_origin(), i.modifiers.shift));
        let Some(position) = pointer.map(to_image) else { return };
        if response.hovered() {
            outcome.pointer = Some(position);
        }
        let limits = [base.width() as f32, base.height() as f32];
        let inside = |p: Point| [p[0].round().clamp(0.0, limits[0]), p[1].round().clamp(0.0, limits[1])];
        let grip = 7.0 / scale;
        let handle_at = |canvas: &Canvas, objects: &[Object], p: Point| {
            let index = canvas.selected?;
            let list = handles(objects.get(index)?);
            list.into_iter().find(|(_, h)| (h[0] - p[0]).abs() < grip && (h[1] - p[1]).abs() < grip).map(|(h, _)| (index, h))
        };
        let object_at = |objects: &[Object], p: Point| objects.iter().rposition(|o| o.hit(p, 5.0 / scale));

        // Dời khung nhìn bằng nút giữa.
        if response.dragged_by(egui::PointerButton::Middle) {
            ui.scroll_with_delta(response.drag_delta());
            return;
        }
        if response.hovered() {
            let icon = match self.tool {
                Tool::Select => match handle_at(self, objects, position) {
                    Some((_, Handle::Edge(x, y))) if x == 0 || y == 0 => if x == 0 { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal },
                    Some((_, Handle::Edge(x, y))) => if x == y { CursorIcon::ResizeNwSe } else { CursorIcon::ResizeNeSw },
                    Some((_, Handle::Scale)) => CursorIcon::ResizeNwSe,
                    Some(_) => CursorIcon::Crosshair,
                    None if object_at(objects, position).is_some() => CursorIcon::Move,
                    None => CursorIcon::Default,
                },
                Tool::Draw(Kind::Text) => CursorIcon::Text,
                _ => CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
        }

        if response.drag_started_by(egui::PointerButton::Primary) {
            let start = press.map_or(position, to_image);
            if self.editing.is_some() {
                self.finish(objects);
            }
            match self.tool {
                Tool::Select => {
                    if let Some((index, handle)) = handle_at(self, objects, start) {
                        self.drag = Drag::Resize { index, handle, original: objects[index].clone() };
                    } else {
                        self.selected = object_at(objects, start);
                        if let Some(index) = self.selected {
                            self.drag = Drag::Move { index, start, original: objects[index].clone() };
                        }
                    }
                }
                Tool::Area => self.drag = Drag::Area { start: inside(start) },
                Tool::Draw(Kind::Polyline | Kind::Polygon | Kind::Text | Kind::Step) => {}
                Tool::Draw(kind) => {
                    let index = self.create(kind, start, objects);
                    if kind == Kind::Callout {
                        objects[index].points = vec![start];
                        objects[index].fit_text();
                    }
                    self.drag = Drag::Create { index, start };
                }
                Tool::Fill | Tool::PickColor => {}
            }
        }

        match &self.drag {
            Drag::None => {}
            Drag::Create { index, start } => {
                let object = &mut objects[*index];
                if object.kind == Kind::Callout {
                    let frame = object.frame();
                    let (w, h) = (frame[2] - frame[0], frame[3] - frame[1]);
                    object.a = [position[0] - w / 2.0, position[1] - h / 2.0];
                    object.fit_text();
                } else if object.kind.has_points() {
                    if shift {
                        object.points = vec![*start, position];
                    } else if object.points.last().is_none_or(|p| (p[0] - position[0]).hypot(p[1] - position[1]) > 1.2 / scale.max(0.5)) {
                        object.points.push(position);
                    }
                } else {
                    object.b = if shift { constrain(object.kind, *start, position) } else { position };
                }
            }
            Drag::Move { index, start, original } => {
                let mut object = original.clone();
                object.translate((position[0] - start[0]).round(), (position[1] - start[1]).round());
                objects[*index] = object;
            }
            Drag::Resize { index, handle, original } => objects[*index] = resized(original, *handle, position, shift),
            Drag::Area { start } => {
                let end = inside(if shift { constrain(Kind::Rectangle, *start, position) } else { position });
                self.area = Some([start[0].min(end[0]), start[1].min(end[1]), start[0].max(end[0]), start[1].max(end[1])]);
            }
        }
        if response.drag_stopped() || (!matches!(self.drag, Drag::None) && !ui.input(|i| i.pointer.any_down())) {
            match std::mem::replace(&mut self.drag, Drag::None) {
                Drag::Create { index, .. } if objects[index].kind == Kind::Callout => {
                    self.selected = Some(index);
                    self.editing = Some(index);
                    self.focus_text = true;
                }
                Drag::Create { index, .. } => {
                    let [l, t, r, b] = objects[index].frame();
                    if (r - l).max(b - t) < 3.0 {
                        objects.remove(index);
                    } else {
                        self.selected = (!objects[index].kind.has_points()).then_some(index);
                    }
                }
                Drag::Area { .. } if self.area.is_some_and(|[l, t, r, b]| r - l < 2.0 || b - t < 2.0) => self.area = None,
                _ => {}
            }
        }

        if let Some(index) = self.building {
            if let Some(last) = objects.get_mut(index).and_then(|o| o.points.last_mut()) {
                *last = position;
            }
            ui.ctx().request_repaint();
        }
        if response.double_clicked() {
            if self.building.is_some() {
                // Cú bấm đầu của bấm đúp đã thêm một điểm trùng, `finish` sẽ bỏ nó.
                self.finish(objects);
                return;
            }
            if let Some(index) = object_at(objects, position).filter(|i| objects[*i].kind.has_text()) {
                self.selected = Some(index);
                self.editing = Some(index);
                self.focus_text = true;
                return;
            }
        }
        if !response.clicked() {
            return;
        }
        let was_typing = self.editing.is_some();
        if was_typing {
            self.finish(objects);
        }
        match self.tool {
            Tool::Select => self.selected = object_at(objects, position),
            Tool::Area => self.area = None,
            Tool::Draw(kind @ (Kind::Polyline | Kind::Polygon)) => match self.building {
                Some(index) => objects[index].points.push(position),
                None => {
                    let index = self.create(kind, position, objects);
                    objects[index].points.push(position);
                    self.building = Some(index);
                }
            },
            Tool::Draw(Kind::Step) => {
                self.create(Kind::Step, position, objects);
            }
            // Bấm ra ngoài khi đang gõ là kết thúc, không mở thêm ô chữ mới.
            Tool::Draw(Kind::Text) if !was_typing => {
                let index = self.create(Kind::Text, position, objects);
                objects[index].fit_text();
                objects[index].translate(0.0, -self.style.size * 0.6);
                self.selected = Some(index);
                self.editing = Some(index);
                self.focus_text = true;
            }
            Tool::Draw(_) => self.selected = object_at(objects, position),
            Tool::Fill => outcome.fill_at = Some(position),
            Tool::PickColor => {
                let (x, y) = (position[0].floor(), position[1].floor());
                if x >= 0.0 && y >= 0.0 && x < limits[0] && y < limits[1] {
                    // Lấy màu đang nhìn thấy, kể cả của hình đã vẽ. Chỗ trong suốt cũng cho màu tô được.
                    let [r, g, b, _] = annotate::flatten(base, objects).get_pixel(x as u32, y as u32).0;
                    outcome.picked = Some([r, g, b, 255]);
                }
            }
        }
    }

    fn text_box(&mut self, ui: &egui::Ui, origin: Pos2, scale: f32, objects: &mut Vec<Object>) {
        let Some(index) = self.editing else { return };
        let Some(object) = objects.get_mut(index) else {
            self.editing = None;
            return;
        };
        let [l, _, _, b] = object.frame();
        let place = origin + vec2(l, b) * scale + vec2(0.0, 8.0);
        let mut done = false;
        egui::Area::new(egui::Id::new("object text")).order(egui::Order::Foreground).fixed_pos(place).constrain(true).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                let edit = ui.add(egui::TextEdit::multiline(&mut object.text).desired_rows(2).desired_width(280.0).hint_text(tr("Type here", "Gõ chữ vào đây")));
                if self.focus_text {
                    edit.request_focus();
                    self.focus_text = false;
                }
                if edit.changed() {
                    object.fit_text();
                }
                ui.horizontal(|ui| {
                    done = ui.button(tr("Done", "Xong")).clicked();
                    ui.weak(tr("Esc or Ctrl+Enter", "Esc hoặc Ctrl+Enter"));
                });
            });
        });
        done |= ui.input(|i| i.key_pressed(Key::Escape) || (i.modifiers.command && i.key_pressed(Key::Enter)));
        if done {
            self.finish(objects);
        }
    }
}

fn checkerboard(painter: &egui::Painter, rect: egui::Rect, origin: Pos2) {
    const CELL: f32 = 10.0;
    painter.rect_filled(rect, 0.0, Color32::from_gray(245));
    if !rect.is_positive() {
        return;
    }
    let first = |v: f32, start: f32| ((v - start) / CELL).floor() as i32;
    for row in first(rect.top(), origin.y)..=first(rect.bottom(), origin.y) {
        for column in first(rect.left(), origin.x)..=first(rect.right(), origin.x) {
            if (row + column) % 2 != 0 {
                let cell = egui::Rect::from_min_size(origin + vec2(column as f32, row as f32) * CELL, vec2(CELL, CELL)).intersect(rect);
                painter.rect_filled(cell, 0.0, Color32::from_gray(215));
            }
        }
    }
}

/// Nút biểu tượng vẽ từ SVG, đổi màu theo giao diện sáng tối.
#[derive(Default)]
pub struct Icons(HashMap<(usize, u32), TextureHandle>);

impl Icons {
    pub fn button(&mut self, ui: &mut egui::Ui, icon: &'static str, selected: bool, tip: &str) -> egui::Response {
        const SIZE: f32 = 20.0;
        let pixels = (SIZE * ui.ctx().pixels_per_point()).round() as u32;
        let texture = self.0.entry((icon.as_ptr() as usize, pixels)).or_insert_with(|| {
            let image = annotate::render_svg(pixels, pixels, pixels as f32 / 24.0, &icons::place(icon, 0.0, 0.0, 24.0, "white"));
            let image = image.map_or_else(|| RgbaImage::new(1, 1), |p| annotate::to_image(&p));
            let size = [image.width() as usize, image.height() as usize];
            ui.ctx().load_texture("icon", egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()), TextureOptions::LINEAR)
        });
        let tint = if selected { Color32::WHITE } else { ui.visuals().text_color() };
        let picture = egui::Image::new((texture.id(), vec2(SIZE, SIZE))).tint(tint);
        ui.add(egui::ImageButton::new(picture).selected(selected).corner_radius(4.0)).on_hover_text(tip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_handles() {
        let mut object = Object::new(Kind::Rectangle, [10.0, 10.0], Style::default());
        object.b = [30.0, 20.0];
        assert_eq!(resized(&object, Handle::Edge(1, 1), [50.0, 60.0], false).frame(), [10.0, 10.0, 50.0, 60.0]);
        // Kéo quá cạnh đối diện thì hình lật sang bên kia.
        assert_eq!(resized(&object, Handle::Edge(1, 0), [0.0, 0.0], false).frame(), [0.0, 10.0, 10.0, 20.0]);
        let kept = resized(&object, Handle::Edge(1, 1), [50.0, 20.0], true).frame();
        assert_eq!(kept, [10.0, 10.0, 50.0, 30.0]);
        let mut line = Object::new(Kind::Line, [0.0, 0.0], Style::default());
        line.b = [10.0, 0.0];
        assert_eq!(resized(&line, Handle::End, [20.0, 1.0], true).b[1].round(), 0.0);
    }

    #[test]
    fn unfinished_objects_are_dropped() {
        let mut canvas = Canvas::new(Style::default(), Style::default());
        let mut objects = Vec::new();
        let index = canvas.create(Kind::Polyline, [1.0, 1.0], &mut objects);
        objects[index].points.push([1.0, 1.0]);
        canvas.building = Some(index);
        canvas.finish(&mut objects);
        assert!(objects.is_empty());
        for expected in ["1", "2", "3"] {
            let index = canvas.create(Kind::Step, [50.0, 50.0], &mut objects);
            assert_eq!(objects[index].text, expected);
        }
    }
}
