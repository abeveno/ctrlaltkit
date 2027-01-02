//! Nối bộ gõ vào bàn phím thật: phím nào là chữ gì, phím nào bật tắt, và gửi chữ đã sửa cho ứng dụng.

use std::collections::BTreeMap;
use std::sync::Arc;

use fc_typing::config::{Method, Toggle};
use fc_typing::convert::Key;
use fc_typing::dictionary::Dictionary;
use fc_typing::sentence::Learned;
use fc_typing::typist::{Reply, Typist};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, GetKeyboardLayout, INPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, ToUnicodeEx, VK_CAPITAL};
use windows::Win32::UI::Input::{GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEMOUSE, RegisterRawInputDevices};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetForegroundWindow, GetWindowThreadProcessId, HWND_MESSAGE, KBDLLHOOKSTRUCT, RI_MOUSE_BUTTON_1_DOWN, RI_MOUSE_BUTTON_2_DOWN, RI_MOUSE_BUTTON_3_DOWN, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{PCWSTR, w};

use crate::engine::{Act, Answer, DUMMY, Event};
use crate::hook::{input, key_input};
use crate::keys;
use crate::secret::Secret;

const BACKSPACE: u32 = 0x08;
const RIGHT_ALT: u32 = 0xa5;
/// Giữ lâu hơn thế này thì không còn là bấm rồi nhả để bật tắt.
const TAP: u32 = 700;
/// Các chương trình tự điền tiếp chữ đang gõ và bôi đen phần điền thêm.
const SUGGESTING: [&str; 10] = ["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe", "vivaldi.exe", "browser.exe", "arc.exe", "zen.exe", "excel.exe"];
/// Ký tự không thấy được: gõ nó vào thì phần điền thêm biến mất, rồi xoá nó đi.
const EMPTY: u16 = 0x202f;

#[derive(Default)]
pub struct Typed {
    pub swallow: bool,
    pub inputs: Vec<INPUT>,
    pub acts: Vec<Act>,
}

#[derive(Default)]
pub struct Typing {
    typist: Typist,
    enabled: bool,
    /// Trạng thái bật tắt đã lưu lần gần nhất.
    saved: bool,
    /// Trạng thái đã nhớ cho từng chương trình.
    apps: BTreeMap<String, bool>,
    /// Chương trình đang ở trước, chữ thường.
    app: String,
    /// Phím bật tắt đang được bấm, từ lúc nào.
    armed: Option<u32>,
    dictionary: Option<Arc<Dictionary>>,
    mouse: Option<Mouse>,
    secret: Option<Secret>,
}

/// Cửa sổ vô hình nhận tin bấm chuột: bấm chuột là con trỏ chữ đã đi chỗ khác.
struct Mouse(HWND);

impl Mouse {
    fn listen() -> Option<Mouse> {
        unsafe {
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).ok()?;
            let device = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: window };
            let _ = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32);
            Some(Mouse(window))
        }
    }
}

impl Drop for Mouse {
    fn drop(&mut self) {
        unsafe {
            let device = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_REMOVE, hwndTarget: HWND::default() };
            let _ = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32);
            let _ = DestroyWindow(self.0);
        }
    }
}

/// Thông điệp `WM_INPUT` này là một lần bấm chuột xuống.
pub fn is_click(parameter: LPARAM) -> bool {
    let mut data = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    unsafe {
        let read = GetRawInputData(HRAWINPUT(parameter.0 as _), RID_INPUT, Some((&raw mut data).cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32);
        if read == u32::MAX || data.header.dwType != RIM_TYPEMOUSE.0 {
            return false;
        }
        let buttons = data.data.mouse.Anonymous.Anonymous.usButtonFlags as u32;
        buttons & (RI_MOUSE_BUTTON_1_DOWN | RI_MOUSE_BUTTON_2_DOWN | RI_MOUSE_BUTTON_3_DOWN) != 0
    }
}

fn tap(inputs: &mut Vec<INPUT>, key: u32) {
    inputs.extend([true, false].map(|down| key_input(key, down)));
}

fn write(inputs: &mut Vec<INPUT>, unit: u16) {
    inputs.extend([KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|flags| input(0, unit, flags)));
}

/// Chữ của một phím theo bàn phím mà cửa sổ phía trước đang dùng. `None` khi phím không ra chữ, hoặc là phím dấu của bàn phím đó.
fn letter(key: u32, scan: u32, shift: bool, capitals: bool) -> Option<char> {
    let mut state = [0u8; 256];
    if shift {
        state[0x10] = 0x80;
    }
    if capitals {
        state[0x14] = 1;
    }
    let mut buffer = [0u16; 8];
    let count = unsafe {
        let layout = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None));
        // Cờ 4: không làm đổi trạng thái phím dấu của Windows.
        ToUnicodeEx(key, scan, &state, &mut buffer, 4, Some(layout))
    };
    if count != 1 { None } else { char::from_u32(buffer[0] as u32).filter(|c| !c.is_control()) }
}

fn meaning(key: u32, scan: u32, shift: bool, method: Option<Method>) -> Option<Key> {
    Some(match key {
        BACKSPACE => Key::Backspace,
        0x09 => Key::Tab,
        0x0d => Key::Enter,
        0x1b => Key::Escape,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x70..=0x87 => Key::Function((key - 0x6f) as u8),
        // Caps Lock, Num Lock, Scroll Lock, chụp màn hình, âm lượng, phím nhạc: không động tới chữ.
        0x14 | 0x90 | 0x91 | 0x2c | 0xa6..=0xb7 | DUMMY => return None,
        _ => {
            let capitals = unsafe { GetKeyState(VK_CAPITAL.0 as i32) } & 1 != 0;
            // Tiếng Hàn chỉ Shift mới đổi chữ, Caps Lock thì không.
            let capitals = capitals && method != Some(Method::Hangul);
            letter(key, scan, shift, capitals).map_or(Key::Other, Key::Char)
        }
    })
}

impl Typing {
    fn is_active(&self) -> bool {
        self.enabled && !self.typist.settings().skip.iter().any(|a| a.trim().eq_ignore_ascii_case(&self.app))
    }

    fn can_turn(&self) -> bool {
        let method = self.typist.settings().method();
        self.is_active() && method.is_some_and(|m| m.component().is_none() || self.dictionary.is_some())
    }

    pub fn set(&mut self, settings: &fc_typing::Typing) -> Typed {
        let first = !self.enabled && settings.enabled;
        let other = self.typist.settings().method() != settings.method();
        // Trạng thái nhớ cho từng chương trình chỉ nhường khi người dùng vừa bật, tắt ở nơi khác.
        let switched = std::mem::replace(&mut self.saved, settings.on) != settings.on;
        self.enabled = settings.enabled;
        self.apps = settings.apps.clone();
        self.typist.set(settings, self.dictionary.clone(), None);
        if settings.enabled && self.mouse.is_none() && !cfg!(feature = "trial") {
            self.mouse = Mouse::listen();
            self.secret = Some(Secret::watch());
        } else if !settings.enabled {
            self.mouse = None;
            self.secret = None;
        }
        let mut typed = Typed::default();
        if (first || other || !settings.enabled || switched) && self.typist.turn(settings.enabled && settings.on) {
            typed.acts.push(Act::Panel(None));
        }
        typed
    }

    pub fn set_dictionary(&mut self, dictionary: Option<Arc<Dictionary>>, learned: Learned) -> Typed {
        self.dictionary = dictionary;
        let settings = self.typist.settings().clone();
        self.typist.set(&settings, self.dictionary.clone(), Some(learned));
        Typed { acts: vec![Act::Panel(None)], ..Typed::default() }
    }

    /// Con trỏ có thể đã sang ô khác, ví dụ ô mật khẩu.
    pub fn moved(&self) {
        if let Some(secret) = &self.secret {
            secret.moved();
        }
    }

    pub fn clicked(&mut self) {
        self.moved();
        self.armed = None;
        self.typist.leave_word();
    }

    /// Chương trình khác vừa ra phía trước.
    pub fn enter(&mut self, app: String) -> Vec<Act> {
        self.moved();
        self.app = app.to_lowercase();
        self.armed = None;
        let mut acts = Vec::new();
        if !self.enabled {
            return acts;
        }
        if self.typist.forget() {
            acts.push(Act::Panel(None));
        }
        let remembered = self.apps.get(&self.app).copied().filter(|_| self.typist.settings().remember_apps);
        if let Some(on) = remembered.filter(|on| *on != self.typist.is_on()) {
            self.typist.turn(on);
            // Chương trình rỗng: chỉ báo để đổi biểu tượng, không có gì mới để nhớ.
            acts.push(Act::Turned { on, app: String::new() });
        }
        acts
    }

    pub fn turn(&mut self) -> Typed {
        let mut typed = Typed::default();
        if !self.can_turn() {
            return typed;
        }
        let on = !self.typist.is_on();
        if self.typist.turn(on) {
            typed.acts.push(Act::Panel(None));
        }
        self.saved = on;
        self.apps.insert(self.app.clone(), on);
        typed.acts.push(Act::Turned { on, app: self.app.clone() });
        typed
    }

    /// Phím chỉ dành cho bộ gõ: Alt phải nếu được chọn, và phím chuyển có sẵn trên bàn phím Hàn, Nhật.
    pub fn own_key(&mut self, event: &Event, time: u32) -> Option<Typed> {
        let settings = self.typist.settings();
        let ours = match event.key {
            RIGHT_ALT => settings.toggle() == Toggle::RightAlt,
            0x15 => settings.method() == Some(Method::Hangul),
            0x19 | 0xf3 | 0xf4 => settings.method() == Some(Method::Romaji),
            _ => false,
        };
        if !ours || !self.can_turn() {
            return None;
        }
        if event.down {
            self.armed.get_or_insert(time);
            // Phím 半角/全角 gửi lúc bấm xuống, không có lần nhả nào đáng tin.
            if !matches!(event.key, 0xf3 | 0xf4) {
                return Some(Typed { swallow: true, ..Typed::default() });
            }
        }
        let fire = self.armed.take().is_some_and(|from| time.wrapping_sub(from) < TAP);
        Some(Typed { swallow: true, ..if fire { self.turn() } else { Typed::default() } })
    }

    /// Phím bật tắt gồm phím bổ trợ. Trả về `true` khi vừa được bấm đủ.
    fn toggled(&mut self, event: &Event, time: u32, before: u32, after: u32) -> bool {
        let toggle = self.typist.settings().toggle();
        let wanted = match toggle {
            Toggle::CtrlShift => 2 | 4,
            Toggle::Shift => 4,
            _ => 0,
        };
        if event.down {
            let pressed = keys::is_modifier(event.key) && wanted != 0 && after == wanted;
            self.armed = if !pressed { None } else if before == after { self.armed } else { Some(time) };
            let combo = match toggle {
                Toggle::AltZ => (1, 0x5a),
                Toggle::CtrlSpace => (2, 0x20),
                Toggle::ShiftSpace => (4, 0x20),
                _ => return false,
            };
            return (after, event.key) == combo;
        }
        keys::modifier(event.key) & wanted != 0 && self.armed.take().is_some_and(|from| time.wrapping_sub(from) < TAP)
    }

    pub fn key(&mut self, event: &Event, data: &KBDLLHOOKSTRUCT, before: u32, after: u32, answer: &mut Answer) -> Typed {
        if !self.is_active() {
            return Typed::default();
        }
        if self.can_turn() && self.toggled(event, data.time, before, after) {
            let mut typed = self.turn();
            if event.down {
                // Nuốt phím chính, và bấm xen một phím không có thật để nhả Alt không mở thanh menu.
                typed.swallow = true;
                tap(&mut typed.inputs, DUMMY);
            }
            return typed;
        }
        // Phím đã được đổi thành phím khác thì chữ là của phím mới.
        let (key, scan) = match (&answer.acts[..], answer.swallow) {
            ([], false) => (event.key, data.scanCode),
            ([Act::Key { key, down: true }], true) => (*key, unsafe { MapVirtualKeyW(*key, MAPVK_VK_TO_VSC) }),
            _ => {
                if event.down && answer.swallow {
                    self.typist.leave_word();
                }
                return Typed::default();
            }
        };
        if !event.down || keys::is_modifier(key) {
            return Typed::default();
        }
        if after & !4 != 0 {
            // Phím tắt của ứng dụng: dán, chọn hết... chữ quanh con trỏ không còn như cũ.
            self.typist.leave_word();
            return Typed::default();
        }
        if matches!(key, 0x09 | 0x0d) {
            self.moved();
        }
        if self.secret.as_ref().is_some_and(Secret::is_here) {
            // Mật khẩu phải tới nơi đúng như đã bấm, và không được lọt vào bảng chọn chữ hay phần đã học.
            let acts = if self.typist.forget() { vec![Act::Panel(None)] } else { Vec::new() };
            return Typed { acts, ..Typed::default() };
        }
        let shift = after & 4 != 0;
        let Some(meaning) = meaning(key, scan, shift, self.typist.settings().method()) else { return Typed::default() };
        let reply = self.typist.key(meaning, shift);
        if reply.swallow {
            answer.acts.clear();
        }
        self.sent(reply, Some(key))
    }

    /// Chọn bằng chuột một dòng trong bảng.
    pub fn choose(&mut self, number: char) -> Typed {
        let reply = self.typist.key(Key::Char(number), false);
        self.sent(reply, None)
    }

    fn sent(&self, reply: Reply, key: Option<u32>) -> Typed {
        let mut typed = Typed { swallow: reply.swallow, ..Typed::default() };
        if reply.erase > 0 {
            let suggesting = self.typist.settings().fix_suggestions && SUGGESTING.contains(&self.app.as_str());
            if suggesting {
                write(&mut typed.inputs, EMPTY);
            }
            (0..reply.erase + usize::from(suggesting)).for_each(|_| tap(&mut typed.inputs, BACKSPACE));
        }
        for c in reply.text.chars() {
            if c == '\n' {
                // Shift+Enter để ô chat không gửi đi giữa chừng.
                typed.inputs.extend([(keys::SHIFT[0], true), (0x0d, true), (0x0d, false), (keys::SHIFT[0], false)].map(|(key, down)| key_input(key, down)));
            } else if c != '\r' {
                c.encode_utf16(&mut [0; 2]).iter().for_each(|unit| write(&mut typed.inputs, *unit));
            }
        }
        if let Some(key) = key.filter(|_| reply.again) {
            tap(&mut typed.inputs, key);
        }
        typed.acts.extend(reply.panel.map(Act::Panel));
        if reply.learned {
            typed.acts.extend(self.typist.learned().map(|l| Act::Learned(l.to_text())));
        }
        typed
    }
}
