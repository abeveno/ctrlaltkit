//! Xem sách, trang web và Markdown: chữ có định dạng, ảnh, bảng, mục lục và liên kết.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Align, Color32, FontFamily, FontId, RichText, TextureHandle, vec2};
use fc_book::Book;
use fc_book::blocks::{self, Block, Kind, Marker, Piece, blocks};
use fc_capture::tr;

use crate::ui::{ACCENT, fonts};

pub struct BookView {
    book: Arc<Book>,
    chapter: usize,
    /// Tài liệu ngắn thì bày mọi chương liền một mạch; đây là đoạn đầu của từng chương. Rỗng là xem từng chương một.
    starts: Vec<usize>,
    blocks: Vec<Block>,
    /// Chiều cao từng đoạn ở bề ngang hiện tại, để bỏ qua đoạn nằm ngoài màn hình.
    heights: (f32, f32, Vec<Option<f32>>),
    pictures: HashMap<usize, Option<TextureHandle>>,
    contents: bool,
    /// Đoạn cần cuộn tới.
    target: Option<usize>,
    restart: bool,
}

const WIDEST: f32 = 860.0;

/// Số chữ nhiều nhất còn bày liền một mạch.
const SHORT: usize = 300_000;

/// Một đoạn chữ kèm chỗ nằm của các liên kết (theo số chữ).
fn layout(block: &Block, size: f32, width: f32, visuals: &egui::Visuals) -> (LayoutJob, Vec<(std::ops::Range<usize>, String)>) {
    let heading = match block.kind {
        Kind::Heading(1) => 1.7,
        Kind::Heading(2) => 1.4,
        Kind::Heading(3) => 1.2,
        Kind::Heading(_) => 1.05,
        _ => 1.0,
    };
    let code = block.kind == Kind::Preformatted;
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    job.halign = Align::Min;
    let mut links = Vec::new();
    let mut length = 0;
    for piece in &block.pieces {
        let (text, look, link) = match piece {
            Piece::Text { text, look, link } => (text.as_str(), *look, link.as_ref()),
            Piece::Break => ("\n", Default::default(), None),
            _ => continue,
        };
        let family = match (look.monospace || code, look.bold || heading > 1.0) {
            (true, _) => FontFamily::Monospace,
            (_, true) => fonts::bold(),
            _ => FontFamily::Proportional,
        };
        let color = if link.is_some() { ACCENT } else { visuals.text_color() };
        let line = egui::Stroke::new(1.0, color);
        let size = size * heading * if look.shift != 0 { 0.75 } else { 1.0 };
        let format = TextFormat {
            font_id: FontId::new(size, family),
            color,
            italics: look.italic,
            underline: if look.underline || link.is_some() { line } else { egui::Stroke::NONE },
            strikethrough: if look.strike { line } else { egui::Stroke::NONE },
            valign: if look.shift > 0 { Align::TOP } else { Align::BOTTOM },
            background: if look.monospace && !code { visuals.code_bg_color } else { Color32::TRANSPARENT },
            line_height: Some(size * 1.45),
            ..Default::default()
        };
        let count = text.chars().count();
        if let Some(link) = link {
            links.push((length..length + count, link.clone()));
        }
        length += count;
        job.append(text, 0.0, format);
    }
    (job, links)
}

impl BookView {
    pub fn new(book: Arc<Book>) -> BookView {
        let contents = book.toc.len() > 1;
        let mut view = BookView { book, chapter: 0, starts: Vec::new(), blocks: Vec::new(), heights: Default::default(), pictures: HashMap::new(), contents, target: None, restart: false };
        view.join();
        if view.starts.is_empty() {
            view.go(0);
        }
        view
    }

    fn join(&mut self) {
        let (mut all, mut starts, mut length) = (Vec::new(), Vec::new(), 0);
        for body in &self.book.chapters {
            starts.push(all.len());
            let blocks = blocks(&self.book, body);
            length += blocks.iter().map(|b| b.text().len()).sum::<usize>();
            if length > SHORT {
                return;
            }
            all.extend(blocks);
        }
        (self.blocks, self.starts) = (all, starts);
    }

    pub fn sample(&self) -> String {
        let text: String = self.book.chapters.iter().take(40).flat_map(|c| blocks(&self.book, c)).map(|b| b.text()).collect();
        text.chars().take(200_000).filter(|c| !c.is_ascii()).collect()
    }

    pub fn summary(&self) -> String {
        match self.book.chapters.len() {
            0 | 1 => self.book.meta.title.clone(),
            _ if !self.starts.is_empty() => self.book.meta.title.clone(),
            count => format!("{} {}/{count}", tr("Chapter", "Chương"), self.chapter + 1),
        }
    }

    pub fn text(&self) -> String {
        self.blocks.iter().map(|b| b.text()).collect::<Vec<_>>().join("\n\n")
    }

    fn go(&mut self, chapter: usize) {
        if let Some(start) = self.starts.get(chapter) {
            self.chapter = chapter;
            self.target = Some(*start);
            return;
        }
        if let Some(body) = self.book.chapters.get(chapter) {
            self.blocks = blocks(&self.book, body);
            self.chapter = chapter;
            self.heights.2.clear();
            self.restart = true;
            self.target = None;
        }
    }

    fn go_to_anchor(&mut self, anchor: &str) {
        // Các chương có thể dùng trùng mã, nên tìm từ đầu chương đang xem.
        let start = self.starts.get(self.chapter).copied().unwrap_or(0);
        let found = self.blocks[start..].iter().position(|b| b.pieces.iter().any(|p| matches!(p, Piece::Anchor(a) if a == anchor)));
        self.target = found.map(|at| start + at).or(self.target);
    }

    /// Chuyển chương; trả `false` nếu không còn chương nào theo hướng đó.
    pub fn turn(&mut self, by: isize) -> bool {
        if !self.starts.is_empty() {
            return false;
        }
        let next = self.chapter.checked_add_signed(by).filter(|n| *n < self.book.chapters.len());
        next.is_some_and(|n| {
            self.go(n);
            true
        })
    }

    fn follow(&mut self, context: &egui::Context, link: &str) {
        if ["http://", "https://", "mailto:"].iter().any(|s| link.starts_with(s)) {
            context.open_url(egui::OpenUrl::new_tab(link));
            return;
        }
        if let Some((chapter, anchor)) = fc_book::parse_internal(link) {
            if chapter != self.chapter {
                self.go(chapter);
            }
            if let Some(anchor) = anchor {
                self.go_to_anchor(anchor);
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, size: f32, keys: bool) {
        if self.contents {
            let mut chosen = None;
            egui::SidePanel::left("contents").resizable(true).default_width(230.0).show_inside(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 22.0, self.book.toc.len(), |ui, rows| {
                    for entry in &self.book.toc[rows] {
                        ui.horizontal(|ui| {
                            ui.add_space(entry.level.saturating_sub(1).min(6) as f32 * 12.0);
                            let label = egui::SelectableLabel::new(entry.chapter == self.chapter, &entry.title);
                            if ui.add(label).clicked() {
                                chosen = Some(entry.clone());
                            }
                        });
                    }
                });
            });
            if let Some(entry) = chosen {
                if entry.chapter != self.chapter || !self.starts.is_empty() {
                    self.go(entry.chapter);
                }
                if let Some(anchor) = entry.anchor {
                    self.go_to_anchor(&anchor);
                }
            }
        }
        let keys = keys && ui.memory(|m| m.focused().is_none());
        let mut area = egui::ScrollArea::vertical().id_salt("book").auto_shrink(false);
        let id = ui.make_persistent_id(egui::Id::new("book"));
        let mut offset = egui::scroll_area::State::load(ui.ctx(), id).unwrap_or_default().offset;
        let page = ui.available_height() * 0.9;
        let by = if keys {
            ui.input(|i| {
                let down = |key| i.key_pressed(key) as i32 as f32;
                use egui::Key::*;
                (down(ArrowDown) - down(ArrowUp)) * 50.0 + (down(PageDown) - down(PageUp)) * page + (down(End) - down(Home)) * 1e7
            })
        } else {
            0.0
        };
        if std::mem::take(&mut self.restart) {
            offset.y = 0.0;
            area = area.scroll_offset(offset);
        } else if by != 0.0 {
            offset.y = (offset.y + by).max(0.0);
            area = area.scroll_offset(offset);
        }
        let mut link = None;
        area.show_viewport(ui, |ui, view| {
            let width = (ui.available_width() - 48.0).clamp(120.0, WIDEST);
            let margin = ((ui.available_width() - width) / 2.0).max(0.0);
            if (self.heights.0, self.heights.1) != (width, size) || self.heights.2.len() != self.blocks.len() {
                self.heights = (width, size, vec![None; self.blocks.len()]);
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(20.0);
            let mut top = 20.0;
            for index in 0..self.blocks.len() {
                if self.target == Some(index) {
                    ui.scroll_to_cursor(Some(Align::TOP));
                    self.target = None;
                } else if top <= view.top() + 40.0 {
                    if let Ok(chapter) = self.starts.binary_search(&index) {
                        self.chapter = chapter;
                    }
                }
                // Đoạn đã biết chiều cao mà nằm ngoài khung nhìn thì chỉ chừa chỗ.
                if let Some(height) = self.heights.2[index].filter(|h| top + h < view.top() - 50.0 || top > view.bottom() + 50.0) {
                    ui.add_space(height);
                    top += height;
                    continue;
                }
                let before = ui.cursor().top();
                let block = self.blocks[index].clone();
                ui.horizontal_top(|ui| {
                    ui.add_space(margin);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        if let Some(clicked) = self.block(ui, &block, size, width, index) {
                            link = Some(clicked);
                        }
                    });
                });
                let height = ui.cursor().top() - before;
                self.heights.2[index] = Some(height);
                top += height;
            }
            ui.add_space(20.0);
            if self.book.chapters.len() > 1 && self.starts.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.horizontal(|ui| {
                        ui.add_space((ui.available_width() / 2.0 - 120.0).max(0.0));
                        if ui.add_enabled(self.chapter > 0, egui::Button::new(tr("Previous chapter", "Chương trước"))).clicked() {
                            self.turn(-1);
                        }
                        if ui.add_enabled(self.chapter + 1 < self.book.chapters.len(), egui::Button::new(tr("Next chapter", "Chương sau"))).clicked() {
                            self.turn(1);
                        }
                    });
                });
                ui.add_space(20.0);
            }
        });
        if let Some(link) = link {
            self.follow(ui.ctx(), &link);
        }
    }

    fn block(&mut self, ui: &mut egui::Ui, block: &Block, size: f32, width: f32, index: usize) -> Option<String> {
        ui.add_space(size * if matches!(block.kind, Kind::Heading(_)) { 1.1 } else { block.space.unwrap_or(0.55).clamp(0.0, 3.0) });
        let quote = block.quote as f32 * 18.0;
        let mut link = None;
        match &block.kind {
            Kind::Rule => {
                ui.separator();
            }
            Kind::Table(rows) => {
                egui::ScrollArea::horizontal().id_salt(("wide", index)).show(ui, |ui| {
                    let columns = rows.iter().map(|r| r.iter().map(|c| c.columns).sum::<usize>()).max().unwrap_or(1).max(1);
                    let each = (width / columns as f32 - 12.0).clamp(60.0, 360.0);
                    egui::Grid::new(("grid", index)).striped(true).spacing([12.0, 6.0]).show(ui, |ui| {
                        for row in rows {
                            for cell in row {
                                ui.vertical(|ui| {
                                    ui.set_max_width(each);
                                    for inner in &cell.blocks {
                                        let mut inner = inner.clone();
                                        if cell.header {
                                            inner.pieces.iter_mut().for_each(|p| if let Piece::Text { look, .. } = p { look.bold = true });
                                        }
                                        link = self.words(ui, &inner, size, each).or(link.take());
                                    }
                                });
                            }
                            ui.end_row();
                        }
                    });
                });
            }
            Kind::Item { depth, marker } => {
                let indent = 22.0 * (*depth as f32 + 1.0) + quote;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(indent - 20.0);
                    let sign = match marker {
                        Marker::Bullet => "•".to_owned(),
                        Marker::Number(n) => format!("{n}."),
                        Marker::None => String::new(),
                    };
                    ui.allocate_ui_with_layout(vec2(20.0, size * 1.45), egui::Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_width(20.0);
                        ui.add(egui::Label::new(RichText::new(sign).size(size)).extend());
                    });
                    ui.vertical(|ui| link = self.words(ui, block, size, width - indent));
                });
            }
            Kind::Preformatted => {
                egui::Frame::new().fill(ui.visuals().code_bg_color).inner_margin(10.0).corner_radius(4.0).show(ui, |ui| {
                    egui::ScrollArea::horizontal().id_salt(("code", index)).show(ui, |ui| link = self.words(ui, block, size * 0.92, f32::INFINITY));
                });
            }
            _ if quote > 0.0 => {
                let response = ui.horizontal_top(|ui| {
                    ui.add_space(quote);
                    ui.vertical(|ui| link = self.words(ui, block, size, width - quote));
                });
                let rect = response.response.rect;
                ui.painter().vline(rect.left() + quote - 10.0, rect.y_range(), egui::Stroke::new(3.0, ui.visuals().weak_text_color()));
            }
            _ => link = self.words(ui, block, size, width),
        }
        link
    }

    /// Chữ và ảnh của một đoạn; trả về liên kết vừa bấm.
    fn words(&mut self, ui: &mut egui::Ui, block: &Block, size: f32, width: f32) -> Option<String> {
        for piece in &block.pieces {
            let Piece::Image { resource, alt } = piece else { continue };
            let texture = self.pictures.entry(*resource).or_insert_with(|| {
                let data = &self.book.resources.get(*resource)?;
                let image = if data.media_type == "image/svg+xml" {
                    fc_engine::image_io::draw_svg(&data.data, &fc_engine::image_io::svg_options(None), 1.0).ok()?.image.into_rgba8()
                } else {
                    image::load_from_memory(&data.data).ok()?.into_rgba8()
                };
                let most = 2048;
                let image = if image.width().max(image.height()) > most { image::DynamicImage::from(image).thumbnail(most, most).into_rgba8() } else { image };
                let colors = egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw());
                Some(ui.ctx().load_texture("book", colors, egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear))))
            });
            match texture {
                Some(texture) => {
                    let full = texture.size_vec2();
                    let scale = (width.min(WIDEST) / full.x).min(1.0);
                    let layout = if block.align == Some(blocks::Align::Center) { egui::Layout::top_down(Align::Center) } else { egui::Layout::top_down(Align::Min) };
                    ui.with_layout(layout, |ui| ui.add(egui::Image::new((texture.id(), full * scale)).alt_text(alt)));
                }
                None => drop(ui.weak(format!("[{alt}]"))),
            }
        }
        let (mut job, links) = layout(block, size, width, ui.visuals());
        if job.text.trim().is_empty() {
            return None;
        }
        let align = match block.align {
            Some(blocks::Align::Center) => Align::Center,
            Some(blocks::Align::Right) => Align::Max,
            _ => Align::Min,
        };
        job.halign = align;
        let galley = ui.fonts(|f| f.layout_job(job));
        let layout = egui::Layout::top_down(align);
        let response = ui.with_layout(layout, |ui| ui.add(egui::Label::new(Arc::clone(&galley)).sense(egui::Sense::click()))).inner;
        if links.is_empty() {
            return None;
        }
        let at = response.hover_pos()? - response.rect.min;
        let at = vec2(at.x + galley.rect.left(), at.y);
        let index = galley.cursor_from_pos(at).ccursor.index;
        let (_, link) = links.iter().find(|(range, _)| range.contains(&index))?;
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        response.clicked().then(|| link.clone())
    }
}
