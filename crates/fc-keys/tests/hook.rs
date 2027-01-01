//! Thử bộ bắt phím thật của Windows mà không đụng tới bàn phím của người dùng: chỉ phím có dấu `TRIAL` mới được xử lý, và
//! một bộ bắt phím cài trước đó giữ lại mọi kết quả, không cho tới cửa sổ nào.
//!
//!   cargo test -p fc-keys --features trial --test hook
#![cfg(all(windows, feature = "trial"))]

use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use fc_keys::engine::Act;
use fc_keys::hook::{Hook, TRIAL};
use fc_keys::recorder::{Recorder, Want};
use fc_keys::{Combo, Config, Remap, Shortcut, Target};
use fc_typing::{Macro, Method, Toggle, Typing};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY};
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_UP, MSG, SetWindowsHookExW, WH_KEYBOARD_LL};

static SEEN: Mutex<Vec<(u32, u32, bool, usize)>> = Mutex::new(Vec::new());

unsafe extern "system" fn observe(code: i32, wide: WPARAM, long: LPARAM) -> LRESULT {
    let data = unsafe { &*(long.0 as *const KBDLLHOOKSTRUCT) };
    // Bit 0 bật: phím thử hoặc phím `hook` gửi. Phím thật và phím của chương trình khác thì cho qua.
    if code == 0 && (data.dwExtraInfo == TRIAL || data.dwExtraInfo == 0x4341_4b01) {
        SEEN.lock().unwrap().push((data.vkCode, data.scanCode, !data.flags.contains(LLKHF_UP), data.dwExtraInfo));
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, wide, long) }
}

fn press(events: &[(u32, bool)]) {
    for (key, down) in events {
        let flags = if *down { Default::default() } else { KEYEVENTF_KEYUP };
        let keyboard = KEYBDINPUT { wVk: VIRTUAL_KEY(*key as u16), dwFlags: flags, dwExtraInfo: TRIAL, ..Default::default() };
        unsafe { SendInput(&[INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: keyboard } }], size_of::<INPUT>() as i32) };
    }
}

/// Chờ tới khi không có gì mới trong một lúc.
fn take() -> Vec<(u32, u32, bool, usize)> {
    let mut count = usize::MAX;
    loop {
        std::thread::sleep(Duration::from_millis(60));
        let now = SEEN.lock().unwrap().len();
        if now == count {
            return std::mem::take(&mut SEEN.lock().unwrap());
        }
        count = now;
    }
}

fn keys(seen: &[(u32, u32, bool, usize)]) -> Vec<(u32, bool)> {
    seen.iter().filter(|s| s.0 != 0xff).map(|s| (s.0, s.2)).collect()
}

/// Chữ mà một ô nhập sẽ có sau những sự kiện đã thấy.
fn screen(seen: &[(u32, u32, bool, usize)]) -> String {
    let mut text = Vec::new();
    for (key, scan, down, _) in seen {
        match key {
            _ if !down => {}
            0xe7 => text.push(char::from_u32(*scan).unwrap()),
            0x08 => _ = text.pop(),
            0x0d => text.push('\n'),
            0x20 => text.push(' '),
            0xbc => text.push(','),
            0x41..=0x5a => text.push(char::from(*key as u8).to_ascii_lowercase()),
            _ => {}
        }
    }
    text.into_iter().collect()
}

fn write(keys: &str) {
    for c in keys.chars() {
        let key = match c {
            '\n' => 0x0d,
            '<' => 0x08,
            ',' => 0xbc,
            c => c.to_ascii_uppercase() as u32,
        };
        press(&[(key, true), (key, false)]);
    }
}

/// Bộ gõ qua bàn phím thật: sửa chữ, gõ tắt, và phím bật tắt.
fn typing() {
    let settings = Typing { enabled: true, method: Some(Method::Telex), toggle: Some(Toggle::CtrlShift), macros: vec![Macro { from: "vn".into(), to: "Việt Nam".into() }], ..Typing::default() };
    let (acts, work) = channel();
    let hook = Hook::start(&Config { typing: settings.clone(), ..Config::default() }, Box::new(move |act| acts.send(act).unwrap())).unwrap();
    take();
    write("tieengs vieetj, window vn\ntoans<");
    assert_eq!(screen(&take()), "tiếng việt, window Việt Nam\ntóa");

    let turn = || {
        press(&[(0xa2, true), (0xa0, true), (0xa0, false), (0xa2, false)]);
        std::thread::sleep(Duration::from_millis(60));
        work.try_iter().last()
    };
    assert!(matches!(turn(), Some(Act::Turned { on: false, .. })));
    write("tieengs");
    assert_eq!(screen(&take()), "tieengs");
    // Ctrl+Shift cùng một phím khác là phím tắt của ứng dụng, không phải bật tắt.
    press(&[(0xa2, true), (0xa0, true), (0x54, true), (0x54, false), (0xa0, false), (0xa2, false)]);
    take();
    assert_eq!(work.try_recv().ok(), None);
    assert!(matches!(turn(), Some(Act::Turned { on: true, .. })));

    hook.set(&Config { typing: Typing { method: Some(Method::Hangul), ..settings }, ..Config::default() });
    std::thread::sleep(Duration::from_millis(100));
    take();
    write("dkssudgktpdy\n");
    assert_eq!(screen(&take()), "안녕하세요\n");
    let started = Instant::now();
    write(&"dkssudgktpdy ".repeat(40));
    println!("520 phím tiếng Hàn: {:?}", started.elapsed());
    assert_eq!(screen(&take()), "안녕하세요 ".repeat(40));
    drop(hook);
    take();
}

#[test]
fn real_windows_hook() {
    let (ready, started) = channel();
    std::thread::spawn(move || unsafe {
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(observe), None, 0);
        ready.send(hook.is_ok()).unwrap();
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
    });
    assert!(started.recv().unwrap());

    let to = |key| Target::Keys(Combo::key(key));
    let text = "Xin chào 😀\nbạn ".repeat(200);
    let shortcut = |modifiers, key, to| Shortcut { from: Combo { modifiers, key }, to, app: String::new(), enabled: true };
    let mut config = Config {
        keys: vec![Remap { from: 0x21, to: to(0x24), enabled: true }, Remap { from: 0xa4, to: to(0x5b), enabled: true }],
        shortcuts: vec![shortcut(6, 0x30, Target::Text(text.clone())), shortcut(6, 0x31, Target::App("--files".into()))],
        ..Config::default()
    };
    let (acts, work) = channel();
    let hook = Hook::start(&config, Box::new(move |act| acts.send(act).unwrap())).unwrap();

    // Phím không đổi thì đi thẳng, còn nguyên dấu của người gửi.
    press(&[(0x41, true), (0x41, false)]);
    assert!(matches!(take()[..], [(0x41, _, true, TRIAL), (0x41, _, false, TRIAL)]));

    press(&[(0x21, true), (0x21, false), (0xa4, true), (0x45, true), (0x45, false), (0xa4, false)]);
    assert_eq!(keys(&take()), [(0x24, true), (0x24, false), (0x5b, true), (0x45, true), (0x45, false), (0x5b, false)]);

    // Đoạn chữ dài tới đủ và đúng thứ tự, sau khi Ctrl và Shift đã nhả.
    press(&[(0xa2, true), (0xa0, true), (0x30, true), (0x30, false), (0xa0, false), (0xa2, false)]);
    let started = Instant::now();
    let seen = take();
    println!("đoạn {} chữ: {} sự kiện, {:?}", text.chars().count(), seen.len(), started.elapsed());
    assert_eq!(keys(&seen)[..4], [(0xa2, true), (0xa0, true), (0xa0, false), (0xa2, false)]);
    let mut typed = Vec::new();
    for (key, scan, down, _) in &seen[4..] {
        match key {
            0xe7 if *down => typed.push(*scan as u16),
            0x0d if *down => typed.push(10),
            _ => {}
        }
    }
    assert_eq!(String::from_utf16(&typed).unwrap(), text);

    press(&[(0xa2, true), (0xa0, true), (0x31, true), (0x31, true), (0x31, false), (0xa0, false), (0xa2, false)]);
    assert_eq!(work.recv_timeout(Duration::from_secs(2)).unwrap(), Act::App("--files".into()));
    take();
    assert!(work.try_recv().is_err());

    // Mỗi phím chỉ chậm thêm chút xíu.
    let started = Instant::now();
    for _ in 0..500 {
        press(&[(0x41, true), (0x41, false)]);
    }
    println!("1000 phím qua hai bộ bắt phím: {:?}", started.elapsed());
    take();

    // Đổi thiết lập lúc đang chạy, rồi tắt hẳn khi một phím còn giữ.
    press(&[(0xa4, true)]);
    config.keys.remove(0);
    hook.set(&config);
    std::thread::sleep(Duration::from_millis(100));
    press(&[(0x21, true), (0x21, false)]);
    assert_eq!(keys(&take()), [(0x5b, true), (0x21, true), (0x21, false)]);
    drop(hook);
    assert_eq!(keys(&take()), [(0x5b, false)]);
    press(&[(0xa4, false)]);
    assert_eq!(keys(&take()), [(0xa4, false)]);

    typing();

    // Ô "Bấm phím" nghe đủ cả tổ hợp, nuốt hết phím, và nghe lại được nhiều lần.
    for (modifiers, held) in [(2, vec![0xa2]), (6, vec![0xa2, 0xa0]), (4, vec![0xa0]), (3, vec![0xa4, 0xa2])] {
        let recorder = Recorder::start(Want::Shortcut).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        held.iter().for_each(|key| press(&[(*key, true)]));
        press(&[(0x86, true), (0x86, false)]);
        held.iter().for_each(|key| press(&[(*key, false)]));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(recorder.heard().done, Some(Combo { modifiers, key: 0x86 }));
        drop(recorder);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(keys(&take()), []);
    }
}
