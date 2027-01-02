//! So hai văn bản cạnh nhau.

use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Key, Rect, pos2, vec2};
use fc_capture::tr;
use fc_text::{Pair, Side, cells};

use super::theme::Theme;
use crate::ui::fonts::Fonts;
use crate::ui::viewer::scroll::{BAR, Scroller};

pub struct Compare {
    names: [String; 2],
    texts: [String; 2],
    pairs: Vec<Pair>,
    /// Hàng đầu của mỗi chỗ khác nhau.
    starts: Vec<usize>,
    loose: bool,
    scroller: Scroller,
}

impl Compare {
    pub fn new(names: [String; 2], texts: [String; 2], fonts: &mut Fonts, context: &egui::Context) -> Compare {
        fonts.ensure(context, texts.iter().cloned());
        let mut compare = Compare { names, texts, pairs: Vec::new(), starts: Vec::new(), loose: false, scroller: Scroller::default() };
        compare.refresh();
        compare
    }

    fn refresh(&mut self) {
        self.pairs = fc_text::compare(&self.texts[0], &self.texts[1], self.loose);
        self.starts = (0..self.pairs.len()).filter(|i| !self.pairs[*i].same && (*i == 0 || self.pairs[*i - 1].same)).collect();
        self.scroller.top = self.starts.first().map_or(0, |s| s.saturating_sub(3)) as f64;
    }

    fn jump(&mut self, back: bool) {
        let here = self.scroller.top as usize + 3;
        let next = if back { self.starts.iter().rev().find(|s| **s < here) } else { self.starts.iter().find(|s| **s > here) };
        if let Some(start) = next {
            self.scroller.top = start.saturating_sub(3) as f64;
        }
    }

    /// Trả về `false` khi người dùng đóng lại.
    pub fn show(&mut self, ui: &mut egui::Ui, size: f32, tab: usize, theme: &Theme) -> bool {
        let mut stay = true;
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            if self.starts.is_empty() {
                ui.strong(tr("The two texts are the same.", "Hai văn bản giống hệt nhau."));
            } else {
                ui.strong(format!("{} {}", self.starts.len(), tr("different places", "chỗ khác nhau")));
            }
            if ui.button("⏶").on_hover_text("Shift+F7").clicked() || ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, Key::F7)) {
                self.jump(true);
            }
            if ui.button("⏷").on_hover_text("F7").clicked() || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F7)) {
                self.jump(false);
            }
            if ui.checkbox(&mut self.loose, tr("Ignore spaces", "Bỏ qua khoảng trắng")).changed() {
                self.refresh();
            }
            if ui.button(tr("Close the comparison", "Đóng so sánh")).clicked() || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                stay = false;
            }
        });
        let area = ui.available_rect_before_wrap();
        let font = FontId::new(size, FontFamily::Monospace);
        let scale = ui.ctx().pixels_per_point();
        let (wide, high) = ui.fonts(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let cell = vec2((wide * scale).round().max(1.0) / scale, (high * scale * 1.12).ceil().max(1.0) / scale);
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, theme.ground);
        let head = 22.0;
        let body = Rect::from_min_max(pos2(area.left(), area.top() + head), area.max);
        let visible = self.scroller.show(ui, body, self.pairs.len() as u64, cell.y, true);
        let half = (body.width() - BAR) / 2.0;
        let most = self.texts.iter().map(|t| t.split('\n').count()).max().unwrap_or(1);
        let gutter = most.to_string().len().max(3) as f32 * cell.x + 12.0;
        let (gone, added) = if theme.is_dark() { (Color32::from_rgb(0x4b, 0x1f, 0x22), Color32::from_rgb(0x1e, 0x42, 0x2a)) } else { (Color32::from_rgb(0xff, 0xdd, 0xdd), Color32::from_rgb(0xd8, 0xf5, 0xdc)) };
        for side in 0..2 {
            let left = body.left() + side as f32 * half;
            let column = Rect::from_min_max(pos2(left, area.top()), pos2(left + half - 4.0, area.bottom()));
            let painter = painter.with_clip_rect(column);
            painter.text(pos2(left + 8.0, area.top() + 3.0), Align2::LEFT_TOP, &self.names[side], FontId::proportional(13.0), theme.text);
            let color = if side == 0 { gone } else { added };
            for (index, pair) in self.pairs.iter().skip(self.scroller.top as usize).take(visible).enumerate() {
                let y = body.top() + index as f32 * cell.y;
                let row = Rect::from_min_max(pos2(left, y), pos2(column.right(), y + cell.y));
                let Some(Side { line, text, differs }) = (if side == 0 { &pair.left } else { &pair.right }) else {
                    painter.rect_filled(row, 0.0, theme.faint.gamma_multiply(0.12));
                    continue;
                };
                if !pair.same {
                    painter.rect_filled(row, 0.0, color);
                }
                painter.text(pos2(left + gutter - 8.0, y), Align2::RIGHT_TOP, line + 1, font.clone(), theme.faint);
                let (mut at, room) = (0, ((half - gutter) / cell.x) as usize + 1);
                for (byte, c) in text.char_indices() {
                    let place = pos2(left + gutter + at as f32 * cell.x, y);
                    let wide = cells(c, at, tab);
                    if differs.iter().any(|d| d.contains(&byte)) {
                        painter.rect_filled(Rect::from_min_size(place, vec2(wide as f32 * cell.x, cell.y)), 0.0, if side == 0 { theme.color(fc_text::Class::Removed) } else { theme.color(fc_text::Class::Added) }.gamma_multiply(0.35));
                    }
                    if !c.is_whitespace() && !c.is_control() {
                        painter.text(place, Align2::LEFT_TOP, c, font.clone(), theme.text);
                    }
                    at += wide;
                    if at > room {
                        break;
                    }
                }
            }
        }
        painter.vline(body.left() + half - 2.0, area.y_range(), egui::Stroke::new(1.0, theme.faint.gamma_multiply(0.5)));
        stay
    }
}
