//! Màn phủ để chọn vùng chụp trên ảnh màn hình đã đóng băng.
//!
//! Vì màn hình được chụp trước khi phủ, menu đang mở và gợi ý vẫn còn trong ảnh.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::Result;
use fc_model::lang::{self, Language};
use image::RgbaImage;
use rayon::prelude::*;
use windows::Win32::Foundation::{COLORREF, HWND, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CLEARTYPE_QUALITY, COLORONCOLOR, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
    GetTextExtentPoint32W, HDC, InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode, SetStretchBltMode,
    SetTextColor, StretchBlt, TRANSPARENT, TextOutW, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Children, UIA_BoundingRectanglePropertyId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_TOPMOST, IDC_CROSS, LoadCursorW, PostMessageW, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetCursor, SetCursorPos,
    SetForegroundWindow, SetTimer, SetWindowPos, WM_APP, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{HSTRING, w};

use crate::screen::{self, Bitmap, Rect, WindowInfo};
use crate::tr;
use crate::window::{Window, mouse_point, quit, run_loop};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Region,
    Freehand,
    Fixed { width: i32, height: i32 },
    /// Bấm để lấy cửa sổ hoặc đối tượng dưới con trỏ, kéo để tự khoanh vùng.
    Object,
    Color,
    Crosshair,
}

#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub rect: Rect,
    /// Đường khoanh tay; rỗng nếu là hình chữ nhật.
    pub polygon: Vec<POINT>,
    /// Nhiều cửa sổ được chọn cùng lúc bằng Ctrl.
    pub parts: Vec<Rect>,
    pub window: Option<isize>,
    pub title: String,
    pub point: POINT,
    pub color: [u8; 3],
}

pub struct Snapshot {
    pub bitmap: Bitmap,
    pub origin: POINT,
    pub windows: Vec<WindowInfo>,
}

impl Snapshot {
    pub fn take(cursor: bool) -> Result<Snapshot> {
        let rect = screen::virtual_screen();
        let windows = screen::windows();
        Ok(Snapshot { bitmap: screen::grab(rect, cursor)?, origin: POINT { x: rect.left, y: rect.top }, windows })
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(self.origin.x, self.origin.y, self.bitmap.width, self.bitmap.height)
    }

    /// Cắt theo vùng chọn; phần ngoài đường khoanh tay hoặc ngoài các cửa sổ được chọn thì trong suốt.
    pub fn crop(&self, selection: &Selection) -> Result<RgbaImage> {
        let rect = selection.rect.intersect(&self.bounds());
        let part = Bitmap::new(rect.width(), rect.height())?;
        part.copy_from(self.bitmap.dc, rect.left - self.origin.x, rect.top - self.origin.y);
        let mut image = part.to_image();
        if selection.polygon.len() > 2 {
            mask_polygon(&mut image, &selection.polygon, rect);
        } else if selection.parts.len() > 1 {
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                let p = POINT { x: x as i32 + rect.left, y: y as i32 + rect.top };
                if !selection.parts.iter().any(|r| r.contains(p)) {
                    pixel.0 = [0; 4];
                }
            }
        }
        Ok(image)
    }

    fn color_at(&self, p: POINT) -> [u8; 3] {
        let (x, y) = (p.x - self.origin.x, p.y - self.origin.y);
        if x < 0 || y < 0 || x >= self.bitmap.width || y >= self.bitmap.height {
            return [0; 3];
        }
        let index = (y as usize * self.bitmap.width as usize + x as usize) * 4;
        let data = self.bitmap.data();
        [data[index + 2], data[index + 1], data[index]]
    }
}

/// Xoá phần ngoài đa giác, theo quy tắc chẵn lẻ trên từng hàng.
fn mask_polygon(image: &mut RgbaImage, polygon: &[POINT], rect: Rect) {
    let width = image.width() as usize;
    for (row, pixels) in image.chunks_exact_mut(width * 4).enumerate() {
        let y = row as f32 + 0.5 + rect.top as f32;
        let mut crossings: Vec<f32> = Vec::new();
        for (index, a) in polygon.iter().enumerate() {
            let b = polygon[(index + 1) % polygon.len()];
            let (ay, by) = (a.y as f32, b.y as f32);
            if (ay <= y) != (by <= y) {
                crossings.push(a.x as f32 + (y - ay) / (by - ay) * (b.x - a.x) as f32 - rect.left as f32);
            }
        }
        crossings.sort_by(f32::total_cmp);
        for (x, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let before = crossings.iter().take_while(|c| **c <= x as f32 + 0.5).count();
            if before % 2 == 0 {
                pixel.fill(0);
            }
        }
    }
}

const ACCENT: COLORREF = COLORREF(0x00d6_7f2f);
const MESSAGE_ELEMENTS: u32 = WM_APP + 1;

/// Vị trí đã hỏi và các khung lồng nhau tìm được.
type Found = Option<(POINT, Vec<Rect>)>;

/// Tìm đối tượng con bằng UI Automation ở luồng riêng: chương trình bị treo cũng không làm treo màn phủ.
struct Elements {
    requests: mpsc::Sender<(isize, POINT)>,
    found: Arc<Mutex<Found>>,
}

impl Elements {
    fn start(notify: HWND) -> Elements {
        let (requests, receiver) = mpsc::channel::<(isize, POINT)>();
        let found = Arc::new(Mutex::new(None));
        let output = Arc::clone(&found);
        let notify = notify.0 as isize;
        std::thread::spawn(move || {
            let _com = fc_engine::platform::ComGuard::multithreaded();
            let Ok(automation) = (unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }) else { return };
            while let Ok(mut request) = receiver.recv() {
                // Chỉ quan tâm vị trí mới nhất của con trỏ.
                while let Ok(newer) = receiver.try_recv() {
                    request = newer;
                }
                let list = nested_elements(&automation, request.0, request.1).unwrap_or_default();
                *output.lock().unwrap_or_else(|e| e.into_inner()) = Some((request.1, list));
                unsafe {
                    let _ = PostMessageW(Some(HWND(notify as _)), MESSAGE_ELEMENTS, WPARAM(0), Default::default());
                }
            }
        });
        Elements { requests, found }
    }
}

fn nested_elements(automation: &IUIAutomation, window: isize, point: POINT) -> windows::core::Result<Vec<Rect>> {
    unsafe {
        let started = Instant::now();
        let cache = automation.CreateCacheRequest()?;
        cache.AddProperty(UIA_BoundingRectanglePropertyId)?;
        let condition = automation.ControlViewCondition()?;
        let mut element = automation.ElementFromHandleBuildCache(HWND(window as _), &cache)?;
        let mut found = Vec::new();
        while found.len() < 40 && started.elapsed() < Duration::from_millis(1500) {
            let children = element.FindAllBuildCache(TreeScope_Children, &condition, &cache)?;
            let mut best = None;
            for index in 0..children.Length()?.min(2000) {
                let child = children.GetElement(index)?;
                let rect = Rect::from(child.CachedBoundingRectangle().unwrap_or_default());
                if rect.contains(point) && best.as_ref().is_none_or(|(area, _, _)| rect.area() < *area) {
                    best = Some((rect.area(), rect, child));
                }
            }
            let Some((_, rect, child)) = best else { break };
            found.push(rect);
            element = child;
        }
        Ok(found)
    }
}

struct State {
    snapshot: Rc<Snapshot>,
    pick: Pick,
    magnifier: bool,
    dimmed: Bitmap,
    back: Bitmap,
    cursor: POINT,
    /// Góc đầu của vùng đang kéo.
    start: Option<POINT>,
    /// Bấm rồi thả tại chỗ: góc thứ hai chọn bằng lần bấm sau.
    two_clicks: bool,
    path: Vec<POINT>,
    size: (i32, i32),
    parts: Vec<Rect>,
    elements: Option<Elements>,
    /// Khung lồng nhau dưới con trỏ, từ trong ra ngoài.
    candidates: Vec<Rect>,
    level: usize,
    /// Khung người dùng đã chọn bằng con lăn: giữ tới khi con trỏ ra ngoài.
    locked: Option<Rect>,
    result: Option<Selection>,
    scale: f32,
}

/// Hiện màn phủ và chờ người dùng chọn. `None` nếu bị huỷ.
pub fn pick(snapshot: &Rc<Snapshot>, pick: Pick, magnifier: bool) -> Result<Option<Selection>> {
    let bounds = snapshot.bounds();
    let mut dimmed = Bitmap::new(bounds.width(), bounds.height())?;
    dimmed.copy_from(snapshot.bitmap.dc, 0, 0);
    if !matches!(pick, Pick::Color | Pick::Crosshair) {
        dimmed.data_mut().par_chunks_mut(1 << 16).for_each(|chunk| chunk.iter_mut().for_each(|v| *v = ((*v as u32 * 150) >> 8) as u8));
    }
    let size = match pick {
        Pick::Fixed { width, height } => (width.clamp(1, bounds.width()), height.clamp(1, bounds.height())),
        _ => (0, 0),
    };
    let cursor = screen::cursor_position();
    let state = Rc::new(RefCell::new(State {
        snapshot: Rc::clone(snapshot),
        pick,
        magnifier: magnifier || matches!(pick, Pick::Color | Pick::Crosshair),
        dimmed,
        back: Bitmap::new(bounds.width(), bounds.height())?,
        cursor,
        start: None,
        two_clicks: false,
        path: Vec::new(),
        size,
        parts: Vec::new(),
        elements: None,
        candidates: Vec::new(),
        level: 0,
        locked: None,
        result: None,
        scale: screen::monitor_at(cursor).scale,
    }));

    let shared = Rc::clone(&state);
    let window = Window::new("Ctrl-Alt-Kit", WS_EX_TOPMOST | WS_EX_TOOLWINDOW, WS_POPUP, bounds, move |window, message, wide, long| {
        shared.borrow_mut().message(window, message, wide, mouse_point(long))
    })?;
    {
        let mut state = state.borrow_mut();
        if pick == Pick::Object {
            state.elements = Some(Elements::start(window.0));
        }
        state.moved(cursor);
    }
    unsafe {
        SetWindowPos(window.0, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW)?;
        let _ = SetForegroundWindow(window.0);
        let _ = SetFocus(Some(window.0));
        SetTimer(Some(window.0), 1, 30, None);
    }
    run_loop();
    drop(window);
    let result = state.borrow_mut().result.take();
    Ok(result)
}

fn pressed(key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

impl State {
    fn message(&mut self, window: HWND, message: u32, wide: WPARAM, mouse: POINT) -> Option<LRESULT> {
        let origin = self.snapshot.origin;
        let point = POINT { x: mouse.x + origin.x, y: mouse.y + origin.y };
        let redraw = || unsafe {
            let _ = InvalidateRect(Some(window), None, false);
        };
        match message {
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_SETCURSOR => unsafe {
                SetCursor(LoadCursorW(None, IDC_CROSS).ok());
                return Some(LRESULT(1));
            },
            WM_PAINT => unsafe {
                self.draw();
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                let _ = BitBlt(dc, 0, 0, self.back.width, self.back.height, Some(self.back.dc), 0, 0, SRCCOPY);
                let _ = EndPaint(window, &paint);
            },
            // Phòng khi cửa sổ không nhận được bàn phím.
            WM_TIMER => {
                if unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0 {
                    quit();
                }
            }
            WM_MOUSEMOVE => {
                if point != self.cursor {
                    self.moved(point);
                    redraw();
                }
            }
            MESSAGE_ELEMENTS => {
                self.refresh_candidates();
                redraw();
            }
            WM_MOUSEWHEEL => {
                let up = (wide.0 >> 16) as i16 > 0;
                self.wheel(up);
                redraw();
            }
            WM_LBUTTONDOWN => {
                self.press(point);
                unsafe { SetCapture(window) };
                redraw();
            }
            WM_LBUTTONUP => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.release(point);
                redraw();
            }
            WM_RBUTTONUP => {
                if !self.reset() {
                    quit();
                }
                redraw();
            }
            WM_KEYUP if wide.0 == VK_CONTROL.0 as usize && !self.parts.is_empty() => self.finish_parts(),
            WM_KEYDOWN => {
                self.key(wide.0 as u16);
                redraw();
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    /// Bỏ phần đang chọn dở. Trả `false` nếu chưa chọn gì.
    fn reset(&mut self) -> bool {
        let active = self.start.is_some() || !self.path.is_empty() || !self.parts.is_empty();
        self.start = None;
        self.two_clicks = false;
        self.path.clear();
        self.parts.clear();
        active
    }

    fn key(&mut self, key: u16) {
        let step = if pressed(VK_CONTROL) { 10 } else { 1 };
        let (dx, dy) = match key {
            k if k == VK_LEFT.0 => (-step, 0),
            k if k == VK_RIGHT.0 => (step, 0),
            k if k == VK_UP.0 => (0, -step),
            k if k == VK_DOWN.0 => (0, step),
            _ => (0, 0),
        };
        if (dx, dy) != (0, 0) {
            if pressed(VK_SHIFT) && matches!(self.pick, Pick::Fixed { .. }) {
                let bounds = self.snapshot.bounds();
                self.size = ((self.size.0 + dx).clamp(1, bounds.width()), (self.size.1 + dy).clamp(1, bounds.height()));
            } else {
                unsafe {
                    let _ = SetCursorPos(self.cursor.x + dx, self.cursor.y + dy);
                }
            }
            return;
        }
        match key {
            k if k == VK_ESCAPE.0 => quit(),
            k if k == VK_BACK.0 || (k == VK_Z.0 && pressed(VK_CONTROL)) => {
                self.reset();
            }
            k if k == VK_RETURN.0 || k == VK_SPACE.0 => {
                if !self.parts.is_empty() {
                    self.finish_parts();
                } else if self.start.is_none() && matches!(self.pick, Pick::Region | Pick::Freehand) {
                    self.press(self.cursor);
                    self.two_clicks = self.pick == Pick::Region;
                } else {
                    self.press(self.cursor);
                    self.two_clicks = false;
                    self.finish(self.cursor);
                }
            }
            // Đổi sang góc đối diện để chỉnh lại góc đầu.
            k if k == VK_TAB.0 => {
                if let Some(start) = self.start {
                    self.start = Some(self.cursor);
                    self.cursor = start;
                    unsafe {
                        let _ = SetCursorPos(start.x, start.y);
                    }
                }
            }
            _ => {}
        }
    }

    fn moved(&mut self, point: POINT) {
        self.cursor = point;
        if self.pick == Pick::Freehand && self.start.is_some() && self.path.last() != Some(&point) {
            self.path.push(point);
        }
        if self.pick == Pick::Object && self.start.is_none() {
            self.refresh_candidates();
            if let (Some(elements), Some(window)) = (&self.elements, self.top_window()) {
                let _ = elements.requests.send((window.handle, point));
            }
        }
    }

    fn top_window(&self) -> Option<&WindowInfo> {
        self.snapshot.windows.iter().find(|w| w.rect.contains(self.cursor))
    }

    fn refresh_candidates(&mut self) {
        let point = self.cursor;
        let previous = self.current_object();
        let mut list = Vec::new();
        if let Some(elements) = &self.elements {
            if let Some((_, rects)) = &*elements.found.lock().unwrap_or_else(|e| e.into_inner()) {
                list.extend(rects.iter().copied());
            }
        }
        let bounds = self.snapshot.bounds();
        if let Some(window) = self.top_window() {
            list.extend(window.children.iter().copied());
            list.iter_mut().for_each(|r| *r = r.intersect(&window.rect));
            list.push(window.rect);
        }
        list.push(screen::monitor_at(point).rect.intersect(&bounds));
        // Vùng quá nhỏ hầu như là nhiễu.
        list.retain(|r| r.contains(point) && r.width() >= 6 && r.height() >= 6);
        list.sort_by_key(|r| r.area());
        list.dedup();
        self.candidates = list;
        self.level = 0;
        if let Some(locked) = self.locked.filter(|r| r.contains(point)) {
            self.level = self.candidates.iter().position(|r| *r == locked).unwrap_or(0);
            if self.candidates.get(self.level) != Some(&locked) {
                self.locked = previous.filter(|r| r.contains(point));
            }
        } else {
            self.locked = None;
        }
    }

    fn current_object(&self) -> Option<Rect> {
        self.locked.or_else(|| self.candidates.get(self.level).copied())
    }

    fn wheel(&mut self, up: bool) {
        match self.pick {
            Pick::Object if !self.candidates.is_empty() => {
                let level = self.locked.and_then(|r| self.candidates.iter().position(|c| *c == r)).unwrap_or(self.level);
                self.level = if up { (level + 1).min(self.candidates.len() - 1) } else { level.saturating_sub(1) };
                self.locked = self.candidates.get(self.level).copied();
            }
            Pick::Fixed { .. } => {
                let k = if up { 1.05 } else { 1.0 / 1.05 };
                let bounds = self.snapshot.bounds();
                self.size = (
                    ((self.size.0 as f32 * k).round() as i32).clamp(1, bounds.width()),
                    ((self.size.1 as f32 * k).round() as i32).clamp(1, bounds.height()),
                );
            }
            _ => {}
        }
    }

    fn press(&mut self, point: POINT) {
        self.cursor = point;
        if self.two_clicks {
            return;
        }
        self.start = Some(point);
        if self.pick == Pick::Freehand {
            self.path = vec![point];
        }
    }

    fn dragged(&self) -> Option<Rect> {
        let rect = Rect::from_points(self.start?, self.cursor);
        (rect.width() > 4 || rect.height() > 4).then_some(rect)
    }

    fn release(&mut self, point: POINT) {
        self.cursor = point;
        let Some(start) = self.start else { return };
        match self.pick {
            // Bấm một cái rồi thả: chờ lần bấm thứ hai cho góc còn lại.
            Pick::Region if !self.two_clicks && self.dragged().is_none() => self.two_clicks = true,
            Pick::Object if self.dragged().is_none() && pressed(VK_CONTROL) => {
                self.start = None;
                if let Some(rect) = self.current_object() {
                    match self.parts.iter().position(|r| *r == rect) {
                        Some(index) => {
                            self.parts.remove(index);
                        }
                        None => self.parts.push(rect),
                    }
                }
            }
            _ => {
                let _ = start;
                self.finish(point);
            }
        }
    }

    fn finish_parts(&mut self) {
        let rect = self.parts.iter().copied().reduce(|a, b| a.union(&b)).unwrap_or_default();
        self.result = Some(Selection { rect, parts: std::mem::take(&mut self.parts), ..self.describe() });
        quit();
    }

    fn describe(&self) -> Selection {
        let window = self.top_window();
        Selection {
            window: window.map(|w| w.handle),
            title: window.map(|w| w.title.clone()).unwrap_or_default(),
            point: self.cursor,
            color: self.snapshot.color_at(self.cursor),
            ..Default::default()
        }
    }

    fn fixed_rect(&self) -> Rect {
        Rect::new(self.cursor.x - self.size.0 / 2, self.cursor.y - self.size.1 / 2, self.size.0, self.size.1)
            .keep_inside(&self.snapshot.bounds())
    }

    fn finish(&mut self, point: POINT) {
        let mut selection = self.describe();
        match self.pick {
            Pick::Region => {
                let Some(start) = self.start else { return };
                selection.rect = Rect::from_points(start, point);
            }
            Pick::Object => {
                let Some(rect) = self.dragged().or_else(|| self.current_object()) else { return };
                selection.rect = rect;
            }
            Pick::Fixed { .. } => selection.rect = self.fixed_rect(),
            Pick::Freehand => {
                if self.path.len() < 3 {
                    self.reset();
                    return;
                }
                selection.rect = self.path.iter().map(|p| Rect::new(p.x, p.y, 1, 1)).reduce(|a, b| a.union(&b)).unwrap_or_default();
                selection.polygon = std::mem::take(&mut self.path);
            }
            Pick::Color | Pick::Crosshair => selection.rect = Rect::new(point.x, point.y, 1, 1),
        }
        selection.rect = selection.rect.intersect(&self.snapshot.bounds());
        if selection.rect.is_empty() {
            return;
        }
        self.result = Some(selection);
        quit();
    }

    fn draw(&mut self) {
        let origin = self.snapshot.origin;
        let local = |r: Rect| r.offset(-origin.x, -origin.y);
        let dc = self.back.dc;
        self.back.copy_from(self.dimmed.dc, 0, 0);
        let reveal = |r: Rect| unsafe {
            let r = local(r);
            let _ = BitBlt(dc, r.left, r.top, r.width(), r.height(), Some(self.snapshot.bitmap.dc), r.left, r.top, SRCCOPY);
        };
        let thick = (2.0 * self.scale).round() as i32;

        let current = match self.pick {
            Pick::Region => self.start.map(|s| Rect::from_points(s, self.cursor)),
            Pick::Object => self.dragged().or_else(|| self.current_object()),
            Pick::Fixed { .. } => Some(self.fixed_rect()),
            _ => None,
        };
        for part in &self.parts {
            reveal(*part);
            outline(dc, local(*part), thick, ACCENT);
        }
        if let Some(rect) = current {
            reveal(rect);
            outline(dc, local(rect), thick, ACCENT);
        }

        let cursor = POINT { x: self.cursor.x - origin.x, y: self.cursor.y - origin.y };
        if self.pick == Pick::Freehand {
            for pair in self.path.windows(2) {
                line(dc, pair[0], pair[1], origin, thick);
            }
        }
        if matches!(self.pick, Pick::Region | Pick::Crosshair) && !(self.pick == Pick::Region && self.start.is_some()) {
            fill(dc, Rect::new(cursor.x, 0, 1, self.back.height), ACCENT);
            fill(dc, Rect::new(0, cursor.y, self.back.width, 1), ACCENT);
        }

        let mut lines = Vec::new();
        if let Some(rect) = current {
            lines.push(format!("{} × {}", rect.width(), rect.height()));
        }
        if self.magnifier {
            lines.push(format!("X {}  Y {}", self.cursor.x, self.cursor.y));
            let [r, g, b] = self.snapshot.color_at(self.cursor);
            lines.push(format!("#{r:02X}{g:02X}{b:02X}  ({r}, {g}, {b})"));
        }
        self.draw_info(dc, cursor, &lines);
        self.draw_hint(dc);
    }

    /// Kính lúp và thông số cạnh con trỏ, tự né mép màn hình.
    fn draw_info(&self, dc: HDC, cursor: POINT, lines: &[String]) {
        if lines.is_empty() {
            return;
        }
        let px = |v: f32| (v * self.scale).round() as i32;
        let font = Font::new(px(14.0));
        let _selected = font.select(dc);
        let text_width = lines.iter().map(|l| text_size(dc, l).0).max().unwrap_or(0);
        let line_height = text_size(dc, "X").1;
        const CELLS: i32 = 17;
        let cell = px(8.0).max(6);
        let lens = if self.magnifier { CELLS * cell } else { 0 };
        let pad = px(6.0);
        let (width, height) = (lens.max(text_width + pad * 2), lens + line_height * lines.len() as i32 + pad);
        let monitor = screen::monitor_at(self.cursor).rect.offset(-self.snapshot.origin.x, -self.snapshot.origin.y);
        let gap = px(22.0);
        let x = if cursor.x + gap + width > monitor.right { cursor.x - gap - width } else { cursor.x + gap };
        let y = if cursor.y + gap + height > monitor.bottom { cursor.y - gap - height } else { cursor.y + gap };
        let frame = Rect::new(x, y, width, height);
        fill(dc, frame, COLORREF(0x0020_2020));
        if lens > 0 {
            let left = x + (width - lens) / 2;
            unsafe {
                SetStretchBltMode(dc, COLORONCOLOR);
                let _ = StretchBlt(
                    dc, left, y, lens, lens, Some(self.snapshot.bitmap.dc), cursor.x - CELLS / 2, cursor.y - CELLS / 2, CELLS, CELLS, SRCCOPY,
                );
            }
            let middle = Rect::new(left + CELLS / 2 * cell, y + CELLS / 2 * cell, cell, cell);
            outline(dc, middle, 1, COLORREF(0x00ff_ffff));
            outline(dc, Rect { left: middle.left - 1, top: middle.top - 1, right: middle.right + 1, bottom: middle.bottom + 1 }, 1, COLORREF(0));
        }
        for (index, text) in lines.iter().enumerate() {
            draw_text(dc, text, x + pad, y + lens + pad / 2 + line_height * index as i32, COLORREF(0x00ff_ffff));
        }
        outline(dc, frame, 1, COLORREF(0x0080_8080));
    }

    fn draw_hint(&self, dc: HDC) {
        let text = match self.pick {
            Pick::Region => tr(
                "Drag, or click two corners.  Arrows: move 1 px  ·  Tab: other corner  ·  Ctrl+Z: start over  ·  Esc: cancel",
                "Kéo chuột, hoặc bấm hai góc.  Mũi tên: dời 1 px  ·  Tab: đổi góc  ·  Ctrl+Z: chọn lại  ·  Esc: huỷ",
            ),
            Pick::Freehand => tr("Draw around the area.  Esc: cancel", "Giữ chuột và khoanh vùng cần chụp.  Esc: huỷ"),
            Pick::Fixed { .. } => tr(
                "Click to capture.  Shift+arrows or wheel: resize  ·  Esc: cancel",
                "Bấm để chụp.  Shift+mũi tên hoặc con lăn: đổi cỡ  ·  Esc: huỷ",
            ),
            Pick::Object => tr(
                "Click an object, or drag a region.  Wheel: larger or smaller  ·  Ctrl+click: several  ·  Esc: cancel",
                "Bấm vào đối tượng, hoặc kéo để khoanh vùng.  Con lăn: rộng hơn hoặc hẹp hơn  ·  Ctrl+bấm: chọn nhiều  ·  Esc: huỷ",
            ),
            Pick::Color => tr("Click to copy the color.  Arrows: move 1 px  ·  Esc: close", "Bấm để chép mã màu.  Mũi tên: dời 1 px  ·  Esc: đóng"),
            Pick::Crosshair => tr("Click to copy the coordinates.  Esc: close", "Bấm để chép toạ độ.  Esc: đóng"),
        };
        if self.start.is_some() {
            return;
        }
        let px = |v: f32| (v * self.scale).round() as i32;
        let monitor = screen::monitor_at(self.cursor).rect;
        // Né sang mép dưới khi con trỏ đang ở phía trên.
        let near_top = self.cursor.y - monitor.top < px(140.0);
        let monitor = monitor.offset(-self.snapshot.origin.x, -self.snapshot.origin.y);
        let font = Font::new(px(15.0));
        let _selected = font.select(dc);
        let (width, height) = text_size(dc, text);
        let (width, height) = (width + px(24.0), height + px(12.0));
        let x = (monitor.left + monitor.right - width) / 2;
        let y = if near_top { monitor.bottom - height - px(60.0) } else { monitor.top + px(24.0) };
        fill(dc, Rect::new(x, y, width, height), COLORREF(0x0020_2020));
        outline(dc, Rect::new(x, y, width, height), 1, COLORREF(0x0080_8080));
        draw_text(dc, text, x + px(12.0), y + px(6.0), COLORREF(0x00ff_ffff));
    }
}

fn fill(dc: HDC, rect: Rect, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, &RECT::from(rect), brush);
        let _ = DeleteObject(brush.into());
    }
}

fn outline(dc: HDC, r: Rect, thick: i32, color: COLORREF) {
    fill(dc, Rect { bottom: r.top + thick, ..r }, color);
    fill(dc, Rect { top: r.bottom - thick, ..r }, color);
    fill(dc, Rect { right: r.left + thick, ..r }, color);
    fill(dc, Rect { left: r.right - thick, ..r }, color);
}

fn line(dc: HDC, a: POINT, b: POINT, origin: POINT, thick: i32) {
    let steps = (b.x - a.x).abs().max((b.y - a.y).abs()).max(1);
    for i in 0..=steps {
        let x = a.x + (b.x - a.x) * i / steps - origin.x;
        let y = a.y + (b.y - a.y) * i / steps - origin.y;
        fill(dc, Rect::new(x, y, thick, thick), ACCENT);
    }
}

struct Font(windows::Win32::Graphics::Gdi::HFONT);

struct Selected(HDC, windows::Win32::Graphics::Gdi::HGDIOBJ);

impl Font {
    fn new(height: i32) -> Font {
        let face = match lang::current() {
            Language::Japanese => w!("Yu Gothic UI"),
            Language::Korean => w!("Malgun Gothic"),
            Language::SimplifiedChinese => w!("Microsoft YaHei UI"),
            Language::TraditionalChinese => w!("Microsoft JhengHei UI"),
            _ => w!("Segoe UI"),
        };
        Font(unsafe {
            CreateFontW(
                -height, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
                DEFAULT_PITCH.0 as u32, face,
            )
        })
    }

    fn select(&self, dc: HDC) -> Selected {
        Selected(dc, unsafe { SelectObject(dc, self.0.into()) })
    }
}

impl Drop for Selected {
    fn drop(&mut self) {
        unsafe { SelectObject(self.0, self.1) };
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

fn text_size(dc: HDC, text: &str) -> (i32, i32) {
    let mut size = Default::default();
    unsafe {
        let _ = GetTextExtentPoint32W(dc, &HSTRING::from(text), &mut size);
    }
    (size.cx, size.cy)
}

fn draw_text(dc: HDC, text: &str, x: i32, y: i32, color: COLORREF) {
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color);
        let _ = TextOutW(dc, x, y, &HSTRING::from(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freehand_mask_keeps_only_the_inside() {
        let mut image = RgbaImage::from_pixel(100, 100, image::Rgba([9, 9, 9, 255]));
        let polygon = [(150, 200), (199, 299), (100, 299)].map(|(x, y)| POINT { x, y });
        mask_polygon(&mut image, &polygon, Rect::new(100, 200, 100, 100));
        assert_eq!(image.get_pixel(50, 60)[3], 255);
        assert_eq!(image.get_pixel(5, 10)[3], 0);
        assert_eq!(image.get_pixel(95, 10)[3], 0);
        let kept = image.pixels().filter(|p| p[3] > 0).count();
        assert!((4700..5100).contains(&kept), "{kept}");
    }
}
