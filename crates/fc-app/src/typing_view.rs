//! Phần nhìn thấy của bộ gõ: biểu tượng chữ ở khay hệ thống và bảng chọn chữ cạnh con trỏ.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use anyhow::Result;
use fc_capture::screen::{self, Bitmap, Rect};
use fc_capture::window::{Window, layered, mouse_point, paint_layered_bitmap};
use fc_model::lang::Language;
use fc_typing::Method;
use fc_typing::convert::Panel;
use windows::Win32::Foundation::{COLORREF, HWND, LRESULT, POINT, RECT, SIZE, WPARAM, LPARAM};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, ClientToScreen, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DeleteObject, FONT_QUALITY, FillRect, GetTextExtentPoint32W, HFONT, OUT_DEFAULT_PRECIS, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIcon, GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowThreadProcessId, HICON, MA_NOACTIVATE, OBJID_CARET, PostMessageW, SM_CXSMICON, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{HSTRING, Interface, w};

/// Phông chữ hợp với từng kiểu gõ; chữ nào thiếu Windows tự lấy ở phông khác.
fn font_name(method: Option<Method>) -> &'static str {
    match method.map(Method::language) {
        Some(Language::Japanese) => "Yu Gothic UI",
        Some(Language::SimplifiedChinese) => "Microsoft YaHei UI",
        Some(Language::TraditionalChinese) => "Microsoft JhengHei UI",
        Some(Language::Korean) => "Malgun Gothic",
        _ => "Segoe UI",
    }
}

struct Font(HFONT);

impl Font {
    fn new(name: &str, height: i32, weight: i32, quality: FONT_QUALITY) -> Font {
        Font(unsafe { CreateFontW(-height, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, quality, 0, &HSTRING::from(name)) })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

fn measure(bitmap: &Bitmap, font: &Font, text: &str) -> (i32, i32) {
    let (text, mut size) = (text.encode_utf16().collect::<Vec<u16>>(), SIZE::default());
    unsafe {
        let old = SelectObject(bitmap.dc, font.0.into());
        let _ = GetTextExtentPoint32W(bitmap.dc, &text, &mut size);
        SelectObject(bitmap.dc, old);
    }
    (size.cx, size.cy)
}

fn color([red, green, blue]: [u8; 3]) -> COLORREF {
    COLORREF(u32::from_le_bytes([red, green, blue, 0]))
}

fn write(bitmap: &Bitmap, font: &Font, x: i32, y: i32, text: &str, ink: [u8; 3]) {
    let text: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let old = SelectObject(bitmap.dc, font.0.into());
        SetBkMode(bitmap.dc, TRANSPARENT);
        SetTextColor(bitmap.dc, color(ink));
        let _ = TextOutW(bitmap.dc, x, y, &text);
        SelectObject(bitmap.dc, old);
    }
}

fn fill(bitmap: &Bitmap, rect: Rect, paint: [u8; 3]) {
    unsafe {
        let brush = CreateSolidBrush(color(paint));
        FillRect(bitmap.dc, &RECT { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom }, brush);
        let _ = DeleteObject(brush.into());
    }
}

/// Điểm (x, y) nằm trong hình chữ nhật bo góc tới đâu: 0 là ngoài, 1 là trong, lưng chừng ở mép.
fn inside(x: i32, y: i32, width: i32, height: i32, radius: f32) -> f32 {
    let (w, h) = (width as f32 / 2.0, height as f32 / 2.0);
    let (dx, dy) = (((x as f32 + 0.5 - w).abs() - (w - radius)).max(0.0), ((y as f32 + 0.5 - h).abs() - (h - radius)).max(0.0));
    (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0)
}

/// Ô màu có chữ, cho biết đang gõ thứ tiếng nào. Ảnh BGRA chưa nhân alpha.
fn badge(method: Option<Method>, on: bool, size: i32) -> Result<Vec<u8>> {
    let text = if on { method.map_or("V", Method::badge) } else { "E" };
    let mut bitmap = Bitmap::new(size, size)?;
    let font = Font::new(font_name(method.filter(|_| on)), size * 13 / 16, 700, ANTIALIASED_QUALITY);
    let (width, height) = measure(&bitmap, &font, text);
    write(&bitmap, &font, (size - width) / 2, (size - height) / 2, text, [255; 3]);
    let ground = if on { [0xd6, 0x33, 0x2e] } else { [0x33, 0x6f, 0xc4] };
    for (index, pixel) in bitmap.data_mut().chunks_exact_mut(4).enumerate() {
        let (x, y) = (index as i32 % size, index as i32 / size);
        let ink = pixel[1] as f32 / 255.0;
        for (channel, value) in ground.into_iter().rev().enumerate() {
            pixel[channel] = (value as f32 + (255.0 - value as f32) * ink) as u8;
        }
        pixel[3] = (inside(x, y, size, size, size as f32 * 0.2) * 255.0) as u8;
    }
    Ok(bitmap.data().to_vec())
}

pub fn icon(method: Option<Method>, on: bool) -> Option<HICON> {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    let pixels = badge(method, on, size).ok()?;
    // Mặt nạ toàn số 0: độ trong suốt nằm ở alpha.
    let mask = vec![0u8; (size as usize).div_ceil(16) * 2 * size as usize];
    unsafe { CreateIcon(None, size, size, 1, 32, mask.as_ptr(), pixels.as_ptr()) }.ok()
}

fn is_dark() -> bool {
    let (mut value, mut size) = (1u32, 4u32);
    let result = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut size))
    };
    result.is_ok() && value == 0
}

/// Chỗ con trỏ chữ đang nhấp nháy, tính theo màn hình.
fn caret() -> Rect {
    unsafe {
        let front = GetForegroundWindow();
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let _ = GetGUIThreadInfo(GetWindowThreadProcessId(front, None), &mut info);
        if !info.hwndCaret.is_invalid() && info.rcCaret.bottom > info.rcCaret.top {
            let mut corner = POINT { x: info.rcCaret.left, y: info.rcCaret.top };
            let _ = ClientToScreen(info.hwndCaret, &mut corner);
            // Có ứng dụng (Tk) báo con trỏ cao một điểm ảnh: coi như cao một dòng chữ để bảng không đè lên nó.
            let height = info.rcCaret.bottom - info.rcCaret.top;
            return Rect::new(corner.x, corner.y, 1, if height < 8 { 32 } else { height });
        }
        // Trình duyệt và nhiều ứng dụng mới tự vẽ con trỏ, nhưng báo chỗ của nó cho trình đọc màn hình.
        let focus = if info.hwndFocus.is_invalid() { front } else { info.hwndFocus };
        let mut object = std::ptr::null_mut();
        if AccessibleObjectFromWindow(focus, OBJID_CARET.0 as u32, &IAccessible::IID, &mut object).is_ok() && !object.is_null() {
            let object = IAccessible::from_raw(object);
            let (mut x, mut y, mut width, mut height) = (0, 0, 0, 0);
            if object.accLocation(&mut x, &mut y, &mut width, &mut height, &VARIANT::from(0i32)).is_ok() && height > 0 {
                return Rect::new(x, y, 1, height);
            }
        }
        let window = screen::window_rect(focus);
        let middle = (window.left + window.right) / 2;
        Rect::new(middle, window.bottom - 60, 1, 20)
    }
}

/// Ảnh của bảng, kèm khoảng dọc của từng lựa chọn để bấm chuột.
fn draw(panel: &Panel, method: Option<Method>, scale: f32, dark: bool) -> Result<(Bitmap, Vec<(i32, i32)>)> {
    let px = |value: f32| (value * scale).round() as i32;
    let (ground, ink, weak, line, chosen) =
        if dark { ([0x2b; 3], [0xf3; 3], [0xa0; 3], [0x55; 3], [0x1f, 0x4f, 0x8a]) } else { ([0xfb; 3], [0x1b; 3], [0x70; 3], [0xc4; 3], [0xcc, 0xe3, 0xfa]) };
    let name = font_name(method);
    let (font, small) = (Font::new(name, px(17.0), 400, CLEARTYPE_QUALITY), Font::new("Segoe UI", px(12.0), 400, CLEARTYPE_QUALITY));
    let probe = Bitmap::new(1, 1)?;
    let (edge, number) = (px(10.0), px(20.0));
    let row = measure(&probe, &font, "国Ag").1 + px(5.0);
    let parts: Vec<(&str, bool, i32)> = panel.line.iter().map(|(text, focus)| (text.as_str(), *focus, measure(&probe, &font, text).0)).collect();
    let line_width: i32 = parts.iter().map(|p| p.2 + px(2.0)).sum();
    let widest = panel.choices.iter().map(|c| number + measure(&probe, &font, c).0).max().unwrap_or(0);
    let pages = if panel.pages > 1 { format!("{} / {}", panel.page + 1, panel.pages) } else { String::new() };
    let width = (line_width.max(widest) + edge * 2).max(px(90.0));
    let top = row + px(6.0);
    let height = top + if panel.choices.is_empty() { 0 } else { row * panel.choices.len() as i32 + px(7.0) } + if pages.is_empty() { 0 } else { px(18.0) };
    let mut bitmap = Bitmap::new(width, height)?;
    fill(&bitmap, Rect::new(0, 0, width, height), ground);
    let mut x = edge;
    for (text, focus, part) in parts {
        write(&bitmap, &font, x, px(4.0), text, ink);
        // Đoạn đang sửa gạch đậm, các đoạn khác gạch mảnh.
        let under = top - px(3.0);
        fill(&bitmap, Rect::new(x, under, part, px(if focus { 2.0 } else { 1.0 }).max(1)), if focus { [0x3b, 0x8e, 0xea] } else { weak });
        x += part + px(2.0);
    }
    let mut rows = Vec::new();
    for (index, choice) in panel.choices.iter().enumerate() {
        let y = top + px(4.0) + row * index as i32;
        if index == panel.chosen {
            fill(&bitmap, Rect::new(px(4.0), y, width - px(8.0), row), chosen);
        }
        let digit = (index + 1).to_string();
        write(&bitmap, &small, edge, y + (row - measure(&probe, &small, &digit).1) / 2, &digit, weak);
        write(&bitmap, &font, edge + number, y + px(2.0), choice, ink);
        rows.push((y, y + row));
    }
    if !pages.is_empty() {
        write(&bitmap, &small, width - edge - measure(&probe, &small, &pages).0, height - px(18.0), &pages, weak);
    }
    let radius = 7.0 * scale;
    for (index, pixel) in bitmap.data_mut().chunks_exact_mut(4).enumerate() {
        let (x, y) = (index as i32 % width, index as i32 / width);
        let whole = inside(x, y, width, height, radius);
        let border = 1.0 - inside(x - 1, y - 1, width - 2, height - 2, radius - 1.0);
        for (channel, value) in line.into_iter().rev().enumerate() {
            pixel[channel] = ((pixel[channel] as f32 * (1.0 - border) + value as f32 * border) * whole) as u8;
        }
        pixel[3] = (whole * 255.0) as u8;
    }
    Ok((bitmap, rows))
}

/// Bảng chọn chữ. Không bao giờ lấy tiêu điểm của ứng dụng đang gõ.
pub struct Candidates {
    window: Window,
    rows: Rc<RefCell<Vec<(i32, i32)>>>,
    /// Chỗ của con trỏ khi bắt đầu gõ; giữ nguyên tới khi bảng đóng để bảng không nhảy.
    caret: Cell<Option<Rect>>,
}

impl Candidates {
    /// Bấm vào một dòng thì gửi `message` cho `owner`, kèm số thứ tự từ 1.
    pub fn new(owner: HWND, message: u32) -> Result<Candidates> {
        let rows: Rc<RefCell<Vec<(i32, i32)>>> = Rc::default();
        let shared = Rc::clone(&rows);
        let window = Window::new("CtrlAltKitTyping", layered() | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST, WS_POPUP, Rect::new(0, 0, 1, 1), move |_, received, _, long| match received {
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_LBUTTONDOWN => {
                let y = mouse_point(long).y;
                if let Some(index) = shared.borrow().iter().position(|(from, to)| (*from..*to).contains(&y)) {
                    let _ = unsafe { PostMessageW(Some(owner), message, WPARAM(index + 1), LPARAM(0)) };
                }
                Some(LRESULT(0))
            }
            _ => None,
        })?;
        Ok(Candidates { window, rows, caret: Cell::new(None) })
    }

    pub fn show(&self, panel: Option<&Panel>, method: Option<Method>) {
        let Some(panel) = panel else {
            self.caret.set(None);
            return self.window.show(false);
        };
        let place = self.caret.get().unwrap_or_else(caret);
        self.caret.set(Some(place));
        let monitor = screen::monitor_at(POINT { x: place.left, y: place.top });
        let Ok((bitmap, rows)) = draw(panel, method, monitor.scale, is_dark()) else { return };
        let gap = (4.0 * monitor.scale) as i32;
        let x = place.left.min(monitor.work.right - bitmap.width).max(monitor.work.left);
        // Dưới con trỏ hết chỗ thì hiện phía trên.
        let y = if place.bottom + gap + bitmap.height <= monitor.work.bottom { place.bottom + gap } else { (place.top - gap - bitmap.height).max(monitor.work.top) };
        *self.rows.borrow_mut() = rows;
        if paint_layered_bitmap(self.window.0, POINT { x, y }, &bitmap, 255).is_ok() {
            self.window.show(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TYPING_PICTURES=<thư mục>: lưu ảnh để xem bằng mắt.
    fn keep(name: &str, width: i32, height: i32, pixels: &[u8]) {
        if let Ok(folder) = std::env::var("TYPING_PICTURES") {
            let rgba: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
            image::save_buffer(std::path::Path::new(&folder).join(name), &rgba, width as u32, height as u32, image::ColorType::Rgba8).unwrap();
        }
    }

    #[test]
    fn icons_have_a_letter() {
        for size in [16, 24, 32] {
            for (index, method) in Method::ALL.into_iter().map(Some).enumerate() {
                let pixels = badge(method, true, size).unwrap();
                let white = pixels.chunks_exact(4).filter(|p| p[0] > 200 && p[1] > 200 && p[3] == 255).count();
                assert!(white > 5, "{method:?} {size}: {white}");
                keep(&format!("badge-{size}-{index}.png"), size, size, &pixels);
            }
            keep(&format!("badge-{size}-off.png"), size, size, &badge(None, false, size).unwrap());
        }
        assert_ne!(badge(Some(Method::Telex), true, 16).unwrap(), badge(Some(Method::Telex), false, 16).unwrap());
    }

    #[test]
    fn every_choice_can_be_clicked() {
        let choices: Vec<String> = ["橋", "箸", "端", "はし", "ハシ", "嘴", "梯", "恥", "走", "階"].map(String::from).to_vec();
        let panel = Panel::new(vec![("橋".into(), true), ("を渡る".into(), false)], &choices, 1);
        for (name, scale, dark) in [("light.png", 1.0, false), ("dark.png", 1.5, true)] {
            let (bitmap, rows) = draw(&panel, Some(Method::Romaji), scale, dark).unwrap();
            assert_eq!(rows.len(), 9);
            assert!(rows.windows(2).all(|r| r[0].1 <= r[1].0) && rows[8].1 < bitmap.height);
            keep(name, bitmap.width, bitmap.height, bitmap.data());
        }
        // Chưa có lựa chọn nào thì chỉ có dòng đang gõ.
        let (small, rows) = draw(&Panel::new(vec![("に".into(), false)], &[], 0), Some(Method::Romaji), 1.0, false).unwrap();
        assert!(rows.is_empty() && small.height < 50);
    }
}
