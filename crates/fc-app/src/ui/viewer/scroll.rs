//! Cuộn theo dòng, chịu được hàng trăm triệu dòng; `ScrollArea` của egui tính bằng điểm ảnh nên mất chính xác.

use eframe::egui::{self, Key, Rect, Sense, pos2};

pub const BAR: f32 = 12.0;

#[derive(Default)]
pub struct Scroller {
    /// Dòng trên cùng, có thể lẻ.
    pub top: f64,
    wheel: f32,
}

impl Scroller {
    /// Đưa dòng này vào khung nhìn.
    pub fn reveal(&mut self, row: usize, visible: usize) {
        let row = row as f64;
        if row < self.top || row > self.top + visible as f64 - 2.0 {
            self.top = (row - visible as f64 / 3.0).max(0.0);
        }
    }

    /// Nhận con lăn, phím và thanh cuộn ở mép phải của `area`. `keys`: có được nhận phím không.
    pub fn show(&mut self, ui: &mut egui::Ui, area: Rect, rows: u64, row_height: f32, keys: bool) -> usize {
        let visible = (area.height() / row_height).max(1.0) as f64;
        let most = (rows as f64 - visible.floor() + 1.0).max(0.0);
        if ui.rect_contains_pointer(area) {
            self.wheel -= ui.input(|i| i.smooth_scroll_delta.y);
            let moved = (self.wheel / row_height).trunc();
            self.top += moved as f64;
            self.wheel -= moved * row_height;
        }
        if keys {
            let page = (visible - 1.0).max(1.0);
            let by = ui.input(|i| {
                let down = |key| i.key_pressed(key) as i32 as f64;
                let far = if i.modifiers.command { most.max(1.0) } else { 0.0 };
                down(Key::ArrowDown) - down(Key::ArrowUp) + (down(Key::PageDown) - down(Key::PageUp)) * page + (down(Key::End) - down(Key::Home)) * far.max(rows as f64)
            });
            self.top += by;
        }
        let track = Rect::from_min_max(pos2(area.right() - BAR, area.top()), area.max);
        if most > 0.0 {
            let response = ui.interact(track, ui.id().with("scroll"), Sense::click_and_drag());
            let length = ((visible / rows as f64) as f32 * track.height()).clamp(24.0, track.height());
            let room = (track.height() - length).max(1.0);
            if let Some(at) = response.interact_pointer_pos() {
                self.top = ((at.y - track.top() - length / 2.0) / room).clamp(0.0, 1.0) as f64 * most;
            }
            let y = track.top() + (self.top.clamp(0.0, most) / most) as f32 * room;
            let visuals = ui.style().interact(&response);
            let handle = Rect::from_min_max(pos2(track.left() + 2.0, y), pos2(track.right() - 2.0, y + length));
            ui.painter().rect_filled(handle, 4.0, visuals.fg_stroke.color.gamma_multiply(0.45));
        }
        self.top = self.top.clamp(0.0, most).floor();
        visible.ceil() as usize
    }
}
