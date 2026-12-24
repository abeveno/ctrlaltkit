//! Quay thử không giao diện: `record <thư mục> <giây> <fps> <0|1 phần cứng> [audio]`. Thiết lập và video nằm gọn trong thư mục đó.
use std::time::{Duration, Instant};

use fc_capture::config::{Config, RecordArea};
use fc_capture::record::{Session, audio, frames, pick_encoder};
use fc_capture::screen::{self, Rect};

fn main() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args().collect();
    let folder = std::path::PathBuf::from(&arguments[1]);
    fc_model::settings::set_program_folder(&folder);
    screen::enable_dpi_awareness();
    let area = screen::monitor_at(screen::cursor_position()).rect;

    let mut config = Config::default();
    let recorder = &mut config.recorder;
    recorder.folder = folder.join("video").to_string_lossy().into_owned();
    recorder.fps = arguments[3].parse()?;
    recorder.hardware = arguments[4] == "1";
    recorder.microphone = true;
    recorder.highlight_cursor = true;
    recorder.click_sound = true;
    let only_sound = arguments.get(5).is_some_and(|a| a == "audio");
    if only_sound {
        recorder.area = RecordArea::AudioOnly;
    }
    println!("microphones: {}", audio::microphones().len());
    println!("encoder: {}", pick_encoder(&fc_engine::ffmpeg::locate().unwrap(), recorder.hardware));

    for (name, mut grabber) in [("open", frames::Grabber::open(area)?), ("gdi", frames::Grabber::Gdi { bitmap: screen::Bitmap::new(area.width(), area.height())? })] {
        let kind = if matches!(grabber, frames::Grabber::Gpu(_)) { "gpu" } else { "gdi" };
        let mut frame = vec![0; (area.width() * area.height() * 4) as usize];
        let start = Instant::now();
        for _ in 0..30 {
            grabber.read(area, &mut frame)?;
        }
        let bright = frame.iter().filter(|v| **v > 0).count() * 100 / frame.len();
        println!("{name} {kind}: {:.2} ms/frame, {bright}% non-zero", start.elapsed().as_secs_f64() * 1000.0 / 30.0);
    }

    let session = Session::start(&config, (!only_sound).then_some(area), "thử nghiệm")?;
    let total: f64 = arguments[2].parse()?;
    std::thread::sleep(Duration::from_secs_f64(total / 2.0));
    session.zoom.store(true, std::sync::atomic::Ordering::Relaxed);
    session.clock.set_paused(true);
    std::thread::sleep(Duration::from_secs(1));
    session.clock.set_paused(false);
    std::thread::sleep(Duration::from_secs_f64(total / 2.0));
    println!("position {:.2}", session.clock.position());
    let start = Instant::now();
    let (path, warnings) = session.finish(true)?;
    println!("saved in {:.2}s: {} {warnings:?}", start.elapsed().as_secs_f64(), path.display());
    let _ = Rect::default();
    Ok(())
}
