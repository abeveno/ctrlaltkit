//! Màn hình, cửa sổ, con trỏ và ảnh DIB. Mọi toạ độ là điểm ảnh thật của màn hình ảo.

use std::ffi::c_void;

use anyhow::{Result, bail};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmFlush, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC, GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DestroyIcon, DrawIconEx, EnumChildWindows, EnumWindows, GetClassNameW, GetCursorInfo, GetCursorPos,
    GetIconInfo, GetSystemMetrics, GetWindowRect, GetWindowTextW, HCURSOR, ICONINFO, IsIconic, IsWindowVisible, CopyIcon,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use windows::core::BOOL;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn new(left: i32, top: i32, width: i32, height: i32) -> Self {
        Rect { left, top, right: left + width, bottom: top + height }
    }

    /// Khung chứa cả hai điểm, tính luôn điểm ảnh ở mép.
    pub fn from_points(a: POINT, b: POINT) -> Self {
        Rect { left: a.x.min(b.x), top: a.y.min(b.y), right: a.x.max(b.x) + 1, bottom: a.y.max(b.y) + 1 }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub fn area(&self) -> i64 {
        if self.is_empty() { 0 } else { self.width() as i64 * self.height() as i64 }
    }

    pub fn contains(&self, p: POINT) -> bool {
        p.x >= self.left && p.x < self.right && p.y >= self.top && p.y < self.bottom
    }

    pub fn intersect(&self, other: &Rect) -> Rect {
        Rect {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    pub fn union(&self, other: &Rect) -> Rect {
        Rect {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect { left: self.left + dx, top: self.top + dy, right: self.right + dx, bottom: self.bottom + dy }
    }

    /// Dời vào trong `bounds`, không đổi kích thước nếu còn vừa.
    pub fn keep_inside(&self, bounds: &Rect) -> Rect {
        let dx = (bounds.right - self.right).min(0).max(bounds.left - self.left);
        let dy = (bounds.bottom - self.bottom).min(0).max(bounds.top - self.top);
        self.offset(dx, dy)
    }
}

impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

impl From<Rect> for RECT {
    fn from(r: Rect) -> Self {
        RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

/// Phải gọi trước khi tạo cửa sổ đầu tiên, nếu không Windows sẽ phóng ảnh và làm lệch toạ độ.
pub fn enable_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Ảnh 32 bit BGRA nằm trong DC, vẽ được bằng GDI và đọc được trực tiếp.
pub struct Bitmap {
    pub dc: HDC,
    handle: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    pub width: i32,
    pub height: i32,
}

// Mỗi Bitmap chỉ có một chủ; GDI cho phép dùng DC bộ nhớ ở luồng khác miễn không dùng đồng thời.
unsafe impl Send for Bitmap {}

impl Bitmap {
    pub fn new(width: i32, height: i32) -> Result<Bitmap> {
        if width <= 0 || height <= 0 || width as i64 * height as i64 > 1 << 29 {
            bail!("invalid bitmap size {width}x{height}");
        }
        unsafe {
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let handle = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(handle) => handle,
                Err(error) => {
                    let _ = DeleteDC(dc);
                    return Err(error.into());
                }
            };
            let previous = SelectObject(dc, handle.into());
            Ok(Bitmap { dc, handle, previous, bits: bits.cast(), width, height })
        }
    }

    pub fn data(&self) -> &[u8] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, self.width as usize * self.height as usize * 4)
        }
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.width as usize * self.height as usize * 4)
        }
    }

    pub fn copy_from(&self, source: HDC, x: i32, y: i32) {
        unsafe {
            let _ = BitBlt(self.dc, 0, 0, self.width, self.height, Some(source), x, y, SRCCOPY);
        }
    }

    pub fn to_image(&self) -> RgbaImage {
        let mut rgba = self.data().to_vec();
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        RgbaImage::from_raw(self.width as u32, self.height as u32, rgba).expect("đúng kích thước")
    }

    pub fn from_image(image: &RgbaImage) -> Result<Bitmap> {
        let mut bitmap = Bitmap::new(image.width() as i32, image.height() as i32)?;
        for (target, source) in bitmap.data_mut().chunks_exact_mut(4).zip(image.as_raw().chunks_exact(4)) {
            target.copy_from_slice(&[source[2], source[1], source[0], source[3]]);
        }
        Ok(bitmap)
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.handle.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

pub fn virtual_screen() -> Rect {
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Monitor {
    pub rect: Rect,
    /// Trừ thanh tác vụ.
    pub work: Rect,
    /// 1.0 ứng với 96 dpi.
    pub scale: f32,
}

fn monitor_info(monitor: HMONITOR) -> Monitor {
    unsafe {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        Monitor { rect: info.rcMonitor.into(), work: info.rcWork.into(), scale: x as f32 / 96.0 }
    }
}

pub fn monitor_at(point: POINT) -> Monitor {
    monitor_info(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<Monitor>)).push(monitor_info(monitor)) };
        true.into()
    }
    let mut list: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut list as isize));
    }
    list
}

pub fn cursor_position() -> POINT {
    #[cfg(feature = "screenshots")]
    if let Some((x, y)) = std::env::var("FC_SCREENSHOT").ok().and_then(|p| std::fs::read_to_string(p.replace(".png", ".cursor")).ok()).as_deref().and_then(|t| t.trim().split_once(' ')) {
        return POINT { x: x.parse().unwrap_or(0), y: y.parse().unwrap_or(0) };
    }
    let mut point = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    point
}

/// Chờ Windows vẽ xong màn hình, vd. sau khi vừa ẩn một cửa sổ.
pub fn wait_for_composition() {
    unsafe {
        for _ in 0..3 {
            let _ = DwmFlush();
        }
    }
}

pub struct ScreenDc(pub HDC);

impl ScreenDc {
    pub fn get() -> Self {
        ScreenDc(unsafe { GetDC(None) })
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe { ReleaseDC(None, self.0) };
    }
}

pub fn grab(rect: Rect, cursor: bool) -> Result<Bitmap> {
    // Desktop ẩn không cho đọc màn hình, nên khi thử thì lấy từ một ảnh.
    #[cfg(feature = "screenshots")]
    if let Some(path) = std::env::var_os("FC_SCREEN") {
        let image = image::open(path)?.into_rgba8();
        return Bitmap::from_image(&image::imageops::crop_imm(&image, rect.left as u32, rect.top as u32, rect.width() as u32, rect.height() as u32).to_image());
    }
    let bitmap = Bitmap::new(rect.width(), rect.height())?;
    let screen = ScreenDc::get();
    unsafe { BitBlt(bitmap.dc, 0, 0, bitmap.width, bitmap.height, Some(screen.0), rect.left, rect.top, SRCCOPY | CAPTUREBLT)? };
    if cursor {
        draw_cursor(&bitmap, POINT { x: rect.left, y: rect.top });
    }
    Ok(bitmap)
}

/// Con trỏ hiện tại: handle, vị trí góc trên trái của hình.
pub fn current_cursor() -> Option<(HCURSOR, POINT)> {
    unsafe {
        let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        GetCursorInfo(&mut info).ok()?;
        if info.flags != CURSOR_SHOWING || info.hCursor.is_invalid() {
            return None;
        }
        let icon = CopyIcon(info.hCursor.into()).ok()?;
        let mut details = ICONINFO::default();
        let known = GetIconInfo(icon, &mut details);
        let _ = DestroyIcon(icon);
        known.ok()?;
        let _ = DeleteObject(details.hbmMask.into());
        if !details.hbmColor.is_invalid() {
            let _ = DeleteObject(details.hbmColor.into());
        }
        let position = info.ptScreenPos;
        Some((info.hCursor, POINT { x: position.x - details.xHotspot as i32, y: position.y - details.yHotspot as i32 }))
    }
}

pub fn draw_cursor(bitmap: &Bitmap, origin: POINT) {
    if let Some((cursor, position)) = current_cursor() {
        unsafe {
            let _ = DrawIconEx(bitmap.dc, position.x - origin.x, position.y - origin.y, cursor.into(), 0, 0, 0, None, DI_NORMAL);
        }
    }
}

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub handle: isize,
    pub rect: Rect,
    pub title: String,
    pub class: String,
    /// Khung của các cửa sổ con đang hiện.
    pub children: Vec<Rect>,
}

impl WindowInfo {
    pub fn hwnd(&self) -> HWND {
        HWND(self.handle as *mut c_void)
    }
}

/// Khung nhìn thấy được, không gồm viền trong suốt mà Windows 10/11 thêm vào.
pub fn window_rect(window: HWND) -> Rect {
    unsafe {
        let mut rect = RECT::default();
        let size = size_of::<RECT>() as u32;
        if DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut rect).cast(), size).is_err() || rect.right <= rect.left {
            let _ = GetWindowRect(window, &mut rect);
        }
        rect.into()
    }
}

pub fn window_title(window: HWND) -> String {
    let mut buffer = [0u16; 512];
    let length = unsafe { GetWindowTextW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

pub fn class_name(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    let length = unsafe { GetClassNameW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    unsafe {
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
    }
    cloaked != 0
}

/// Các cửa sổ đang hiện, từ trên xuống dưới. Gồm cả menu và gợi ý, vì chúng cũng là cửa sổ.
pub fn windows() -> Vec<WindowInfo> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<HWND>)).push(window) };
        true.into()
    }
    let mut handles: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&raw mut handles as isize));
    }
    let screen = virtual_screen();
    handles
        .into_iter()
        .filter(|w| unsafe { IsWindowVisible(*w).as_bool() && !IsIconic(*w).as_bool() } && !is_cloaked(*w))
        .filter_map(|window| {
            let rect = window_rect(window).intersect(&screen);
            if rect.is_empty() {
                return None;
            }
            let mut children: Vec<HWND> = Vec::new();
            unsafe {
                let _ = EnumChildWindows(Some(window), Some(add), LPARAM(&raw mut children as isize));
            }
            let children = children
                .into_iter()
                .filter(|c| unsafe { IsWindowVisible(*c).as_bool() })
                .filter_map(|child| {
                    let mut bounds = RECT::default();
                    unsafe { GetWindowRect(child, &mut bounds).ok()? };
                    let bounds = Rect::from(bounds).intersect(&rect);
                    (!bounds.is_empty()).then_some(bounds)
                })
                .collect();
            Some(WindowInfo { handle: window.0 as isize, rect, title: window_title(window), class: class_name(window), children })
        })
        .collect()
}
