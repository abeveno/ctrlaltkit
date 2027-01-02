//! Thanh công cụ nổi thường trú: nút chụp, phím tắt, khay hệ thống và tự ẩn ở mép trên màn hình.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_LBUTTON,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, HDROP, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, HWND_TOPMOST, LoadIconW, PostMessageW, RegisterWindowMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos,
    WM_APP, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DROPFILES, WM_HOTKEY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP, WM_TIMER,
    WS_EX_ACCEPTFILES, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::annotate::render_svg;
use crate::capture::{self, Captured, Notice};
use crate::config::{Config, Destination, Mode};
use crate::screen::{self, Monitor, Rect};
use crate::tools::{self, EditAction, Menu, drag_window, position, toast};
use crate::window::{Seat, Window, layered, mouse_point, paint_layered, quit, run_loop};
use crate::{icons, output, tr};

const TITLE: PCWSTR = w!("FileConverterCapturePanel");
const MESSAGE_RUN: u32 = WM_APP + 10;
const MESSAGE_RELOAD: u32 = WM_APP + 11;
const MESSAGE_DONE: u32 = WM_APP + 12;
const MESSAGE_TRAY: u32 = WM_APP + 13;

/// Bề cao phần còn ló ra khi thanh đã ẩn.
const STRIP: i32 = 3;

/// Thời gian thanh đứng yên khi người dùng vừa mở, đủ để thấy nó ở đâu trước khi nó trượt lên.
const WELCOME: Duration = Duration::from_secs(5);

type FilesAction = Arc<dyn Fn(&[PathBuf]) + Send + Sync>;

/// Việc mà ứng dụng chính làm thay, vì thư viện này không biết gì về cửa sổ chỉnh sửa.
#[derive(Clone)]
pub struct Actions {
    pub edit: EditAction,
    pub open_files: FilesAction,
    pub open_editor: Arc<dyn Fn() + Send + Sync>,
    pub settings: Arc<dyn Fn() + Send + Sync>,
    pub record: Arc<dyn Fn() + Send + Sync>,
    pub converter: Arc<dyn Fn() + Send + Sync>,
    pub command: Arc<dyn Fn() + Send + Sync>,
    /// Thêm mục của ứng dụng chính vào menu, với mã từ `EXTRA` trở lên.
    pub extra_menu: Arc<dyn Fn(&Menu) + Send + Sync>,
    pub extra_command: Arc<dyn Fn(usize) + Send + Sync>,
}

/// Mã menu đầu tiên dành cho ứng dụng chính.
pub const EXTRA: usize = 1000;

fn existing() -> Option<HWND> {
    unsafe { FindWindowW(PCWSTR::null(), TITLE) }.ok().filter(|w| !w.is_invalid())
}

/// Mã tiến trình của thanh công cụ đang chạy.
pub fn process() -> Option<u32> {
    let mut process = 0;
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(existing()?, Some(&mut process)) };
    (process != 0).then_some(process)
}

fn post(message: u32, value: usize) -> bool {
    existing().is_some_and(|window| unsafe { PostMessageW(Some(window), message, WPARAM(value), LPARAM(0)) }.is_ok())
}

/// Nhờ thanh công cụ đang chạy thực hiện một lần chụp. `false` nếu nó chưa chạy.
pub fn request(mode: Mode) -> bool {
    post(MESSAGE_RUN, mode as usize)
}

/// Báo cho thanh công cụ đọc lại thiết lập.
pub fn reload() {
    post(MESSAGE_RELOAD, 0);
}

pub fn is_running() -> bool {
    existing().is_some()
}

pub fn close() {
    post(WM_CLOSE, 0);
}

static BUSY: AtomicBool = AtomicBool::new(false);
static AUTOMATIC: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Mode(Mode),
    Editor,
    Output,
    Menu,
}

impl Button {
    fn icon(self) -> &'static str {
        match self {
            Button::Mode(mode) => icons::mode(mode),
            Button::Editor => icons::EDITOR,
            Button::Output => icons::OUTPUT,
            Button::Menu => icons::MENU,
        }
    }
}

struct Panel {
    window: HWND,
    config: Config,
    modified: Option<SystemTime>,
    actions: Actions,
    buttons: Vec<Button>,
    hover: Option<usize>,
    hover_since: Instant,
    pressed: Option<usize>,
    tooltip: Option<Notice>,
    /// Vị trí khi hiện đủ.
    home: POINT,
    /// 0 là hiện hết, 1 là ẩn hết.
    hidden: f32,
    target: f32,
    outside_since: Option<Instant>,
    inside_since: Option<Instant>,
    /// Chưa tự ẩn trước lúc này.
    stay_until: Option<Instant>,
    /// Ẩn hẳn: cửa sổ toàn màn hình đang che hoặc đang quay.
    suspended: bool,
    failed_keys: Vec<String>,
    taskbar_created: u32,
}

/// Chạy tới khi người dùng thoát. Trả về ngay nếu thanh công cụ đã chạy ở tiến trình khác.
/// `background` là khởi động cùng Windows: giữ trạng thái ẩn hiện của lần trước.
pub fn run(actions: Actions, background: bool) -> Result<()> {
    let tell = || existing().is_some() && (background || post(MESSAGE_RUN, usize::MAX));
    if tell() {
        return Ok(());
    }
    let Some(_seat) = Seat::take("FileConverterCapturePanel", tell) else { return Ok(()) };
    crate::annotate::preload_fonts();
    let mut config = Config::load();
    if !background {
        config.panel.visible = true;
    }
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let shared: Rc<RefCell<Option<Panel>>> = Rc::default();
    let handler = Rc::clone(&shared);
    let extended = layered() | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_ACCEPTFILES;
    let title = unsafe { TITLE.to_string() }.unwrap_or_default();
    let window = Window::new(&title, extended, WS_POPUP, Rect::new(0, 0, 1, 1), move |_, message, wide, long| {
        handler.borrow_mut().as_mut()?.message(message, wide, long)
    })?;
    window.hold();
    window.hide_from_capture();
    unsafe { DragAcceptFiles(window.0, true) };

    let now = Instant::now();
    let mut panel = Panel {
        window: window.0,
        config,
        modified: Config::modified(),
        actions,
        buttons: Vec::new(),
        hover: None,
        hover_since: now,
        pressed: None,
        tooltip: None,
        home: POINT::default(),
        hidden: 0.0,
        target: 0.0,
        outside_since: None,
        inside_since: None,
        stay_until: None,
        suspended: false,
        failed_keys: Vec::new(),
        taskbar_created,
    };
    panel.tray(true);
    panel.apply();
    if !background {
        panel.welcome();
    }
    unsafe { SetTimer(Some(window.0), 1, 30, None) };
    let failed = panel.failed_keys.clone();
    *shared.borrow_mut() = Some(panel);
    window.ready();
    if !failed.is_empty() {
        std::thread::spawn(move || {
            let text = tr("These shortcuts are used by another program:", "Các phím tắt này đang bị chương trình khác giữ:");
            toast(&format!("{text} {}", failed.join(", ")), 6000);
        });
    }
    run_loop();
    if let Some(panel) = shared.borrow_mut().take() {
        panel.tray(false);
        panel.unregister_keys();
    }
    Ok(())
}

impl Panel {
    fn monitor(&self) -> Monitor {
        screen::monitor_at(POINT { x: self.home.x + self.size().0 / 2, y: self.home.y + 4 })
    }

    fn scale(&self) -> f32 {
        // Vị trí lưu lại có thể ở màn hình khác, nên lấy theo điểm neo.
        screen::monitor_at(POINT { x: self.home.x + 20, y: self.home.y + 4 }).scale * if self.config.panel.large { 1.3 } else { 1.0 }
    }

    /// Bề rộng, bề cao theo điểm ảnh.
    fn size(&self) -> (i32, i32) {
        let scale = self.scale();
        (((GRIP + self.buttons.len() as f32 * CELL + PAD) * scale) as i32, ((CELL + PAD * 2.0) * scale) as i32)
    }

    /// Đọc thiết lập mới và dựng lại thanh.
    fn apply(&mut self) {
        let panel = &self.config.panel;
        self.buttons = panel.buttons.iter().copied().map(Button::Mode).chain([Button::Editor, Button::Output, Button::Menu]).collect();
        let main = screen::monitor_at(screen::cursor_position());
        let (width, _) = {
            self.home = panel.position.map_or(POINT { x: main.work.left, y: main.work.top }, |(x, y)| POINT { x, y });
            self.size()
        };
        if self.config.panel.position.is_none() {
            self.home.x = main.work.left + (main.work.width() - width) / 2;
        }
        self.keep_on_screen();
        self.register_keys();
        self.hidden = 0.0;
        self.target = 0.0;
        self.outside_since = Some(Instant::now());
        self.redraw();
    }

    fn keep_on_screen(&mut self) {
        let (width, height) = self.size();
        let monitor = self.monitor();
        let rect = Rect::new(self.home.x, self.home.y, width, height).keep_inside(&monitor.rect);
        self.home = POINT { x: rect.left, y: rect.top };
    }

    fn docked(&self) -> bool {
        let monitor = self.monitor();
        self.config.panel.auto_hide && (self.home.y - monitor.rect.top).abs().min((self.home.y - monitor.work.top).abs()) <= 2
    }

    fn unregister_keys(&self) {
        for mode in Mode::ALL {
            unsafe {
                let _ = UnregisterHotKey(Some(self.window), mode as i32 + 1);
            }
        }
    }

    fn register_keys(&mut self) {
        self.unregister_keys();
        self.failed_keys.clear();
        for (mode, key) in &self.config.hotkeys {
            let modifiers = HOT_KEY_MODIFIERS(key.modifiers) | MOD_NOREPEAT;
            if unsafe { RegisterHotKey(Some(self.window), *mode as i32 + 1, modifiers, key.key) }.is_err() {
                self.failed_keys.push(key.text());
            }
        }
    }

    fn tray(&self, add: bool) {
        unsafe {
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.window,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: MESSAGE_TRAY,
                hIcon: GetModuleHandleW(None).ok().and_then(|m| LoadIconW(Some(m.into()), PCWSTR(1 as _)).ok()).unwrap_or_default(),
                ..Default::default()
            };
            for (target, source) in data.szTip.iter_mut().zip("Ctrl-Alt-Kit - Capture".encode_utf16()) {
                *target = source;
            }
            let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &data);
        }
    }

    fn redraw(&mut self) {
        let window = self.window;
        if !self.config.panel.visible || self.suspended {
            self.tooltip = None;
            show(window, false);
            return;
        }
        let scale = self.scale();
        let (width, height) = self.size();
        let (w, h) = (width as f32 / scale, height as f32 / scale);
        let mut body = format!("<rect x=\"0.5\" y=\"0.5\" width=\"{}\" height=\"{}\" rx=\"8\" fill=\"#262a31\" stroke=\"#4a505b\"/>", w - 1.0, h - 1.0);
        for i in 0..3 {
            for j in 0..2 {
                body += &format!("<circle cx=\"{}\" cy=\"{}\" r=\"1.1\" fill=\"#8a919e\"/>", 6.0 + j as f32 * 4.0, h / 2.0 - 5.0 + i as f32 * 5.0);
            }
        }
        for (index, button) in self.buttons.iter().enumerate() {
            let x = GRIP + index as f32 * CELL;
            if self.hover == Some(index) {
                let color = if self.pressed == Some(index) { "#2f7fd6" } else { "#3c434f" };
                body += &format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"5\" fill=\"{color}\"/>", x + 1.0, PAD + 1.0, CELL - 2.0, CELL - 2.0);
            }
            if *button == Button::Editor {
                body += &format!("<path d=\"M{x} {}v{}\" stroke=\"#4a505b\"/>", PAD + 5.0, CELL - 10.0);
            }
            body += &icons::place(button.icon(), x + (CELL - ICON) / 2.0, PAD + (CELL - ICON) / 2.0, ICON, "#e8eaee");
        }
        // Vạch sáng ở đáy là phần còn thấy khi thanh trượt lên.
        if self.docked() {
            body += &format!("<rect x=\"8\" y=\"{}\" width=\"{}\" height=\"2\" rx=\"1\" fill=\"#2f7fd6\"/>", h - 2.5, w - 16.0);
        }
        let slide = ((height - STRIP) as f32 * self.hidden).round() as i32;
        if let Some(pixmap) = render_svg(width as u32, height as u32, scale, &body) {
            // Phần trượt lên bị cắt bỏ, để không lấn sang màn hình phía trên.
            let visible = height - slide;
            let part = resvg::tiny_skia::IntRect::from_xywh(0, slide, width as u32, visible as u32).and_then(|r| pixmap.clone_rect(r));
            let _ = paint_layered(window, self.home, part.as_ref().unwrap_or(&pixmap), 255);
        }
        show(window, true);
    }

    fn button_at(&self, p: POINT) -> Option<usize> {
        let scale = self.scale();
        let (x, y) = (p.x as f32 / scale - GRIP, p.y as f32 / scale);
        let index = (x / CELL).floor();
        (x >= 0.0 && y >= 0.0 && (index as usize) < self.buttons.len()).then_some(index as usize)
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
                    self.redraw();
                }
            }
            WM_LBUTTONDOWN => match self.button_at(mouse_point(long)) {
                Some(index) => {
                    self.pressed = Some(index);
                    self.tooltip = None;
                    self.redraw();
                }
                None => self.drag(),
            },
            WM_LBUTTONUP => {
                let pressed = self.pressed.take();
                let released = self.button_at(mouse_point(long));
                self.redraw();
                if let Some(index) = pressed.filter(|p| released == Some(*p)) {
                    self.click(self.buttons[index]);
                }
            }
            WM_RBUTTONUP => self.menu(),
            WM_HOTKEY => {
                if let Some(mode) = Mode::ALL.get(wide.0.wrapping_sub(1)) {
                    self.start(*mode);
                }
            }
            MESSAGE_RUN => match Mode::ALL.into_iter().find(|m| *m as usize == wide.0) {
                Some(mode) => self.start(mode),
                None => {
                    self.set_visible(true);
                    self.welcome();
                }
            },
            MESSAGE_RELOAD => {
                self.reload();
                self.apply();
            }
            MESSAGE_DONE => self.reload(),
            MESSAGE_TRAY => match long.0 as u32 & 0xffff {
                WM_LBUTTONUP => self.set_visible(!self.config.panel.visible || self.hidden > 0.5),
                WM_RBUTTONUP => self.menu(),
                _ => {}
            },
            WM_DROPFILES => {
                let drop = HDROP(wide.0 as *mut _);
                let files = output::dropped_files(drop);
                unsafe { DragFinish(drop) };
                (self.actions.open_files)(&files);
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.keep_on_screen();
                self.redraw();
            }
            WM_CLOSE => quit(),
            other if other == self.taskbar_created && other != 0 => self.tray(true),
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn reload(&mut self) {
        let visible = self.config.panel.visible;
        self.config = Config::load();
        self.config.panel.visible = visible;
        self.modified = Config::modified();
    }

    fn change(&mut self, change: impl Fn(&mut Config)) {
        change(&mut self.config);
        Config::update(change);
        self.modified = Config::modified();
    }

    fn set_visible(&mut self, visible: bool) {
        self.change(|c| c.panel.visible = visible);
        self.hidden = 0.0;
        self.target = 0.0;
        self.outside_since = Some(Instant::now());
        self.redraw();
    }

    /// Giữ thanh lại một lúc và chỉ cách gọi nó ra, vì sau khi ẩn chỉ còn một vạch mảnh.
    fn welcome(&mut self) {
        if !self.docked() {
            return;
        }
        self.stay_until = Some(Instant::now() + WELCOME);
        let (width, height) = self.size();
        let anchor = POINT { x: self.home.x + width / 2, y: self.home.y + height + 10 };
        std::thread::spawn(move || {
            let text = tr(
                "This toolbar hides by itself. Move the mouse to the top edge of the screen, right here, to bring it back.",
                "Thanh này sẽ tự ẩn. Đưa chuột lên mép trên màn hình, đúng chỗ này, để hiện lại.",
            );
            tools::notice_at(anchor, text, WELCOME.as_millis() as u64);
        });
    }

    fn drag(&mut self) {
        if self.config.panel.locked {
            return;
        }
        drag_window(self.window);
        let place = position(self.window);
        self.home = POINT { x: place.left, y: place.top };
        let monitor = self.monitor();
        // Hút vào mép trên khi thả đủ gần.
        if (self.home.y - monitor.work.top).abs() < 14 || self.home.y < monitor.work.top {
            self.home.y = monitor.work.top;
        }
        self.keep_on_screen();
        let home = (self.home.x, self.home.y);
        self.change(|c| c.panel.position = Some(home));
        self.outside_since = Some(Instant::now());
        self.redraw();
    }

    fn tick(&mut self) {
        self.update_suspended();
        if !self.config.panel.visible || self.suspended {
            return;
        }
        let mouse = screen::cursor_position();
        let (width, height) = self.size();
        let rect = Rect::new(self.home.x, self.home.y, width, height);
        let button_down = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;

        if self.docked() {
            let shown = self.target == 0.0;
            let area = if shown { Rect { left: rect.left - 6, top: rect.top - 6, right: rect.right + 6, bottom: rect.bottom + 10 } } else { Rect { bottom: rect.top + STRIP, ..rect } };
            let elapsed = |since: &mut Option<Instant>, active: bool| -> Duration {
                if !active {
                    *since = None;
                }
                active.then(|| since.get_or_insert_with(Instant::now).elapsed()).unwrap_or_default()
            };
            let inside = area.contains(mouse);
            let out = elapsed(&mut self.outside_since, shown && !inside && !button_down);
            // Kéo file từ Explorer lên mép cũng làm thanh hiện ra.
            let over = elapsed(&mut self.inside_since, !shown && inside);
            let staying = self.stay_until.is_some_and(|t| Instant::now() < t);
            if shown && !staying && out > Duration::from_millis(self.config.panel.hide_delay_ms as u64) {
                self.target = 1.0;
            } else if !shown && inside && over >= Duration::from_millis(self.config.panel.show_delay_ms as u64) {
                self.target = 0.0;
            }
        } else {
            self.target = 0.0;
        }
        if self.hidden != self.target {
            let step = 0.22;
            self.hidden = if self.target > self.hidden { (self.hidden + step).min(self.target) } else { (self.hidden - step).max(self.target) };
            self.redraw();
        }

        if self.hover.is_some() && !rect.contains(mouse) {
            self.hover = None;
            self.tooltip = None;
            self.redraw();
        }
        if let (Some(index), None) = (self.hover, &self.tooltip) {
            if self.hover_since.elapsed() > Duration::from_millis(450) && self.pressed.is_none() && self.hidden == 0.0 {
                self.show_tooltip(index, rect);
            }
        }
    }

    fn update_suspended(&mut self) {
        let recording = self.config.panel.hide_while_recording && crate::record::is_recording();
        let covered = || {
            let Some(window) = capture::foreground_window() else { return false };
            let monitor = self.monitor();
            window != self.window && screen::window_rect(window) == monitor.rect && screen::class_name(window) != "FileConverterCapture"
        };
        let suspended = recording || (self.docked() && self.target == 1.0 && covered());
        if suspended != self.suspended {
            self.suspended = suspended;
            self.redraw();
        }
    }

    fn show_tooltip(&mut self, index: usize, rect: Rect) {
        let text = match self.buttons[index] {
            Button::Mode(mode) => match self.config.hotkey(mode) {
                Some(key) => format!("{}  ({})", mode.name(), key.text()),
                None => mode.name().to_owned(),
            },
            Button::Editor => tr("Open the editor", "Mở trình chỉnh sửa").into(),
            Button::Output => format!("{} {}", tr("Send captures to:", "Đưa ảnh chụp tới:"), self.config.destination.name()),
            Button::Menu => tr("Menu and settings", "Menu và cài đặt").into(),
        };
        let x = rect.left + ((GRIP + (index as f32 + 0.5) * CELL) * self.scale()) as i32;
        self.tooltip = Notice::new(POINT { x, y: rect.bottom + 8 }).ok();
        if let Some(tooltip) = &self.tooltip {
            tooltip.show(&text);
        }
    }

    fn click(&mut self, button: Button) {
        match button {
            Button::Mode(mode) => self.start(mode),
            Button::Editor => (self.actions.open_editor)(),
            Button::Output => {
                let menu = Menu::new();
                self.fill_outputs(&menu);
                let id = menu.show(self.window);
                self.command(id);
            }
            Button::Menu => self.menu(),
        }
    }

    fn fill_outputs(&self, menu: &Menu) {
        for (index, destination) in Destination::ALL.iter().enumerate() {
            menu.item(100 + index, destination.name(), *destination == self.config.destination);
        }
        menu.separator();
        menu.item(1, tr("Always copy to the clipboard too", "Luôn chép thêm vào clipboard"), self.config.copy_always);
        menu.item(2, tr("Add date and time", "Đóng dấu ngày giờ"), self.config.date_stamp);
        menu.item(3, tr("Include the mouse pointer", "Chụp cả con trỏ chuột"), self.config.cursor);
        let delay = Menu::new();
        for seconds in [0, 2, 3, 5, 10, 20] {
            let name = if seconds == 0 { tr("None", "Không").to_owned() } else { format!("{seconds} s") };
            delay.item(200 + seconds as usize, &name, self.config.delay == seconds);
        }
        menu.submenu(tr("Delay before capture", "Chờ trước khi chụp"), delay);
    }

    fn menu(&mut self) {
        let menu = Menu::new();
        let title = |mode: Mode| match self.config.hotkey(mode) {
            Some(key) => format!("{}\t{}", mode.name(), key.text()),
            None => mode.name().to_owned(),
        };
        menu.item(300 + Mode::Command as usize, &title(Mode::Command), false);
        menu.separator();
        for mode in [Mode::ActiveWindow, Mode::Object, Mode::Region, Mode::Freehand, Mode::FullScreen, Mode::Scrolling, Mode::Fixed, Mode::Repeat, Mode::Text, Mode::Clipboard] {
            menu.item(300 + mode as usize, &title(mode), false);
        }
        menu.separator();
        menu.item(300 + Mode::Record as usize, &title(Mode::Record), false);
        let tools = Menu::new();
        for mode in [Mode::ColorPicker, Mode::Magnifier, Mode::Ruler, Mode::Crosshair, Mode::Focus] {
            tools.item(300 + mode as usize, &title(mode), false);
        }
        menu.submenu(tr("Tools", "Công cụ"), tools);
        let outputs = Menu::new();
        self.fill_outputs(&outputs);
        menu.submenu(tr("Output", "Đầu ra"), outputs);
        let interval = if self.config.interval == 0 { 10 } else { self.config.interval };
        menu.item(4, &format!("{} {interval} s", tr("Capture automatically every", "Tự động chụp mỗi")), AUTOMATIC.load(Ordering::Relaxed));
        menu.separator();
        menu.item(5, tr("Hide automatically at the top of the screen", "Tự ẩn ở mép trên màn hình"), self.config.panel.auto_hide);
        menu.item(6, tr("Lock position", "Khoá vị trí"), self.config.panel.locked);
        menu.item(7, tr("Larger buttons", "Nút lớn hơn"), self.config.panel.large);
        menu.item(8, tr("Move to the top center", "Đưa về giữa mép trên"), false);
        if self.config.panel.visible {
            menu.item(9, tr("Hide to the notification area", "Ẩn xuống khay hệ thống"), false);
        } else {
            menu.item(10, tr("Show the toolbar", "Hiện thanh công cụ"), false);
        }
        menu.separator();
        (self.actions.extra_menu)(&menu);
        menu.separator();
        menu.item(11, tr("Open the editor", "Mở trình chỉnh sửa"), false);
        menu.item(12, tr("Open the converter", "Mở trình chuyển đổi file"), false);
        menu.item(13, tr("Settings...", "Cài đặt..."), false);
        menu.item(14, tr("Exit", "Thoát"), false);
        let id = menu.show(self.window);
        drop(menu);
        self.command(id);
    }

    fn command(&mut self, id: usize) {
        match id {
            1 => self.change(|c| c.copy_always = !c.copy_always),
            2 => self.change(|c| c.date_stamp = !c.date_stamp),
            3 => self.change(|c| c.cursor = !c.cursor),
            4 => self.toggle_automatic(),
            5 => {
                self.change(|c| c.panel.auto_hide = !c.panel.auto_hide);
                self.hidden = 0.0;
                self.target = 0.0;
                self.redraw();
            }
            6 => self.change(|c| c.panel.locked = !c.panel.locked),
            7 => {
                self.change(|c| c.panel.large = !c.panel.large);
                self.keep_on_screen();
                self.redraw();
            }
            8 => {
                self.change(|c| c.panel.position = None);
                self.apply();
            }
            9 => self.set_visible(false),
            10 => self.set_visible(true),
            11 => (self.actions.open_editor)(),
            12 => (self.actions.converter)(),
            13 => (self.actions.settings)(),
            14 => quit(),
            100..=199 => {
                if let Some(destination) = Destination::ALL.get(id - 100) {
                    self.change(|c| c.destination = *destination);
                }
            }
            200..=299 => self.change(|c| c.delay = (id - 200) as u32),
            EXTRA.. => (self.actions.extra_command)(id),
            300.. => {
                if let Some(mode) = Mode::ALL.into_iter().find(|m| *m as usize == id - 300) {
                    self.start(mode);
                }
            }
            _ => {}
        }
        // Giữ nguyên lựa chọn mà người dùng vừa đổi, không tự ẩn ngay.
        self.outside_since = Some(Instant::now());
    }

    fn start(&mut self, mode: Mode) {
        self.tooltip = None;
        if mode == Mode::TogglePanel {
            let hidden = !self.config.panel.visible || self.hidden > 0.5;
            return self.set_visible(hidden);
        }
        if mode == Mode::Command {
            return (self.actions.command)();
        }
        if Config::modified() != self.modified {
            self.reload();
        }
        if mode == Mode::Record {
            return (self.actions.record)();
        }
        if BUSY.swap(true, Ordering::SeqCst) {
            return;
        }
        let (config, actions, window) = (self.config.clone(), self.actions.clone(), self.window.0 as isize);
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| perform(mode, &config, &actions)));
            BUSY.store(false, Ordering::SeqCst);
            unsafe {
                let _ = PostMessageW(Some(HWND(window as _)), MESSAGE_DONE, WPARAM(0), LPARAM(0));
            }
            if let Ok(Err(error)) = result {
                toast(&format!("{error:#}"), 4500);
            }
        });
    }

    /// Chụp lặp lại vùng gần nhất (hoặc toàn màn hình) và lưu ra file.
    fn toggle_automatic(&mut self) {
        if AUTOMATIC.fetch_xor(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(|| {
            let mut count = 0;
            while AUTOMATIC.load(Ordering::SeqCst) {
                let config = Config { delay: 0, ..Config::load() };
                let mode = if config.last_region.is_some() { Mode::Repeat } else { Mode::FullScreen };
                let saved = capture::run(mode, &config).and_then(|c| c.context("no picture")).and_then(|c| output::save_automatically(&c.image, &c.title, &config));
                match saved {
                    Ok(path) if count == 0 => toast(&format!("{} {}", tr("Saving to", "Đang lưu vào"), path.parent().unwrap_or(&path).display()), 2500),
                    Ok(_) => {}
                    Err(error) => {
                        AUTOMATIC.store(false, Ordering::SeqCst);
                        toast(&format!("{error:#}"), 4500);
                        return;
                    }
                }
                count += 1;
                let wait = Duration::from_secs(if config.interval == 0 { 10 } else { config.interval } as u64);
                let end = Instant::now() + wait;
                while Instant::now() < end && AUTOMATIC.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            toast(&format!("{} {count}", tr("Automatic captures:", "Số ảnh đã tự chụp:")), 2500);
        });
    }
}

const GRIP: f32 = 16.0;
const CELL: f32 = 34.0;
const PAD: f32 = 4.0;
const ICON: f32 = 21.0;

fn show(window: HWND, visible: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};
    unsafe {
        if IsWindowVisible(window).as_bool() != visible {
            let _ = ShowWindow(window, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            if visible {
                let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

/// Thực hiện một chế độ rồi đưa kết quả tới nơi đã chọn.
pub fn perform(mode: Mode, config: &Config, actions: &Actions) -> Result<()> {
    let _com = fc_engine::platform::ComGuard::multithreaded();
    match mode {
        Mode::ColorPicker => return tools::color_picker(config),
        Mode::Magnifier => return tools::magnifier(),
        Mode::Ruler => return tools::ruler(),
        Mode::Crosshair => return tools::crosshair(),
        Mode::Focus => return tools::focus(),
        _ => {}
    }
    let Some(captured) = capture::run(mode, config)? else { return Ok(()) };
    if let Some(region) = captured.region.filter(|_| mode != Mode::Repeat) {
        Config::update(|c| c.last_region = Some((mode, region)));
    }
    deliver(captured, config, actions)
}

fn deliver(captured: Captured, config: &Config, actions: &Actions) -> Result<()> {
    if captured.mode == Mode::Text {
        let text = crate::ocr::recognize(&captured.image, "")?;
        if text.is_empty() {
            toast(tr("No text was found.", "Không tìm thấy chữ."), 2500);
        } else {
            output::copy_text(&text)?;
            let preview: String = text.lines().next().unwrap_or_default().chars().take(60).collect();
            toast(&format!("{} {preview}", tr("Text copied:", "Đã chép chữ:")), 2500);
        }
        return Ok(());
    }
    let image = if config.date_stamp { capture::stamp_date(&captured.image) } else { captured.image.clone() };
    if let Err(error) = send(&image, &captured, config, actions) {
        // Ổ đầy, không có Word, clipboard bị giữ...: mở ảnh ra để người dùng còn lưu được.
        if config.destination != Destination::Editor {
            (actions.edit)(&image, &captured.title);
        }
        return Err(error);
    }
    if let Some(warning) = captured.warning {
        toast(warning, 4000);
    }
    Ok(())
}

/// Đưa ảnh đã chụp tới nơi đã chọn.
fn send(image: &image::RgbaImage, captured: &Captured, config: &Config, actions: &Actions) -> Result<()> {
    if config.copy_always {
        output::copy_image(image)?;
    }
    use fc_engine::office::OfficeApp;
    match config.destination {
        Destination::Editor => (actions.edit)(image, &captured.title),
        Destination::Clipboard => {
            output::copy_image(image)?;
            toast(tr("Copied to the clipboard.", "Đã chép vào clipboard."), 1500);
        }
        Destination::File => {
            let path = output::save_automatically(image, &captured.title, config)?;
            toast(&format!("{} {}", tr("Saved:", "Đã lưu:"), path.display()), 2500);
        }
        Destination::Pin => {
            let (edit, title) = (Arc::clone(&actions.edit), captured.title.clone());
            let at = captured.region.filter(|_| captured.mode != Mode::Scrolling).map(|r| POINT { x: r.left - 1, y: r.top - 1 });
            tools::pin_in_background(image.clone(), title, at, edit);
        }
        Destination::Printer => drop(output::print(None, image, &captured.title)?),
        Destination::Email => output::email(&output::temporary_png(image)?)?,
        Destination::Word => output::send_to_office(image, OfficeApp::Word)?,
        Destination::Excel => output::send_to_office(image, OfficeApp::Excel)?,
        Destination::PowerPoint => output::send_to_office(image, OfficeApp::PowerPoint)?,
        Destination::ExternalEditor => output::open_external(image, &config.external_editor)?,
    }
    Ok(())
}
