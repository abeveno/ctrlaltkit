//! Cắt, ghép thật bằng ffmpeg rồi so từng khung hình và từng gói âm thanh với file gốc.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fc_cut::detect::{self, Detector};
use fc_cut::export::{Changes, CutMode, Options, OutputMode, Project, Report, export};
use fc_cut::images::{self, Pick};
use fc_cut::merge::{self, MergeOptions};
use fc_cut::tracks::{Source, Track};
use fc_cut::{Control, Kind, Media, Segment, run};

struct Samples {
    folder: tempfile::TempDir,
}

fn ffmpeg(arguments: &[&str]) -> String {
    let output = run::command(&run::ffmpeg().unwrap()).args(["-loglevel", "error"]).args(arguments).stdout(std::process::Stdio::piped()).output().unwrap();
    assert!(output.status.success(), "{arguments:?}\n{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Các file mẫu dùng chung, tạo một lần. Tên có dấu, khoảng trắng và nháy đơn.
fn samples() -> &'static Path {
    static SAMPLES: OnceLock<Samples> = OnceLock::new();
    SAMPLES
        .get_or_init(|| {
            let folder = tempfile::Builder::new().prefix("fc-cắt it's ").tempdir().unwrap();
            let at = |name: &str| folder.path().join(name).to_string_lossy().into_owned();
            std::fs::write(at("phụ đề.srt"), "1\n00:00:01,000 --> 00:00:03,000\nXin chào\n\n2\n00:00:05,000 --> 00:00:07,500\nPhụ đề hai\n").unwrap();
            std::fs::write(at("chương.txt"), ";FFMETADATA1\ntitle=Phim thử\nartist=A\\=B\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=6000\ntitle=Mở đầu\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=6000\nEND=12000\ntitle=Phần 2\n").unwrap();
            let (srt, chapters) = (at("phụ đề.srt"), at("chương.txt"));
            let video = |fps: &str| format!("testsrc2=s=320x240:r={fps}:d=12");
            let sound = "sine=440:d=12,volume='0.2+0.7*mod(t,1)':eval=frame";
            let (v30, v25) = (video("30"), video("25"));
            std::thread::scope(|scope| {
                scope.spawn(|| ffmpeg(&["-f", "lavfi", "-i", &v30, "-f", "lavfi", "-i", sound, "-c:v", "libx264", "-preset", "veryfast", "-g", "90", "-keyint_min", "90", "-sc_threshold", "0", "-pix_fmt", "yuv420p", "-c:a", "aac", "-metadata", "title=Đầu", "-timecode", "01:00:00:00", &at("h264.mp4")]));
                scope.spawn(|| {
                    ffmpeg(&[
                        "-f", "lavfi", "-i", &v25, "-f", "lavfi", "-i", sound, "-f", "lavfi", "-i", "sine=880:d=12", "-i", &srt, "-i", &chapters, "-map", "0", "-map", "1", "-map", "2", "-map", "3", "-map_metadata", "4",
                        "-map_chapters", "4", "-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "log-level=error:keyint=75:min-keyint=75:open-gop=1:bframes=3", "-c:a:0", "aac", "-c:a:1", "libopus", "-c:s", "srt",
                        "-metadata:s:a:0", "language=vie", "-metadata:s:a:0", "title=Tiếng Việt", "-metadata:s:a:1", "language=eng", "-disposition:a:1", "comment", &at("hevc.mkv"),
                    ])
                });
                scope.spawn(|| ffmpeg(&["-f", "lavfi", "-i", &v25, "-f", "lavfi", "-i", sound, "-c:v", "mpeg2video", "-b:v", "3M", "-g", "50", "-bf", "2", "-c:a", "mp2", "-output_ts_offset", "100", &at("mpeg2.ts")]));
                scope.spawn(|| ffmpeg(&["-f", "lavfi", "-i", &v25, "-f", "lavfi", "-i", sound, "-c:v", "libvpx-vp9", "-b:v", "500k", "-g", "75", "-keyint_min", "75", "-deadline", "realtime", "-cpu-used", "8", "-c:a", "libopus", &at("vp9.webm")]));
                scope.spawn(|| ffmpeg(&["-f", "lavfi", "-i", "sine=440:d=12,volume='if(between(t,4,7),0,0.3+t/20)':eval=frame", "-b:a", "128k", "-metadata", "title=Bài", &at("nhạc.mp3")]));
                scope.spawn(|| {
                    ffmpeg(&["-f", "lavfi", "-i", "testsrc2=s=320x240:r=25:d=4", "-f", "lavfi", "-i", "color=black:s=320x240:r=25:d=2", "-f", "lavfi", "-i", "mandelbrot=s=320x240:r=25,trim=duration=4", "-filter_complex", "[0]format=yuv420p[a];[2]format=yuv420p[c];[a][1][c]concat=n=3:v=1[v]", "-map", "[v]", "-c:v", "libx264", "-preset", "ultrafast", &at("cảnh.mp4")])
                });
                scope.spawn(|| ffmpeg(&["-f", "lavfi", "-i", "color=red:s=64x64:d=1", "-frames:v", "1", &at("bìa.jpg")]));
            });
            ffmpeg(&["-display_rotation", "-90", "-i", &at("h264.mp4"), "-c", "copy", &at("xoay.mp4")]);
            Samples { folder }
        })
        .folder
        .path()
}

/// Giờ của từng khung hình (hay từng gói), theo mã băm của nó.
fn hashes(path: &Path, arguments: &[&str]) -> Vec<(f64, String)> {
    // Giờ ghi trong file, vì với TS ffmpeg đổi gốc thời gian tuỳ theo track nào được đọc.
    let origin = Media::open(path).unwrap().start;
    let path = path.to_string_lossy();
    let mut all = vec!["-copyts", "-noautorotate", "-i", &path];
    all.extend(arguments);
    all.push("-");
    let text = ffmpeg(&all);
    let mut base = 1.0;
    let mut found = Vec::new();
    for line in text.lines() {
        if let Some((a, b)) = line.strip_prefix("#tb 0: ").and_then(|t| t.split_once('/')) {
            base = a.parse::<f64>().unwrap() / b.parse::<f64>().unwrap();
        } else if !line.starts_with('#') {
            let cells: Vec<&str> = line.split(',').map(str::trim).collect();
            found.push((cells[2].parse::<f64>().unwrap() * base - origin, cells[5].to_owned()));
        }
    }
    found
}

fn frames(path: &Path) -> Vec<(f64, String)> {
    // Đếm giờ theo vạch của file; mặc định ffmpeg mới làm tròn về từng khung hình.
    hashes(path, &["-map", "0:v:0", "-fps_mode", "passthrough", "-enc_time_base", "demux", "-f", "framemd5"])
}

fn sounds(path: &Path) -> Vec<(f64, String)> {
    hashes(path, &["-map", "0:a:0", "-c", "copy", "-f", "framehash"])
}

struct Match {
    /// Số khung hình giống hệt bản gốc, trên tổng số.
    same: usize,
    total: usize,
    /// Giờ trong file gốc của khung hình giống hệt đầu tiên và cuối cùng.
    first: f64,
    last: f64,
    /// Giờ gốc trừ giờ trong file ra; phải như nhau suốt file.
    offset: f64,
    spread: f64,
}

fn compare(original: &[(f64, String)], result: &[(f64, String)]) -> Match {
    let mut times: HashMap<&str, Vec<f64>> = HashMap::new();
    original.iter().for_each(|(t, h)| times.entry(h).or_default().push(*t));
    // Gói trùng nội dung (như im lặng) không cho biết vị trí.
    let pairs: Vec<(f64, f64)> = result.iter().filter_map(|(t, h)| times.get(h.as_str()).filter(|v| v.len() == 1).map(|v| (v[0], *t))).collect();
    let offsets: Vec<f64> = pairs.iter().map(|(a, b)| a - b).collect();
    let (low, high) = offsets.iter().fold((f64::MAX, f64::MIN), |(l, h), o| (l.min(*o), h.max(*o)));
    Match {
        same: pairs.len(),
        total: result.len(),
        first: pairs.first().map_or(f64::NAN, |p| p.0),
        last: pairs.last().map_or(f64::NAN, |p| p.0),
        offset: offsets.iter().sum::<f64>() / offsets.len().max(1) as f64,
        spread: high - low,
    }
}

fn project(name: &str, segments: &[(f64, f64)]) -> Project {
    let media = Media::open(&samples().join(name)).unwrap();
    let mut keyframes = Vec::new();
    media.scan_keyframes(&Control::default(), |t| keyframes.extend_from_slice(t)).unwrap();
    keyframes.sort_by(f64::total_cmp);
    Project {
        tracks: Track::of(0, &media),
        sources: vec![Source::new(media)],
        segments: segments.iter().map(|(a, b)| Segment::new(*a, *b)).collect(),
        keyframes: Some(keyframes),
        changes: Changes::default(),
    }
}

fn save(project: &Project, options: Options) -> (Report, tempfile::TempDir) {
    let folder = tempfile::Builder::new().prefix("ra it's ").tempdir().unwrap();
    let options = Options { folder: folder.path().to_owned(), ..options };
    let control = Control::default();
    let report = export(project, &options, &control).unwrap_or_else(|e| panic!("{e:#}\n{}", control.commands().join("\n")));
    let left: Vec<_> = std::fs::read_dir(folder.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(".fc-")).collect();
    assert!(left.is_empty(), "còn file tạm: {left:?}");
    (report, folder)
}

/// Cắt mọi loại hình bằng cả ba kiểu, rồi kiểm tra điểm bắt đầu, khung hình thừa thiếu, và tiếng khớp hình.
fn check_cuts(name: &str, start: f64, end: f64, fps: f64, before: f64, after: f64) {
    let source = samples().join(name);
    let mut project = project(name, &[(start, end)]);
    let keys = project.keyframes.clone().unwrap();
    let near = |t: f64| keys.iter().any(|k| (k - t).abs() < 0.03);
    assert!(near(before) && near(after), "{name}: keyframe {keys:?}");
    let (pictures, packets) = (frames(&source), sounds(&source));
    for (cut, known) in [(CutMode::Keyframe, true), (CutMode::Keyframe, false), (CutMode::Normal, true), (CutMode::Smart, true), (CutMode::Smart, false)] {
        project.keyframes = known.then(|| keys.clone());
        let (report, _folder) = save(&project, Options { cut, ..Options::default() });
        let result = frames(&report.files[0]);
        let video = compare(&pictures, &result);
        let audio = compare(&packets, &sounds(&report.files[0]));
        let what = format!("{name} {cut:?} {known}: hình {}/{} từ {:.3} tới {:.3}, lệch {:.4} ±{:.4}; tiếng {}/{} từ {:.3} tới {:.3}, lệch {:.4} ±{:.4}", video.same, video.total, video.first, video.last, video.offset, video.spread, audio.same, audio.total, audio.first, audio.last, audio.offset, audio.spread);
        println!("{what}");
        let first = if cut == CutMode::Keyframe { before } else { after };
        assert!((video.first - first).abs() < 0.045, "hình bắt đầu sai: {what}");
        // Khung hình cuối có thể thừa vài khung vì thứ tự giải mã, nhưng không được thiếu.
        assert!(video.last > end - 1.5 / fps && video.last < end + 4.5 / fps, "hình kết thúc sai: {what}");
        assert!(video.spread < 0.003 && (video.offset - audio.offset).abs() < 0.035 && audio.spread < 0.003, "lệch tiếng: {what}");
        let sound_from = if cut == CutMode::Keyframe { before } else { start };
        assert!((audio.first - sound_from).abs() < 0.06 && (audio.last - end).abs() < 0.08, "tiếng sai chỗ: {what}");
        assert!(audio.same + 2 >= audio.total, "tiếng bị đổi: {what}");
        if cut == CutMode::Smart {
            let wanted = ((end - start) * fps).round() as usize;
            assert!((wanted..=wanted + 4).contains(&video.total), "số khung hình sai, cần {wanted}: {what}");
            let steps: Vec<f64> = result.windows(2).map(|w| w[1].0 - w[0].0).collect();
            assert!(steps.iter().take(wanted - 1).all(|s| (s - 1.0 / fps).abs() < 0.6 / fps), "nhịp không đều: {what} {steps:?}");
        } else {
            assert_eq!(video.same, video.total, "có hình lạ: {what}");
        }
    }
}

#[test]
fn cuts_h264_mp4() {
    check_cuts("h264.mp4", 4.5, 10.1, 30.0, 3.0, 6.0);
}

#[test]
fn cuts_open_gop_hevc_mkv() {
    check_cuts("hevc.mkv", 4.4, 10.4, 25.0, 3.0, 6.0);
}

#[test]
fn cuts_mpeg2_ts_with_late_start() {
    check_cuts("mpeg2.ts", 4.52, 9.0, 25.0, 3.96, 5.88);
}

#[test]
fn cuts_vp9_webm() {
    check_cuts("vp9.webm", 4.4, 10.4, 25.0, 3.0, 6.0);
}

#[test]
fn rotation_survives() {
    let mut project = project("xoay.mp4", &[(4.5, 8.0), (9.5, 11.0)]);
    assert_eq!(project.sources[0].media.video().unwrap().display_size(), (240, 320));
    for cut in [CutMode::Keyframe, CutMode::Smart] {
        let (report, _folder) = save(&project, Options { cut, output: OutputMode::Both, ..Options::default() });
        assert_eq!(report.files.len(), 3);
        for file in &report.files {
            assert_eq!(Media::open(file).unwrap().video().unwrap().rotation, -90.0, "{cut:?} {}", file.display());
        }
    }
    project.tracks[0].rotation = Some(180);
    let (report, _folder) = save(&project, Options { output: OutputMode::Merge, ..Options::default() });
    assert_eq!(Media::open(&report.files[0]).unwrap().video().unwrap().rotation.abs(), 180.0);
}

#[test]
fn tracks_metadata_and_chapters() {
    let mut project = project("hevc.mkv", &[(3.03, 9.03)]);
    project.segments[0].name = "Đoạn: 1".into();
    let (report, _folder) = save(&project, Options::default());
    assert!(report.files[0].file_name().unwrap().to_string_lossy().ends_with("-Đoạn_ 1.mkv"), "{:?}", report.files);
    let media = Media::open(&report.files[0]).unwrap();
    assert_eq!(media.streams.iter().map(|s| s.kind).collect::<Vec<_>>(), [Kind::Video, Kind::Audio, Kind::Audio, Kind::Subtitle]);
    assert_eq!((media.streams[1].language.as_str(), media.streams[1].tag("title")), ("vie", Some("Tiếng Việt")));
    assert_eq!(media.streams[2].dispositions, ["comment"]);
    assert!(media.tags.contains(&("ARTIST".into(), "A=B".into())), "{:?}", media.tags);
    let chapters: Vec<(f64, f64, &str)> = media.chapters.iter().map(|c| ((c.start * 10.0).round() / 10.0, (c.end * 10.0).round() / 10.0, c.title.as_str())).collect();
    assert_eq!(chapters, [(0.0, 3.0, "Mở đầu"), (3.0, 6.0, "Phần 2")]);

    // Sang MP4: phụ đề được đổi dạng, bỏ một track, sửa thẻ, bỏ chương.
    project.tracks[2].enabled = false;
    project.tracks[1].set_tag("language", "jpn".into());
    project.tracks[1].set_tag("title", "Mới".into());
    project.changes.tags.insert("title".into(), "Tên mới".into());
    project.changes.tags.insert("ARTIST".into(), String::new());
    let (report, _folder) = save(&project, Options { container: "mp4".into(), keep_chapters: false, ..Options::default() });
    let media = Media::open(&report.files[0]).unwrap();
    assert_eq!(media.streams.iter().map(|s| s.codec.as_str()).collect::<Vec<_>>(), ["hevc", "aac", "mov_text"]);
    assert!(media.streams[0].details.contains("hvc1"), "{}", media.streams[0].details);
    assert_eq!(media.streams[1].language, "jpn");
    assert!(media.chapters.is_empty() && !media.tags.iter().any(|(k, _)| k.eq_ignore_ascii_case("artist")));
    assert!(media.tags.contains(&("title".into(), "Tên mới".into())), "{:?}", media.tags);
    let folder = tempfile::tempdir().unwrap();
    let subtitles = folder.path().join("a.srt");
    ffmpeg(&["-i", &report.files[0].to_string_lossy(), "-map", "0:s:0", &subtitles.to_string_lossy()]);
    let text = std::fs::read_to_string(subtitles).unwrap();
    assert!(text.contains("Phụ đề hai") && !text.contains("Xin chào") && text.contains("00:00:02,0"), "{text}");

    // Không giữ metadata.
    let (report, _folder) = save(&project, Options { keep_metadata: false, ..Options::default() });
    assert!(!Media::open(&report.files[0]).unwrap().tags.iter().any(|(_, v)| v == "A=B"));
}

#[test]
fn merging_segments() {
    let source = samples().join("h264.mp4");
    let pictures = frames(&source);
    for cut in [CutMode::Keyframe, CutMode::Smart] {
        let mut project = project("h264.mp4", &[(6.0, 8.0), (1.0, 2.5), (9.0, 10.0)]);
        project.segments[2].selected = false;
        project.segments[0].name = "Hai".into();
        project.segments[1].name = "Một".into();
        let (report, _folder) = save(&project, Options { cut, output: OutputMode::Merge, segment_chapters: true, ..Options::default() });
        assert_eq!(report.files.len(), 1);
        let result = frames(&report.files[0]);
        let matched = compare(&pictures, &result);
        let wanted = if cut == CutMode::Keyframe { 60 + 75 } else { 60 + 45 };
        assert!((wanted..wanted + 9).contains(&result.len()), "{cut:?}: {} khung hình, cần {wanted}", result.len());
        // Đoạn 6-8 đứng trước đoạn 1-2,5 như thứ tự trong danh sách.
        assert!((matched.first - 6.0).abs() < 0.01, "{cut:?} {}", matched.first);
        let steps: Vec<_> = result.windows(2).map(|w| (w[0].0, w[1].0 - w[0].0)).filter(|s| s.1 <= 0.0 || s.1 > 0.12).collect();
        assert!(steps.is_empty(), "{cut:?} {steps:?}");
        let media = Media::open(&report.files[0]).unwrap();
        assert_eq!(media.chapters.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Hai", "Một"]);
        assert!(media.tags.contains(&("title".into(), "Đầu".into())));
    }
}

#[test]
fn chapters_only_and_whole_file() {
    let mut project = project("h264.mp4", &[(5.0, 12.0), (0.0, 5.0)]);
    project.segments[1].name = "A".into();
    project.segments[0].name = "B".into();
    let (report, _folder) = save(&project, Options { output: OutputMode::Chapters, ..Options::default() });
    let media = Media::open(&report.files[0]).unwrap();
    assert_eq!(media.chapters.iter().map(|c| (c.start, c.title.as_str())).collect::<Vec<_>>(), [(0.0, "A"), (5.0, "B")]);
    assert_eq!(frames(&report.files[0]).len(), 360);

    // Không có đoạn nào: chép cả file sang kiểu khác.
    project.segments.clear();
    let (report, _folder) = save(&project, Options { container: "mkv".into(), ..Options::default() });
    let matched = compare(&frames(&samples().join("h264.mp4")), &frames(&report.files[0]));
    assert_eq!((matched.same, matched.total), (360, 360));
}

#[test]
fn audio_files_and_covers() {
    let mut project = project("nhạc.mp3", &[(2.0, 5.0)]);
    let (report, _folder) = save(&project, Options::default());
    let matched = compare(&sounds(&samples().join("nhạc.mp3")), &sounds(&report.files[0]));
    assert!((matched.first - 2.0).abs() < 0.06, "{}", matched.first);
    assert!((Media::open(&report.files[0]).unwrap().duration - 3.0).abs() < 0.08);

    let cover = Media::open(&samples().join("bìa.jpg")).unwrap();
    let mut track = Track::new(1, cover.streams[0].clone());
    track.dispositions = vec!["attached pic".into()];
    project.tracks.push(track);
    project.sources.push(Source::new(cover));
    let (report, folder) = save(&project, Options::default());
    let media = Media::open(&report.files[0]).unwrap();
    assert!(media.streams.iter().any(|s| s.is_cover()) && (media.duration - 3.0).abs() < 0.08, "{media:?}");

    // Cắt tiếp file đã có ảnh bìa bên trong; ảnh bìa phải còn, kể cả khi ghép.
    let tracks = Track::of(0, &media);
    let again = Project { tracks, sources: vec![Source::new(media)], segments: vec![Segment::new(1.0, 2.0), Segment::new(2.0, 2.8)], keyframes: None, changes: Changes::default() };
    let (report, _second) = save(&again, Options { output: OutputMode::Both, ..Options::default() });
    for (file, length) in report.files.iter().zip([1.0, 0.8, 1.8]) {
        let media = Media::open(file).unwrap();
        assert!(media.streams.iter().any(|s| s.is_cover()) && (media.duration - length).abs() < 0.12, "{} {media:?}", file.display());
    }
    drop(folder);
}

#[test]
fn adding_a_shifted_sound_track() {
    let mut project = project("h264.mp4", &[(6.0, 9.0)]);
    let music = Media::open(&samples().join("nhạc.mp3")).unwrap();
    project.tracks[1].enabled = false;
    project.tracks.push(Track::new(1, music.streams[0].clone()));
    project.sources.push(Source { media: music, shift: 4.0 });
    let (report, _folder) = save(&project, Options { container: "mkv".into(), ..Options::default() });
    // Giờ 6 của phim ứng với giờ 2 của nhạc.
    let matched = compare(&sounds(&samples().join("nhạc.mp3")), &sounds(&report.files[0]));
    let video = compare(&frames(&samples().join("h264.mp4")), &frames(&report.files[0]));
    assert!((matched.first - 2.0).abs() < 0.06 && ((video.offset - matched.offset) - 4.0).abs() < 0.03, "{} {} {}", matched.first, video.offset, matched.offset);

    // Dời về sau quá điểm bắt đầu: tiếng vào muộn.
    project.sources[1].shift = 7.0;
    let (report, _folder) = save(&project, Options { container: "mkv".into(), ..Options::default() });
    let matched = compare(&sounds(&samples().join("nhạc.mp3")), &sounds(&report.files[0]));
    let video = compare(&frames(&samples().join("h264.mp4")), &frames(&report.files[0]));
    assert!(((video.offset - matched.offset) - 7.0).abs() < 0.03 && matched.first < 0.1, "{} {}", video.offset, matched.offset);
}

#[test]
fn speed_keyframes_and_crop() {
    let mut project = project("h264.mp4", &[]);
    project.changes.fps = Some(60.0);
    let (report, _folder) = save(&project, Options::default());
    let result = frames(&report.files[0]);
    assert!(result.len() == 360 && (result[359].0 - result[0].0 - 359.0 / 60.0).abs() < 0.01, "{} {:?}", result.len(), result.last());
    assert_eq!(report.notices.len(), 1);

    // Cắt giữa hai keyframe kiểu thông minh: phần nén lại cũng phải chạy theo tốc độ mới.
    let segments = std::mem::replace(&mut project.segments, vec![Segment::new(1.3, 5.3)]);
    let (report, _folder) = save(&project, Options { cut: CutMode::Smart, ..Options::default() });
    let result = frames(&report.files[0]);
    // Cuối đoạn có thể thừa vài khung vì thứ tự giải mã, như khi không đổi tốc độ.
    assert!((120..=124).contains(&result.len()), "{}", result.len());
    assert!(result.windows(2).take(119).all(|w| (w[1].0 - w[0].0 - 1.0 / 60.0).abs() < 0.6 / 60.0), "nhịp không đều");
    project.segments = segments;

    project.changes = Changes { only_keyframes: true, ..Changes::default() };
    let (report, _folder) = save(&project, Options::default());
    assert_eq!(frames(&report.files[0]).len(), 4);

    project.changes = Changes { crop: [40, 20, 40, 20], aspect: Some((4, 3)), ..Changes::default() };
    let (report, _folder) = save(&project, Options::default());
    let media = Media::open(&report.files[0]).unwrap();
    assert_eq!((media.streams[0].width, media.streams[0].height), (240, 200), "{}", media.streams[0].details);
    assert!((media.streams[0].sample_aspect - 200.0 / 240.0 * 4.0 / 3.0).abs() < 0.01, "{}", media.streams[0].details);
}

#[test]
fn detecting() {
    let control = Control::default();
    let near = |s: &Segment, a: f64, b: f64| (s.start - a).abs() < 0.15 && (s.end.unwrap() - b).abs() < 0.15;
    let scenes = Media::open(&samples().join("cảnh.mp4")).unwrap();
    let black = detect::run(&scenes, 0, Detector::Black { shortest: 0.5, level: 0.1 }, (0.0, 10.0), &control).unwrap();
    assert!(black.len() == 1 && near(&black[0], 4.0, 6.0), "{black:?}");
    let black = detect::run(&scenes, 0, Detector::Black { shortest: 0.5, level: 0.1 }, (3.0, 10.0), &control).unwrap();
    assert!(black.len() == 1 && near(&black[0], 4.0, 6.0), "{black:?}");
    let silence = detect::run(&Media::open(&samples().join("nhạc.mp3")).unwrap(), 0, Detector::Silence { shortest: 1.0, level: -40.0 }, (0.0, 12.0), &control).unwrap();
    assert!(silence.len() == 1 && near(&silence[0], 4.0, 7.0), "{silence:?}");
    let changes = detect::run(&scenes, 0, Detector::Scene { level: 0.3 }, (0.0, 10.0), &control).unwrap();
    let times: Vec<f64> = changes.iter().map(|s| s.start).collect();
    assert!(times.iter().any(|t| (t - 4.0).abs() < 0.05), "{times:?}");
}

#[test]
fn pictures_and_single_tracks() {
    let control = Control::default();
    let folder = tempfile::tempdir().unwrap();
    // Không cảnh nào đủ khác: nói rõ và không để lại thư mục trống.
    let (media, empty) = (Media::open(&samples().join("h264.mp4")).unwrap(), folder.path().join("trống"));
    assert!(images::extract(&media, 0, (0.0, 2.0), images::Pick::Scenes(1.0), "png", &empty, &control).unwrap_err().to_string().contains("No picture"));
    assert!(!empty.exists());
    for name in ["h264.mp4", "mpeg2.ts"] {
        let media = Media::open(&samples().join(name)).unwrap();
        let snapshot = folder.path().join("ảnh.png");
        images::snapshot(&media, 0, 5.0, &snapshot, &control).unwrap();
        assert_eq!(Media::open(&snapshot).unwrap().streams[0].width, 320);
        // Phải đúng khung hình của thời điểm đó, kể cả giữa hai keyframe.
        let exact = |path: &str, more: &[&str]| {
            let mut all = vec!["-i", path];
            all.extend(more);
            all.extend(["-pix_fmt", "rgb24", "-f", "framemd5", "-"]);
            ffmpeg(&all).lines().last().unwrap().rsplit(',').next().unwrap().trim().to_owned()
        };
        let number = if name == "h264.mp4" { 150 } else { 125 };
        let filter = format!("select=eq(n\\,{number})");
        assert_eq!(exact(&snapshot.to_string_lossy(), &[]), exact(&samples().join(name).to_string_lossy(), &["-map", "0:v", "-vf", &filter, "-frames:v", "1"]), "{name}");
        // Khung hình cuối cũng chụp được.
        images::snapshot(&media, 0, media.duration, &snapshot, &control).unwrap();
        let count = |pick, range| {
            let out = folder.path().join(format!("{name} {pick:?}").replace([':', '.'], "_"));
            images::extract(&media, 0, range, pick, "jpg", &out, &control).unwrap()
        };
        let files = count(Pick::EverySeconds(2.0), (1.0, 9.0));
        let names: Vec<String> = files.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(files.len(), 4, "{names:?}");
        assert!(names[0].contains("00.00.01.0") && names[3].contains("00.00.07.0"), "{names:?}");
        assert_eq!(count(Pick::EveryFrames(10), (0.0, 2.0)).len(), if name == "h264.mp4" { 6 } else { 5 });
        assert!(!count(Pick::BestOf(3.0), (0.0, 12.0)).is_empty());
    }
    let media = Media::open(&samples().join("hevc.mkv")).unwrap();
    let files = images::split_tracks(&media, &Track::of(0, &media), folder.path(), &control).unwrap();
    let extensions: Vec<&str> = files.iter().map(|f| f.extension().unwrap().to_str().unwrap()).collect();
    assert_eq!(extensions, ["mp4", "m4a", "opus", "srt"]);
    assert!(files[1].file_name().unwrap().to_string_lossy().contains("-2-audio-vie"), "{files:?}");
    assert!(files.iter().all(|f| f.metadata().unwrap().len() > 50));
}

#[test]
fn merging_files() {
    let folder = tempfile::tempdir().unwrap();
    let one = Media::open(&samples().join("h264.mp4")).unwrap();
    let other = Media::open(&samples().join("vp9.webm")).unwrap();
    assert!(merge::differences(&[one.clone(), one.clone()]).is_empty());
    let notes = merge::differences(&[one.clone(), other]);
    assert!(notes.iter().any(|n| n.contains("vp9 ≠ h264")), "{notes:?}");

    let output = folder.path().join("ghép.mp4");
    let options = MergeOptions { chapters: true, keep_metadata: true };
    merge::merge(&[one.clone(), one.clone()], options, &output, &Control::default()).unwrap();
    let media = Media::open(&output).unwrap();
    assert!((media.duration - 24.0).abs() < 0.1 && media.chapters.len() == 2 && media.chapters[1].title == "h264", "{media:?}");
    assert!(media.tags.contains(&("title".into(), "Đầu".into())));
    assert_eq!(frames(&output).len(), 720);
    assert!(merge::merge(std::slice::from_ref(&one), options, &one.path, &Control::default()).is_err());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    assert!(merge::suggested_output(&[one]).unwrap().ends_with("h264-merged.mp4"));
}

/// Các file có đồng hồ khác nhau (15360 và 90000 vạch mỗi giây) vẫn phải ghép ra đúng tốc độ.
#[test]
fn merging_files_with_other_clocks() {
    let folder = tempfile::tempdir().unwrap();
    let source = samples().join("h264.mp4");
    let slow = folder.path().join("khác.mp4");
    ffmpeg(&["-i", &source.to_string_lossy(), "-map", "0:v", "-map", "0:a", "-c", "copy", "-video_track_timescale", "90000", &slow.to_string_lossy()]);
    let files = [&source, &slow, &source].map(|p| Media::open(p).unwrap());
    let output = folder.path().join("ghép.mp4");
    merge::merge(&files, MergeOptions { chapters: false, keep_metadata: true }, &output, &Control::default()).unwrap();
    let result = frames(&output);
    assert_eq!(result.len(), 1080);
    let steps: Vec<f64> = result.windows(2).map(|w| w[1].0 - w[0].0).filter(|s| !(0.02..0.08).contains(s)).collect();
    assert!(steps.is_empty(), "{steps:?}");
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
}

/// Bỏ tiếng của file TS rồi cắt ngay gần đầu: ffmpeg đổi gốc thời gian, nhưng kết quả vẫn phải đúng chỗ.
#[test]
fn early_cut_without_sound_in_ts() {
    let mut project = project("mpeg2.ts", &[(0.5, 5.0)]);
    let keys = project.keyframes.clone().unwrap();
    project.tracks.iter_mut().find(|t| t.stream.kind == Kind::Audio).unwrap().enabled = false;
    let pictures = frames(&samples().join("mpeg2.ts"));
    for cut in [CutMode::Keyframe, CutMode::Smart] {
        let (report, _folder) = save(&project, Options { cut, ..Options::default() });
        let matched = compare(&pictures, &frames(&report.files[0]));
        let first = if cut == CutMode::Keyframe { keys[0] } else { keys[1] };
        assert!((matched.first - first).abs() < 0.045 && matched.last > 4.95 - 0.045, "{cut:?} {} {} {keys:?}", matched.first, matched.last);
    }
}

#[test]
fn canceling_and_errors_leave_nothing() {
    let project = project("h264.mp4", &[(3.0, 9.0)]);
    let folder = tempfile::tempdir().unwrap();
    let options = Options { folder: folder.path().to_owned(), ..Options::default() };
    let control = Control::default();
    control.cancel();
    assert!(export(&project, &options, &control).is_err());
    // WebM không chứa được H.264.
    assert!(export(&project, &Options { container: "webm".into(), ..options.clone() }, &Control::default()).is_err());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);

    // Xuất hai lần không ghi đè, trừ khi được yêu cầu.
    let run = |overwrite| export(&project, &Options { overwrite, ..options.clone() }, &Control::default()).unwrap().files;
    let first: Vec<PathBuf> = run(false);
    assert_ne!(run(false), first);
    assert_eq!(run(true), first);
    assert!(Media::open(&folder.path().join("không có.mp4")).is_err());
}

/// Tải từ một máy chủ web nhỏ chạy ngay trong test.
#[test]
fn downloading_from_the_web() {
    use std::io::{Read, Write};
    let source = samples().join("mpeg2.ts");
    let bytes = std::fs::read(&source).unwrap();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/a.ts", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for connection in server.incoming() {
            let Ok(mut connection) = connection else { continue };
            let _ = connection.read(&mut [0; 4096]);
            let _ = connection.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: video/mp2t\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).as_bytes());
            let _ = connection.write_all(&bytes);
        }
    });
    let folder = tempfile::tempdir().unwrap();
    let output = folder.path().join("tải.mkv");
    merge::download(&address, &output, &Control::default()).unwrap();
    assert_eq!(frames(&output).len(), frames(&source).len());
    // Địa chỉ hỏng thì báo lỗi và không để lại file dở.
    let missing = folder.path().join("hỏng.mkv");
    assert!(merge::download("http://127.0.0.1:1/a.ts", &missing, &Control::default()).is_err());
    assert!(!missing.exists());
    // File cũ cùng tên thì còn nguyên.
    let kept = std::fs::read(&output).unwrap();
    assert!(merge::download("http://127.0.0.1:1/a.ts", &output, &Control::default()).is_err());
    assert!(std::fs::read(&output).unwrap() == kept && std::fs::read_dir(folder.path()).unwrap().count() == 1);
}
