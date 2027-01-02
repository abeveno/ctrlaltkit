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
    // Ổ đĩa của Linux coi A.JPG và a.jpg là hai tên khác nhau.
    let taken = folder.path().join(if cfg!(any(windows, target_os = "macos")) { "A.JPG" } else { "a.jpg" });
    std::fs::write(&taken, "có sẵn").unwrap();
    let jobs = convert(Preset::new("x", OutputType::Jpg), &files);

    // Tên được giữ chỗ theo thứ tự danh sách, dù các luồng chạy song song.
    for (job, name) in jobs.iter().zip(["a (2).jpg", "a (3).jpg", "a (4).jpg"]) {
        let status = job.status();
        assert_eq!(status.state, State::Done, "{:?}", status.error);
        assert_eq!(status.outputs, [folder.path().join(name)]);
    }
    assert_eq!(std::fs::read_to_string(taken).unwrap(), "có sẵn");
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
    // Trên macOS dấu hỏi được phép có trong tên file.
    if cfg!(windows) {
        let mut invalid = Preset::new("x", OutputType::Jpg);
        invalid.template = "(p)(f)?".into();
        assert!(matches!(error(invalid, &image), JobError::InvalidOutputPath(_)));
    }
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

/// Các định dạng âm thanh, video thêm ở bản 0.7, với nguồn dễ gây lỗi: 5.1 kênh và có ảnh bìa.
#[test]
fn new_sound_and_video_formats() {
    let folder = tempfile::tempdir().unwrap();
    let ffmpeg = ffmpeg::locate().expect("cần ffmpeg.exe trong PATH");
    let run = |arguments: &str, output: &Path| {
        let status = Command::new(&ffmpeg).args(["-v", "error", "-y"]).args(arguments.split(' ')).arg(output).status().unwrap();
        assert!(status.success(), "{arguments}");
    };
    let film = folder.path().join("phim.mkv");
    run("-f lavfi -i testsrc2=s=160x120:d=1 -f lavfi -i sine=d=1 -af aformat=channel_layouts=5.1(side) -c:v libx264 -c:a ac3", &film);
    let cover = picture(&folder.path().join("bìa.png"), [200, 30, 30]);
    let song = folder.path().join("nhạc.mp3");
    let status = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=d=1", "-i"])
        .arg(&cover)
        .args(["-map", "0", "-map", "1", "-c:v", "mjpeg", "-disposition:v", "attached_pic"])
        .arg(&song)
        .status()
        .unwrap();
    assert!(status.success());

    let streams = |file: &Path| {
        let output = Command::new(&ffmpeg).args(["-hide_banner", "-i"]).arg(file).output().unwrap();
        String::from_utf8_lossy(&output.stderr).lines().filter(|l| l.trim_start().starts_with("Stream #")).map(str::to_owned).collect::<Vec<_>>()
    };
    for (output, input, sound, picture) in [
        (OutputType::M4a, &film, "aac", None),
        (OutputType::M4a, &song, "aac", Some("attached pic")),
        (OutputType::Opus, &film, "opus", None),
        (OutputType::Opus, &song, "opus", None),
        (OutputType::Mov, &film, "aac", Some("h264")),
    ] {
        let mut preset = Preset::new("x", output);
        preset.template = format!("(p){}-(f)", output.name());
        let status = convert(preset, &[input.clone()])[0].status();
        assert_eq!(status.state, State::Done, "{} {:?}", output.name(), status.error);
        let list = streams(&status.outputs[0]);
        assert!(list.iter().any(|l| l.contains(&format!("Audio: {sound}"))), "{list:?}");
        match picture {
            Some(text) => assert!(list.iter().any(|l| l.contains("Video:") && l.contains(text)), "{list:?}"),
            None => assert!(!list.iter().any(|l| l.contains("Video:")), "{list:?}"),
        }
    }
}

#[test]
fn silent_video_has_no_sound_to_convert() {
    let folder = tempfile::tempdir().unwrap();
    let silent = folder.path().join("câm.mp4");
    let made = Command::new(ffmpeg::locate().unwrap()).args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=64x64:d=1"]).arg(&silent).status().unwrap();
    assert!(made.success());
    for output in [OutputType::Mp3, OutputType::M4a, OutputType::Opus, OutputType::Wav] {
        let jobs = convert(Preset::new("x", output), &[silent.clone()]);
        assert_eq!(jobs[0].status().error, Some(JobError::NoSound), "{}", output.name());
    }
    assert_eq!(names(folder.path()), ["câm.mp4"]);
}

#[test]
fn results_go_to_the_chosen_folder() {
    let folder = tempfile::tempdir().unwrap();
    // Tên thư mục có "(f)" không được coi là mẫu tên file.
    let chosen = folder.path().join("ra (f)");
    std::fs::create_dir(folder.path().join("khác")).unwrap();
    let files = [picture(&folder.path().join("a.png"), [1, 2, 3]), picture(&folder.path().join("khác/a.png"), [4, 5, 6])];
    let mut preset = Preset::new("x", OutputType::Jpg);
    preset.template = "(p)con\\(f)-nhỏ".into();
    let options = EngineOptions { max_simultaneous: 0, hardware_acceleration: HardwareAcceleration::Off, archive_folder: "x".into() };
    let preset = Arc::new(preset);
    let jobs: Vec<_> = files.iter().map(|f| Job::into_folder(f.clone(), Arc::clone(&preset), Some(chosen.clone()))).collect();
    Engine::new(options, || {}).run(&jobs);
    assert_eq!(names(&chosen), ["a-nhỏ (2).jpg", "a-nhỏ.jpg"]);
    assert_eq!(names(folder.path()), ["a.png", "khác", "ra (f)"]);
}

#[cfg(windows)]
#[test]
fn a_locked_file_is_named_as_such() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = tempfile::tempdir().unwrap();
    let file = picture(&folder.path().join("a.png"), [1, 2, 3]);
    let _held = std::fs::File::options().read(true).write(true).share_mode(0).open(&file).unwrap();
    assert_eq!(convert(Preset::new("x", OutputType::Jpg), &[file])[0].status().error, Some(JobError::InputInUse));
}

/// Máy có card NVIDIA thì chạy bằng card, không có thì tự làm lại bằng CPU; kết quả đều phải ra.
#[test]
fn missing_graphics_card_falls_back_to_the_processor() {
    let folder = tempfile::tempdir().unwrap();
    let video = folder.path().join("a.mkv");
    // FFV1 không card nào giải mã được.
    let made = Command::new(ffmpeg::locate().unwrap()).args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=320x240:d=1", "-c:v", "ffv1"]).arg(&video).status().unwrap();
    assert!(made.success());
    for hardware_acceleration in [HardwareAcceleration::Cuda, HardwareAcceleration::Amf] {
        let options = EngineOptions { max_simultaneous: 0, hardware_acceleration, archive_folder: "x".into() };
        let job = Job::new(video.clone(), Arc::new(Preset::new("x", OutputType::Mp4)));
        Engine::new(options, || {}).run(&[Arc::clone(&job)]);
        assert_eq!(job.status().state, State::Done, "{:?}", job.status().error);
    }
}

#[test]
fn a_book_keeps_its_text_through_every_format() {
    let folder = tempfile::tempdir().unwrap();
    let mut file = folder.path().join("Dế Mèn.txt");
    let story = "Chương 1\n\nTôi sống độc lập từ thuở bé. Ấy là tục lệ lâu đời trong họ nhà dế chúng tôi.\n\nChương 2\n\n“Anh đi đâu đấy?” – “Tôi đi chơi xa, đi cho biết đó biết đây.”\n";
    std::fs::write(&file, story).unwrap();
    use OutputType::*;
    for output in [Epub, Azw3, Mobi, Fb2, Html, Docx, Pdf, Epub, Txt] {
        let jobs = convert(Preset::new("x", output), &[file.clone()]);
        let status = jobs[0].status();
        if status.error == Some(JobError::BrowserNotFound) {
            continue;
        }
        assert_eq!(status.state, State::Done, "{output:?}: {:?}", status.error);
        file = status.outputs[0].clone();
        assert_eq!(file.extension().unwrap(), output.extension());
    }
    let text = std::fs::read_to_string(&file).unwrap();
    let words = |text: &str| text.trim_start_matches('\u{feff}').split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    assert!(words(&text).join(" ").ends_with(&words(story).join(" ")), "{text}");
}

#[test]
fn books_that_cannot_be_read_say_why() {
    let folder = tempfile::tempdir().unwrap();
    let error = |name: &str, data: &[u8], output| {
        let file = folder.path().join(name);
        std::fs::write(&file, data).unwrap();
        convert(Preset::new("x", output), &[file])[0].status().error.unwrap()
    };
    assert!(matches!(error("a.epub", b"not a book", OutputType::Mobi), JobError::BookDamaged(_)));
    assert_eq!(error("a.azw", b"\xeaDRMION\xee....", OutputType::Epub), JobError::BookNotSupported("KFX".into()));
    assert_eq!(error("b.epub", b"x", OutputType::Jpg), JobError::IncompatibleInput);
    // Ảnh quét không có chữ.
    let scan = folder.path().join("scan.pdf");
    let input = picture(&folder.path().join("p.png"), [200, 200, 200]);
    let status = convert(Preset::new("x", OutputType::Pdf), &[input])[0].status();
    std::fs::rename(&status.outputs[0], &scan).unwrap();
    assert_eq!(convert(Preset::new("x", OutputType::Epub), &[scan])[0].status().error, Some(JobError::NoText));
    assert_eq!(names(folder.path()), ["a.azw", "a.epub", "b.epub", "p.png", "scan.pdf"]);
}
