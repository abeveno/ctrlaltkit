//! Chương trình nền nhỏ cho việc đổi phím và giữ máy thức. Chỉ chạy khi có việc, tự thoát khi hết việc.
//!
//! Tách khỏi thanh chụp màn hình để ai không dùng thanh đó vẫn đổi phím được, và để một việc nặng bên kia không làm chậm bàn phím.

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use fc_capture::panel;
use fc_capture::screen::{self, Rect};
use fc_capture::tools::{Menu, toast};
use fc_capture::tr;
use fc_capture::window::{Window, quit, run_loop};
use fc_keys::config::now;
use fc_keys::engine::Act;
use fc_keys::hook::{self, Hook};
use fc_keys::{Config, Mode, awake};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, LoadIconW, PostMessageW, RegisterWindowMessageW, SW_SHOWNORMAL, SetTimer, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_ENDSESSION, WM_LBUTTONUP,
    WM_RBUTTONUP, WM_TIMER, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::capture;
use crate::launch::{launch, start};

const MESSAGE_RELOAD: u32 = WM_APP + 21;
const MESSAGE_TRAY: u32 = WM_APP + 22;
/// Các khoảng cho chọn nhanh, tính bằng phút.
pub const TIMES: [u64; 6] = [30, 60, 120, 240, 480, 720];

/// Bản chạy thử dùng thiết lập riêng thì có chương trình nền riêng.
fn title() -> HSTRING {
    match std::env::var("FILECONVERTER_SETTINGS") {
        Ok(path) => HSTRING::from(format!("CtrlAltKitService {path}")),
        Err(_) => HSTRING::from("CtrlAltKitService"),
    }
}

fn existing() -> Option<HWND> {
    unsafe { FindWindowW(PCWSTR::null(), &title()) }.ok().filter(|w| !w.is_invalid())
}

fn post(message: u32) -> bool {
    existing().is_some_and(|window| unsafe { PostMessageW(Some(window), message, WPARAM(0), LPARAM(0)) }.is_ok())
}

pub fn is_running() -> bool {
    existing().is_some()
}

/// Cho chương trình nền chạy đúng theo thiết lập vừa lưu: bật lên, đọc lại hoặc tự thoát.
pub fn apply(config: &Config) -> Result<()> {
    let needed = config.is_needed();
    run_at_startup(needed)?;
    if !post(MESSAGE_RELOAD) && needed { launch(["--service"]) } else { Ok(()) }
}

/// Bản chạy thử không được đăng ký chạy cùng Windows.
fn run_at_startup(enable: bool) -> Result<()> {
    if std::env::var_os("FILECONVERTER_SETTINGS").is_some() { Ok(()) } else { capture::run_at_startup(capture::SERVICE, enable) }
}

/// Đổi thiết lập rồi áp dụng ngay.
pub fn change(change: impl FnOnce(&mut Config)) -> Result<Config> {
    let config = Config::update(change)?;
    apply(&config)?;
    Ok(config)
}

/// Đóng chương trình nền của bản này và chờ nó thoát hẳn. `false` nếu nó không chạy.
pub fn exit() -> bool {
    let Some(window) = existing() else { return false };
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    if !capture::runs_this_program(process) || !post(WM_CLOSE) {
        return false;
    }
    for _ in 0..50 {
        if !is_running() {
            std::thread::sleep(Duration::from_millis(300));
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// "2 giờ", "30 phút".
pub fn duration(minutes: u64) -> String {
    let hours = |h: u64| if h == 1 { tr("1 hour", "1 giờ").to_owned() } else { tr("{} hours", "{} giờ").replace("{}", &h.to_string()) };
    let rest = |m: u64| if m == 1 { tr("1 minute", "1 phút").to_owned() } else { tr("{} minutes", "{} phút").replace("{}", &m.to_string()) };
    match (minutes / 60, minutes % 60) {
        (0, m) => rest(m),
        (h, 0) => hours(h),
        (h, m) => format!("{} {}", hours(h), rest(m)),
    }
}

/// Trạng thái giữ máy thức, viết thành câu.
pub fn awake_text(config: &Config) -> String {
    match (config.awake.mode, config.awake.minutes_left()) {
        (_, Some(minutes)) => tr("Staying awake for another {}.", "Còn giữ máy thức {} nữa.").replace("{}", &duration(minutes)),
        (Mode::Always, _) => tr("Staying awake until you turn it off.", "Đang giữ máy thức tới khi bạn tắt.").to_owned(),
        _ => tr("The computer sleeps as set in Windows.", "Máy ngủ theo cài đặt của Windows.").to_owned(),
    }
}

/// Mục bàn phím và giữ máy thức trong menu, mã bắt đầu từ `first`.
pub fn fill(menu: &Menu, first: usize) {
    let config = Config::load();
    let on = config.awake.is_on();
    let times = Menu::new();
    times.item(first, tr("Off", "Tắt"), !on);
    times.item(first + 1, tr("Until I turn it off", "Tới khi tôi tắt"), on && config.awake.mode == Mode::Always);
    times.separator();
    for (index, minutes) in TIMES.into_iter().enumerate() {
        times.item(first + 10 + index, &duration(minutes), false);
    }
    times.separator();
    times.item(first + 2, tr("Keep the screen on too", "Giữ cả màn hình sáng"), config.awake.screen);
    let title = match config.awake.minutes_left() {
        Some(minutes) => format!("{} ({})", tr("Keep awake", "Giữ máy thức"), duration(minutes)),
        None if on => format!("{} ✓", tr("Keep awake", "Giữ máy thức")),
        None => tr("Keep awake", "Giữ máy thức").to_owned(),
    };
    menu.submenu(&title, times);
    if !config.keys.is_empty() || !config.shortcuts.is_empty() {
        menu.item(first + 3, tr("Use my keys and shortcuts", "Dùng phím và phím tắt của tôi"), config.enabled);
    }
    menu.item(first + 4, tr("Keyboard...", "Bàn phím..."), false);
}

/// Làm việc của mục menu vừa chọn.
pub fn command(id: usize) {
    let result = match id {
        0 => change(|c| c.awake.mode = Mode::Off).map(drop),
        1 => change(|c| c.awake.mode = Mode::Always).map(drop),
        2 => change(|c| c.awake.screen = !c.awake.screen).map(drop),
        3 => change(|c| c.enabled = !c.enabled).map(drop),
        4 => launch(["--keyboard"]),
        _ => match TIMES.get(id.wrapping_sub(10)) {
            Some(minutes) => change(|c| c.awake.stay_for(*minutes)).map(drop),
            None => Ok(()),
        },
    };
    if let Err(error) = result {
        toast(&format!("{error:#}"), 4000);
    }
}

/// `--keep-awake`: on, off, toggle hoặc số phút. Báo lại bằng một dòng chữ vì không có cửa sổ nào.
pub fn keep_awake(how: &str) -> ExitCode {
    let minutes = how.parse::<u64>().ok();
    if minutes.is_none() && !["on", "off", "toggle"].contains(&how) {
        crate::print_error("--keep-awake needs on, off, toggle or a number of minutes");
        return ExitCode::from(2);
    }
    let result = change(|c| match minutes {
        Some(minutes) => c.awake.stay_for(minutes),
        None if how == "on" || how == "toggle" && !c.awake.is_on() => c.awake.mode = Mode::Always,
        None => c.awake.mode = Mode::Off,
    });
    screen::enable_dpi_awareness();
    match result {
        Ok(config) => toast(&awake_text(&config), 2500),
        Err(error) => {
            toast(&format!("{error:#}"), 4000);
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// Mở chương trình, file, thư mục hay trang web. Gọi ở luồng riêng vì Windows có thể mất vài giây.
fn open(path: &str, arguments: &str) {
    let path = path.trim().trim_matches('"');
    // Chương trình chạy trong thư mục của nó, như khi bấm đúp.
    let folder = std::path::Path::new(path).parent().filter(|p| p.is_absolute()).map(HSTRING::from).unwrap_or_default();
    let result = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), &HSTRING::from(arguments), &folder, SW_SHOWNORMAL) };
    if result.0 as usize <= 32 {
        toast(&format!("{} {path}", tr("Cannot open", "Không mở được")), 4000);
    }
}

fn act(act: Act) {
    hook::earn_foreground();
    match act {
        Act::Open { path, arguments } => open(&path, &arguments),
        Act::App(action) => match start(action.split_whitespace()) {
            Ok(child) => _ = unsafe { AllowSetForegroundWindow(child.id()) },
            Err(error) => toast(&format!("{error:#}"), 4000),
        },
        Act::Key { .. } | Act::Text(_) => {}
    }
}

struct Service {
    window: HWND,
    config: Config,
    hook: Option<Hook>,
    tray: bool,
    modified: Option<SystemTime>,
    taskbar_created: u32,
}

impl Service {
    fn show_tray(&mut self, show: bool) {
        self.tray = show;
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
            for (target, source) in data.szTip.iter_mut().zip("Ctrl-Alt-Kit".encode_utf16()) {
                *target = source;
            }
            let _ = Shell_NotifyIconW(if show { NIM_ADD } else { NIM_DELETE }, &data);
        }
    }

    /// Đọc lại thiết lập. Hết việc thì thoát.
    fn reload(&mut self) {
        self.modified = Config::modified();
        self.config = Config::load();
        awake::apply(&self.config.awake);
        match (&self.hook, self.config.changes_keys()) {
            (Some(hook), true) => hook.set(&self.config),
            (Some(_), false) => self.hook = None,
            (None, true) => match Hook::start(&self.config, Box::new(act)) {
                Ok(hook) => self.hook = Some(hook),
                Err(error) => toast(&format!("{error:#}"), 5000),
            },
            (None, false) => {}
        }
        if !self.config.is_needed() {
            quit();
        }
    }

    fn tick(&mut self) {
        // Thanh chụp màn hình đã có biểu tượng với cùng các mục này thì không cần cái thứ hai.
        let alone = !panel::is_running();
        if alone != self.tray {
            self.show_tray(alone);
        }
        // Lời nhắn đọc lại có thể tới đúng lúc menu đang mở và bị bỏ qua.
        if Config::modified() != self.modified {
            self.reload();
        }
        let awake = self.config.awake;
        if awake.mode == Mode::Until && awake.until <= now() {
            toast(tr("No longer keeping the computer awake.", "Đã thôi giữ máy thức."), 4000);
            match Config::update(|c| c.awake.mode = Mode::Off) {
                Ok(config) => _ = run_at_startup(config.is_needed()),
                Err(error) => toast(&format!("{error:#}"), 4000),
            }
            self.reload();
        }
    }

    fn message(&mut self, message: u32, wide: WPARAM, long: LPARAM) -> Option<LRESULT> {
        match message {
            WM_TIMER => self.tick(),
            MESSAGE_RELOAD => self.reload(),
            MESSAGE_TRAY if matches!(long.0 as u32 & 0xffff, WM_RBUTTONUP | WM_LBUTTONUP) => {
                let menu = Menu::new();
                fill(&menu, 1);
                menu.separator();
                menu.item(90, tr("Exit", "Thoát"), false);
                match menu.show(self.window) {
                    0 => {}
                    90 => quit(),
                    id => command(id - 1),
                }
            }
            WM_CLOSE => quit(),
            // Máy sắp tắt: nhả phím và thoát gọn.
            WM_ENDSESSION if wide.0 != 0 => quit(),
            other if other == self.taskbar_created && other != 0 && self.tray => self.show_tray(true),
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

pub fn run() -> ExitCode {
    let config = Config::load();
    if post(MESSAGE_RELOAD) || !config.is_needed() {
        return ExitCode::SUCCESS;
    }
    screen::enable_dpi_awareness();
    let shared: Rc<RefCell<Option<Service>>> = Rc::default();
    let handler = Rc::clone(&shared);
    let window = Window::new(&title().to_string(), WINDOW_EX_STYLE(0), WS_POPUP, Rect::new(0, 0, 1, 1), move |_, message, wide, long| {
        // Menu đang mở cũng nhận thông điệp; lúc đó bỏ qua, bộ đếm sẽ gọi lại sau.
        handler.try_borrow_mut().ok()?.as_mut()?.message(message, wide, long)
    });
    let window = match window {
        Ok(window) => window,
        Err(error) => {
            crate::print_error(&format!("{error:#}"));
            return ExitCode::FAILURE;
        }
    };
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let mut service = Service { window: window.0, config, hook: None, tray: false, modified: None, taskbar_created };
    service.reload();
    service.tick();
    unsafe { SetTimer(Some(window.0), 1, 2000, None) };
    *shared.borrow_mut() = Some(service);
    run_loop();
    if let Some(mut service) = shared.borrow_mut().take() {
        if service.tray {
            service.show_tray(false);
        }
        service.hook = None;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_well() {
        assert_eq!([1, 30, 60, 61, 120, 150].map(duration), ["1 minute", "30 minutes", "1 hour", "1 hour 1 minute", "2 hours", "2 hours 30 minutes"]);
    }
}
