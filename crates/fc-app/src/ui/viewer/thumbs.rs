//! Ảnh thu nhỏ của nhiều file, làm dần ở luồng riêng; dùng chung cho trình xem và trình quản lý file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex};

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, TextureHandle, Vec2, vec2};
use fc_model::paths::extension_of;
use image::RgbaImage;

use crate::ui::{ACCENT, file_name};

const PIXELS: u32 = 256;
/// Số ảnh giữ trong bộ nhớ (mỗi ảnh tối đa 256 KB).
const KEPT: usize = 800;
const WORKERS: usize = 3;

#[derive(Default)]
struct Queue {
    /// Ảnh xin sau được làm trước, vì đó là những ảnh đang thấy.
    wanted: Vec<PathBuf>,
    quit: bool,
}

pub struct Thumbs {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    made: Receiver<(PathBuf, Option<RgbaImage>)>,
    /// `None`: loại file này không có hình.
    ready: HashMap<PathBuf, (u64, Option<TextureHandle>)>,
    asked: HashSet<PathBuf>,
    clock: u64,
}

impl Thumbs {
    pub fn new(context: &egui::Context) -> Thumbs {
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (sender, made) = channel();
        for _ in 0..WORKERS {
            let (queue, sender, context) = (Arc::clone(&queue), sender.clone(), context.clone());
            std::thread::spawn(move || {
                let _com = fc_engine::platform::ComGuard::multithreaded();
                let ffmpeg = fc_cut::run::ffmpeg().ok();
                loop {
                    let path = {
                        let mut state = queue.0.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if state.quit {
                                return;
                            }
                            if let Some(path) = state.wanted.pop() {
                                break path;
                            }
                            state = queue.1.wait(state).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let stopped = || queue.0.lock().map(|q| q.quit).unwrap_or(true);
                    let options = fc_view::Options { ffmpeg: ffmpeg.as_deref(), canceled: &stopped };
                    let image = fc_view::thumbnail(&path, PIXELS, &options);
                    if sender.send((path, image)).is_err() {
                        return;
                    }
                    context.request_repaint();
                }
            });
        }
        Thumbs { queue, made, ready: HashMap::new(), asked: HashSet::new(), clock: 0 }
    }

    /// Gọi mỗi khung hình với những file đang thấy.
    pub fn want<'a>(&mut self, context: &egui::Context, visible: impl Iterator<Item = &'a Path>) {
        for (path, image) in self.made.try_iter() {
            let texture = image.map(|i| {
                let colors = egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw());
                context.load_texture("thumb", colors, egui::TextureOptions::LINEAR)
            });
            self.asked.remove(&path);
            self.ready.insert(path, (self.clock, texture));
        }
        self.clock += 1;
        let mut wanted = Vec::new();
        for path in visible {
            match self.ready.get_mut(path) {
                Some((used, _)) => *used = self.clock,
                None => wanted.push(path.to_owned()),
            }
        }
        if let Ok(mut queue) = self.queue.0.lock() {
            // Những ảnh đã cuộn khỏi màn hình thì thôi không làm nữa.
            for path in queue.wanted.drain(..) {
                self.asked.remove(&path);
            }
            wanted.retain(|p| self.asked.insert(p.clone()));
            wanted.reverse();
            queue.wanted = wanted;
        }
        self.queue.1.notify_all();
        if self.ready.len() > KEPT {
            let old = self.clock.saturating_sub(120);
            self.ready.retain(|_, (used, _)| *used > old);
        }
    }

    pub fn get(&self, path: &Path) -> Option<&TextureHandle> {
        self.ready.get(path)?.1.as_ref()
    }

    /// Làm lại từ đầu, khi file có thể đã đổi.
    pub fn clear(&mut self) {
        self.ready.clear();
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        if let Ok(mut queue) = self.queue.0.lock() {
            queue.quit = true;
        }
        self.queue.1.notify_all();
    }
}

/// Vẽ một ô: hình thu nhỏ (hoặc đuôi file) và tên ở dưới.
pub fn tile(ui: &egui::Ui, rect: Rect, path: &Path, texture: Option<&TextureHandle>, folder: bool, selected: bool, hovered: bool) {
    let visuals = ui.visuals();
    let painter = ui.painter_at(rect);
    if selected || hovered {
        painter.rect_filled(rect.shrink(2.0), 6.0, if selected { ACCENT.gamma_multiply(0.45) } else { visuals.widgets.hovered.weak_bg_fill });
    }
    let picture = Rect::from_min_max(rect.min + Vec2::splat(8.0), rect.max - vec2(8.0, 26.0));
    match texture {
        Some(texture) => {
            let size = texture.size_vec2();
            let scale = (picture.width() / size.x).min(picture.height() / size.y).min(1.0);
            let place = Rect::from_center_size(picture.center(), size * scale);
            painter.image(texture.id(), place, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => {
            let extension = extension_of(path).to_uppercase();
            let (text, size) = if folder { ("📁", 44.0) } else { (extension.as_str(), 20.0) };
            painter.text(picture.center(), Align2::CENTER_CENTER, text, FontId::proportional(size), visuals.weak_text_color());
        }
    }
    let mut job = egui::text::LayoutJob::simple_singleline(file_name(path), FontId::proportional(13.0), visuals.text_color());
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 10.0);
    let galley = ui.fonts(|f| f.layout_job(job));
    painter.galley(egui::pos2(rect.center().x - galley.size().x / 2.0, rect.bottom() - 21.0), galley, visuals.text_color());
}

const CELL: Vec2 = vec2(150.0, 156.0);

/// Lưới ảnh của cả danh sách. Trả về ô vừa bấm và có phải bấm đúp không.
pub fn grid(ui: &mut egui::Ui, thumbs: &mut Thumbs, files: &[PathBuf], current: usize, follow: bool) -> Option<(usize, bool)> {
    let columns = ((ui.available_width() - 14.0) / CELL.x).floor().max(1.0) as usize;
    let rows = files.len().div_ceil(columns);
    let width = (ui.available_width() - 14.0) / columns as f32;
    let mut area = egui::ScrollArea::vertical().id_salt("thumbs").auto_shrink(false);
    if follow {
        let top = (current / columns) as f32 * CELL.y;
        area = area.vertical_scroll_offset((top - ui.available_height() / 2.0 + CELL.y / 2.0).max(0.0));
    }
    let mut clicked = None;
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    area.show_rows(ui, CELL.y, rows, |ui, rows| {
        let visible = rows.start * columns..(rows.end * columns).min(files.len());
        thumbs.want(ui.ctx(), files[visible].iter().map(PathBuf::as_path));
        for row in rows {
            ui.horizontal(|ui| {
                for (index, path) in files.iter().enumerate().skip(row * columns).take(columns) {
                    let (rect, response) = ui.allocate_exact_size(vec2(width, CELL.y), Sense::click());
                    tile(ui, rect, path, thumbs.get(path), false, index == current, response.hovered());
                    if response.clicked() {
                        clicked = Some((index, response.double_clicked()));
                    }
                    response.on_hover_text(file_name(path));
                }
            });
        }
    });
    clicked
}
