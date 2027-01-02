//! Bắt phím thật bằng `WH_KEYBOARD_LL`, hỏi `engine` rồi gửi phím mới.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result};
use fc_typing::dictionary::Dictionary;
use fc_typing::sentence::Learned;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetThreadPriority,
    THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetClassNameW, EnumWindows, EVENT_OBJECT_FOCUS, EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetMessageW, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, KillTimer, HHOOK, KBDLLHOOKSTRUCT, KBDLLHOOKSTRUCT_FLAGS, LLKHF_INJECTED, LLKHF_UP,
    MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WINEVENT_OUTOFCONTEXT, WM_APP, WM_INPUT, WM_QUIT, WM_TIMER,
};
use windows::core::{BOOL, PWSTR};

use crate::config::Config;
use crate::engine::{Act, DUMMY, Engine, Event};
use crate::keys;
use crate::typing::{self, Typing};

/// Dấu trên mọi phím chương trình này gửi. Bit 0 bật là để Keyboard Manager của PowerToys, nếu đang chạy, không đổi thêm lần nữa.
const SIGNATURE: usize = 0x4341_4b01;
/// Dấu của phím do chương trình thử gửi.
pub const TRIAL: usize = 0x5452_4901;

const MESSAGE_ORDER: u32 = WM_APP + 1;
const ENTER: u32 = 0x0d;
/// Ứng dụng nhận chữ chậm vẫn theo kịp, mà đoạn dài vẫn xong trong nháy mắt.
const CHUNK: usize = 160;

/// Im lặng suốt khoảng này, tính bằng mili giây, thì cài lại bộ bắt phím.
const RENEWAL: u32 = 60_000;

/// Việc không làm trong lúc Windows đang chờ trả lời: gõ chữ, mở chương trình.
pub type Worker = Box<dyn Fn(Act) + Send>;

struct State {
    engine: Engine,
    worker: Sender<Act>,
    hook: HHOOK,
    typing: Typing,
    /// Cửa sổ đang ở trước chạy bằng quyền quản trị: phím ở đó không đi qua đây.
    elevated: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// Windows có gọi `keyboard` từ lần kiểm tra trước không.
    static CALLED: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn input(key: u32, unicode: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let scan = if unicode != 0 { unicode } else { (unsafe { MapVirtualKeyW(key, MAPVK_VK_TO_VSC) }) as u16 };
    let keyboard = KEYBDINPUT { wVk: VIRTUAL_KEY(key as u16), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: SIGNATURE };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: keyboard } }
}

pub(crate) fn key_input(key: u32, down: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if keys::is_extended(key) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    input(key, 0, flags)
}

pub(crate) fn send(inputs: &[INPUT]) {
    if !inputs.is_empty() {
        unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    }
}

fn send_keys(acts: &[Act]) {
    let inputs: Vec<INPUT> = acts.iter().filter_map(|act| if let Act::Key { key, down } = act { Some(key_input(*key, *down)) } else { None }).collect();
    send(&inputs);
}

/// Windows không gọi bộ bắt phím vừa cài trong chính chương trình đang ở trước khi có phím đầu tiên, nên phím đó lọt mất.
/// Nhả một phím không tồn tại để phím thật đầu tiên không phải là phím bị lọt.
pub(crate) fn wake() {
    send(&[key_input(DUMMY, false)]);
}

/// Gõ một đoạn chữ vào cửa sổ đang dùng. Xuống dòng là Shift+Enter để ô chat không gửi đi giữa chừng.
pub fn type_text(text: &str) {
    let mut inputs = Vec::new();
    for c in text.replace("\r\n", "\n").chars() {
        if c == '\n' || c == '\r' {
            let shift = keys::SHIFT[0];
            inputs.extend([(shift, true), (ENTER, true), (ENTER, false), (shift, false)].map(|(key, down)| key_input(key, down)));
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                inputs.extend([KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|flags| input(0, *unit, flags)));
            }
        }
        if inputs.len() >= CHUNK {
            send(&inputs);
            inputs.clear();
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    send(&inputs);
}

/// Windows chỉ cho chương trình vừa có phím bấm đưa cửa sổ lên trước.
pub fn earn_foreground() {
    send(&[key_input(DUMMY, true), key_input(DUMMY, false)]);
}

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// Tên file của chương trình đang ở trước, ví dụ "chrome.exe".
pub fn foreground_app() -> String {
    app_of(unsafe { GetForegroundWindow() })
}

/// Tên file của các chương trình đang có cửa sổ, xếp theo tên.
pub fn open_apps() -> Vec<String> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        unsafe {
            if IsWindowVisible(window).as_bool() && GetWindowTextLengthW(window) > 0 {
                (*(list.0 as *mut Vec<HWND>)).push(window);
            }
        }
        true.into()
    }
    let mut windows: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut windows as isize)) };
    let mut names: Vec<String> = windows.into_iter().map(app_of).filter(|n| !n.is_empty()).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

pub(crate) fn app_of(window: HWND) -> String {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_of(window)) else { return String::new() };
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        if found.is_err() {
            return String::new();
        }
    }
    String::from_utf16_lossy(&buffer[..length as usize]).rsplit('\\').next().unwrap_or_default().to_owned()
}

/// Cửa sổ thuộc chương trình có quyền cao hơn chương trình này.
fn is_elevated(window: HWND) -> bool {
    let elevated = |process| unsafe {
        let mut token = Default::default();
        // Bị từ chối cũng là dấu hiệu quyền cao hơn.
        if OpenProcessToken(process, TOKEN_QUERY, &mut token).is_err() {
            return true;
        }
        let (mut elevation, mut size) = (TOKEN_ELEVATION::default(), 0);
        let read = GetTokenInformation(token, TokenElevation, Some((&raw mut elevation).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut size);
        let _ = CloseHandle(token);
        read.is_ok() && elevation.TokenIsElevated != 0
    };
    unsafe {
        if elevated(GetCurrentProcess()) {
            return false;
        }
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_of(window)) else { return false };
        let result = elevated(process);
        let _ = CloseHandle(process);
        result
    }
}

#[cfg(not(feature = "trial"))]
fn is_down(key: u32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}

/// Phím thử bị chặn lại trước khi tới Windows nên không hỏi Windows được.
#[cfg(feature = "trial")]
fn is_down(_key: u32) -> bool {
    true
}

/// Phím người dùng bấm thật, không phải do chương trình nào gửi.
pub(crate) fn is_ours(data: &KBDLLHOOKSTRUCT) -> bool {
    if cfg!(feature = "trial") { data.dwExtraInfo == TRIAL } else { data.flags & LLKHF_INJECTED == KBDLLHOOKSTRUCT_FLAGS(0) }
}

unsafe extern "system" fn keyboard(code: i32, wide: WPARAM, long: LPARAM) -> LRESULT {
    CALLED.set(true);
    if code == 0 {
        let data = unsafe { &*(long.0 as *const KBDLLHOOKSTRUCT) };
        // Gửi phím từ trong này làm Windows gọi lại hàm này; phím mình gửi đã bị loại ở đây nên không mượn `STATE` hai lần.
        if is_ours(data) && std::panic::catch_unwind(|| handle(data)).unwrap_or(false) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wide, long) }
}

fn handle(data: &KBDLLHOOKSTRUCT) -> bool {
    let event = Event { key: data.vkCode, down: data.flags & LLKHF_UP == KBDLLHOOKSTRUCT_FLAGS(0), fake_ctrl: data.vkCode == keys::CTRL[0] && data.scanCode == 0x21d };
    let Some((mut answer, typed, worker)) = STATE.with(|state| {
        let mut state = state.try_borrow_mut().ok()?;
        let state = state.as_mut()?;
        if let Some(typed) = state.typing.own_key(&event, data.time) {
            return Some((Default::default(), typed, state.worker.clone()));
        }
        if event.down && !keys::is_modifier(event.key) {
            state.engine.forget_released(&is_down);
        }
        let before = state.engine.modifiers();
        let mut answer = state.engine.handle(event, &foreground_app);
        let typed = state.typing.key(&event, data, before, state.engine.modifiers(), &mut answer);
        Some((answer, typed, state.worker.clone()))
    }) else {
        return false;
    };
    send_keys(&answer.acts);
    send(&typed.inputs);
    answer.acts.extend(typed.acts);
    for act in answer.acts {
        if !matches!(act, Act::Key { .. }) {
            let _ = worker.send(act);
        }
    }
    answer.swallow || typed.swallow
}

fn install() -> Result<HHOOK> {
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(GetModuleHandleW(None)?.into()), 0) }.context("cannot watch the keyboard")
}

/// Thanh tác vụ, khay hệ thống, và chính chương trình nền này.
fn is_taskbar(window: HWND) -> bool {
    let (mut process, mut name) = (0, [0u16; 64]);
    let length = unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        GetClassNameW(window, &mut name)
    };
    let name = String::from_utf16_lossy(&name[..length as usize]);
    process == std::process::id() || ["Shell_TrayWnd", "NotifyIconOverflowWindow", "TopLevelWindowForOverflowXamlIsland", "XamlExplorerHostIslandWindow"].contains(&name.as_str())
}

fn reset() {
    let acts = STATE.with(|state| state.try_borrow_mut().ok().and_then(|mut s| Some(s.as_mut()?.engine.reset())));
    send_keys(&acts.unwrap_or_default());
}

/// Windows lặng lẽ gỡ bộ bắt phím khi máy vừa thức dậy hoặc quá bận, và không báo cho ai; cài lại thì luôn đúng.
fn renew() {
    STATE.with(|state| {
        if let (Some(state), Ok(fresh)) = (state.borrow_mut().as_mut(), install()) {
            let _ = unsafe { UnhookWindowsHookEx(std::mem::replace(&mut state.hook, fresh)) };
        }
    });
}

unsafe extern "system" fn changed(_: HWINEVENTHOOK, event: u32, window: HWND, _: i32, _: i32, _: u32, _: u32) {
    if event == EVENT_SYSTEM_DESKTOPSWITCH {
        reset();
        renew();
    } else if event == EVENT_OBJECT_FOCUS {
        STATE.with(|state| {
            if let Some(state) = state.borrow().as_ref() {
                state.typing.moved();
            }
        });
    } else if event == EVENT_SYSTEM_FOREGROUND {
        let elevated = is_elevated(window);
        let before = STATE.with(|state| state.borrow_mut().as_mut().is_some_and(|s| std::mem::replace(&mut s.elevated, elevated)));
        if elevated || before {
            reset();
        }
        STATE.with(|state| {
            if let Some(state) = state.borrow_mut().as_mut() {
                if is_taskbar(window) {
                    // Bấm vào khay hệ thống để đổi trạng thái của chương trình vừa dùng, không phải của thanh tác vụ.
                    return state.typing.clicked();
                }
                state.typing.enter(app_of(window)).into_iter().for_each(|act| _ = state.worker.send(act));
            }
        });
    }
}

/// Bộ bắt phím đang chạy; bỏ giá trị này đi thì mọi phím trở lại như cũ.
pub struct Hook {
    thread: Option<JoinHandle<()>>,
    id: u32,
    orders: Sender<Order>,
}

enum Order {
    Set(Box<Config>),
    Dictionary(Option<Arc<Dictionary>>, Learned),
    Choose(char),
    Turn,
}

impl Hook {
    pub fn start(config: &Config, worker: Worker) -> Result<Hook> {
        let (orders, waiting) = channel::<Order>();
        let (ready, started) = channel();
        let config = config.clone();
        let thread = std::thread::spawn(move || watch(config, waiting, worker, ready));
        let id = started.recv().context("the keyboard thread stopped")??;
        Ok(Hook { thread: Some(thread), id, orders })
    }

    pub fn set(&self, config: &Config) {
        self.order(Order::Set(Box::new(config.clone())));
    }

    /// Từ điển cho kiểu gõ cần chọn chữ, cùng những gì đã nhớ.
    pub fn set_dictionary(&self, dictionary: Option<Arc<Dictionary>>, learned: Learned) {
        self.order(Order::Dictionary(dictionary, learned));
    }

    /// Chọn một dòng trong bảng bằng chuột; `number` như phím số.
    pub fn choose(&self, number: char) {
        self.order(Order::Choose(number));
    }

    /// Bật hoặc tắt bộ gõ, như bấm phím tắt.
    pub fn turn(&self) {
        self.order(Order::Turn);
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
        let _ = unsafe { PostThreadMessageW(self.id, MESSAGE_ORDER, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        let _ = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn obey(order: Order) {
    let typed = STATE.with(|state| {
        let mut state = state.borrow_mut();
        let state = state.as_mut()?;
        let typed = match order {
            Order::Set(config) => {
                state.engine.set(&config);
                state.typing.set(&config.typing)
            }
            Order::Dictionary(dictionary, learned) => state.typing.set_dictionary(dictionary, learned),
            Order::Choose(number) => state.typing.choose(number),
            Order::Turn => state.typing.turn(),
        };
        Some((typed, state.worker.clone()))
    });
    if let Some((typed, worker)) = typed {
        send(&typed.inputs);
        typed.acts.into_iter().for_each(|act| _ = worker.send(act));
    }
}

fn watch(config: Config, orders: Receiver<Order>, worker: Worker, ready: Sender<Result<u32>>) {
    let mut message = MSG::default();
    let hook = unsafe {
        // Tạo hàng đợi thông điệp trước khi cho ai biết mã luồng.
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        // Mọi phím trên máy đều chờ luồng này.
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        match install() {
            Ok(hook) => hook,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        }
    };
    let (acts, work) = channel::<Act>();
    std::thread::spawn(move || {
        for act in work {
            match act {
                Act::Text(text) => type_text(&text),
                act => worker(act),
            }
        }
    });
    let mut engine = Engine::default();
    engine.set(&config);
    let mut typing = Typing::default();
    let first = typing.set(&config.typing);
    first.acts.into_iter().chain(typing.enter(foreground_app())).for_each(|act| _ = acts.send(act));
    STATE.with(|state| *state.borrow_mut() = Some(State { engine, worker: acts, hook, typing, elevated: false }));
    let events = [EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_FOCUS].map(|event| unsafe { SetWinEventHook(event, event, None, Some(changed), 0, 0, WINEVENT_OUTOFCONTEXT) });
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
    unsafe {
        let timer = SetTimer(None, 0, RENEWAL, None);
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if message.message == MESSAGE_ORDER {
                orders.try_iter().for_each(obey);
            } else if message.message == WM_TIMER && message.hwnd.is_invalid() && message.wParam.0 == timer {
                // Vừa được gọi thì nó còn đó; cài lại chỉ làm nó chen lên trước bộ bắt phím của chương trình khác.
                if !CALLED.take() {
                    renew();
                }
            } else if message.message == WM_INPUT && typing::is_click(message.lParam) {
                STATE.with(|state| {
                    if let Some(state) = state.borrow_mut().as_mut() {
                        state.typing.clicked();
                    }
                });
            }
            DispatchMessageW(&message);
        }
        let _ = KillTimer(None, timer);
        for event in events {
            let _ = UnhookWinEvent(event);
        }
    }
    reset();
    if let Some(state) = STATE.with(|state| state.borrow_mut().take()) {
        let _ = unsafe { UnhookWindowsHookEx(state.hook) };
    }
}
