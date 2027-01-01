//! Chờ người dùng bấm phím muốn chọn: thấy cả phím trái phải, phím đa phương tiện, và chặn để Win hay Alt không mở gì.

use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetWindowThreadProcessId, KBDLLHOOKSTRUCT, KBDLLHOOKSTRUCT_FLAGS, KillTimer, LLKHF_UP, MSG, GetMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
};

use crate::config::Combo;
use crate::keys;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Want {
    /// Phím đầu tiên bấm xuống, kể cả Ctrl hay Alt.
    #[default]
    Key,
    /// Cả tổ hợp, xong khi bấm một phím thường.
    Shortcut,
    /// Tổ hợp, hoặc một phím bổ trợ bấm rồi nhả.
    Any,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    /// Phím đang giữ, theo thứ tự bấm.
    pub held: Vec<u32>,
    pub done: Option<Combo>,
}

impl Heard {
    fn take(&mut self, key: u32, down: bool, want: Want) {
        if !down {
            if want == Want::Any && self.done.is_none() && self.held == [key] {
                self.done = Some(Combo::key(key));
            }
            self.held.retain(|k| *k != key);
            return;
        }
        if self.held.contains(&key) {
            return;
        }
        if self.done.is_none() {
            if want == Want::Key {
                self.done = Some(Combo::key(key));
            } else if !keys::is_modifier(key) {
                self.done = Some(Combo { modifiers: self.held.iter().fold(0, |bits, k| bits | keys::modifier(*k)), key });
            }
        }
        self.held.push(key);
    }
}

#[derive(Default)]
struct Session {
    heard: Heard,
    want: Want,
    running: bool,
}

static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(Mutex::default);

fn session() -> std::sync::MutexGuard<'static, Session> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_our_window() -> bool {
    // Chương trình thử không có cửa sổ; lúc đó chỉ phím có dấu thử mới tới được đây.
    if cfg!(feature = "trial") {
        return true;
    }
    let mut process = 0;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process));
        process == GetCurrentProcessId()
    }
}

unsafe extern "system" fn keyboard(code: i32, wide: WPARAM, long: LPARAM) -> LRESULT {
    if code == 0 {
        let data = unsafe { &*(long.0 as *const KBDLLHOOKSTRUCT) };
        let fake_ctrl = data.vkCode == keys::CTRL[0] && data.scanCode == 0x21d;
        if crate::hook::is_ours(data) && is_our_window() {
            if !fake_ctrl {
                let mut session = session();
                let want = session.want;
                session.heard.take(data.vkCode, data.flags & LLKHF_UP == KBDLLHOOKSTRUCT_FLAGS(0), want);
            }
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wide, long) }
}

/// Đang nghe bàn phím; bỏ đi là thôi.
pub struct Recorder {
    _alive: Arc<()>,
}

impl Recorder {
    /// Trả về `None` nếu lần nghe trước chưa dứt.
    pub fn start(want: Want) -> Option<Recorder> {
        let mut session = session();
        if session.running {
            return None;
        }
        *session = Session { want, running: true, ..Session::default() };
        drop(session);
        let alive = Arc::new(());
        let watch = Arc::downgrade(&alive);
        std::thread::spawn(move || {
            let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), GetModuleHandleW(None).ok().map(Into::into), 0) };
            crate::hook::wake();
            // Chờ trong `GetMessageW` để Windows gọi được bộ bắt phím ngay, kể cả với phím đầu tiên; bộ đếm giờ đánh thức để xem đã thôi nghe chưa.
            let timer = unsafe { SetTimer(None, 0, 10, None) };
            let mut stopped = None;
            let mut message = MSG::default();
            while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                if watch.strong_count() == 0 {
                    // Đợi nhả hết phím rồi mới thôi chặn, không thì phím Win vừa bấm sẽ mở menu Start.
                    let since = *stopped.get_or_insert_with(Instant::now);
                    if self::session().heard.held.is_empty() || since.elapsed() > Duration::from_secs(2) {
                        break;
                    }
                }
            }
            let _ = unsafe { KillTimer(None, timer) };
            if let Ok(hook) = hook {
                let _ = unsafe { UnhookWindowsHookEx(hook) };
            }
            self::session().running = false;
        });
        Some(Recorder { _alive: alive })
    }

    pub fn heard(&self) -> Heard {
        session().heard.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hear(want: Want, events: &[(u32, bool)]) -> Option<Combo> {
        let mut heard = Heard::default();
        events.iter().for_each(|(key, down)| heard.take(*key, *down, want));
        heard.done
    }

    #[test]
    fn keys_and_shortcuts_are_heard() {
        assert_eq!(hear(Want::Key, &[(0xa4, true)]), Some(Combo::key(0xa4)));
        assert_eq!(hear(Want::Shortcut, &[(0xa4, true), (0xa4, false)]), None);
        assert_eq!(hear(Want::Any, &[(0xa4, true), (0xa4, false)]), Some(Combo::key(0xa4)));
        assert_eq!(hear(Want::Any, &[(0xa2, true), (0x43, true), (0x43, false), (0xa2, false)]), Some(Combo { modifiers: 2, key: 0x43 }));
        assert_eq!(hear(Want::Shortcut, &[(0xa2, true), (0xa0, true), (0xa0, false), (0xa1, true), (0x30, true), (0x31, true)]), Some(Combo { modifiers: 6, key: 0x30 }));
        assert_eq!(hear(Want::Shortcut, &[(0xa2, true), (0xa2, false), (0x70, true)]), Some(Combo::key(0x70)));
    }
}
