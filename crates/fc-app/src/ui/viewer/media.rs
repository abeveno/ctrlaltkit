//! Xem phim, nghe nhạc ngay trong trình xem.

use std::path::Path;
use std::sync::Arc;

use eframe::egui::{self, RichText, Vec2, vec2};
use fc_capture::{icons, tr};
use fc_cut::Media;

use super::canvas::{Canvas, Outcome};
use crate::ui::editor::canvas::Icons;
use crate::ui::video::export::Info;
use crate::ui::video::player::Player;

/// Hình lấy ra lớn nhất chừng này; to hơn thì nhiều máy giải mã không kịp.
const LARGEST: (f64, f64) = (1920.0, 1080.0);

pub fn is_midi(path: &Path) -> bool {
    matches!(fc_model::paths::extension_of(path).as_str(), "mid" | "midi" | "rmi" | "kar")
}

pub fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

pub struct MediaView {
    sound: Sound,
    duration: f64,
    units: Vec2,
    title: Vec<String>,
    time: f64,
    pub repeat: bool,
    speed: f64,
    /// Đã phát xong, để trình chiếu chuyển sang file sau.
    pub ended: bool,
    was_playing: bool,
}

enum Sound {
    Player(Player),
    Midi(midi::Midi),
}

impl MediaView {
    pub fn new(media: Media, context: &egui::Context) -> MediaView {
        let (units, info) = match media.video() {
            Some(video) => {
                let (w, h) = video.display_size();
                let scale = (LARGEST.0 / w as f64).min(LARGEST.1 / h as f64).min(1.0);
                let even = |v: u32| ((v as f64 * scale / 2.0).round() as u32 * 2).max(2);
                (vec2(w as f32, h as f32), Info { duration: media.duration, width: even(w), height: even(h), fps: media.fps(), audio: media.audio().next().is_some() })
            }
            None => (Vec2::ZERO, Info { duration: media.duration, width: 1, height: 1, fps: 30.0, audio: true }),
        };
        let tag = |name: &str| media.tags.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
        let title = ["title", "artist", "album", "date"].iter().filter_map(|n| tag(n)).collect();
        let duration = media.duration;
        MediaView { sound: Sound::Player(Player::new(media, info, context.clone())), duration, units, title, time: 0.0, repeat: false, speed: 1.0, ended: false, was_playing: false }
    }

    pub fn midi(path: &Path) -> anyhow::Result<MediaView> {
        let midi = midi::Midi::open(path)?;
        let duration = midi.duration();
        Ok(MediaView { sound: Sound::Midi(midi), duration, units: Vec2::ZERO, title: Vec::new(), time: 0.0, repeat: false, speed: 1.0, ended: false, was_playing: false })
    }

    /// Cỡ hình gốc; bằng 0 nếu chỉ có tiếng.
    pub fn units(&self) -> Vec2 {
        self.units
    }

    pub fn summary(&self) -> String {
        let length = clock(self.duration);
        if self.units == Vec2::ZERO { length } else { format!("{} × {}  ·  {length}", self.units.x, self.units.y) }
    }

    pub fn is_playing(&self) -> bool {
        match &self.sound {
            Sound::Player(player) => player.is_playing(),
            Sound::Midi(midi) => midi.is_playing(),
        }
    }

    /// Khung hình đang hiện.
    pub fn picture(&self) -> Option<Arc<image::RgbaImage>> {
        match &self.sound {
            Sound::Player(player) if self.units != Vec2::ZERO => player.frame().map(|(_, image)| image),
            _ => None,
        }
    }

    pub fn play(&mut self, volume: f32) {
        if self.time >= self.duration - 0.05 {
            self.time = 0.0;
        }
        self.ended = false;
        self.was_playing = true;
        match &self.sound {
            Sound::Player(player) => player.play(self.time, self.duration, volume, self.speed),
            Sound::Midi(midi) => midi.play(self.time),
        }
    }

    pub fn toggle(&mut self, volume: f32) {
        if self.is_playing() {
            self.stop();
        } else {
            self.play(volume);
        }
    }

    pub fn stop(&mut self) {
        self.was_playing = false;
        match &self.sound {
            Sound::Player(player) => player.stop(),
            Sound::Midi(midi) => midi.stop(),
        }
    }

    pub fn seek(&mut self, time: f64, volume: f32) {
        let playing = self.is_playing();
        self.time = time.clamp(0.0, self.duration);
        if playing {
            self.play(volume);
        } else if let Sound::Player(player) = &self.sound {
            player.seek(self.time);
        }
    }

    pub fn skip(&mut self, by: f64, volume: f32) {
        self.seek(self.time + by, volume);
    }

    fn follow(&mut self, context: &egui::Context, volume: f32) {
        let playing = self.is_playing();
        match &self.sound {
            Sound::Player(player) if playing => self.time = player.frame().map_or(self.time, |(t, _)| t),
            Sound::Midi(midi) if playing => self.time = midi.position(),
            _ => {}
        }
        if self.was_playing && !playing {
            self.was_playing = false;
            self.time = self.duration;
            self.ended = !self.repeat;
            if self.repeat {
                self.play(volume);
            }
        }
        if playing {
            context.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, canvas: &mut Canvas, icons: &mut Icons, volume: &mut f32) -> Outcome {
        self.follow(ui.ctx(), *volume);
        egui::TopBottomPanel::bottom("player").show_inside(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let playing = self.is_playing();
                let (icon, tip) = if playing { (icons::PAUSE, tr("Pause", "Tạm dừng")) } else { (icons::PLAY, tr("Play", "Phát")) };
                if icons.button(ui, icon, false, tip).clicked() {
                    self.toggle(*volume);
                }
                ui.monospace(clock(self.time));
                let right = if matches!(self.sound, Sound::Midi(_)) { 130.0 } else { 390.0 };
                ui.spacing_mut().slider_width = (ui.available_width() - right).max(80.0);
                let mut time = self.time;
                let slider = ui.add(egui::Slider::new(&mut time, 0.0..=self.duration.max(0.01)).show_value(false));
                if slider.changed() {
                    self.seek(time, *volume);
                }
                ui.monospace(clock(self.duration));
                ui.toggle_value(&mut self.repeat, tr("Loop", "Lặp"));
                if matches!(self.sound, Sound::Player(_)) {
                    let before = self.speed;
                    egui::ComboBox::from_id_salt("speed").width(62.0).selected_text(format!("{}×", self.speed)).show_ui(ui, |ui| {
                        for speed in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 4.0] {
                            ui.selectable_value(&mut self.speed, speed, format!("{speed}×"));
                        }
                    });
                    ui.spacing_mut().slider_width = 80.0;
                    let loudness = ui.add(egui::Slider::new(volume, 0.0..=1.0).show_value(false)).on_hover_text(tr("Volume", "Âm lượng"));
                    let changed = loudness.drag_stopped() || loudness.changed() && !loudness.dragged();
                    if (changed || before != self.speed) && self.is_playing() {
                        self.play(*volume);
                    }
                }
            });
            ui.add_space(4.0);
        });
        if let Some(picture) = self.picture() {
            let still = !self.is_playing();
            return canvas.show(ui, &picture, self.units, still);
        }
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 90.0).max(0.0));
            ui.label(RichText::new("♪").size(72.0).color(crate::ui::ACCENT));
            for (index, line) in self.title.iter().enumerate() {
                ui.label(if index == 0 { RichText::new(line).size(22.0).strong() } else { RichText::new(line).size(16.0) });
            }
        });
        Outcome::default()
    }
}

#[cfg(windows)]
mod midi {
    //! Nhạc MIDI phát qua bộ tổng hợp có sẵn của Windows.
    use std::path::Path;

    use anyhow::{Result, bail};
    use fc_capture::tr;
    use windows::Win32::Media::Multimedia::mciSendStringW;
    use windows::core::HSTRING;

    pub struct Midi {
        name: String,
    }

    fn send(command: &str) -> Option<String> {
        let mut answer = [0u16; 128];
        let code = unsafe { mciSendStringW(&HSTRING::from(command), Some(&mut answer), None) };
        let length = answer.iter().position(|c| *c == 0).unwrap_or(0);
        (code == 0).then(|| String::from_utf16_lossy(&answer[..length]))
    }

    impl Midi {
        pub fn open(path: &Path) -> Result<Midi> {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("midi{}", NEXT.fetch_add(1, Ordering::Relaxed));
            if send(&format!("open \"{}\" type sequencer alias {name}", path.display())).is_none() {
                bail!("{}", tr("Cannot open this MIDI file.", "Không mở được file MIDI này."));
            }
            send(&format!("set {name} time format milliseconds"));
            Ok(Midi { name })
        }

        fn number(&self, what: &str) -> f64 {
            send(&format!("status {} {what}", self.name)).and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0) / 1000.0
        }

        pub fn duration(&self) -> f64 {
            self.number("length")
        }

        pub fn position(&self) -> f64 {
            self.number("position")
        }

        pub fn is_playing(&self) -> bool {
            send(&format!("status {} mode", self.name)).is_some_and(|m| m == "playing")
        }

        pub fn play(&self, from: f64) {
            send(&format!("play {} from {}", self.name, (from * 1000.0) as u64));
        }

        pub fn stop(&self) {
            send(&format!("stop {}", self.name));
        }
    }

    impl Drop for Midi {
        fn drop(&mut self) {
            send(&format!("close {}", self.name));
        }
    }
}

#[cfg(not(windows))]
mod midi {
    //! macOS không có sẵn cách phát MIDI gọn như Windows.
    use std::path::Path;

    use anyhow::{Result, bail};
    use fc_capture::tr;

    pub struct Midi;

    impl Midi {
        pub fn open(_: &Path) -> Result<Midi> {
            bail!("{}", tr("MIDI files can only be played on Windows.", "File MIDI chỉ phát được trên Windows."))
        }

        pub fn duration(&self) -> f64 {
            0.0
        }

        pub fn position(&self) -> f64 {
            0.0
        }

        pub fn is_playing(&self) -> bool {
            false
        }

        pub fn play(&self, _: f64) {}

        pub fn stop(&self) {}
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clock_text() {
        assert_eq!([0.0, 61.9, 3725.0].map(super::clock), ["0:00", "1:01", "1:02:05"]);
    }
}
