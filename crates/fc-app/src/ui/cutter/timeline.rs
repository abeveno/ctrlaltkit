//! Thanh thời gian: ảnh thu nhỏ, dạng sóng, keyframe và các đoạn cắt, phóng to được.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use fc_cut::time;

use super::super::{ACCENT, FAILURE};
use super::background::{Scan, Thumbnails};
use super::document::Document;

const COLORS: [Color32; 8] = [
    Color32::from_rgb(0x2f, 0x7f, 0xd6), Color32::from_rgb(0x2e, 0x9e, 0x5b), Color32::from_rgb(0xd9, 0x8a, 0x1f), Color32::from_rgb(0x9b, 0x59, 0xc4),
    Color32::from_rgb(0xc9, 0x4f, 0x7c), Color32::from_rgb(0x1f, 0x9f, 0xa8), Color32::from_rgb(0x8a, 0x8f, 0x2a), Color32::from_rgb(0xc2, 0x5b, 0x35),
];

pub fn color(index: usize) -> Color32 {
    COLORS[index % COLORS.len()]
}

/// Khoảng thời gian đang thấy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub start: f64,
    pub length: f64,
}

impl View {
    pub fn whole(duration: f64) -> View {
        View { start: 0.0, length: duration.max(0.01) }
    }

    pub fn is_whole(&self, duration: f64) -> bool {
        self.length >= duration - 1e-6
    }

    /// Phóng to `factor` lần, giữ nguyên chỗ của `anchor`.
    pub fn zoom(&mut self, factor: f64, anchor: f64, duration: f64) {
        let length = (self.length / factor).clamp(0.2f64.min(duration), duration.max(0.01));
        let share = ((anchor - self.start) / self.length).clamp(0.0, 1.0);
        self.start = anchor - share * length;
        self.length = length;
        self.pan(0.0, duration);
    }

    pub fn pan(&mut self, by: f64, duration: f64) {
        self.start = (self.start + by).clamp(0.0, (duration - self.length).max(0.0));
    }

    /// Cuộn để thấy `time`.
    pub fn follow(&mut self, time: f64, duration: f64) {
        if time < self.start || time > self.start + self.length {
            self.start = time - self.length * 0.1;
            self.pan(0.0, duration);
        }
    }

    pub fn end(&self) -> f64 {
        self.start + self.length
    }
}

const STEPS: [f64; 19] = [0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0, 7200.0, 18000.0];

/// Khoảng cách giữa hai vạch giờ, đủ thưa để chữ không đè nhau.
fn tick_step(seconds_per_label: f64) -> f64 {
    STEPS.into_iter().find(|s| *s >= seconds_per_label).unwrap_or(36000.0)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Grab {
    /// Đang kéo con trỏ thời gian.
    Cursor,
    Start(usize),
    End(usize),
}

#[derive(Default)]
pub struct Answer {
    pub seek: Option<f64>,
    pub select: Option<usize>,
}

pub struct Timeline<'a> {
    pub document: &'a mut Document,
    pub view: &'a mut View,
    pub grab: &'a mut Option<Grab>,
    pub scan: &'a Scan,
    pub thumbnails: Option<&'a mut Thumbnails>,
    pub waveform: bool,
    pub time: f64,
    /// Số hình mỗi giây; `None` khi file chỉ có tiếng.
    pub fps: Option<f64>,
}

/// Khung hình gần `time` nhất, để giờ của đoạn cắt trùng với hình đang thấy.
fn nearest_frame(time: f64, fps: f64, keyframes: &[f64], duration: f64) -> f64 {
    if time + 0.5 / fps >= duration {
        return duration;
    }
    // Hình đầu tiên không phải lúc nào cũng ở giây 0.
    let first = keyframes.first().copied().unwrap_or(0.0);
    (first + ((time - first) * fps).round() / fps).clamp(0.0, duration)
}

impl Timeline<'_> {
    pub fn show(self, ui: &mut egui::Ui) -> Answer {
        let Timeline { document, view, grab, scan, thumbnails, waveform, time: now, fps } = self;
        const RULER: f32 = 18.0;
        const WAVE: f32 = 40.0;
        const SEGMENTS: f32 = 28.0;
        const BAR: f32 = 8.0;
        let duration = document.duration();
        let pictures = thumbnails.as_ref().map_or(0.0, |t| t.size.y);
        let wave = if waveform { WAVE } else { 0.0 };
        let height = RULER + pictures + wave + SEGMENTS + if view.is_whole(duration) { 0.0 } else { BAR + 2.0 };
        let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
        let painter = ui.painter_at(area);
        let visuals = ui.visuals().clone();
        let mut answer = Answer::default();

        // Lăn chuột: Ctrl để phóng to, không thì cuộn ngang.
        if response.hovered() {
            let (scroll, zoom, pointer) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
            if zoom != 1.0 {
                let anchor = pointer.map_or(now, |p| view.start + ((p.x - area.left()) / area.width()) as f64 * view.length);
                view.zoom(zoom as f64, anchor, duration);
            } else if scroll != egui::Vec2::ZERO {
                let by = if scroll.x.abs() > scroll.y.abs() { scroll.x } else { scroll.y };
                view.pan(-(by / area.width()) as f64 * view.length, duration);
            }
        }
        let view = *view;
        let x_of = |time: f64| area.left() + ((time - view.start) / view.length) as f32 * area.width();
        let time_at = |x: f32| (view.start + ((x - area.left()) / area.width()) as f64 * view.length).clamp(0.0, duration);

        painter.rect_filled(area, 3.0, visuals.extreme_bg_color);
        let step = tick_step(view.length / (area.width() as f64 / 90.0).max(1.0));
        let mut tick = (view.start / step).ceil() * step;
        while tick <= view.end() + 1e-9 {
            let x = x_of(tick);
            painter.line_segment([pos2(x, area.top() + RULER - 5.0), pos2(x, area.top() + RULER)], Stroke::new(1.0, visuals.weak_text_color()));
            painter.text(pos2(x + 3.0, area.top() + 1.0), Align2::LEFT_TOP, time::short(tick), FontId::proportional(11.0), visuals.weak_text_color());
            tick += step;
        }
        let mut top = area.top() + RULER;

        if let Some(thumbnails) = thumbnails {
            // Ảnh gắn với mốc thời gian cố định, để cuộn không phải lấy lại.
            // Ảnh sau đè lên ảnh trước, nên khoảng cách nhỏ hơn bề ngang ảnh thì không bị hở.
            let widest = thumbnails.size.x as f64 / area.width() as f64 * view.length;
            let share = STEPS.into_iter().rev().find(|s| *s <= widest).unwrap_or(widest);
            let first = (view.start / share).floor() as i64;
            let last = (view.end().min(duration - 0.001) / share).floor() as i64;
            let times: Vec<i64> = (first..=last).map(|i| (i as f64 * share * 1000.0).round() as i64).collect();
            let strip = painter.with_clip_rect(Rect::from_min_max(pos2(area.left(), top), pos2(area.right(), top + pictures)));
            for (time, picture) in times.iter().zip(thumbnails.show(ui.ctx(), &times)) {
                if let Some(picture) = picture {
                    let place = Rect::from_min_size(pos2(x_of(*time as f64 / 1000.0), top), thumbnails.size);
                    strip.image(picture, place, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
            }
            top += pictures;
        }

        if waveform {
            let middle = top + WAVE / 2.0;
            if let Some(peaks) = scan.columns(view.start, view.end(), area.width() as usize) {
                let color = visuals.text_color().gamma_multiply(0.55);
                for (i, peak) in peaks.into_iter().enumerate() {
                    let x = area.left() + i as f32 + 0.5;
                    let half = (peak.sqrt() * (WAVE / 2.0 - 2.0)).max(0.5);
                    painter.line_segment([pos2(x, middle - half), pos2(x, middle + half)], Stroke::new(1.0, color));
                }
            }
            top += WAVE;
        }

        // Đoạn cắt.
        let row = Rect::from_min_max(pos2(area.left(), top), pos2(area.right(), top + SEGMENTS));
        painter.rect_filled(row, 0.0, visuals.faint_bg_color);
        for (index, segment) in document.segments.iter().enumerate() {
            let current = index == document.current;
            let color = if segment.selected { color(index) } else { Color32::from_gray(110) };
            let left = x_of(segment.start);
            let Some(end) = segment.end else {
                let tip = pos2(left, row.top() + 2.0);
                painter.add(egui::Shape::convex_polygon(vec![tip + vec2(-5.0, 0.0), tip + vec2(5.0, 0.0), tip + vec2(0.0, 9.0)], color, Stroke::NONE));
                painter.line_segment([pos2(left, row.top()), pos2(left, row.bottom())], Stroke::new(if current { 2.0 } else { 1.0 }, color));
                continue;
            };
            let block = Rect::from_min_max(pos2(left, row.top() + 3.0), pos2(x_of(end).max(left + 2.0), row.bottom() - 3.0));
            if !block.intersects(row) {
                continue;
            }
            painter.rect_filled(block, 3.0, color.gamma_multiply(if current { 0.95 } else { 0.55 }));
            if current {
                painter.rect_stroke(block, 3.0, Stroke::new(2.0, visuals.strong_text_color()), StrokeKind::Inside);
                // Phần sẽ giữ lại cũng được tô nhẹ lên ảnh và dạng sóng.
                let shade = Rect::from_min_max(pos2(block.left(), area.top() + RULER), pos2(block.right(), row.top()));
                painter.rect_filled(shade, 0.0, color.gamma_multiply(0.18));
            }
            let name = if segment.name.is_empty() { (index + 1).to_string() } else { format!("{} {}", index + 1, segment.name) };
            let visible = block.intersect(row);
            if visible.width() > 16.0 {
                painter.with_clip_rect(visible).text(pos2(visible.left() + 6.0, visible.center().y), Align2::LEFT_CENTER, name, FontId::proportional(12.0), Color32::WHITE);
            }
        }

        // Keyframe chỉ vẽ khi đủ thưa để nhìn ra.
        let from = document.keyframes.partition_point(|t| *t < view.start);
        let to = document.keyframes.partition_point(|t| *t <= view.end());
        if to - from < (area.width() / 5.0) as usize {
            for time in &document.keyframes[from..to] {
                let x = x_of(*time);
                painter.line_segment([pos2(x, row.bottom() - 6.0), pos2(x, row.bottom())], Stroke::new(1.0, Color32::from_rgb(0xe0, 0xa0, 0x20)));
            }
        }

        // Thanh cuộn khi đang phóng to.
        let bar = Rect::from_min_max(pos2(area.left(), row.bottom() + 2.0), area.right_bottom());
        if !view.is_whole(duration) {
            let at = |t: f64| bar.left() + (t / duration) as f32 * bar.width();
            painter.rect_filled(Rect::from_min_max(pos2(at(view.start), bar.top()), pos2(at(view.end()).max(at(view.start) + 6.0), bar.bottom())), 3.0, visuals.weak_text_color());
        }

        let x = x_of(now);
        painter.line_segment([pos2(x, area.top()), pos2(x, row.bottom())], Stroke::new(2.0, FAILURE));

        // Mép đoạn đang chọn kéo được.
        let edge_at = |document: &Document, x: f32| {
            let segment = document.segment()?;
            let (a, b) = (x_of(segment.start), segment.end.map(x_of));
            let near = |edge: f32| (x - edge).abs() <= 5.0;
            match b {
                Some(b) if near(b) && (x >= b || !near(a)) => Some(Grab::End(document.current)),
                _ if near(a) => Some(Grab::Start(document.current)),
                _ => None,
            }
        };
        let hover = response.hover_pos().filter(|p| row.contains(*p)).and_then(|p| edge_at(document, p.x));
        if hover.is_some() || matches!(grab, Some(Grab::Start(_) | Grab::End(_))) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if response.drag_started() || (response.clicked() && grab.is_none()) {
            let origin = ui.input(|i| i.pointer.press_origin()).or(response.interact_pointer_pos()).unwrap_or(area.min);
            *grab = Some(if row.contains(origin) { edge_at(document, origin.x).filter(|_| !response.clicked()).unwrap_or(Grab::Cursor) } else { Grab::Cursor });
            if matches!(grab, Some(Grab::Start(_) | Grab::End(_))) {
                document.checkpoint();
            } else if row.contains(origin) && response.clicked() {
                let at = time_at(origin.x);
                // Bấm lại vào chỗ nhiều đoạn chồng nhau thì chọn đoạn kế tiếp.
                let count = document.segments.len();
                let hit = |i: &usize| {
                    let s = &document.segments[*i];
                    s.end.map_or((x_of(s.start) - origin.x).abs() < 6.0, |e| s.start <= at && at <= e)
                };
                answer.select = (1..=count).map(|k| (document.current + k) % count).find(hit);
            }
        }
        if let (Some(pointer), Some(held)) = (response.interact_pointer_pos(), *grab) {
            let at = time_at(pointer.x);
            let at = fps.map_or(at, |fps| nearest_frame(at, fps, &document.keyframes, duration));
            match held {
                Grab::Cursor => {}
                Grab::Start(index) => {
                    if let Some(segment) = document.segments.get_mut(index) {
                        segment.start = segment.end.map_or(at, |e| at.min(e - 0.01)).max(0.0);
                    }
                }
                Grab::End(index) => {
                    if let Some(segment) = document.segments.get_mut(index) {
                        segment.end = Some(at.max(segment.start + 0.01).min(duration));
                    }
                }
            }
            if response.clicked() || response.dragged() {
                answer.seek = Some(at);
            }
        }
        if response.drag_stopped() || response.clicked() {
            *grab = None;
        }
        if let Some(pointer) = response.hover_pos().filter(|_| !response.dragged()) {
            painter.line_segment([pos2(pointer.x, area.top()), pos2(pointer.x, row.bottom())], Stroke::new(1.0, ACCENT.gamma_multiply(0.6)));
            response.on_hover_text_at_pointer(time::clock(time_at(pointer.x)));
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_found() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(nearest_frame(8.77, 30.0, &[], 20.0), 263.0 / 30.0));
        assert!(near(nearest_frame(1.01, 25.0, &[0.023], 20.0), 1.023));
        assert_eq!(nearest_frame(0.0, 25.0, &[0.023], 20.0), 0.0);
        assert_eq!(nearest_frame(19.99, 25.0, &[0.023], 20.0), 20.0);
    }

    #[test]
    fn zooming_keeps_the_anchor() {
        let mut view = View::whole(100.0);
        view.zoom(4.0, 50.0, 100.0);
        assert_eq!(view, View { start: 37.5, length: 25.0 });
        view.zoom(2.0, 60.0, 100.0);
        assert!((view.length - 12.5).abs() < 1e-9 && ((60.0 - view.start) / view.length - 0.9).abs() < 1e-9);
        view.pan(-500.0, 100.0);
        assert_eq!(view.start, 0.0);
        view.follow(99.0, 100.0);
        assert!(view.start <= 99.0 && view.end() <= 100.0 && view.end() >= 99.0);
        view.zoom(0.001, 99.0, 100.0);
        assert_eq!(view, View::whole(100.0));
        // File rất ngắn cũng không được phóng quá cỡ.
        let mut tiny = View::whole(0.1);
        tiny.zoom(50.0, 0.0, 0.1);
        assert_eq!(tiny, View::whole(0.1));
    }

    #[test]
    fn ticks_stay_apart() {
        assert_eq!(tick_step(0.01), 0.05);
        assert_eq!(tick_step(6.0), 10.0);
        assert_eq!(tick_step(1e9), 36000.0);
    }
}
