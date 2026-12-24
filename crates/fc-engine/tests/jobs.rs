//! Kiểm thử hàng đợi với file thật: đặt tên, xử lý file gốc, huỷ và dọn dẹp.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fc_engine::{Engine, EngineOptions, Job, JobError, State, ffmpeg};
use fc_model::{HardwareAcceleration, OutputType, PostAction, Preset, keys};

fn engine() -> Arc<Engine> {
    let options = EngineOptions {
        max_simultaneous: 0,
        hardware_acceleration: HardwareAcceleration::Off,
        archive_folder: "Lưu trữ".into(),
    };
    Engine::new(options, || {})
}

fn picture(path: &Path, color: [u8; 3]) -> PathBuf {
    image::RgbImage::from_pixel(64, 32, image::Rgb(color)).save(path).unwrap();
    path.to_owned()
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn convert(preset: Preset, files: &[PathBuf]) -> Vec<Arc<Job>> {
    let preset = Arc::new(preset);
    let jobs: Vec<_> = files.iter().map(|f| Job::new(f.clone(), Arc::clone(&preset))).collect();
    engine().run(&jobs);
    jobs
}

#[test]
fn same_output_name_never_collides() {
    let folder = tempfile::tempdir().unwrap();
    let files = [
        picture(&folder.path().join("a.png"), [255, 0, 0]),
        picture(&folder.path().join("a.bmp"), [0, 255, 0]),
        picture(&folder.path().join("a.tga"), [0, 0, 255]),
    ];
    std::fs::write(folder.path().join("A.JPG"), "có sẵn").unwrap();
    let jobs = convert(Preset::new("x", OutputType::Jpg), &files);

    // Tên được giữ chỗ theo thứ tự danh sách, dù các luồng chạy song song.
    for (job, name) in jobs.iter().zip(["a (2).jpg", "a (3).jpg", "a (4).jpg"]) {
        let status = job.status();
        assert_eq!(status.state, State::Done, "{:?}", status.error);
        assert_eq!(status.outputs, [folder.path().join(name)]);
    }
    assert_eq!(std::fs::read_to_string(folder.path().join("A.JPG")).unwrap(), "có sẵn");
}

#[test]
fn archive_keeps_original_name_for_the_result() {
    let folder = tempfile::tempdir().unwrap();
    let input = picture(&folder.path().join("ảnh.png"), [9, 9, 9]);
    let original = std::fs::read(&input).unwrap();
    let mut preset = Preset::new("x", OutputType::Png);
    preset.set(keys::IMAGE_SCALE, "0.5");
    preset.post_action = PostAction::MoveInArchiveFolder;

    let jobs = convert(preset, &[input.clone()]);
    assert_eq!(jobs[0].status().state, State::Done, "{:?}", jobs[0].status().error);
    assert_eq!(names(folder.path()), ["Lưu trữ", "ảnh.png"]);
    assert_eq!(jobs[0].status().outputs, [input.clone()]);
    assert_eq!(image::image_dimensions(&input).unwrap(), (32, 16));
    assert_eq!(std::fs::read(folder.path().join("Lưu trữ").join("ảnh.png")).unwrap(), original);
}

#[test]
fn failure_never_touches_the_input() {
    for action in [PostAction::Delete, PostAction::MoveInArchiveFolder] {
        let folder = tempfile::tempdir().unwrap();
        let input = folder.path().join("hỏng.png");
        std::fs::write(&input, "không phải ảnh").unwrap();
        let mut preset = Preset::new("x", OutputType::Png);
        preset.post_action = action;
        let jobs = convert(preset, &[input]);
        assert_eq!(jobs[0].status().state, State::Failed);
        assert_eq!(names(folder.path()), ["hỏng.png"]);
    }
}

/// Đưa một file nhỏ vào Thùng rác thật nên không chạy mặc định.
#[test]
#[ignore = "dùng Thùng rác của Windows"]
fn delete_moves_input_to_recycle_bin() {
    let folder = tempfile::tempdir().unwrap();
    let input = picture(&folder.path().join("fileconverter-test-ổn.bmp"), [1, 2, 3]);
    let mut preset = Preset::new("x", OutputType::Png);
    preset.post_action = PostAction::Delete;
    let jobs = convert(preset, &[input]);
    assert_eq!(jobs[0].status().state, State::Done, "{:?}", jobs[0].status().error);
    assert_eq!(names(folder.path()), ["fileconverter-test-ổn.png"]);
}

#[test]
fn timestamps_and_folders() {
    let folder = tempfile::tempdir().unwrap();
    let input = picture(&folder.path().join("a.bmp"), [1, 2, 3]);
    let old = std::time::SystemTime::now() - Duration::from_secs(86_400 * 30);
    std::fs::File::options().write(true).open(&input).unwrap().set_modified(old).unwrap();
    let mut preset = Preset::new("x", OutputType::Png);
    preset.template = "(p)con\\cháu\\(f)-(i)".into();
    let jobs = convert(preset, &[input.clone()]);
    let output = folder.path().join("con").join("cháu").join("a-bmp.png");
    assert_eq!(jobs[0].status().outputs, [output.clone()]);
    let modified = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
    assert_eq!(modified(&output), modified(&input));
}

#[test]
fn refusals_are_specific() {
    let folder = tempfile::tempdir().unwrap();
    let image = picture(&folder.path().join("a.png"), [1, 2, 3]);
    let error = |preset: Preset, file: &Path| convert(preset, &[file.to_owned()])[0].status().error.unwrap();

    assert_eq!(error(Preset::new("x", OutputType::Mp3), &image), JobError::IncompatibleInput);
    let missing = folder.path().join("không có.png");
    assert_eq!(error(Preset::new("x", OutputType::Jpg), &missing), JobError::InputNotFound);
    let mut invalid = Preset::new("x", OutputType::Jpg);
    invalid.template = "(p)(f)?".into();
    assert!(matches!(error(invalid, &image), JobError::InvalidOutputPath(_)));
}

#[test]
fn cancel_stops_ffmpeg_and_removes_partial_output() {
    let Some(ffmpeg) = ffmpeg::locate() else {
        eprintln!("bỏ qua: không có ffmpeg");
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("dài.mp4");
    let made = Command::new(ffmpeg)
        .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=120"])
        .args(["-c:v", "libx264", "-preset", "ultrafast"])
        .arg(&input)
        .status()
        .unwrap();
    assert!(made.success());

    let mut preset = Preset::new("x", OutputType::Mkv);
    preset.set(keys::VIDEO_ENCODING_SPEED, "VerySlow");
    let job = Job::new(input, Arc::new(preset));
    let handle = engine().start(vec![Arc::clone(&job)], |success| assert!(!success));
    let deadline = Instant::now() + Duration::from_secs(20);
    while job.status().progress <= 0.0 {
        assert!(Instant::now() < deadline, "không có tiến độ");
        std::thread::sleep(Duration::from_millis(10));
    }
    let canceled_at = Instant::now();
    job.cancel();
    handle.join().unwrap();
    assert!(canceled_at.elapsed() < Duration::from_secs(2), "huỷ quá chậm: {:?}", canceled_at.elapsed());
    assert_eq!(job.status().error, Some(JobError::Canceled));
    assert_eq!(names(folder.path()), ["dài.mp4"]);
}
