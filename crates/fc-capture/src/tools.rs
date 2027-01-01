//! Công cụ phụ trên màn hình. Mỗi hàm chạy trọn trong luồng gọi nó, tới khi người dùng đóng công cụ.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use image::RgbaImage;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLORONCOLOR, HALFTONE, SRCCOPY, SetStretchBltMode, StretchBlt};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_ADD, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_N, VK_OEM_MINUS,
    VK_OEM_PLUS, VK_RIGHT, VK_SUBTRACT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, HTCAPTION, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, SendMessageW, SetForegroundWindow, SetTimer,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, GetWindowRect,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{HSTRING, PCSTR, PCWSTR, w};

use crate::annotate::{measure, render_svg, Style};
use crate::capture::Notice;
use crate::config::Config;
use crate::overlay::{self, Pick, Snapshot};
use crate::screen::{self, Bitmap, Rect, ScreenDc};
use crate::window::{Window, layered, mouse_point, paint_layered, paint_layered_bitmap, quit, run_loop};
use crate::{output, tr};
pub use crate::color::{COLOR_FORMATS, format_color};

/// Mở ảnh trong trình chỉnh sửa, kèm tiêu đề.
pub type EditAction = Arc<dyn Fn(&RgbaImage, &str) + Send + Sync>;

/// Menu bật lên; `show` trả về mã của mục được chọn, 0 nếu bỏ qua.
pub struct Menu(HMENU);

impl Default for Menu {
    fn default() -> Self {
        Menu::new()
    }
}

impl Menu {
    pub fn new() -> Menu {
        follow_dark_mode();
        Menu(unsafe { CreatePopupMenu() }.unwrap_or_default())
    }

    pub fn item(&self, id: usize, text: &str, checked: bool) {
        let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
        unsafe {
            let _ = AppendMenuW(self.0, flags, id, &HSTRING::from(text.replace('&', "&&")));
        }
    }

    pub fn label(&self, text: &str) {
        unsafe {
            let _ = AppendMenuW(self.0, MF_STRING | MF_GRAYED, 0, &HSTRING::from(text));
        }
    }

    pub fn separator(&self) {
        unsafe {
            let _ = AppendMenuW(self.0, MF_SEPARATOR, 0, PCWSTR::null());
        }
    }

    pub fn submenu(&self, text: &str, menu: Menu) {
        unsafe {
            let _ = AppendMenuW(self.0, MF_POPUP, menu.0.0 as usize, &HSTRING::from(text));
        }
        // Menu cha sở hữu và sẽ tự huỷ menu con.
        std::mem::forget(menu);
    }

    pub fn show(&self, owner: HWND) -> usize {
        let point = screen::cursor_position();
        unsafe {
            // Không có bước này thì menu không tự đóng khi bấm ra ngoài.
            let _ = SetForegroundWindow(owner);
            TrackPopupMenu(self.0, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, None, owner, None).0 as usize
        }
    }
}

/// Menu của Windows mặc định luôn sáng. Hai hàm không tên này của uxtheme là cách Explorer và nhiều ứng dụng khác dùng để theo
/// chế độ tối; không có thì menu vẫn chạy, chỉ là màu sáng.
fn follow_dark_mode() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(library) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        let (Some(set_mode), Some(flush)) = (GetProcAddress(library, PCSTR(135 as _)), GetProcAddress(library, PCSTR(136 as _))) else { return };
        let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
        let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
        set_mode(1);
        flush();
    });
}

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

/// Để Windows tự xử lý việc kéo cửa sổ đi.
pub fn drag_window(window: HWND) {
    unsafe {
        let _ = ReleaseCapture();
        SendMessageW(window, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
    }
}

pub fn position(window: HWND) -> Rect {
    let mut rect = Default::default();
    unsafe {
        let _ = GetWindowRect(window, &mut rect);
    }
    rect.into()
}

fn control() -> bool {
    unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 }
}

/// Thông báo ngắn ở cuối màn hình.
pub fn toast(text: &str, milliseconds: u64) {
    let work = screen::monitor_at(screen::cursor_position()).work;
    notice_at(POINT { x: (work.left + work.right) / 2, y: work.bottom - 90 }, text, milliseconds);
}

/// Như `toast` nhưng đặt giữa cạnh trên tại `anchor`.
pub fn notice_at(anchor: POINT, text: &str, milliseconds: u64) {
    if let Ok(notice) = Notice::new(anchor) {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(milliseconds);
        notice.show(text);
        while std::time::Instant::now() < end {
            crate::capture::pump();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

// ---------------------------------------------------------------- Ghim ảnh

struct Pin {
    image: Arc<RgbaImage>,
    scaled: Option<(u32, Bitmap)>,
    zoom: f32,
    opacity: u8,
    title: String,
    edit: EditAction,
}

impl Pin {
    fn paint(&mut self, window: HWND, position: POINT) -> Result<()> {
        let key = (self.zoom * 1000.0) as u32;
        if self.scaled.as_ref().is_none_or(|(k, _)| *k != key) {
            let (w, h) = self.image.dimensions();
            let size = |v: u32| ((v as f32 * self.zoom).round() as u32).max(8);
            let mut image = crate::effects::frame(&crate::effects::resize(&self.image, size(w), size(h)), 1, [0x2f, 0x7f, 0xd6, 255], false);
            for p in image.pixels_mut() {
                let a = p[3] as u32;
                (0..3).for_each(|i| p[i] = (p[i] as u32 * a / 255) as u8);
            }
            self.scaled = Some((key, Bitmap::from_image(&image)?));
        }
        let (_, bitmap) = self.scaled.as_ref().expect("vừa tạo");
        paint_layered_bitmap(window, position, bitmap, self.opacity)
    }

    /// Đổi cỡ quanh con trỏ chuột.
    fn resize(&mut self, window: HWND, zoom: f32) {
        let old = position(window);
        let zoom = zoom.clamp(0.1, 8.0);
        let mouse = screen::cursor_position();
        let ratio = zoom / self.zoom;
        self.zoom = zoom;
        let at = POINT {
            x: mouse.x - ((mouse.x - old.left) as f32 * ratio) as i32,
            y: mouse.y - ((mouse.y - old.top) as f32 * ratio) as i32,
        };
        let _ = self.paint(window, at);
    }

    fn menu(&mut self, window: HWND) {
        let menu = Menu::new();
        menu.item(1, tr("Copy", "Chép"), false);
        menu.item(2, tr("Save", "Lưu"), false);
        menu.item(3, tr("Edit", "Chỉnh sửa"), false);
        menu.separator();
        menu.item(4, tr("Actual size", "Cỡ thật"), self.zoom == 1.0);
        let opacity = Menu::new();
        for percent in [100, 80, 60, 40, 20] {
            opacity.item(100 + percent, &format!("{percent}%"), self.opacity as usize == percent * 255 / 100);
        }
        menu.submenu(tr("Opacity", "Độ đậm"), opacity);
        menu.separator();
        menu.item(5, tr("Close", "Đóng"), false);
        let place = position(window);
        match menu.show(window) {
            1 => drop(output::copy_image(&self.image)),
            2 => {
                let (image, title) = (Arc::clone(&self.image), self.title.clone());
                std::thread::spawn(move || match output::save_automatically(&image, &title, &Config::load()) {
                    Ok(path) => toast(&format!("{} {}", tr("Saved:", "Đã lưu:"), path.display()), 2500),
                    Err(error) => toast(&format!("{error:#}"), 4000),
                });
            }
            3 => {
                (self.edit)(&self.image, &self.title);
                quit();
            }
            4 => self.resize(window, 1.0),
            5 => quit(),
            id @ 101..=200 => {
                self.opacity = ((id - 100) * 255 / 100) as u8;
                let _ = self.paint(window, POINT { x: place.left, y: place.top });
            }
            _ => {}
        }
    }
}

static PINS: AtomicUsize = AtomicUsize::new(0);

/// Ghim ảnh ở một luồng mới.
pub fn pin_in_background(image: RgbaImage, title: String, at: Option<POINT>, edit: EditAction) {
    PINS.fetch_add(1, Ordering::SeqCst);
    let at = at.map(|p| (p.x, p.y));
    std::thread::spawn(move || {
        let _ = pin(Arc::new(image), title, at.map(|(x, y)| POINT { x, y }), edit);
        PINS.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Chờ người dùng đóng hết ảnh ghim, cho tiến trình chỉ chụp một lần.
pub fn wait_for_pins() {
    while PINS.load(Ordering::SeqCst) > 0 {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Ghim ảnh lên trên mọi cửa sổ. Kéo để dời, con lăn đổi cỡ, Ctrl+con lăn đổi độ đậm, bấm đúp để đóng.
pub fn pin(image: Arc<RgbaImage>, title: String, at: Option<POINT>, edit: EditAction) -> Result<()> {
    let work = screen::monitor_at(screen::cursor_position()).work;
    let (w, h) = (image.width() as f32, image.height() as f32);
    // Ảnh lớn hơn màn hình thì bắt đầu ở cỡ vừa mắt.
    let zoom = (work.width() as f32 * 0.8 / w).min(work.height() as f32 * 0.8 / h).min(1.0);
    let at = at.unwrap_or(POINT {
        x: work.left + (work.width() - (w * zoom) as i32) / 2,
        y: work.top + (work.height() - (h * zoom) as i32) / 2,
    });
    let state = Rc::new(RefCell::new(Pin { image, scaled: None, zoom, opacity: 255, title, edit }));
    let shared = Rc::clone(&state);
    let window = Window::new("Ctrl-Alt-Kit Pin", layered() | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, WS_POPUP, Rect::new(at.x, at.y, 1, 1), move |window, message, wide, _| {
        let mut pin = shared.borrow_mut();
        let place = position(window);
        match message {
            WM_LBUTTONDOWN => {
                drop(pin);
                drag_window(window);
            }
            WM_LBUTTONDBLCLK => quit(),
            WM_RBUTTONUP => pin.menu(window),
            WM_MOUSEWHEEL => {
                let up = (wide.0 >> 16) as i16 > 0;
                if control() {
                    pin.opacity = if up { pin.opacity.saturating_add(20) } else { pin.opacity.saturating_sub(20).max(40) };
                    let _ = pin.paint(window, POINT { x: place.left, y: place.top });
                } else {
                    let zoom = pin.zoom * if up { 1.1 } else { 1.0 / 1.1 };
                    pin.resize(window, zoom);
                }
            }
            WM_KEYDOWN => {
                let (dx, dy) = match VIRTUAL_KEY(wide.0 as u16) {
                    VK_ESCAPE => {
                        quit();
                        (0, 0)
                    }
                    VK_LEFT => (-1, 0),
                    VK_RIGHT => (1, 0),
                    VK_UP => (0, -1),
                    VK_DOWN => (0, 1),
                    _ => return None,
                };
                let _ = pin.paint(window, POINT { x: place.left + dx, y: place.top + dy });
            }
            _ => return None,
        }
        Some(LRESULT(0))
    })?;
    state.borrow_mut().paint(window.0, at)?;
    window.show(true);
    run_loop();
    Ok(())
}

// ---------------------------------------------------------------- Kính lúp

/// Kính lúp chạy theo con trỏ. `+` `-` đổi độ phóng, `N` đảo màu, Esc đóng.
pub fn magnifier() -> Result<()> {
    let scale = screen::monitor_at(screen::cursor_position()).scale;
    let (width, height) = ((420.0 * scale) as i32, (260.0 * scale) as i32);
    let mut zoom = 3;
    let mut negative = false;
    let mut held = false;
    let mut lens = Bitmap::new(width, height)?;
    let window = Window::new(
        "Ctrl-Alt-Kit Magnifier",
        layered() | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        WS_POPUP,
        Rect::new(0, 0, width, height),
        move |window, message, _, _| {
            if message != WM_TIMER {
                return None;
            }
            let down = |keys: &[VIRTUAL_KEY]| keys.iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0);
            if down(&[VK_ESCAPE]) {
                quit();
            }
            let (more, less, flip) = (down(&[VK_ADD, VK_OEM_PLUS]), down(&[VK_SUBTRACT, VK_OEM_MINUS]), down(&[VK_N]));
            if !held {
                zoom = (zoom + more as i32 - less as i32).clamp(2, 16);
                negative ^= flip;
            }
            held = more || less || flip;

            let mouse = screen::cursor_position();
            let (sw, sh) = (width / zoom, height / zoom);
            {
                let source = ScreenDc::get();
                unsafe {
                    SetStretchBltMode(lens.dc, if zoom > 4 { COLORONCOLOR } else { HALFTONE });
                    let _ = StretchBlt(lens.dc, 0, 0, width, height, Some(source.0), mouse.x - sw / 2, mouse.y - sh / 2, sw, sh, SRCCOPY);
                }
            }
            let border = 2;
            let (cx, cy) = (width / 2, height / 2);
            for (index, p) in lens.data_mut().chunks_exact_mut(4).enumerate() {
                let (x, y) = (index as i32 % width, index as i32 / width);
                if negative {
                    p.iter_mut().for_each(|v| *v = 255 - *v);
                }
                let edge = x < border || y < border || x >= width - border || y >= height - border;
                let mark = (x == cx && (y - cy).abs() < 9) || (y == cy && (x - cx).abs() < 9);
                if edge || mark {
                    p.copy_from_slice(&[0xd6, 0x7f, 0x2f, 255]);
                }
                p[3] = 255;
            }
            let monitor = screen::monitor_at(mouse).rect;
            let gap = 28;
            let x = if mouse.x + gap + width > monitor.right { mouse.x - gap - width } else { mouse.x + gap };
            let y = if mouse.y + gap + height > monitor.bottom { mouse.y - gap - height } else { mouse.y + gap };
            let _ = paint_layered_bitmap(window, POINT { x, y }, &lens, 255);
            Some(LRESULT(0))
        },
    )?;
    // Kính phải vô hình với lệnh chụp, nếu không nó sẽ phóng to chính nó.
    window.hide_from_capture();
    window.show(true);
    unsafe { SetTimer(Some(window.0), 1, 16, None) };
    let hint = std::thread::spawn(|| toast(tr("Magnifier:  + / -  zoom   ·   N  invert   ·   Esc  close", "Kính lúp:  + / -  độ phóng   ·   N  đảo màu   ·   Esc  đóng"), 2500));
    run_loop();
    let _ = hint.join();
    Ok(())
}

// ---------------------------------------------------------------- Thước đo

#[derive(Clone, Copy, PartialEq)]
enum RulerKind {
    Horizontal,
    Vertical,
    Protractor,
}

struct Ruler {
    kind: RulerKind,
    length: f32,
    scale: f32,
    /// Vị trí chuột trong thước, theo đơn vị chưa nhân tỉ lệ.
    mouse: [f32; 2],
    resizing: bool,
}

const RULER_THICK: f32 = 58.0;

impl Ruler {
    fn size(&self) -> (f32, f32) {
        match self.kind {
            RulerKind::Horizontal => (self.length, RULER_THICK),
            RulerKind::Vertical => (RULER_THICK, self.length),
            RulerKind::Protractor => (420.0, 236.0),
        }
    }

    fn body(&self) -> String {
        let (w, h) = self.size();
        let style = |size: f32| Style { size, ..Style::default() };
        let text = |x: f32, y: f32, size: f32, anchor: &str, value: &str| {
            format!("<text x=\"{x}\" y=\"{y}\" font-family=\"Segoe UI\" font-size=\"{size}\" fill=\"#222\" text-anchor=\"{anchor}\">{value}</text>")
        };
        let _ = style;
        if self.kind == RulerKind::Protractor {
            let (cx, cy, r) = (w / 2.0, h - 24.0, 200.0);
            let mut out = format!("<path d=\"M{} {cy} A{r} {r} 0 0 1 {} {cy} V{h} H{} Z\" fill=\"#fff3c4\" fill-opacity=\"0.88\" stroke=\"#8a6d00\"/>", cx - r, cx + r, cx - r);
            for degree in 0..=180 {
                let angle = (degree as f32).to_radians();
                let inner = if degree % 10 == 0 { 20.0 } else if degree % 5 == 0 { 13.0 } else { 7.0 };
                let at = |k: f32| (cx + angle.cos() * k, cy - angle.sin() * k);
                let ((x1, y1), (x2, y2)) = (at(r), at(r - inner));
                out += &format!("<path d=\"M{x1} {y1} L{x2} {y2}\" stroke=\"#444\" stroke-width=\"0.8\"/>");
                if degree % 20 == 0 {
                    let (x, y) = at(r - 32.0);
                    out += &text(x, y + 4.0, 11.0, "middle", &degree.to_string());
                }
            }
            let angle = (cy - self.mouse[1]).atan2(self.mouse[0] - cx).clamp(0.0, std::f32::consts::PI);
            out += &format!("<path d=\"M{cx} {cy} L{} {}\" stroke=\"#d62828\" stroke-width=\"1.4\"/>", cx + angle.cos() * r, cy - angle.sin() * r);
            return out + &text(cx, h - 6.0, 15.0, "middle", &format!("{:.1}°", angle.to_degrees()));
        }
        // Vạch chia theo điểm ảnh thật của màn hình, không theo đơn vị đã phóng.
        let horizontal = self.kind == RulerKind::Horizontal;
        let mut out = format!("<rect x=\"0.5\" y=\"0.5\" width=\"{}\" height=\"{}\" fill=\"#fff3c4\" fill-opacity=\"0.88\" stroke=\"#8a6d00\"/>", w - 1.0, h - 1.0);
        let pixels = (self.length * self.scale) as i32;
        for p in (0..pixels).step_by(if self.scale > 1.4 { 5 } else { 2 }) {
            if p % 10 != 0 && p % 5 != 0 && self.scale > 1.4 {
                continue;
            }
            let size = if p % 100 == 0 { 18.0 } else if p % 50 == 0 { 14.0 } else if p % 10 == 0 { 9.0 } else { 5.0 };
            let at = p as f32 / self.scale + 0.5 / self.scale;
            let mark = if horizontal { format!("M{at} 0V{size}M{at} {h}V{}", h - size) } else { format!("M0 {at}H{size}M{w} {at}H{}", w - size) };
            out += &format!("<path d=\"{mark}\" stroke=\"#444\" stroke-width=\"{}\"/>", 0.8 / self.scale);
            if p % 100 == 0 && p > 0 {
                out += &if horizontal { text(at, 30.0, 11.0, "middle", &p.to_string()) } else { text(w / 2.0, at + 4.0, 11.0, "middle", &p.to_string()) };
            }
        }
        let at = if horizontal { self.mouse[0] } else { self.mouse[1] };
        let value = format!("{} / {pixels} px", (at * self.scale).round());
        out += &if horizontal {
            format!("<path d=\"M{at} 0V{h}\" stroke=\"#d62828\"/>{}", text((at + 6.0).clamp(4.0, w - 90.0), 46.0, 12.0, "start", &value))
        } else {
            let label = text(0.0, 0.0, 10.0, "middle", &value.replace(" px", ""));
            format!("<path d=\"M0 {at}H{w}\" stroke=\"#d62828\"/><g transform=\"translate({} {})\">{label}</g>", w / 2.0, (at + 14.0).clamp(14.0, h - 6.0))
        };
        out
    }

    fn paint(&self, window: HWND, at: POINT) {
        let (w, h) = self.size();
        let pixels = |v: f32| (v * self.scale).round().max(1.0) as u32;
        if let Some(pixmap) = render_svg(pixels(w), pixels(h), self.scale, &self.body()) {
            let _ = paint_layered(window, at, &pixmap, 255);
        }
    }

    /// Gần đầu cuối của thước thì kéo để đổi độ dài.
    fn at_end(&self) -> bool {
        match self.kind {
            RulerKind::Horizontal => self.mouse[0] > self.length - 14.0,
            RulerKind::Vertical => self.mouse[1] > self.length - 14.0,
            RulerKind::Protractor => false,
        }
    }
}

/// Thước ngang, dọc và thước đo góc. Kéo để dời, kéo đầu cuối để đổi độ dài, chuột phải để đổi loại.
pub fn ruler() -> Result<()> {
    let mouse = screen::cursor_position();
    let monitor = screen::monitor_at(mouse);
    let mut ruler = Ruler { kind: RulerKind::Horizontal, length: 600.0, scale: monitor.scale, mouse: [0.0, 0.0], resizing: false };
    let start = POINT { x: monitor.work.left + monitor.work.width() / 2 - (300.0 * ruler.scale) as i32, y: monitor.work.top + monitor.work.height() / 2 };
    let window = Window::new("Ctrl-Alt-Kit Ruler", layered() | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, WS_POPUP, Rect::new(start.x, start.y, 1, 1), move |window, message, wide, long| {
        let place = position(window);
        let mut at = POINT { x: place.left, y: place.top };
        match message {
            // Lần vẽ đầu tiên.
            WM_TIMER => unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(window), 1);
            },
            WM_MOUSEMOVE => {
                let p = mouse_point(long);
                ruler.mouse = [p.x as f32 / ruler.scale, p.y as f32 / ruler.scale];
                if ruler.resizing {
                    let wanted = if ruler.kind == RulerKind::Horizontal { ruler.mouse[0] } else { ruler.mouse[1] };
                    ruler.length = wanted.clamp(80.0, 6000.0);
                }
            }
            WM_LBUTTONDOWN if ruler.at_end() => {
                ruler.resizing = true;
                unsafe { SetCapture(window) };
            }
            WM_LBUTTONDOWN => {
                drag_window(window);
                return Some(LRESULT(0));
            }
            WM_LBUTTONUP => {
                ruler.resizing = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            WM_KEYDOWN => match VIRTUAL_KEY(wide.0 as u16) {
                VK_ESCAPE => quit(),
                VK_LEFT => at.x -= 1,
                VK_RIGHT => at.x += 1,
                VK_UP => at.y -= 1,
                VK_DOWN => at.y += 1,
                _ => return None,
            },
            WM_RBUTTONUP => {
                let menu = Menu::new();
                menu.item(1, tr("Horizontal", "Ngang"), ruler.kind == RulerKind::Horizontal);
                menu.item(2, tr("Vertical", "Dọc"), ruler.kind == RulerKind::Vertical);
                menu.item(3, tr("Protractor", "Đo góc"), ruler.kind == RulerKind::Protractor);
                menu.separator();
                menu.item(4, tr("Copy the measurement", "Chép số đo"), false);
                menu.item(5, tr("Close (Esc)", "Đóng (Esc)"), false);
                match menu.show(window) {
                    1 => ruler.kind = RulerKind::Horizontal,
                    2 => ruler.kind = RulerKind::Vertical,
                    3 => ruler.kind = RulerKind::Protractor,
                    4 => {
                        let value = if ruler.kind == RulerKind::Horizontal { ruler.mouse[0] } else { ruler.mouse[1] };
                        let _ = output::copy_text(&format!("{}", (value * ruler.scale).round()));
                    }
                    5 => quit(),
                    _ => {}
                }
            }
            _ => return None,
        }
        ruler.paint(window, at);
        Some(LRESULT(0))
    })?;
    unsafe { SetTimer(Some(window.0), 1, 1, None) };
    window.show(true);
    run_loop();
    Ok(())
}

// ---------------------------------------------------------------- Làm nổi, lấy màu, đường ngắm

/// Làm tối phần còn lại của màn hình, chuột vẫn bấm xuyên qua được. Esc để đóng.
pub fn focus() -> Result<()> {
    let snapshot = Rc::new(Snapshot::take(false)?);
    let Some(selection) = overlay::pick(&snapshot, Pick::Object, false)? else { return Ok(()) };
    let bounds = snapshot.bounds();
    drop(snapshot);
    let mut shade = Bitmap::new(bounds.width(), bounds.height())?;
    let hole = selection.rect.offset(-bounds.left, -bounds.top);
    for (index, p) in shade.data_mut().chunks_exact_mut(4).enumerate() {
        let at = POINT { x: index as i32 % bounds.width(), y: index as i32 / bounds.width() };
        p.copy_from_slice(&[0, 0, 0, if hole.contains(at) { 0 } else { 170 }]);
    }
    let extended = layered() | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
    let window = Window::new("Ctrl-Alt-Kit Focus", extended, WS_POPUP, bounds, |_, message, _, _| {
        if message == WM_TIMER && unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0 {
            quit();
        }
        None
    })?;
    paint_layered_bitmap(window.0, POINT { x: bounds.left, y: bounds.top }, &shade, 255)?;
    window.show(true);
    unsafe { SetTimer(Some(window.0), 1, 40, None) };
    run_loop();
    Ok(())
}

pub fn color_picker(config: &Config) -> Result<()> {
    let snapshot = Rc::new(Snapshot::take(false)?);
    if let Some(selection) = overlay::pick(&snapshot, Pick::Color, true)? {
        let text = format_color(selection.color, config.color_format);
        output::copy_text(&text)?;
        toast(&format!("{} {text}", tr("Copied:", "Đã chép:")), 1800);
    }
    Ok(())
}

pub fn crosshair() -> Result<()> {
    let snapshot = Rc::new(Snapshot::take(false)?);
    if let Some(selection) = overlay::pick(&snapshot, Pick::Crosshair, true)? {
        let text = format!("{}, {}", selection.point.x, selection.point.y);
        output::copy_text(&text)?;
        toast(&format!("{} {text}", tr("Copied:", "Đã chép:")), 1800);
    }
    Ok(())
}

/// Bề rộng chữ, dùng khi tự vẽ nút.
pub fn text_width(text: &str, size: f32) -> f32 {
    measure(text, &Style { size, ..Style::default() }).0
}
