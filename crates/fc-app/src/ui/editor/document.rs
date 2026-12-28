//! Một ảnh đang mở: ảnh nền, các hình chú thích, lịch sử hoàn tác và file dự án.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use fc_capture::annotate::{self, Object};
use fc_capture::output;
use image::RgbaImage;

/// Phần mở rộng của file dự án, giữ nguyên các hình để sửa tiếp.
pub const PROJECT: &str = "fcshot";
const MAGIC: &[u8; 8] = b"FCSHOT1\n";
const MAX_STEPS: usize = 100;
/// Tổng dung lượng ảnh nền giữ trong lịch sử.
const MAX_BYTES: usize = 800 << 20;

#[derive(Clone, PartialEq)]
struct State {
    base: Arc<RgbaImage>,
    objects: Vec<Object>,
}

pub struct Document {
    pub title: String,
    pub path: Option<PathBuf>,
    pub base: Arc<RgbaImage>,
    pub objects: Vec<Object>,
    last: State,
    undo: Vec<State>,
    redo: Vec<State>,
    pub unsaved: bool,
    /// Mở từ ảnh động: chỉ có khung đầu, nên không được lưu đè lên file gốc.
    pub animated: bool,
}

fn same(a: &State, base: &Arc<RgbaImage>, objects: &[Object]) -> bool {
    Arc::ptr_eq(&a.base, base) && a.objects == objects
}

impl Document {
    pub fn new(image: RgbaImage, title: String, path: Option<PathBuf>, unsaved: bool) -> Document {
        let base = Arc::new(image);
        let last = State { base: Arc::clone(&base), objects: Vec::new() };
        Document { title, path, base, objects: Vec::new(), last, undo: Vec::new(), redo: Vec::new(), unsaved, animated: false }
    }

    pub fn open(path: &Path) -> Result<Document> {
        let title = path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        if !fc_model::paths::extension_of(path).eq_ignore_ascii_case(PROJECT) {
            let mut document = Document::new(output::open(path)?, title, Some(path.to_owned()), false);
            document.animated = output::is_animated(path);
            return Ok(document);
        }
        let data = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        let (objects, png) = split_project(&data).context("the project file is damaged")?;
        let mut document = Document::new(image::load_from_memory(png)?.into_rgba8(), title, Some(path.to_owned()), false);
        document.objects = serde_json::from_slice(objects)?;
        document.last.objects = document.objects.clone();
        Ok(document)
    }

    pub fn flattened(&self) -> RgbaImage {
        annotate::flatten(&self.base, &self.objects)
    }

    /// Ghi nhận thay đổi vào lịch sử nếu có. Gọi khi không có thao tác dở.
    pub fn commit(&mut self) {
        if same(&self.last, &self.base, &self.objects) {
            return;
        }
        let state = State { base: Arc::clone(&self.base), objects: self.objects.clone() };
        self.undo.push(std::mem::replace(&mut self.last, state));
        self.redo.clear();
        self.unsaved = true;
        let bytes = |states: &[State]| -> usize {
            states.windows(2).filter(|w| !Arc::ptr_eq(&w[0].base, &w[1].base)).map(|w| w[0].base.as_raw().len()).sum()
        };
        while self.undo.len() > MAX_STEPS || (self.undo.len() > 1 && bytes(&self.undo) > MAX_BYTES) {
            self.undo.remove(0);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn step(&mut self, back: bool) {
        self.commit();
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(state) = from.pop() {
            to.push(std::mem::replace(&mut self.last, state.clone()));
            self.base = state.base;
            self.objects = state.objects;
            self.unsaved = true;
        }
    }

    /// Thay ảnh nền sau khi đã gộp các hình vào.
    pub fn replace(&mut self, image: RgbaImage) {
        self.base = Arc::new(image);
        self.objects.clear();
    }

    /// Đổi ảnh nền nhưng giữ các hình, dời theo khi mép ảnh thay đổi.
    pub fn replace_keeping_objects(&mut self, image: RgbaImage, dx: f32, dy: f32) {
        self.base = Arc::new(image);
        self.objects.iter_mut().for_each(|o| o.translate(dx, dy));
    }

    pub fn save(&mut self, path: &Path, quality: u8) -> Result<()> {
        if fc_model::paths::extension_of(path).eq_ignore_ascii_case(PROJECT) {
            let objects = serde_json::to_vec(&self.objects)?;
            let mut data = MAGIC.to_vec();
            data.extend((objects.len() as u32).to_le_bytes());
            data.extend(&objects);
            data.extend(output::png_bytes(&self.base)?);
            let temporary = path.with_extension("fcshot.tmp");
            std::fs::write(&temporary, data).and_then(|_| std::fs::rename(&temporary, path)).with_context(|| format!("cannot write {}", path.display()))?;
        } else {
            output::save(&self.flattened(), path, quality)?;
        }
        self.path = Some(path.to_owned());
        self.title = path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        self.unsaved = false;
        self.animated = false;
        Ok(())
    }
}

fn split_project(data: &[u8]) -> Result<(&[u8], &[u8])> {
    let Some(rest) = data.strip_prefix(MAGIC) else { bail!("not a project file") };
    let (length, rest) = rest.split_at_checked(4).context("too short")?;
    let length = u32::from_le_bytes(length.try_into()?) as usize;
    rest.split_at_checked(length).context("too short")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fc_capture::annotate::{Kind, Style};

    fn document() -> Document {
        Document::new(RgbaImage::from_pixel(20, 10, image::Rgba([9, 9, 9, 255])), "a".into(), None, false)
    }

    fn line() -> Object {
        let mut object = Object::new(Kind::Line, [1.0, 1.0], Style::default());
        object.b = [15.0, 8.0];
        object
    }

    #[test]
    fn animated_pictures_are_known() {
        let folder = std::env::temp_dir().join(format!("fc-động-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for (name, frames) in [("một.gif", 1), ("hai.gif", 2)] {
            let path = folder.join(name);
            let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&path).unwrap());
            encoder.encode_frames((0..frames).map(|i| image::Frame::new(RgbaImage::from_pixel(8, 8, image::Rgba([i * 90, 0, 0, 255]))))).unwrap();
            drop(encoder);
            let mut document = Document::open(&path).unwrap();
            assert_eq!(document.animated, frames == 2);
            document.save(&folder.join("a.png"), 90).unwrap();
            assert!(!document.animated);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn undo_and_redo() {
        let mut document = document();
        document.commit();
        assert!(!document.can_undo() && !document.unsaved);
        document.objects.push(line());
        document.commit();
        document.replace(RgbaImage::new(5, 5));
        document.commit();
        document.step(true);
        assert_eq!((document.base.width(), document.objects.len()), (20, 1));
        document.step(true);
        assert!(document.objects.is_empty() && !document.can_undo());
        document.step(false);
        document.step(false);
        assert_eq!((document.base.width(), document.objects.len()), (5, 0));
        // Thay đổi mới xoá nhánh làm lại.
        document.step(true);
        document.objects.clear();
        document.commit();
        assert!(!document.can_redo());
    }

    #[test]
    fn projects_keep_objects_editable() {
        let folder = std::env::temp_dir().join(format!("fc-project-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("ảnh.fcshot");
        let mut document = document();
        document.objects.push(line());
        document.save(&path, 90).unwrap();
        let opened = Document::open(&path).unwrap();
        assert_eq!(opened.objects, document.objects);
        assert_eq!(*opened.base, *document.base);
        assert!(!opened.unsaved);
        std::fs::write(&path, b"FCSHOT1\n\xff\xff\xff\xffx").unwrap();
        assert!(Document::open(&path).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
