//! Xuất các đoạn cắt mà không mã hoá lại.
//!
//! ffmpeg tua không chính xác (nhất là với TS và MKV có B-frame), nên mọi lệnh ở đây tua sớm một chút rồi dùng
//! bộ lọc gói `noise=drop` để bỏ đúng những gói nằm trước điểm bắt đầu.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context, Result, bail};
use fc_capture::tr;
use fc_engine::platform::copy_timestamps;
use serde::{Deserialize, Serialize};

use crate::keyframes::{self, EPSILON};
use crate::media::{Chapter, Kind, Stream};
use crate::run::{self, Control};
use crate::segments::{self, Segment};
use crate::template::{self, Values};
use crate::tracks::{Fit, Source, Track, fit, same_container};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum CutMode {
    /// Bắt đầu ở keyframe liền trước điểm cắt.
    #[default]
    Keyframe,
    /// Tiếng bắt đầu đúng điểm cắt, hình bắt đầu ở keyframe kế tiếp.
    Normal,
    /// Chỉ mã hoá lại phần từ điểm cắt tới keyframe kế tiếp.
    Smart,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum OutputMode {
    #[default]
    Separate,
    Merge,
    Both,
    /// Giữ nguyên cả file, chỉ ghi các đoạn thành chương.
    Chapters,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Đuôi file; rỗng là như file gốc.
    pub container: String,
    pub cut: CutMode,
    pub output: OutputMode,
    /// Rỗng là cùng thư mục với file gốc.
    pub folder: PathBuf,
    pub template: String,
    pub merged_template: String,
    pub overwrite: bool,
    pub keep_metadata: bool,
    pub keep_chapters: bool,
    /// Khi ghép, mỗi đoạn thành một chương.
    pub segment_chapters: bool,
    pub fast_start: bool,
    /// Giữ các thẻ riêng của MOV/MP4 (máy quay, vị trí...).
    pub all_tags: bool,
    pub avoid_negative: String,
    pub experimental: bool,
    pub keep_times: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            container: String::new(),
            cut: CutMode::Keyframe,
            output: OutputMode::Separate,
            folder: PathBuf::new(),
            template: template::SEGMENT.into(),
            merged_template: template::MERGED.into(),
            overwrite: false,
            keep_metadata: true,
            keep_chapters: true,
            segment_chapters: false,
            fast_start: true,
            all_tags: false,
            avoid_negative: "auto".into(),
            experimental: false,
            keep_times: false,
        }
    }
}

/// Những thay đổi chỉ áp dụng cho file đang mở, không lưu thành thiết lập chung.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    /// Thẻ của cả file; giá trị rỗng là xoá.
    pub tags: BTreeMap<String, String>,
    /// Chỉ giữ keyframe (tua nhanh thời gian).
    pub only_keyframes: bool,
    /// Đổi số khung hình mỗi giây mà không mã hoá lại; tiếng bị bỏ.
    pub fps: Option<f64>,
    /// Số điểm ảnh bỏ ở trái, trên, phải, dưới. Chỉ H.264 và H.265.
    pub crop: [u32; 4],
    pub aspect: Option<(u32, u32)>,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub sources: Vec<Source>,
    pub tracks: Vec<Track>,
    pub segments: Vec<Segment>,
    /// Đã xếp thứ tự; `None` khi chưa đọc xong.
    pub keyframes: Option<Vec<f64>>,
    pub changes: Changes,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub files: Vec<PathBuf>,
    /// Điều người dùng nên biết, như track bị bỏ lại.
    pub notices: Vec<String>,
}

/// File đang ghi dở; bị xoá nếu không được chuyển thành kết quả.
struct Partial(PathBuf);

impl Partial {
    /// Nằm cạnh file kết quả để đổi tên là xong, không phải chép.
    fn beside(folder: &Path, extension: &str) -> Partial {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        Partial(folder.join(format!(".fc-{}-{}.{extension}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed))))
    }

    fn finish(self, output: &Path) -> Result<()> {
        std::fs::rename(&self.0, output).with_context(|| format!("{} {}", tr("Cannot write", "Không ghi được"), output.display()))
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Đường dẫn trong danh sách của ffmpeg: dấu nháy đơn phải đóng, thoát rồi mở lại.
pub(crate) fn concat_line(path: &Path) -> String {
    // Ngoài Windows, `\` là một ký tự bình thường trong tên file.
    let path = if cfg!(windows) { path.to_string_lossy().replace('\\', "/") } else { path.to_string_lossy().into_owned() };
    format!("file 'file:{}'\n", path.replace('\'', r"'\''"))
}

fn escape_metadata(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if ['=', ';', '#', '\\', '\n'].contains(&c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub(crate) fn chapter_file(chapters: &[Chapter]) -> String {
    let mut text = String::from(";FFMETADATA1\n");
    for chapter in chapters {
        let ms = |t: f64| (t.max(0.0) * 1000.0).round() as u64;
        text += &format!("[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n", ms(chapter.start), ms(chapter.end).max(ms(chapter.start) + 1), escape_metadata(&chapter.title));
    }
    text
}

/// Bộ lọc bỏ gói có thời điểm nhỏ hơn `from`, tính theo giờ của file ra.
fn drop_before(from: f64) -> String {
    let limit = format!("{:.4}", from - EPSILON);
    format!(r"noise=drop=if(eq(pts\,nopts)\,lt(dts*tb\,{limit})\,lt(pts*tb\,{limit}))")
}

/// Tua sớm chừng này để chắc chắn không lỡ keyframe cần tới.
const MARGIN: f64 = 1.0;

/// Cách mã hoá lại phần đầu cho khớp với phần chép nguyên.
fn encoder(stream: &Stream) -> Option<(Vec<&'static str>, &'static str, &'static str)> {
    // (tham số, bộ lọc gói cho phần chép, kiểu file trung gian)
    Some(match stream.codec.as_str() {
        "h264" => (vec!["-c:v", "libx264", "-crf", "14", "-preset", "medium"], "h264_mp4toannexb,dump_extra=freq=keyframe", "ts"),
        "hevc" => (vec!["-c:v", "libx265", "-crf", "14", "-preset", "fast", "-x265-params", "log-level=error:repeat-headers=1:open-gop=0"], "hevc_mp4toannexb,dump_extra=freq=keyframe", "ts"),
        "mpeg2video" => (vec!["-c:v", "mpeg2video", "-q:v", "2", "-bf", "2"], "dump_extra=freq=keyframe", "ts"),
        "vp9" => (vec!["-c:v", "libvpx-vp9", "-crf", "15", "-b:v", "0", "-row-mt", "1", "-deadline", "good", "-cpu-used", "4"], "", "mkv"),
        "vp8" => (vec!["-c:v", "libvpx", "-crf", "6", "-b:v", "20M", "-deadline", "good", "-cpu-used", "4"], "", "mkv"),
        "av1" => (vec!["-c:v", "libsvtav1", "-crf", "20", "-preset", "7"], "", "mkv"),
        _ => return None,
    })
}

pub fn can_cut_smart(stream: &Stream) -> bool {
    encoder(stream).is_some()
}

/// Kế hoạch cho một đoạn: hình và các track khác bắt đầu từ đâu.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    /// Gốc thời gian của file ra.
    base: f64,
    end: f64,
    /// Hình bắt đầu ở đây (theo giờ file gốc).
    video: f64,
    /// Số giây đầu phải mã hoá lại.
    encode: f64,
}

struct Exporter<'a> {
    project: &'a Project,
    options: &'a Options,
    control: &'a Control,
    ffmpeg: PathBuf,
    container: String,
    /// Chỉ số trong `project.tracks` của các track được ghi, kèm cách ghi.
    tracks: Vec<(usize, Fit)>,
    folder: PathBuf,
    /// Phụ đề dạng chữ đã đọc ra, theo chỉ số track.
    subtitles: RefCell<HashMap<usize, Rc<Vec<Segment>>>>,
}

impl Exporter<'_> {
    fn main_video(&self) -> Option<&Track> {
        self.tracks.iter().map(|(i, _)| &self.project.tracks[*i]).find(|t| t.source == 0 && t.stream.kind == Kind::Video && !t.is_cover())
    }

    fn duration(&self) -> f64 {
        self.project.sources[0].media.duration
    }

    fn plan(&self, start: f64, end: f64) -> Result<Plan> {
        let exact = Plan { base: start, end, video: start, encode: 0.0 };
        let Some(video) = self.main_video() else { return Ok(exact) };
        if start <= EPSILON {
            return Ok(Plan { base: 0.0, video: 0.0, ..exact });
        }
        let near;
        let times = match &self.project.keyframes {
            Some(times) => times,
            None => {
                near = keyframes::around(&self.project.sources[0].media, video.stream.index, start, self.control)?;
                &near
            }
        };
        let half_frame = 0.5 / video.stream.fps;
        let before = keyframes::before(times, start + half_frame).unwrap_or(0.0);
        let after = keyframes::after(times, start - half_frame).filter(|t| *t < end - half_frame);
        Ok(match self.options.cut {
            CutMode::Keyframe => Plan { base: before, video: before, ..exact },
            // Điểm cắt rơi đúng keyframe thì mọi kiểu cắt giống nhau.
            _ if (before - start).abs() <= half_frame => Plan { base: before, video: before, ..exact },
            CutMode::Normal => match after {
                Some(next) => Plan { video: next, ..exact },
                None => bail!(tr("There is no keyframe inside a segment. Use another cut mode.", "Có đoạn không chứa keyframe nào. Hãy dùng kiểu cắt khác.")),
            },
            CutMode::Smart => match after {
                // Lấy trọn số khung hình, để phần chép nguyên nối tiếp đều nhịp.
                Some(next) => {
                    let encode = ((next - start) * video.stream.fps + 0.05).floor() / video.stream.fps;
                    Plan { base: next - encode, end, video: next, encode }
                }
                None => Plan { base: start, end, video: end, encode: end - start },
            },
        })
    }

    /// Mã hoá phần đầu, chép phần còn lại, rồi trả danh sách nối và các file tạm.
    fn smart_video(&self, plan: &Plan, share: (f64, f64)) -> Result<(PathBuf, Vec<Partial>)> {
        let track = self.main_video().context("no video")?;
        let stream = &track.stream;
        let media = &self.project.sources[0].media;
        let Some((arguments, filter, extension)) = encoder(stream) else {
            bail!("{} {}", tr("Smart cut does not support", "Cắt thông minh chưa hỗ trợ"), stream.codec);
        };
        let split = share.0 + (share.1 - share.0) * 0.8;
        let head = Partial::beside(&self.folder, extension);
        let seek = (plan.base - 3.0 - MARGIN).max(0.0);
        let mut command = run::command(&self.ffmpeg);
        command.args(["-loglevel", "error", "-noautorotate"]);
        run::open_at(&mut command, media, seek, plan.base);
        // Trừ sai số để không lấy nhầm khung hình liền trước hay chính keyframe.
        command.args(["-ss", &format!("{:.4}", -EPSILON), "-t", &format!("{:.4}", plan.encode - EPSILON)]);
        command.args(["-map", &format!("0:{}", stream.index)]).args(&arguments);
        if ["yuv420p10le", "yuv422p", "yuv422p10le", "yuv444p", "yuv444p10le", "yuvj420p"].contains(&stream.pixel_format.as_str()) {
            command.args(["-pix_fmt", &stream.pixel_format]);
        }
        if stream.interlaced && ["h264", "mpeg2video"].contains(&stream.codec.as_str()) {
            command.args(["-flags", "+ilme+ildct"]);
        }
        command.args(["-fps_mode", "passthrough"]).arg(&head.0);
        run::run(&mut command, plan.encode, (share.0, split), self.control)?;

        let mut list = format!("ffconcat version 1.0\n{}duration {:.6}\n", concat_line(&head.0), plan.encode);
        let mut files = vec![head];
        if plan.end - plan.video > EPSILON {
            let tail = Partial::beside(&self.folder, extension);
            let seek = (plan.video - MARGIN).max(0.0);
            let mut command = run::command(&self.ffmpeg);
            command.args(["-loglevel", "error"]);
            run::open_at(&mut command, media, seek, plan.video);
            command.args(["-t", &format!("{:.4}", plan.end - plan.video), "-map", &format!("0:{}", stream.index), "-c", "copy"]);
            // Các khung hình đứng trước keyframe trong thứ tự hiển thị cũng bị bỏ: chúng cần hình của phần đã mã hoá lại.
            let mut filters = drop_before(0.0);
            if !filter.is_empty() {
                filters += &format!(",{filter}");
            }
            command.args(["-bsf:v", &filters]).arg(&tail.0);
            run::run(&mut command, plan.end - plan.video, (split, share.1), self.control)?;
            list += &format!("{}duration {:.6}\n", concat_line(&tail.0), plan.end - plan.video);
            files.push(tail);
        }
        let path = Partial::beside(&self.folder, "txt");
        std::fs::write(&path.0, list)?;
        let name = path.0.clone();
        files.push(path);
        Ok((name, files))
    }

    /// Phụ đề phải đổi dạng được tự cắt ở đây: ffmpeg tính sai giờ khi vừa tua vừa đổi dạng phụ đề.
    fn subtitle_piece(&self, index: usize, plan: &Plan) -> Result<Partial> {
        let track = &self.project.tracks[index];
        let source = &self.project.sources[track.source];
        let known = self.subtitles.borrow().get(&index).cloned();
        let all = match known {
            Some(all) => all,
            None => {
                let cues = Rc::new(crate::formats::subtitles_of(&source.media, track.stream.index, self.control)?);
                self.subtitles.borrow_mut().insert(index, Rc::clone(&cues));
                cues
            }
        };
        let (from, to) = (plan.base - source.shift, plan.end - source.shift);
        let mut cues: Vec<Segment> = all
            .iter()
            .filter_map(|c| {
                let (a, b) = (c.start.max(from), c.end?.min(to));
                (b - a > 0.01).then(|| Segment::new(a - from, b - from).named(c.name.clone()))
            })
            .collect();
        if cues.is_empty() {
            // Mọi đoạn phải có cùng số track thì mới ghép được, nên vẫn ghi một câu trống.
            cues.push(Segment::new(0.0, 0.01).named("\u{200b}"));
        }
        let file = Partial::beside(&self.folder, "srt");
        std::fs::write(&file.0, crate::formats::export(crate::formats::Format::Srt, &cues, Path::new("")))?;
        Ok(file)
    }

    /// Tham số đặt thẻ, cờ và mã định dạng cho track thứ `out` của file ra.
    fn track_arguments(&self, track: &Track, out: usize) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = Vec::new();
        let mut tags: BTreeMap<String, String> = BTreeMap::new();
        if self.options.keep_metadata {
            for (key, value) in &track.stream.tags {
                // Số liệu thống kê của file cũ không còn đúng sau khi cắt.
                let stale = ["BPS", "DURATION", "NUMBER_OF_", "_STATISTICS", "ENCODER"].iter().any(|k| key.to_ascii_uppercase().starts_with(k));
                tags.insert(key.clone(), if stale { String::new() } else { value.clone() });
            }
        }
        for (key, value) in &track.tags {
            tags.retain(|k, _| !k.eq_ignore_ascii_case(key));
            tags.insert(key.clone(), value.clone());
        }
        let language = track.tag("language");
        if !language.is_empty() || !track.stream.language.is_empty() {
            tags.insert("language".into(), language.to_owned());
        }
        for (key, value) in tags {
            arguments.push(format!("-metadata:s:{out}").into());
            arguments.push(format!("{key}={value}").into());
        }
        let flags: Vec<String> = track.dispositions.iter().map(|d| d.replace(' ', "_")).collect();
        arguments.push(format!("-disposition:{out}").into());
        arguments.push(if flags.is_empty() { "0".into() } else { flags.join("+").into() });

        let mp4 = ["mp4", "mov", "m4v"].contains(&self.container.as_str());
        let mut tag = track.codec_tag.as_str();
        // Máy Apple chỉ phát H.265 có mã hvc1. Mã này không cho phép đổi tham số giữa chừng như khi cắt thông minh.
        if tag.is_empty() && mp4 && track.stream.codec == "hevc" && self.options.cut != CutMode::Smart {
            tag = "hvc1";
        }
        if !tag.is_empty() {
            arguments.push(format!("-tag:{out}").into());
            arguments.push(tag.into());
        }
        arguments
    }

    fn global_arguments(&self) -> Vec<OsString> {
        // Không dùng `-map_metadata -1`: nó xoá luôn tên chương.
        let mut arguments: Vec<OsString> = ["-map_metadata:g", "-1", "-map_metadata:s", "-1"].map(OsString::from).to_vec();
        let mut tags: BTreeMap<String, String> = BTreeMap::new();
        if self.options.keep_metadata {
            tags.extend(self.project.sources[0].media.tags.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("encoder")).cloned());
        }
        for (key, value) in &self.project.changes.tags {
            tags.retain(|k, _| !k.eq_ignore_ascii_case(key));
            tags.insert(key.clone(), value.clone());
        }
        for (key, value) in tags.into_iter().filter(|(_, v)| !v.is_empty()) {
            arguments.push("-metadata".into());
            arguments.push(format!("{key}={value}").into());
        }
        if ["mp4", "mov", "m4v", "m4a"].contains(&self.container.as_str()) {
            let mut flags = String::new();
            if self.options.fast_start {
                flags += "+faststart";
            }
            if self.options.all_tags {
                flags += "+use_metadata_tags";
            }
            if !flags.is_empty() {
                arguments.extend(["-movflags".into(), flags.into()]);
            }
            // Các đoạn phải dùng chung một đồng hồ thì ghép lại mới chạy đúng tốc độ.
            if let Some(video) = self.main_video() {
                let scale = if (10_000..=240_000).contains(&video.stream.time_scale) { video.stream.time_scale } else { 90_000 };
                arguments.extend(["-video_track_timescale".into(), scale.to_string().into()]);
            }
        }
        if self.options.experimental {
            arguments.extend(["-strict".into(), "experimental".into()]);
        }
        arguments.extend(["-avoid_negative_ts".into(), self.options.avoid_negative.clone().into()]);
        if self.container == "ts" {
            arguments.extend(["-f".into(), "mpegts".into()]);
        }
        arguments
    }

    /// Các bộ lọc gói sửa hình mà không mã hoá lại.
    fn picture_filters(&self, track: &Track) -> Vec<String> {
        let changes = &self.project.changes;
        let mut filters = Vec::new();
        if track.stream.kind != Kind::Video || track.is_cover() || track.source != 0 {
            return filters;
        }
        if changes.only_keyframes {
            filters.push("noise=drop=not(key)".into());
        }
        let name = match track.stream.codec.as_str() {
            "h264" => "h264_metadata",
            "hevc" => "hevc_metadata",
            _ => return filters,
        };
        if changes.crop != [0; 4] {
            let [left, top, right, bottom] = changes.crop.map(|v| v / 2 * 2);
            filters.push(format!("{name}=crop_left={left}:crop_right={right}:crop_top={top}:crop_bottom={bottom}"));
        }
        filters
    }

    /// Độ co giãn thời gian khi đổi số khung hình mỗi giây.
    fn stretch(&self) -> f64 {
        match (self.project.changes.fps, self.main_video()) {
            (Some(fps), Some(video)) if fps > 0.0 => video.stream.fps / fps,
            _ => 1.0,
        }
    }

    fn chapters(&self, plan: &Plan) -> Vec<Chapter> {
        if !self.options.keep_chapters {
            return Vec::new();
        }
        let chapters = self.project.sources[0].media.chapters.iter();
        chapters
            .filter(|c| c.end > plan.base + 0.05 && c.start < plan.end - 0.05)
            .map(|c| Chapter { start: (c.start - plan.base).max(0.0) * self.stretch(), end: (c.end.min(plan.end) - plan.base) * self.stretch(), title: c.title.clone() })
            .collect()
    }

    /// Ghi một đoạn ra `output`. `covers` là có kèm ảnh bìa hay không.
    fn piece(&self, plan: &Plan, output: &Path, covers: bool, chapters: &[Chapter], share: (f64, f64)) -> Result<()> {
        let whole = plan.base <= 0.0 && plan.end >= self.duration() - 0.05;
        let mut smart = None;
        let mut share = share;
        if plan.encode > 0.0 {
            let middle = share.0 + (share.1 - share.0) * 0.6;
            smart = Some(self.smart_video(plan, (share.0, middle))?);
            share.0 = middle;
        }
        let stretch = self.stretch();
        let mut command = run::command(&self.ffmpeg);
        command.args(["-loglevel", "error"]);
        for (index, source) in self.project.sources.iter().enumerate() {

            for (track, _) in self.tracks.iter().map(|(i, f)| (&self.project.tracks[*i], f)).filter(|(t, _)| t.source == index) {
                if track.rotation.is_some() {
                    command.args([format!("-display_rotation:{}", track.stream.index), format!("{}", track.output_rotation())]);
                }
                if stretch != 1.0 && track.stream.kind == Kind::Video && !track.is_cover() {
                    command.args([format!("-itsscale:{}", track.stream.index), format!("{stretch:.8}")]);
                }
            }
            // Chép cả file thì để ffmpeg tự nối những chỗ đồng hồ bị nhảy, thường gặp ở TS thu từ truyền hình.
            if source.is_picture() || (whole && self.project.sources.len() == 1) {
                command.arg("-i").arg(&source.media.path);
            } else {
                // Giờ 0 của file ra ứng với giờ này của file nguồn.
                let own = plan.base - source.shift;
                run::open_at(&mut command, &source.media, (own - MARGIN).max(0.0), own);
            }
        }
        let mut inputs = self.project.sources.len();
        let mut joined = None;
        if let (Some((list, _)), Some(track)) = (&smart, self.main_video()) {
            if track.output_rotation() != 0.0 {
                command.args(["-display_rotation:v:0", &format!("{}", track.output_rotation())]);
            }
            if stretch != 1.0 {
                command.args(["-itsscale", &format!("{stretch:.8}")]);
            }
            command.args(["-f", "concat", "-safe", "0", "-i"]).arg(list);
            joined = Some(inputs);
            inputs += 1;
        }
        let mut subtitles = HashMap::new();
        for (index, _) in self.tracks.iter().filter(|(_, f)| matches!(f, Fit::Convert(_))) {
            let file = self.subtitle_piece(*index, plan)?;
            command.args(["-f", "srt", "-i"]).arg(&file.0);
            subtitles.insert(*index, (inputs, file));
            inputs += 1;
        }
        let chapter_list = (!chapters.is_empty()).then(|| Partial::beside(&self.folder, "txt"));
        if let Some(file) = &chapter_list {
            std::fs::write(&file.0, chapter_file(chapters))?;
            command.args(["-f", "ffmetadata", "-i"]).arg(&file.0);
        }

        let main = self.main_video().map(|t| (t.source, t.stream.index));
        let mut out = 0;
        for (index, fit) in self.tracks.iter().copied() {
            let track = &self.project.tracks[index];
            if track.is_cover() && !covers {
                continue;
            }
            let is_main = main == Some((track.source, track.stream.index));
            match (joined.filter(|_| is_main), subtitles.get(&index)) {
                (Some(input), _) => command.args(["-map", &format!("{input}:v:0")]),
                (_, Some((input, _))) => command.args(["-map", &format!("{input}:0")]),
                _ => command.args(["-map", &format!("{}:{}", track.source, track.stream.index)]),
            };
            let codec = if let Fit::Convert(codec) = fit { codec } else { "copy" };
            command.args([format!("-c:{out}"), codec.to_owned()]);
            let mut filters = Vec::new();
            // Ảnh bìa không có thời điểm; phần đã nối và phụ đề đổi dạng thì đã cắt sẵn.
            let ready = track.is_cover() || codec != "copy" || (is_main && joined.is_some());
            if !ready && !whole {
                filters.push(drop_before(if is_main { plan.video - plan.base } else { 0.0 } * stretch));
            }
            filters.extend(self.picture_filters(track));
            if !filters.is_empty() {
                command.args([format!("-bsf:{out}"), filters.join(",")]);
            }
            if is_main {
                if let Some((w, h)) = self.project.changes.aspect {
                    // ffmpeg tính theo cỡ hình trước khi xén, nên phải bù lại.
                    let [left, top, right, bottom] = if filters.iter().any(|f| f.contains("crop_left")) { self.project.changes.crop } else { [0; 4] };
                    let (width, height) = (track.stream.width.max(1), track.stream.height.max(1));
                    let (kept_width, kept_height) = (width.saturating_sub(left + right).max(1), height.saturating_sub(top + bottom).max(1));
                    let ratio = w as f64 / h as f64 * (kept_height as f64 / kept_width as f64) * (width as f64 / height as f64);
                    command.args([format!("-aspect:{out}"), format!("{ratio:.6}")]);
                }
            }
            command.args(self.track_arguments(track, out));
            out += 1;
        }
        if !whole {
            command.args(["-t", &format!("{:.4}", (plan.end - plan.base) * stretch)]);
        }
        let chapter_input = if chapter_list.is_some() { inputs.to_string() } else { "-1".into() };
        command.args(["-map_chapters", &chapter_input]).args(self.global_arguments());
        run::run(command.arg(output), (plan.end - plan.base) * stretch, share, self.control)?;
        Ok(())
    }

    /// Nối các đoạn đã xuất thành một file, rồi thêm lại ảnh bìa và thẻ.
    fn join(&self, pieces: &[(PathBuf, String)], output: &Path, length: f64, share: (f64, f64)) -> Result<()> {
        let list = Partial::beside(&self.folder, "txt");
        std::fs::write(&list.0, pieces.iter().fold("ffconcat version 1.0\n".to_owned(), |text, (p, _)| text + &concat_line(p)))?;
        let mut command = run::command(&self.ffmpeg);
        command.args(["-loglevel", "error"]);
        let tracks: Vec<&Track> = self.tracks.iter().map(|(i, _)| &self.project.tracks[*i]).collect();
        // Danh sách nối không mang theo góc xoay.
        if let Some(track) = self.main_video().filter(|t| t.output_rotation() != 0.0) {
            command.args(["-display_rotation:v:0", &format!("{}", track.output_rotation())]);
        }
        command.args(["-f", "concat", "-safe", "0", "-i"]).arg(&list.0);
        let covers = tracks.iter().any(|t| t.is_cover());
        if covers {
            for source in &self.project.sources {
                command.arg("-i").arg(&source.media.path);
            }
        }
        let mut chapter_list = None;
        if self.options.segment_chapters {
            let mut at = 0.0;
            let mut chapters = Vec::new();
            for (path, name) in pieces {
                let length = crate::media::duration_of(path)?;
                chapters.push(Chapter { start: at, end: at + length, title: name.clone() });
                at += length;
            }
            let file = Partial::beside(&self.folder, "txt");
            std::fs::write(&file.0, chapter_file(&chapters))?;
            command.args(["-f", "ffmetadata", "-i"]).arg(&file.0);
            chapter_list = Some(file);
        }
        let mut from_list = 0;
        for (out, track) in tracks.iter().enumerate() {
            if track.is_cover() {
                command.args(["-map", &format!("{}:{}", track.source + 1, track.stream.index)]);
            } else {
                command.args(["-map", &format!("0:{from_list}")]);
                from_list += 1;
            }
            command.args(self.track_arguments(track, out));
        }
        let chapter_input = 1 + if covers { self.project.sources.len() } else { 0 };
        command.args(["-map_chapters", &if chapter_list.is_some() { chapter_input.to_string() } else { "-1".into() }]);
        command.args(["-c", "copy"]).args(self.global_arguments());
        run::run(command.arg(output), length, share, self.control)?;
        Ok(())
    }

    /// Đường dẫn kết quả; không bao giờ trùng file nguồn.
    fn output_path(&self, template: &str, segment: Option<(&Segment, usize, usize, usize)>, taken: &[PathBuf]) -> Result<PathBuf> {
        let values = Values { source: &self.project.sources[0].media.path, extension: &self.container, segment };
        let name = template::expand(template, &values).with_context(|| format!("{} {template}", tr("This file name template cannot be used:", "Mẫu tên file không dùng được:")))?;
        let path = self.folder.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("{} {}", tr("Cannot create", "Không tạo được"), parent.display()))?;
        }
        let same = |a: &Path, b: &Path| a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
        let busy = |p: &str| {
            let p = Path::new(p);
            self.project.sources.iter().any(|s| same(&s.media.path, p)) || taken.iter().any(|t| same(t, p)) || (!self.options.overwrite && p.exists())
        };
        Ok(PathBuf::from(fc_model::paths::unique_path(&path.to_string_lossy(), busy)))
    }
}

/// Container sẽ dùng, và các track không ghi vào được.
pub fn container(project: &Project, options: &Options) -> (String, Vec<String>) {
    let container = if options.container.is_empty() { same_container(&project.sources[0].media.path, &project.tracks) } else { options.container.clone() };
    let left_out = project
        .tracks
        .iter()
        .filter(|t| t.enabled && fit(&container, &t.stream, t.is_cover()) == Fit::No)
        .map(|t| format!("#{} {}", t.stream.index + 1, t.stream.codec))
        .collect();
    (container, left_out)
}

pub fn export(project: &Project, options: &Options, control: &Control) -> Result<Report> {
    let media = &project.sources.first().context("no source")?.media;
    let duration = media.duration;
    let (container, left_out) = container(project, options);
    let speed_changed = project.changes.fps.is_some() || project.changes.only_keyframes;
    let tracks: Vec<(usize, Fit)> = project
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.enabled && (!speed_changed || t.stream.kind == Kind::Video))
        .map(|(i, t)| (i, fit(&container, &t.stream, t.is_cover())))
        .filter(|(_, f)| *f != Fit::No)
        .collect();
    if tracks.iter().all(|(i, _)| project.tracks[*i].is_cover()) {
        bail!("{} {}", tr("No enabled track can be written to", "Không có track nào ghi được vào"), container.to_uppercase());
    }
    let mut report = Report::default();
    if !left_out.is_empty() {
        report.notices.push(format!("{} {}: {}", container.to_uppercase(), tr("cannot hold these tracks, they were left out", "không chứa được các track này nên đã bỏ qua"), left_out.join(", ")));
    }
    if speed_changed && project.tracks.iter().any(|t| t.enabled && t.stream.kind == Kind::Audio) {
        report.notices.push(tr("Sound was left out because the speed changed.", "Đã bỏ tiếng vì tốc độ hình thay đổi.").into());
    }

    let folder = if options.folder.as_os_str().is_empty() { media.path.parent().unwrap_or(Path::new(".")).to_owned() } else { options.folder.clone() };
    std::fs::create_dir_all(&folder).with_context(|| format!("{} {}", tr("Cannot create", "Không tạo được"), folder.display()))?;
    let exporter = Exporter { project, options, control, ffmpeg: run::ffmpeg()?, container, tracks, folder, subtitles: RefCell::default() };

    let mut chosen: Vec<(usize, Segment)> = project.segments.iter().cloned().enumerate().filter(|(_, s)| s.selected && s.end.is_some()).collect();
    let whole = Segment::new(0.0, duration);
    if options.output == OutputMode::Chapters {
        if chosen.is_empty() {
            bail!(tr("Select the segments to turn into chapters.", "Hãy chọn các đoạn để làm chương."));
        }
        let mut list: Vec<Segment> = chosen.into_iter().map(|(_, s)| s).collect();
        segments::sort(&mut list);
        let chapters: Vec<Chapter> = list.iter().map(|s| Chapter { start: s.start * exporter.stretch(), end: s.end.unwrap_or(duration) * exporter.stretch(), title: s.name.clone() }).collect();
        let output = exporter.output_path("${FILENAME}-chapters", None, &[])?;
        let partial = Partial::beside(&exporter.folder, &exporter.container);
        exporter.piece(&Plan { base: 0.0, end: duration, video: 0.0, encode: 0.0 }, &partial.0, true, &chapters, (0.0, 1.0))?;
        partial.finish(&output)?;
        report.files.push(output);
    } else {
        if chosen.is_empty() {
            if !project.segments.iter().any(|s| s.end.is_some()) {
                chosen.push((0, whole));
            } else {
                bail!(tr("No segment is selected.", "Chưa chọn đoạn nào."));
            }
        }
        let is_whole = chosen.len() == 1 && chosen[0].1.start <= 0.0 && chosen[0].1.end.is_some_and(|e| e >= duration);
        let merge = matches!(options.output, OutputMode::Merge | OutputMode::Both) && chosen.len() > 1;
        let separate = !merge || options.output == OutputMode::Both;
        let total: f64 = chosen.iter().map(|(_, s)| s.length()).sum::<f64>() * if merge { 2.0 } else { 1.0 };
        let width = project.segments.len().max(1).to_string().len();
        let mut done = 0.0;
        let mut pieces: Vec<(PathBuf, String)> = Vec::new();
        let mut temporary = Vec::new();
        for (order, (index, segment)) in chosen.iter().enumerate() {
            let plan = exporter.plan(segment.start, segment.end.unwrap_or(duration))?;
            let share = (done / total, (done + segment.length()) / total);
            done += segment.length();
            let partial = Partial::beside(&exporter.folder, &exporter.container);
            exporter.piece(&plan, &partial.0, separate, &if separate { exporter.chapters(&plan) } else { Vec::new() }, share)?;
            if separate {
                let template = if is_whole { "${FILENAME}-export" } else { &options.template };
                let output = exporter.output_path(template, Some((segment, index + 1, order + 1, width)), &report.files)?;
                partial.finish(&output)?;
                if merge {
                    pieces.push((output.clone(), segment.name.clone()));
                }
                report.files.push(output);
            } else {
                pieces.push((partial.0.clone(), segment.name.clone()));
                temporary.push(partial);
            }
        }
        if merge {
            let output = exporter.output_path(&options.merged_template, None, &report.files)?;
            let partial = Partial::beside(&exporter.folder, &exporter.container);
            exporter.join(&pieces, &partial.0, total / 2.0, (0.5, 1.0))?;
            partial.finish(&output)?;
            report.files.push(output);
        }
    }
    if options.keep_times {
        if let Ok(original) = std::fs::metadata(&media.path) {
            for file in &report.files {
                let _ = copy_timestamps(&original, file);
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_and_chapter_escaping() {
        let expected = if cfg!(windows) { "file 'file:C:/a b/it'\\''s.mp4'\n" } else { "file 'file:C:\\a b\\it'\\''s.mp4'\n" };
        assert_eq!(concat_line(Path::new(r"C:\a b\it's.mp4")), expected);
        let text = chapter_file(&[Chapter { start: 1.0, end: 1.0, title: "a=b;#\\\nc".into() }]);
        assert!(text.contains("START=1000\nEND=1001\ntitle=a\\=b\\;\\#\\\\\\\nc\n"), "{text}");
    }

    #[test]
    fn options_survive_missing_fields() {
        let options: Options = serde_json::from_str(r#"{"cut":"Smart"}"#).unwrap();
        assert_eq!((options.cut, options.keep_metadata, options.avoid_negative.as_str()), (CutMode::Smart, true, "auto"));
    }
}
