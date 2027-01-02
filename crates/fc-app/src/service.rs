//! Chương trình nền nhỏ cho việc đổi phím và giữ máy thức. Chỉ chạy khi có việc, tự thoát khi hết việc.
//!
//! Tách khỏi thanh chụp màn hình để ai không dùng thanh đó vẫn đổi phím được, và để một việc nặng bên kia không làm chậm bàn phím.

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use fc_capture::panel;
use fc_capture::screen::{self, Rect};
use fc_capture::tools::{Menu, toast};
use fc_capture::tr;
use fc_capture::window::{Seat, Window, quit, run_loop};
use fc_keys::config::now;
use fc_keys::engine::Act;
use fc_keys::config::learned_path;
use fc_keys::hook::{self, Hook};
use fc_keys::{Config, Mode, awake};
use fc_model::store;
use fc_typing::dictionary::Dictionary;
use fc_typing::sentence::Learned;
use fc_typing::{Charset, Method, convert};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, DestroyIcon, FindWindowW, GetWindowThreadProcessId, HICON, LoadIconW, PostMessageW, RegisterWindowMessageW, SW_SHOWNORMAL, SendMessageW, SetTimer, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_ENDSESSION, WM_LBUTTONUP,
    WM_RBUTTONUP, WM_TIMER, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::capture;
use crate::launch::{launch, start};
use crate::typing_view::{self, Candidates};

const MESSAGE_RELOAD: u32 = WM_APP + 21;
const MESSAGE_TRAY: u32 = WM_APP + 22;
/// Có việc của bộ gõ trong `NEWS`.
const MESSAGE_NEWS: u32 = WM_APP + 23;
/// Bấm một dòng trong bảng chọn chữ.
const MESSAGE_CHOOSE: u32 = WM_APP + 24;
const MESSAGE_TURN: u32 = WM_APP + 25;
/// Buông file từ điển để xoá hoặc thay được.
const MESSAGE_RELEASE: u32 = WM_APP + 26;

/// Việc bộ gõ gửi về luồng có cửa sổ.
enum News {
    Panel(Option<convert::Panel>),
    Turned(bool),
    Loaded(Method, Result<Arc<Dictionary>>),
}

static NEWS: Mutex<Vec<News>> = Mutex::new(Vec::new());

fn tell(news: News) {
    NEWS.lock().unwrap_or_else(|e| e.into_inner()).push(news);
    post(MESSAGE_NEWS);
}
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

/// Cho chương trình nền xem lại mọi thứ, ví dụ khi vừa tải xong từ điển.
pub fn reload() -> Result<()> {
    apply(&Config::load())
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
    capture::runs_this_program(process) && capture::close_and_wait(process, || post(WM_CLOSE))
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

/// Thôi dùng từ điển của bộ gõ để xoá hoặc thay được file. Lần đọc thiết lập sau sẽ nạp lại.
pub fn release_dictionary() {
    if let Some(window) = existing() {
        unsafe { SendMessageW(window, MESSAGE_RELEASE, None, None) };
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Bộ gõ trong menu, mã bắt đầu từ `first`.
fn fill_typing(menu: &Menu, first: usize, config: &Config) {
    let typing = &config.typing;
    let methods: Vec<Method> = Method::here().collect();
    if typing.enabled {
        let list = Menu::new();
        let name = typing.method().map_or("", Method::name);
        let key = match typing.toggle() {
            fc_typing::Toggle::None => String::new(),
            toggle => format!("\t{}", toggle.name()),
        };
        list.item(first + 5, &format!("{}{key}", tr("Type with {}", "Gõ bằng {}").replace("{}", name)), typing.on);
        list.separator();
        for (index, method) in Method::ALL.into_iter().enumerate().filter(|(_, m)| methods.contains(m) || typing.method() == Some(*m)) {
            list.item(first + 30 + index, method.name(), typing.method() == Some(method));
        }
        if typing.method().is_some_and(Method::is_vietnamese) {
            list.separator();
            for (index, charset) in Charset::ALL.into_iter().enumerate() {
                list.item(first + 40 + index, charset.name(), typing.charset == charset);
            }
        }
        list.separator();
        list.item(first + 6, tr("Typing settings...", "Cài đặt bộ gõ..."), false);
        menu.submenu(tr("Typing", "Bộ gõ"), list);
    } else if !methods.is_empty() {
        menu.item(first + 6, tr("Typing...", "Bộ gõ..."), false);
    }
}

/// Mục bộ gõ, bàn phím và giữ máy thức trong menu, mã bắt đầu từ `first`.
pub fn fill(menu: &Menu, first: usize) {
    let config = Config::load();
    fill_typing(menu, first, &config);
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
        5 => {
            post(MESSAGE_TURN);
            Ok(())
        }
        6 => launch(["--typing"]),
        30..40 => change(|c| {
            c.typing.method = Method::ALL.get(id - 30).copied().or(c.typing.method);
            c.typing.on = true;
        })
        .map(drop),
        40..50 => change(|c| c.typing.charset = Charset::ALL.get(id - 40).copied().unwrap_or_default()).map(drop),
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
    match act {
        Act::Panel(panel) => return tell(News::Panel(panel)),
        Act::Turned { on, app } => {
            // Chương trình rỗng nghĩa là chỉ theo trạng thái đã nhớ, không có gì mới để ghi.
            if !app.is_empty() {
                let saved = Config::update(|c| {
                    c.typing.on = on;
                    if c.typing.remember_apps {
                        c.typing.apps.insert(app, on);
                    }
                });
                if let Err(error) = saved {
                    toast(&format!("{error:#}"), 4000);
                }
            }
            return tell(News::Turned(on));
        }
        Act::Learned(text) => {
            // Không ghi được thì bộ gõ vẫn nhớ tới khi thoát; không đáng ngắt người đang gõ.
            if let Some(path) = Config::load().typing.method().and_then(learned_path) {
                let _ = store::write(&path, text.as_bytes());
            }
            return;
        }
        _ => hook::earn_foreground(),
    }
    match act {
        Act::Open { path, arguments } => open(&path, &arguments),
        Act::App(action) => match start(action.split_whitespace()) {
            Ok(child) => _ = unsafe { AllowSetForegroundWindow(child.id()) },
            Err(error) => toast(&format!("{error:#}"), 4000),
        },
        _ => {}
    }
}

struct Service {
    window: HWND,
    config: Config,
    hook: Option<Hook>,
    tray: bool,
    modified: Option<SystemTime>,
    taskbar_created: u32,
    /// Bộ gõ đang bật trong chương trình phía trước.
    typing: bool,
    /// Kiểu gõ có từ điển đã nạp, hoặc đang nạp.
    dictionary: Option<Method>,
    ready: bool,
    candidates: Option<Candidates>,
    icon: Option<HICON>,
}

impl Service {
    /// Chữ ở khay cho biết gõ sẽ ra gì, chứ không phải chỉ là đã bật hay chưa.
    fn is_typing(&self) -> bool {
        self.typing && (self.ready || self.config.typing.method().is_some_and(|m| m.component().is_none()))
    }

    fn show_tray(&mut self, show: bool) {
        let action = if !show { NIM_DELETE } else if self.tray { NIM_MODIFY } else { NIM_ADD };
        self.tray = show;
        let typing = &self.config.typing;
        let icon = (show && typing.enabled).then(|| typing_view::icon(typing.method(), self.is_typing())).flatten();
        let tip = if typing.enabled { format!("Ctrl-Alt-Kit: {}", if self.is_typing() { typing.method().map_or("", Method::name) } else { tr("typing tool off", "đang tắt bộ gõ") }) } else { "Ctrl-Alt-Kit".to_owned() };
        unsafe {
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.window,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: MESSAGE_TRAY,
                hIcon: icon.or_else(|| LoadIconW(Some(GetModuleHandleW(None).ok()?.into()), PCWSTR(1 as _)).ok()).unwrap_or_default(),
                ..Default::default()
            };
            for (target, source) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
                *target = source;
            }
            let _ = Shell_NotifyIconW(action, &data);
            if let Some(old) = std::mem::replace(&mut self.icon, icon) {
                let _ = DestroyIcon(old);
            }
        }
    }

    /// Thanh chụp màn hình đã có biểu tượng với cùng các mục này thì không cần cái thứ hai, trừ khi phải cho thấy trạng thái bộ gõ.
    fn wants_tray(&self) -> bool {
        self.config.typing.enabled || !panel::is_running()
    }

    /// Nạp từ điển ở luồng riêng: lần đầu sau khi tải về mất vài giây để gộp.
    fn load_dictionary(&mut self) {
        let wanted = self.config.typing.method().filter(|m| self.config.typing.enabled && m.component().is_some());
        if wanted == self.dictionary {
            return;
        }
        self.dictionary = None;
        if std::mem::take(&mut self.ready) {
            self.give_dictionary(None, Learned::default());
        }
        let Some(method) = wanted else { return };
        let Ok(folder) = fc_tools::components::require(method.component().unwrap_or_default()) else { return };
        self.dictionary = wanted;
        std::thread::spawn(move || tell(News::Loaded(method, fc_typing::import::open(method, &folder))));
    }

    fn give_dictionary(&self, dictionary: Option<Arc<Dictionary>>, learned: Learned) {
        if let Some(hook) = &self.hook {
            hook.set_dictionary(dictionary, learned);
        }
    }

    fn show_panel(&mut self, panel: Option<convert::Panel>) {
        if self.candidates.is_none() && panel.is_some() {
            self.candidates = Candidates::new(self.window, MESSAGE_CHOOSE).ok();
        }
        if let Some(candidates) = &self.candidates {
            candidates.show(panel.as_ref(), self.config.typing.method());
        }
    }

    fn hear_news(&mut self) {
        let news = std::mem::take(&mut *NEWS.lock().unwrap_or_else(|e| e.into_inner()));
        let mut changed = false;
        // Gõ nhanh thì nhiều bảng dồn lại; chỉ cái cuối đáng vẽ.
        let mut panel = None;
        for news in news {
            match news {
                News::Panel(latest) => panel = Some(latest),
                News::Turned(on) => (self.typing, changed) = (on, true),
                News::Loaded(method, result) if self.dictionary == Some(method) => match result {
                    Ok(dictionary) => {
                        let learned = learned_path(method).and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Learned::from_text(&t)).unwrap_or_default();
                        self.give_dictionary(Some(dictionary), learned);
                        (self.ready, changed) = (true, true);
                    }
                    Err(error) => toast(&format!("{error:#}"), 5000),
                },
                News::Loaded(..) => {}
            }
        }
        if let Some(panel) = panel {
            self.show_panel(panel);
        }
        if changed && self.tray {
            self.show_tray(true);
        }
    }

    /// Đọc lại thiết lập. Hết việc thì thoát.
    fn reload(&mut self) {
        self.modified = Config::modified();
        let before = std::mem::replace(&mut self.config, Config::load());
        if before.typing.on != self.config.typing.on || self.hook.is_none() {
            self.typing = self.config.typing.on;
        }
        awake::apply(&self.config.awake);
        match (&self.hook, self.config.watches_keys()) {
            (Some(hook), true) => hook.set(&self.config),
            (Some(_), false) => (self.hook, self.dictionary, self.ready) = (None, None, false),
            (None, true) => match Hook::start(&self.config, Box::new(act)) {
                Ok(hook) => self.hook = Some(hook),
                Err(error) => toast(&format!("{error:#}"), 5000),
            },
            (None, false) => {}
        }
        self.load_dictionary();
        if !self.config.typing.enabled {
            self.candidates = None;
        }
        if self.tray && before.typing != self.config.typing {
            self.show_tray(true);
        }
        if !self.config.is_needed() {
            quit();
        }
    }

    fn tick(&mut self) {
        let wanted = self.wants_tray();
        if wanted != self.tray {
            self.show_tray(wanted);
        }
        self.hear_news();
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
            MESSAGE_NEWS => self.hear_news(),
            MESSAGE_CHOOSE => {
                if let (Some(hook), Some(digit)) = (&self.hook, char::from_digit(wide.0 as u32, 10)) {
                    hook.choose(digit);
                }
            }
            MESSAGE_TURN => {
                if let Some(hook) = &self.hook {
                    hook.turn();
                }
            }
            MESSAGE_RELEASE => {
                self.dictionary = None;
                self.ready = false;
                self.give_dictionary(None, Learned::default());
            }
            // Bấm trái đổi ngay giữa gõ có dấu và gõ thẳng, như mọi bộ gõ quen thuộc.
            MESSAGE_TRAY if self.config.typing.enabled && long.0 as u32 & 0xffff == WM_LBUTTONUP => {
                if let Some(hook) = &self.hook {
                    hook.turn();
                }
            }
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
            other if other == self.taskbar_created && other != 0 && self.tray => {
                // Explorer vừa chạy lại: biểu tượng cũ đã mất.
                self.tray = false;
                self.show_tray(true);
            }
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
    // Đăng nhập, bộ cài và cửa sổ cài đặt có thể cùng mở nó lên một lúc; hai bộ bắt phím thì chữ bị sửa hai lần.
    let Some(_seat) = Seat::take(&title().to_string(), || post(MESSAGE_RELOAD)) else { return ExitCode::SUCCESS };
    screen::enable_dpi_awareness();
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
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
    window.hold();
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let mut service = Service { window: window.0, config, hook: None, tray: false, modified: None, taskbar_created, typing: false, dictionary: None, ready: false, candidates: None, icon: None };
    service.reload();
    service.tick();
    unsafe { SetTimer(Some(window.0), 1, 2000, None) };
    *shared.borrow_mut() = Some(service);
    window.ready();
    run_loop();
    if let Some(mut service) = shared.borrow_mut().take() {
        if service.tray {
            service.show_tray(false);
        }
        service.candidates = None;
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
