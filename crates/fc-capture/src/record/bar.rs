//! Chọn vùng, đếm ngược, thanh điều khiển và khung viền trong lúc quay.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, bail};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, MSG, PostMessageW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetTimer, SetWindowPos, WM_CLOSE, WM_HOTKEY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_TIMER,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR};

use super::Session;
use crate::annotate::render_svg;
use crate::capture::{self, Notice};
use crate::config::{Config, Hotkey, RecordArea};
use crate::overlay::{self, Pick, Snapshot};
use crate::screen::{self, Rect};
use crate::tools::{drag_window, position, text_width, toast};
use crate::window::{Window, layered, mouse_point, paint_layered, quit, run_loop};
use crate::{icons, tr};

const TITLE: &str = "FileConverterRecorderBar";

/// Dừng và lưu lần quay ở tiến trình khác. `false` nếu không có.
pub fn stop_running() -> bool {
    unsafe {
        FindWindowW(PCWSTR::null(), &HSTRING::from(TITLE)).is_ok_and(|window| PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok())
    }
}

/// Thông điệp đòi dừng gửi tới thanh điều khiển.
fn stops(bar: HWND, message: &MSG) -> bool {
    message.hwnd == bar && (message.message == WM_CLOSE || message.message == WM_HOTKEY && message.wParam.0 == STOP)
}

/// Mã phím tắt dừng; hai phím sau nó là tạm dừng và phóng to.
const STOP: usize = 1;
const HEIGHT: f32 = 40.0;
const CELL: f32 = 34.0;
/// Phần đầu thanh: tay cầm, chấm đỏ, thời gian và mức âm.
const HEAD: f32 = 128.0;

/// Người dùng chọn vùng; `None` là huỷ. Kết quả bên trong là `None` khi chỉ ghi âm.
#[allow(clippy::type_complexity)]
fn choose_area(config: &Config) -> Result<Option<(Option<Rect>, String)>> {
    let recorder = &config.recorder;
    let pick = match recorder.area {
        RecordArea::AudioOnly => return Ok(Some((None, String::new()))),
        RecordArea::FullScreen => return Ok(Some((Some(screen::monitor_at(screen::cursor_position()).rect), String::new()))),
        RecordArea::FollowMouse => {
            let mouse = screen::cursor_position();
            let bounds = screen::monitor_at(mouse).rect;
            let (width, height) = ((recorder.width as i32).min(bounds.width()), (recorder.height as i32).min(bounds.height()));
            let area = Rect::new(mouse.x - width / 2, mouse.y - height / 2, width, height).keep_inside(&bounds);
            return Ok(Some((Some(area), String::new())));
        }
        RecordArea::Region => Pick::Region,
        RecordArea::Window => Pick::Object,
        RecordArea::Fixed => Pick::Fixed { width: recorder.width as i32, height: recorder.height as i32 },
    };
    let snapshot = Rc::new(Snapshot::take(false)?);
    let Some(selection) = overlay::pick(&snapshot, pick, config.magnifier)? else { return Ok(None) };
    let area = selection.rect.intersect(&screen::virtual_screen());
    Ok(Some((Some(area), selection.title)))
}

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Pause,
    Zoom,
    Stop,
    Discard,
}

const BUTTONS: [Button; 4] = [Button::Pause, Button::Zoom, Button::Stop, Button::Discard];

#[derive(Clone, Copy, PartialEq)]
enum End {
    Save,
    Discard,
}

struct Bar {
    window: HWND,
    scale: f32,
    at: POINT,
    /// Giờ bắt đầu đã hẹn; `None` là đang quay.
    waiting: Option<SystemTime>,
    session: Option<Session>,
    config: Config,
    area: Option<Rect>,
    title: String,
    hover: Option<usize>,
    pressed: Option<usize>,
    tooltip: Option<Notice>,
    hover_since: Instant,
    levels: [f32; 2],
    border: Option<Border>,
    end: Option<End>,
    /// Lúc bấm nút bỏ lần đầu; phải bấm thêm lần nữa mới bỏ thật.
    asked: Option<Instant>,
    error: Option<anyhow::Error>,
}

/// Khung đỏ quanh vùng quay, bấm xuyên qua được và không lọt vào video.
struct Border {
    window: Window,
    area: Rect,
}

const EDGE: i32 = 3;

impl Border {
    fn new(area: Rect) -> Option<Border> {
        let monitor = screen::monitor_at(POINT { x: area.left, y: area.top }).rect;
        if area == monitor {
            return None;
        }
        let extended = layered() | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        let window = Window::new("", extended, WS_POPUP, Rect::new(0, 0, 1, 1), |_, _, _, _| None).ok()?;
        window.hide_from_capture();
        let (w, h) = (area.width() + EDGE * 2, area.height() + EDGE * 2);
        let half = EDGE as f32 / 2.0;
        let body = format!(
            "<rect x=\"{half}\" y=\"{half}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#e5484d\" stroke-width=\"{EDGE}\"/>",
            w - EDGE, h - EDGE
        );
        paint_layered(window.0, POINT { x: area.left - EDGE, y: area.top - EDGE }, &render_svg(w as u32, h as u32, 1.0, &body)?, 220).ok()?;
        window.show(true);
        Some(Border { window, area })
    }

    fn move_to(&mut self, area: Rect) {
        if area != self.area {
            self.area = area;
            unsafe {
                let _ = SetWindowPos(self.window.0, None, area.left - EDGE, area.top - EDGE, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
}

fn clock_text(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

impl Bar {
    fn size(&self) -> (f32, f32) {
        (HEAD + BUTTONS.len() as f32 * CELL + 4.0, HEIGHT)
    }

    fn paint(&mut self) {
        let (w, h) = self.size();
        let paused = self.session.as_ref().is_some_and(|s| s.clock.is_paused());
        let seconds = match (&self.session, self.waiting) {
            (Some(session), _) => session.clock.position(),
            (None, Some(start)) => start.duration_since(SystemTime::now()).map_or(0.0, |d| d.as_secs_f64() + 1.0),
            _ => 0.0,
        };
        let mut body = format!("<rect x=\"0.5\" y=\"0.5\" width=\"{}\" height=\"{}\" rx=\"8\" fill=\"#262a31\" stroke=\"#4a505b\"/>", w - 1.0, h - 1.0);
        let dot = if self.session.is_none() { "#e0a100" } else if paused { "#8a919e" } else { "#e5484d" };
        body += &format!("<circle cx=\"16\" cy=\"20\" r=\"5\" fill=\"{dot}\"/>");
        body += &format!("<text x=\"28\" y=\"25.5\" font-family=\"Segoe UI\" font-size=\"15\" fill=\"#f2f3f5\">{}</text>", clock_text(seconds));
        for (index, level) in self.levels.iter().enumerate() {
            let x = 98.0 + index as f32 * 10.0;
            body += &format!("<rect x=\"{x}\" y=\"9\" width=\"6\" height=\"22\" rx=\"2\" fill=\"#3c434f\"/>");
            let height = 22.0 * level.clamp(0.0, 1.0);
            body += &format!("<rect x=\"{x}\" y=\"{}\" width=\"6\" height=\"{height}\" rx=\"2\" fill=\"#46b36b\"/>", 31.0 - height);
        }
        let zoomed = self.session.as_ref().is_some_and(|s| s.zoom.load(Ordering::Relaxed));
        for (index, button) in BUTTONS.iter().enumerate() {
            let x = HEAD + index as f32 * CELL;
            if self.asked.is_some() && *button == Button::Discard {
                body += &format!("<rect x=\"{}\" y=\"4\" width=\"{}\" height=\"32\" rx=\"5\" fill=\"#e5484d\"/>", x + 1.0, CELL - 2.0);
            } else if self.hover == Some(index) || (*button == Button::Zoom && zoomed) {
                body += &format!("<rect x=\"{}\" y=\"4\" width=\"{}\" height=\"32\" rx=\"5\" fill=\"#3c434f\"/>", x + 1.0, CELL - 2.0);
            }
            let icon = match button {
                Button::Pause if paused || self.session.is_none() => icons::PLAY,
                Button::Pause => icons::PAUSE,
                Button::Zoom => icons::mode(crate::config::Mode::Magnifier),
                Button::Stop => icons::STOP,
                Button::Discard => icons::CLOSE,
            };
            body += &icons::place(icon, x + 7.0, 10.0, 20.0, "#e8eaee");
        }
        if let Some(pixmap) = render_svg((w * self.scale) as u32, (h * self.scale) as u32, self.scale, &body) {
            let _ = paint_layered(self.window, self.at, &pixmap, 255);
        }
    }

    fn button_at(&self, p: POINT) -> Option<usize> {
        let x = p.x as f32 / self.scale - HEAD;
        (x >= 0.0 && ((x / CELL) as usize) < BUTTONS.len()).then_some((x / CELL) as usize)
    }

    fn begin(&mut self) {
        self.waiting = None;
        // Trong lúc đếm, bấm phím dừng hay phím quay lần nữa là thôi không quay.
        let window = self.window;
        if !capture::countdown_until(self.config.recorder.countdown, &mut |m| stops(window, m)) {
            return self.finish(End::Discard);
        }
        // Chờ nhãn đếm ngược biến khỏi màn hình.
        screen::wait_for_composition();
        match Session::start(&self.config, self.area, &self.title) {
            Ok(session) => {
                if self.border.is_none() {
                    self.border = self.area.and_then(Border::new);
                }
                self.session = Some(session);
            }
            Err(error) => {
                self.error = Some(error);
                self.finish(End::Discard);
            }
        }
    }

    fn finish(&mut self, end: End) {
        self.end = Some(end);
        self.tooltip = None;
        quit();
    }

    fn press(&mut self, button: Button) {
        match button {
            Button::Pause => match &self.session {
                Some(session) => session.clock.set_paused(!session.clock.is_paused()),
                None => self.begin(),
            },
            Button::Zoom => {
                if let Some(session) = &self.session {
                    session.zoom.fetch_xor(true, Ordering::Relaxed);
                }
            }
            Button::Stop if self.session.is_some() => self.finish(End::Save),
            Button::Stop => self.finish(End::Discard),
            // Nút này nằm ngay cạnh nút dừng, bấm nhầm là mất cả bản quay.
            Button::Discard if self.session.is_none() || self.asked.is_some() => self.finish(End::Discard),
            Button::Discard => {
                self.asked = Some(Instant::now());
                if let Some(index) = BUTTONS.iter().position(|b| *b == Button::Discard) {
                    self.show_tooltip(index, self.rect());
                }
            }
        }
    }

    fn tick(&mut self) {
        if self.end.is_some() {
            return;
        }
        if self.waiting.is_some_and(|start| SystemTime::now() >= start) {
            self.begin();
        }
        if let Some(session) = &self.session {
            let recorder = &self.config.recorder;
            for (level, source) in self.levels.iter_mut().zip([&session.speaker_level, &session.microphone_level]) {
                // Thang căn bậc hai cho dễ thấy tiếng nhỏ.
                let now = (source.swap(0, Ordering::Relaxed) as f32 / 32768.0).sqrt();
                *level = now.max(*level * 0.75);
            }
            if let Some(border) = &mut self.border {
                border.move_to(*session.area.lock().unwrap_or_else(|e| e.into_inner()));
            }
            let timed_out = recorder.stop_after > 0 && session.clock.position() >= recorder.stop_after as f64;
            if timed_out || session.failed() {
                self.finish(End::Save);
            }
        }
        if self.asked.is_some_and(|at| at.elapsed() > Duration::from_secs(3)) {
            self.asked = None;
            self.tooltip = None;
        }
        let rect = self.rect();
        if self.hover.is_some() && !rect.contains(screen::cursor_position()) {
            self.hover = None;
            self.tooltip = None;
        }
        if let (Some(index), None) = (self.hover, &self.tooltip) {
            if self.hover_since.elapsed() > Duration::from_millis(450) {
                self.show_tooltip(index, rect);
            }
        }
        self.paint();
    }

    fn rect(&self) -> Rect {
        let (w, h) = self.size();
        Rect::new(self.at.x, self.at.y, (w * self.scale) as i32, (h * self.scale) as i32)
    }

    fn show_tooltip(&mut self, index: usize, rect: Rect) {
        let recorder = &self.config.recorder;
        let text = match BUTTONS[index] {
            Button::Pause if self.session.is_none() => tr("Start now", "Bắt đầu ngay").to_owned(),
            Button::Pause => format!("{} ({})", tr("Pause or resume", "Tạm dừng hoặc tiếp tục"), recorder.pause_key.text()),
            Button::Zoom => format!("{} ({})", tr("Zoom in on the pointer", "Phóng to quanh con trỏ"), recorder.zoom_key.text()),
            Button::Stop => format!("{} ({})", tr("Stop and save", "Dừng và lưu"), recorder.stop_key.text()),
            Button::Discard if self.asked.is_some() => tr("Click again to discard the recording", "Bấm lần nữa để bỏ bản quay").to_owned(),
            Button::Discard => tr("Stop without saving", "Dừng và bỏ bản quay").to_owned(),
        };
        let x = rect.left + ((HEAD + (index as f32 + 0.5) * CELL) * self.scale) as i32;
        let work = screen::monitor_at(POINT { x: rect.left, y: rect.top }).work;
        let y = if rect.bottom + 50 > work.bottom { rect.top - 42 } else { rect.bottom + 6 };
        self.tooltip = Notice::new(POINT { x: x.min(work.right - (text_width(&text, 15.0) * self.scale) as i32 / 2 - 20), y }).ok();
        if let Some(tooltip) = &self.tooltip {
            tooltip.show(&text);
        }
    }

    fn message(&mut self, message: u32, wide: WPARAM, long: LPARAM) -> Option<LRESULT> {
        match message {
            WM_TIMER => self.tick(),
            WM_MOUSEMOVE => {
                let hover = self.button_at(mouse_point(long));
                if hover != self.hover {
                    self.hover = hover;
                    self.hover_since = Instant::now();
                    self.tooltip = None;
                }
            }
            WM_LBUTTONDOWN => {
                self.pressed = self.button_at(mouse_point(long));
                if self.pressed.is_none() {
                    drag_window(self.window);
                    let place = position(self.window);
                    self.at = POINT { x: place.left, y: place.top };
                }
            }
            WM_LBUTTONUP => {
                let released = self.button_at(mouse_point(long));
                if let Some(index) = self.pressed.take().filter(|p| released == Some(*p)) {
                    self.press(BUTTONS[index]);
                    self.paint();
                }
            }
            WM_HOTKEY => match wide.0 {
                STOP => self.press(Button::Stop),
                2 => self.press(Button::Pause),
                _ => self.press(Button::Zoom),
            },
            // Đóng từ bên ngoài (đăng xuất, gỡ cài đặt) thì vẫn giữ bản quay.
            WM_CLOSE => self.finish(if self.session.is_some() { End::Save } else { End::Discard }),
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

/// Vị trí thanh điều khiển: ngay dưới vùng quay nếu có chỗ, nếu không thì ở góc dưới phải màn hình.
fn bar_position(area: Option<Rect>, width: i32, height: i32) -> POINT {
    let anchor = area.map_or_else(screen::cursor_position, |a| POINT { x: a.left + a.width() / 2, y: a.top + a.height() / 2 });
    let work = screen::monitor_at(anchor).work;
    if let Some(area) = area {
        let x = (anchor.x - width / 2).clamp(work.left, (work.right - width).max(work.left));
        if area.bottom + 10 + height < work.bottom {
            return POINT { x, y: area.bottom + 8 };
        }
        if area.top - 10 - height > work.top {
            return POINT { x, y: area.top - height - 8 };
        }
    }
    POINT { x: work.right - width - 16, y: work.bottom - height - 16 }
}

/// Quay một lần từ đầu tới cuối. Trả `None` nếu người dùng huỷ.
pub fn run(config: Config, start_at: Option<SystemTime>) -> Result<Option<PathBuf>> {
    if super::is_recording() {
        bail!(tr("Another recording is in progress.", "Đang có một lần quay khác."));
    }
    let recorder = config.recorder.clone();
    if recorder.area == RecordArea::AudioOnly && !recorder.speakers && !recorder.microphone {
        bail!(tr("Choose at least one sound source.", "Hãy chọn ít nhất một nguồn âm thanh."));
    }
    // Dò bộ nén trong lúc người dùng chọn vùng và đếm ngược.
    let hardware = recorder.hardware;
    std::thread::spawn(move || fc_engine::ffmpeg::locate().map(|f| super::pick_encoder(&f, hardware)));
    let Some((area, title)) = choose_area(&config)? else { return Ok(None) };
    Config::update(|c| c.recorder.last_area = area);

    let shared: Rc<RefCell<Option<Bar>>> = Rc::default();
    let handler = Rc::clone(&shared);
    let extended = layered() | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let window = Window::new(TITLE, extended, WS_POPUP, Rect::new(0, 0, 1, 1), move |_, message, wide, long| {
        handler.borrow_mut().as_mut()?.message(message, wide, long)
    })?;
    window.hold();
    let hidden = window.hide_from_capture();
    let mut busy_keys = Vec::new();
    for (id, Hotkey { modifiers, key }) in [(1, recorder.stop_key), (2, recorder.pause_key), (3, recorder.zoom_key)] {
        if unsafe { RegisterHotKey(Some(window.0), id, HOT_KEY_MODIFIERS(modifiers) | MOD_NOREPEAT, key) }.is_err() {
            busy_keys.push(Hotkey { modifiers, key }.text());
        }
    }

    let anchor = area.map_or_else(screen::cursor_position, |a| POINT { x: a.left, y: a.top });
    let mut bar = Bar {
        window: window.0,
        scale: screen::monitor_at(anchor).scale,
        at: POINT::default(),
        waiting: start_at,
        session: None,
        config,
        area,
        title,
        hover: None,
        pressed: None,
        tooltip: None,
        hover_since: Instant::now(),
        levels: [0.0; 2],
        border: None,
        end: None,
        asked: None,
        error: None,
    };
    let (w, h) = bar.size();
    bar.at = bar_position(area, (w * bar.scale) as i32, (h * bar.scale) as i32);
    if start_at.is_none() {
        bar.begin();
    }
    bar.paint();
    if hidden || bar.border.is_some() || start_at.is_some() {
        window.show(true);
    }
    unsafe { SetTimer(Some(window.0), 1, 50, None) };
    *shared.borrow_mut() = Some(bar);
    window.ready();
    if !busy_keys.is_empty() {
        std::thread::spawn(move || {
            let text = tr("These shortcuts are used by another program:", "Các phím tắt này đang bị chương trình khác giữ:");
            toast(&format!("{text} {}", busy_keys.join(", ")), 5000);
        });
    }
    run_loop();
    for id in 1..=3 {
        unsafe {
            let _ = UnregisterHotKey(Some(window.0), id);
        }
    }
    window.show(false);
    let Some(mut bar) = shared.borrow_mut().take() else { return Ok(None) };
    bar.border = None;
    if let Some(error) = bar.error.take() {
        return Err(error);
    }
    let Some(session) = bar.session.take() else { return Ok(None) };
    if bar.end != Some(End::Save) {
        session.cancel();
        return Ok(None);
    }
    let work = screen::monitor_at(anchor).work;
    let notice = Notice::new(POINT { x: (work.left + work.right) / 2, y: work.bottom - 90 })?;
    notice.show(tr("Saving the recording...", "Đang lưu bản quay..."));
    let (path, warnings) = session.finish(recorder.click_sound)?;
    drop(notice);
    if !warnings.is_empty() {
        toast(&warnings.join("\n"), 5000);
    }
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_works_before_the_bar_does() {
        let bar = HWND(8 as _);
        let message = |hwnd, message, wide| MSG { hwnd, message, wParam: WPARAM(wide), ..Default::default() };
        assert!(stops(bar, &message(bar, WM_CLOSE, 0)) && stops(bar, &message(bar, WM_HOTKEY, STOP)));
        // Tạm dừng, phóng to, và thông điệp của cửa sổ khác thì không.
        assert!(!stops(bar, &message(bar, WM_HOTKEY, STOP + 1)) && !stops(bar, &message(bar, WM_TIMER, 1)) && !stops(bar, &message(HWND::default(), WM_CLOSE, 0)));
    }
}
