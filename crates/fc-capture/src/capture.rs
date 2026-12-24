//! Thực hiện một lần chụp theo chế độ đã chọn.

use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use image::RgbaImage;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetForegroundWindow, MSG, PM_REMOVE, PeekMessageW, TranslateMessage, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::annotate::{self, Kind, Object, Style};
use crate::config::{Config, Mode};
use crate::overlay::{self, Pick, Selection, Snapshot};
use crate::screen::{self, Rect};
use crate::window::{Window, layered, paint_layered};
use crate::{scroll, tr};

pub struct Captured {
    pub image: RgbaImage,
    pub title: String,
    pub mode: Mode,
    /// Vùng để lặp lại lần sau.
    pub region: Option<Rect>,
    pub warning: Option<&'static str>,
}

/// Nhãn nhỏ nổi trên màn hình, không lọt vào ảnh chụp.
pub struct Notice {
    window: Window,
    anchor: POINT,
    scale: f32,
}

impl Notice {
    /// `anchor` là điểm giữa cạnh trên của nhãn.
    pub fn new(anchor: POINT) -> Result<Notice> {
        let extended = layered() | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        let window = Window::new("", extended, WS_POPUP, Rect::new(anchor.x, anchor.y, 1, 1), |_, _, _, _| None)?;
        window.hide_from_capture();
        Ok(Notice { window, anchor, scale: screen::monitor_at(anchor).scale })
    }

    pub fn show(&self, text: &str) {
        let style = Style { size: 15.0, ..Style::default() };
        let (width, height) = annotate::measure(text, &style);
        let (width, height) = (width + 28.0, height + 14.0);
        let mut label = Object::new(Kind::Text, [14.0, 6.0], Style { color: [255; 4], ..style });
        label.text = text.to_owned();
        let body = format!("<rect width=\"{width}\" height=\"{height}\" rx=\"8\" fill=\"#202020\" fill-opacity=\"0.92\"/>{}", annotate::object_svg(&label));
        let (w, h) = ((width * self.scale).ceil() as u32, (height * self.scale).ceil() as u32);
        if let Some(pixmap) = annotate::render_svg(w, h, self.scale, &body) {
            let position = POINT { x: self.anchor.x - w as i32 / 2, y: self.anchor.y };
            let _ = paint_layered(self.window.0, position, &pixmap, 255);
            self.window.show(true);
        }
        pump();
    }
}

/// Xử lý các thông điệp đang chờ của luồng.
pub fn pump() {
    unsafe {
        let mut message = MSG::default();
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

pub fn escape_pressed() -> bool {
    unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 }
}

/// Đếm ngược; trả `false` nếu người dùng bấm Esc.
pub fn countdown(seconds: u32) -> bool {
    if seconds == 0 {
        return true;
    }
    let work = screen::monitor_at(screen::cursor_position()).work;
    let notice = Notice::new(POINT { x: (work.left + work.right) / 2, y: work.bottom - 90 }).ok();
    let end = Instant::now() + Duration::from_secs(seconds as u64);
    let mut shown = 0;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let number = left.as_secs() + 1;
        if number != shown {
            shown = number;
            if let Some(notice) = &notice {
                notice.show(&format!("{number}   {}", tr("Esc: cancel", "Esc: huỷ")));
            }
        }
        pump();
        if escape_pressed() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    true
}

/// Cửa sổ đang dùng, bỏ qua màn hình nền và thanh tác vụ.
pub fn foreground_window() -> Option<HWND> {
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() || matches!(screen::class_name(window).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd") {
        return None;
    }
    Some(window)
}

fn whole_screen(config: &Config) -> Rect {
    if config.all_screens { screen::virtual_screen() } else { screen::monitor_at(screen::cursor_position()).rect }
}

/// Trả `None` nếu người dùng huỷ. Gọi trên luồng riêng, sau khi đã ẩn thanh công cụ.
pub fn run(mode: Mode, config: &Config) -> Result<Option<Captured>> {
    if mode == Mode::Clipboard {
        let Some(image) = crate::output::clipboard_image() else {
            bail!(tr("There is no picture in the clipboard.", "Trong clipboard không có ảnh."));
        };
        return Ok(Some(Captured { image, title: "Clipboard".into(), mode, region: None, warning: None }));
    }
    if !countdown(config.delay) {
        return Ok(None);
    }
    screen::wait_for_composition();

    let direct = |rect: Rect, title: String| -> Result<Option<Captured>> {
        let rect = rect.intersect(&screen::virtual_screen());
        if rect.is_empty() {
            bail!(tr("The area is outside the screen.", "Vùng chụp nằm ngoài màn hình."));
        }
        let image = screen::grab(rect, config.cursor)?.to_image();
        Ok(Some(Captured { image, title, mode, region: Some(rect), warning: None }))
    };
    let (pick, scrolling) = match mode {
        Mode::FullScreen => return direct(whole_screen(config), String::new()),
        Mode::ActiveWindow => {
            return match foreground_window() {
                Some(window) => direct(screen::window_rect(window), screen::window_title(window)),
                None => direct(whole_screen(config), String::new()),
            };
        }
        Mode::Repeat => {
            let Some((_, rect)) = config.last_region else {
                bail!(tr("Nothing has been captured yet.", "Chưa có lần chụp nào để lặp lại."));
            };
            return direct(rect, String::new());
        }
        Mode::Region | Mode::Text => (Pick::Region, false),
        Mode::Freehand => (Pick::Freehand, false),
        Mode::Object => (Pick::Object, false),
        Mode::Scrolling => (Pick::Object, true),
        Mode::Fixed => (Pick::Fixed { width: config.fixed_width as i32, height: config.fixed_height as i32 }, false),
        other => bail!("{} is not a capture mode", other.key()),
    };

    let snapshot = Rc::new(Snapshot::take(config.cursor)?);
    let Some(selection) = overlay::pick(&snapshot, pick, config.magnifier)? else { return Ok(None) };
    if scrolling {
        return scroll_capture(selection, mode).map(Some);
    }
    let image = snapshot.crop(&selection)?;
    Ok(Some(Captured { image, title: selection.title, mode, region: Some(selection.rect), warning: None }))
}

fn scroll_capture(selection: Selection, mode: Mode) -> Result<Captured> {
    screen::wait_for_composition();
    let monitor = screen::monitor_at(scroll::center(selection.rect));
    // Đặt nhãn ở phía không che vùng đang cuộn, nếu có chỗ.
    let above = selection.rect.top - monitor.work.top > 60;
    let y = if above { monitor.work.top + 12 } else { monitor.work.bottom - 60 };
    let notice = Notice::new(POINT { x: (monitor.work.left + monitor.work.right) / 2, y })?;
    let text = tr("Scrolling... Esc: stop here", "Đang cuộn... Esc: dừng tại đây");
    notice.show(text);
    let outcome = scroll::capture(selection.window, selection.rect, |height| notice.show(&format!("{text}   {height} px")))?;
    let warning = outcome.incomplete.then(|| {
        tr(
            "Part of the page changed while scrolling, so the picture may stop early.",
            "Trang thay đổi trong lúc cuộn nên ảnh có thể bị dừng sớm.",
        )
    });
    Ok(Captured { image: outcome.image, title: selection.title, mode, region: Some(selection.rect), warning })
}

/// Dấu ngày giờ ở góc dưới phải.
pub fn stamp_date(image: &RgbaImage) -> RgbaImage {
    let now = fc_engine::platform::template_context().now;
    let text = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", now.year, now.month, now.day, now.hour, now.minute, now.second);
    let style = Style { size: 16.0, color: [255, 200, 0, 255], outline: true, bold: true, ..Style::default() };
    let mut label = Object::new(Kind::Text, [0.0, 0.0], style);
    label.text = text;
    label.fit_text();
    label.translate(image.width() as f32 - label.b[0] - 10.0, image.height() as f32 - label.b[1] - 6.0);
    annotate::flatten(image, &[label])
}
