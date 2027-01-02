//! File đang cắt: đoạn cắt, track, hoàn tác và dự án tự lưu.

use std::path::{Path, PathBuf};

use anyhow::Result;
use fc_cut::export::{Changes, Project};
use fc_cut::keyframes;
use fc_cut::segments::{self, Segment};
use fc_cut::tracks::{Source, Track};
use fc_cut::{Media, formats};

/// Trạng thái cần cho hoàn tác.
type Snapshot = (Vec<Segment>, usize);

pub struct Document {
    pub sources: Vec<Source>,
    pub tracks: Vec<Track>,
    pub changes: Changes,
    pub segments: Vec<Segment>,
    pub current: usize,
    pub keyframes: Vec<f64>,
    /// Đã đọc hết keyframe của cả file.
    pub keyframes_ready: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Đoạn cắt đã đổi từ lần lưu dự án gần nhất.
    pub dirty: bool,
}

/// Dự án nằm cạnh video, cùng cách đặt tên với LosslessCut để hai chương trình mở được của nhau.
/// Khi `a.mp4` và `a.mkv` cùng thư mục, dự án thứ hai mang cả tên đầy đủ để không đè lên dự án thứ nhất.
pub fn project_path(media: &Path) -> PathBuf {
    let name = |s: Option<&std::ffi::OsStr>| s.map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let own = media.with_file_name(format!("{}-proj.llc", name(media.file_name())));
    let usual = media.with_file_name(format!("{}-proj.llc", name(media.file_stem())));
    let of_another = || media_of_project(&usual).is_some_and(|m| name(m.file_name()).to_lowercase() != name(media.file_name()).to_lowercase());
    if own.is_file() || of_another() { own } else { usual }
}

/// File video mà dự án `.llc` nói tới.
pub fn media_of_project(path: &Path) -> Option<PathBuf> {
    let project = formats::read_llc(&std::fs::read_to_string(path).ok()?).ok()?;
    let folder = path.parent()?;
    // Tên file trong dự án là dữ liệu từ ngoài: chỉ lấy phần tên, luôn tìm trong cùng thư mục.
    let name = PathBuf::from(project.media_file_name?);
    Some(folder.join(name.file_name()?)).filter(|p| p.is_file())
}

impl Document {
    pub fn new(media: Media) -> Document {
        Document {
            tracks: Track::of(0, &media),
            sources: vec![Source::new(media)],
            changes: Changes::default(),
            segments: Vec::new(),
            current: 0,
            keyframes: Vec::new(),
            keyframes_ready: false,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: false,
        }
    }

    pub fn media(&self) -> &Media {
        &self.sources[0].media
    }

    pub fn duration(&self) -> f64 {
        self.media().duration
    }

    pub fn has_video(&self) -> bool {
        self.media().video().is_some()
    }

    /// Dự án để xuất.
    pub fn project(&self) -> Project {
        Project {
            sources: self.sources.clone(),
            tracks: self.tracks.clone(),
            segments: self.segments.clone(),
            keyframes: self.keyframes_ready.then(|| self.keyframes.clone()),
            changes: self.changes.clone(),
        }
    }

    pub fn load_project(&mut self, path: &Path) -> Result<()> {
        let project = formats::read_llc(&std::fs::read_to_string(path)?)?;
        self.segments = segments::clean(project.segments, self.duration());
        self.current = 0;
        self.dirty = false;
        Ok(())
    }

    pub fn save_project(&mut self, path: &Path) -> Result<()> {
        let text = formats::export(formats::Format::Llc, &self.segments, &self.media().path);
        fc_model::store::write(path, text.as_bytes())?;
        self.dirty = false;
        Ok(())
    }

    // ---- Hoàn tác ----

    /// Gọi trước khi sửa danh sách đoạn.
    pub fn checkpoint(&mut self) {
        let now = (self.segments.clone(), self.current);
        if self.undo.last().is_none_or(|last| last.0 != now.0) {
            self.undo.push(now);
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.dirty = true;
    }

    fn restore(&mut self, back: bool) {
        let now = (self.segments.clone(), self.current);
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        // Bỏ qua những bước không đổi gì, như khi bấm vào ô chữ rồi thôi.
        while let Some(state) = from.pop() {
            if state.0 != now.0 {
                to.push(now);
                (self.segments, self.current) = state;
                self.dirty = true;
                return;
            }
        }
    }

    pub fn undo(&mut self) {
        self.restore(true);
    }

    pub fn redo(&mut self) {
        self.restore(false);
    }

    pub fn can_undo(&self) -> bool {
        self.undo.iter().any(|s| s.0 != self.segments)
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    // ---- Sửa đoạn ----

    pub fn segment(&self) -> Option<&Segment> {
        self.segments.get(self.current)
    }

    /// Thay cả danh sách, hoàn tác được.
    pub fn replace(&mut self, segments: Vec<Segment>) {
        self.checkpoint();
        self.segments = segments::clean(segments, self.duration());
        self.current = self.current.min(self.segments.len().saturating_sub(1));
    }

    /// Thêm một đoạn từ `time` tới đoạn kế tiếp hoặc hết file.
    pub fn add(&mut self, time: f64) {
        let next = self.segments.iter().map(|s| s.start).filter(|s| *s > time + 0.05).fold(self.duration(), f64::min);
        if next - time < 0.01 {
            return;
        }
        self.insert(Segment::new(time, next));
    }

    pub fn add_marker(&mut self, time: f64) {
        self.insert(Segment::marker(time));
    }

    fn insert(&mut self, segment: Segment) {
        self.checkpoint();
        // Danh sách đang theo thứ tự thời gian thì giữ thứ tự đó, không thì thêm vào cuối.
        let sorted = self.segments.windows(2).all(|w| w[0].start <= w[1].start);
        let at = if sorted { self.segments.partition_point(|s| s.start <= segment.start) } else { self.segments.len() };
        self.segments.insert(at, segment);
        self.current = at;
    }

    /// Đặt điểm đầu ở `time`. Nếu `time` đã qua điểm cuối của đoạn đang chọn thì mở đoạn mới.
    pub fn set_start(&mut self, time: f64) {
        match self.segment().and_then(|s| s.end) {
            Some(end) if time < end - 0.001 => {
                self.checkpoint();
                self.segments[self.current].start = time;
            }
            _ => self.add(time),
        }
    }

    /// Đặt điểm cuối ở `time`; mốc đánh dấu thành đoạn. `false` nếu `time` nằm trước điểm đầu.
    pub fn set_end(&mut self, time: f64) -> bool {
        match self.segment().map(|s| s.start) {
            None if time > 0.001 => {
                self.insert(Segment::new(0.0, time));
                true
            }
            Some(start) if time > start + 0.001 => {
                self.checkpoint();
                self.segments[self.current].end = Some(time);
                true
            }
            _ => false,
        }
    }

    pub fn split(&mut self, time: f64) -> bool {
        if self.segments.is_empty() && time > 0.001 && time < self.duration() - 0.001 {
            self.checkpoint();
            self.segments = vec![Segment::new(0.0, time), Segment::new(time, self.duration())];
            self.current = 1;
            return true;
        }
        // Ưu tiên đoạn đang chọn, không thì đoạn nào chứa thời điểm này.
        let inside = |s: &Segment| s.contains(time);
        let Some(index) = Some(self.current).filter(|i| self.segments.get(*i).is_some_and(inside)).or_else(|| self.segments.iter().position(inside)) else { return false };
        self.checkpoint();
        let done = segments::split(&mut self.segments, index, time);
        if done {
            self.current = index + 1;
        }
        done
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.segments.len() {
            self.checkpoint();
            self.segments.remove(index);
            if self.current > index || self.current >= self.segments.len() {
                self.current = self.current.saturating_sub(1);
            }
        }
    }

    pub fn move_segment(&mut self, from: usize, to: usize) {
        if from < self.segments.len() && to < self.segments.len() && from != to {
            self.checkpoint();
            let segment = self.segments.remove(from);
            self.segments.insert(to, segment);
            self.current = to;
        }
    }

    /// Dời điểm đầu và điểm cuối của các đoạn đang chọn.
    pub fn shift(&mut self, start: f64, end: f64) {
        let mut list = self.segments.clone();
        for segment in list.iter_mut().filter(|s| s.selected) {
            segment.start += start;
            segment.end = segment.end.map(|e| e + end);
        }
        self.replace(list);
    }

    /// Đưa điểm đầu, điểm cuối của các đoạn đang chọn về keyframe gần nhất.
    pub fn align_to_keyframes(&mut self) {
        let mut list = self.segments.clone();
        for segment in list.iter_mut().filter(|s| s.selected) {
            segment.start = keyframes::nearest(&self.keyframes, segment.start).unwrap_or(segment.start);
            // Hết file thường không có keyframe, nên giữ nguyên.
            let near = |e: f64| if e >= self.sources[0].media.duration - 0.05 { e } else { keyframes::nearest(&self.keyframes, e).unwrap_or(e) };
            segment.end = segment.end.map(near);
        }
        self.replace(list);
    }

    pub fn duplicate(&mut self, index: usize) {
        if let Some(segment) = self.segments.get(index).cloned() {
            self.checkpoint();
            self.segments.insert(index + 1, segment);
            self.current = index + 1;
        }
    }

    pub fn jump_to(&mut self, index: usize) -> Option<f64> {
        let start = self.segments.get(index)?.start;
        self.current = index;
        Some(start)
    }

    /// Tổng thời lượng sẽ xuất.
    pub fn selected_length(&self) -> f64 {
        if self.segments.iter().all(|s| s.end.is_none()) {
            return self.duration();
        }
        self.segments.iter().filter(|s| s.selected).map(Segment::length).sum()
    }

    pub fn add_source(&mut self, media: Media) {
        let index = self.sources.len();
        self.tracks.extend(Track::of(index, &media));
        self.sources.push(Source::new(media));
    }

    pub fn remove_source(&mut self, index: usize) {
        if index > 0 && index < self.sources.len() {
            self.sources.remove(index);
            self.tracks.retain(|t| t.source != index);
            self.tracks.iter_mut().filter(|t| t.source > index).for_each(|t| t.source -= 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> Document {
        Document::new(Media { duration: 100.0, path: r"C:\phim\a.b.mp4".into(), ..Media::default() })
    }

    fn ranges(document: &Document) -> Vec<(f64, Option<f64>)> {
        document.segments.iter().map(|s| (s.start, s.end)).collect()
    }

    #[test]
    fn marking_points() {
        let mut document = document();
        assert!(document.set_end(20.0));
        document.set_start(5.0);
        assert_eq!(ranges(&document), [(5.0, Some(20.0))]);
        // Qua khỏi đoạn cũ: bấm I mở đoạn mới, bấm O đặt điểm cuối cho nó.
        document.set_start(30.0);
        assert!(document.set_end(40.0) && !document.set_end(29.0));
        assert_eq!((ranges(&document), document.current), (vec![(5.0, Some(20.0)), (30.0, Some(40.0))], 1));
        // Đoạn mới không đè lên đoạn sau nó.
        document.add(22.0);
        assert_eq!((ranges(&document)[1], document.current), ((22.0, Some(30.0)), 1));
        assert!(document.split(25.0));
        assert_eq!(document.segments.len(), 4);
        document.add_marker(50.0);
        assert!(document.set_end(60.0));
        assert_eq!(ranges(&document)[4], (50.0, Some(60.0)));
        assert_eq!(document.selected_length(), 15.0 + 8.0 + 10.0 + 10.0);
    }

    #[test]
    fn a_failed_save_leaves_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        // Chỗ của file đang là một thư mục nên không đổi tên đè lên được.
        let path = folder.path().join("a-proj.llc");
        std::fs::create_dir(&path).unwrap();
        let mut document = document();
        document.checkpoint();
        assert!(document.save_project(&path).is_err() && document.dirty);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn undoing() {
        let mut document = document();
        assert!(document.split(40.0));
        document.remove(0);
        assert_eq!(ranges(&document), [(40.0, Some(100.0))]);
        document.checkpoint();
        document.undo();
        assert_eq!(document.segments.len(), 2);
        document.undo();
        assert!(document.segments.is_empty() && !document.can_undo() && document.can_redo());
        document.undo();
        document.redo();
        document.redo();
        assert_eq!(ranges(&document), [(40.0, Some(100.0))]);
        assert!(!document.can_redo());
        document.undo();
        document.shift(1.0, -1.0);
        assert_eq!(ranges(&document), [(1.0, Some(39.0)), (41.0, Some(99.0))]);
        assert!(!document.can_redo());
    }

    #[test]
    fn keyframes_and_order() {
        let mut document = document();
        document.keyframes = vec![0.0, 10.0, 20.0, 95.0];
        document.replace(vec![Segment::new(9.0, 14.0), Segment::new(18.0, 100.0)]);
        document.align_to_keyframes();
        // 9-14 thu về đúng một keyframe nên không còn gì để cắt.
        assert_eq!(ranges(&document), [(20.0, Some(100.0))]);
        document.undo();
        document.move_segment(1, 0);
        assert_eq!((document.segments[0].start, document.current), (18.0, 0));
        document.duplicate(0);
        document.remove(0);
        assert_eq!((document.segments.len(), document.current), (2, 0));
    }

    #[test]
    fn projects_sit_beside_the_video() {
        assert_eq!(project_path(Path::new(r"C:\phim\a.b.mp4")), Path::new(r"C:\phim\a.b-proj.llc"));
        let folder = std::env::temp_dir().join(format!("fc-dự án-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let video = folder.join("a.mp4");
        std::fs::write(&video, "x").unwrap();
        let mut document = document();
        document.sources[0].media.path = video.clone();
        document.add(3.0);
        let path = project_path(&video);
        document.save_project(&path).unwrap();
        assert!(!document.dirty);
        assert_eq!(media_of_project(&path), Some(video.clone()));
        let twin = folder.join("a.mkv");
        assert_eq!((project_path(&twin), project_path(&video)), (folder.join("a.mkv-proj.llc"), path.clone()));
        let mut other = self::document();
        other.load_project(&path).unwrap();
        assert_eq!(other.segments, document.segments);
        // Dự án trỏ ra ngoài thư mục thì chỉ tìm tên file trong chính thư mục đó.
        std::fs::write(&path, "{version:2, mediaFileName:'../../Windows/win.ini', cutSegments:[]}").unwrap();
        assert_eq!(media_of_project(&path), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
