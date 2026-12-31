//! Phát một quãng ngắn của file tiếng hay video, để nghe từng câu.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eframe::egui;
use fc_cut::run as ffmpeg;

use crate::ui::video::speaker::Speaker;

/// Bỏ đi là dừng phát.
pub struct Clip {
    playing: Arc<AtomicBool>,
}

impl Clip {
    /// Phát từ `start`, dài `length` giây, nhanh gấp `speed` lần.
    pub fn play(context: &egui::Context, file: &Path, start: f64, length: f64, speed: f64) -> Clip {
        let playing = Arc::new(AtomicBool::new(true));
        let (shared, context, file) = (Arc::clone(&playing), context.clone(), file.to_owned());
        std::thread::spawn(move || {
            play(&file, start, length, speed, &shared);
            shared.store(false, Ordering::Relaxed);
            context.request_repaint();
        });
        Clip { playing }
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        self.playing.store(false, Ordering::Relaxed);
    }
}

fn play(file: &PathBuf, start: f64, length: f64, speed: f64, playing: &AtomicBool) {
    let Ok(program) = ffmpeg::ffmpeg() else { return };
    let mut command = ffmpeg::command(&program);
    command.args(["-loglevel", "error", "-ss", &format!("{start:.3}"), "-t", &format!("{length:.3}"), "-i"]).arg(file);
    command.args(["-map", "0:a:0", "-af", &format!("atempo={:.3}", speed.clamp(0.5, 2.0)), "-ac", "2", "-ar", "48000", "-f", "s16le"]);
    let mut sound = Vec::new();
    let read = ffmpeg::pipe(&mut command, 1 << 16, |block| {
        sound.extend_from_slice(block);
        playing.load(Ordering::Relaxed)
    });
    let Some(mut speaker) = Speaker::open().filter(|_| read.is_ok()) else { return };
    let mut rest = &sound[..];
    while playing.load(Ordering::Relaxed) && !(rest.is_empty() && speaker.is_silent()) {
        if !rest.is_empty() && speaker.has_room() {
            speaker.play(|block| {
                let count = block.len().min(rest.len());
                block[..count].copy_from_slice(&rest[..count]);
                rest = &rest[count..];
                count
            });
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
