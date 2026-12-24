//! Hiện phím đang bấm lên video. Phím chỉ nằm trong bộ nhớ chừng một giây để vẽ, không ghi ra đâu cả.

use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DeleteObject, FW_SEMIBOLD, GetTextExtentPoint32W,
    OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, GetKeyboardLayout, ToUnicodeEx};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{HSTRING, w};

use super::frames::blend;
use crate::config::{Hotkey, ShownKeys};
use crate::screen::Bitmap;

const SHIFT: usize = 0x10;
const CONTROL: usize = 0x11;
const ALT: usize = 0x12;
const CAPITAL: usize = 0x14;
const WINDOWS: [usize; 2] = [0x5b, 0x5c];

/// Hiện rõ bao lâu, rồi mờ dần trong bao lâu.
const STAY: f64 = 1.3;
const FADE: f64 = 0.35;
/// Dòng chữ đang gõ dài nhất.
const LONGEST: usize = 32;

/// Tên phím không gõ ra chữ.
fn special(key: usize) -> Option<String> {
    let name = match key {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0d => "Enter",
        0x13 => "Pause",
        0x1b => "Esc",
        0x20 => "Space",
        0x21 => "PgUp",
        0x22 => "PgDn",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "←",
        0x26 => "↑",
        0x27 => "→",
        0x28 => "↓",
        0x2c => "PrtSc",
        0x2d => "Insert",
        0x2e => "Delete",
        0x5d => "Menu",
        0x70..=0x87 => return Some(format!("F{}", key - 0x6f)),
        _ => return None,
    };
    Some(name.to_owned())
}

/// Phím bổ trợ, nút chuột và mã mà bộ gõ dùng nội bộ: không tự hiện lên.
fn is_ignored(key: usize) -> bool {
    matches!(key, 0..=0x07 | 0x0a..=0x0b | 0x0e..=0x12 | 0x14..=0x1a | 0x1c..=0x1f | 0x5b | 0x5c | 0x5f | 0x90..=0x91 | 0xa0..=0xa5 | 0xe5..=0xff)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Modifiers {
    control: bool,
    shift: bool,
    alt: bool,
    windows: bool,
}

impl Modifiers {
    /// Cùng cách đánh số với `Hotkey`.
    fn bits(self) -> u32 {
        self.alt as u32 | (self.control as u32) << 1 | (self.shift as u32) << 2 | (self.windows as u32) << 3
    }

    fn prefix(self) -> String {
        [(self.windows, "Win + "), (self.control, "Ctrl + "), (self.alt, "Alt + "), (self.shift, "Shift + ")]
            .into_iter()
            .filter_map(|(held, name)| held.then_some(name))
            .collect()
    }
}

/// Dòng đang hiện.
#[derive(Debug, Default, PartialEq)]
struct Line {
    text: String,
    /// Đang gõ chữ: chữ sau nối tiếp chữ trước.
    typing: bool,
    repeat: u32,
    time: f64,
}

impl Line {
    fn shown(&self) -> String {
        if self.repeat > 1 { format!("{}  ×{}", self.text, self.repeat) } else { self.text.clone() }
    }

    fn alpha(&self, time: f64) -> f32 {
        if self.text.is_empty() { 0.0 } else { (1.0 - (time - self.time - STAY) / FADE).clamp(0.0, 1.0) as f32 }
    }

    fn press(&mut self, key: usize, held: Modifiers, typed: Option<char>, mode: ShownKeys, time: f64) {
        // Ctrl + Alt là AltGr trên nhiều bàn phím: nếu ra chữ thì đó là gõ chữ.
        let plain = !held.windows && held.control == held.alt;
        let typed = typed.filter(|_| plain);
        let expired = self.alpha(time) == 0.0;
        if let Some(character) = typed.or((key == 0x20 && plain && !held.control).then_some(' ')) {
            if mode != ShownKeys::All {
                return;
            }
            if expired || !self.typing {
                *self = Line { typing: true, ..Line::default() };
            }
            self.text.push(character);
            if self.text.chars().count() > LONGEST {
                self.text = self.text.chars().skip(1).collect();
            }
        } else {
            let function = matches!(key, 0x70..=0x87);
            // Shift một mình không làm thành phím tắt, trừ khi đi với phím chức năng.
            if mode != ShownKeys::All && !function && !held.control && !held.alt && !held.windows {
                return;
            }
            let Some(name) = special(key).or_else(|| char_name(key)) else { return };
            let text = held.prefix() + &name;
            let repeat = if !expired && !self.typing && self.text == text { self.repeat + 1 } else { 1 };
            *self = Line { text, repeat, ..Line::default() };
        }
        self.time = time;
    }
}

/// Bố cục bàn phím của cửa sổ đang gõ.
fn layout() -> windows::Win32::UI::Input::KeyboardAndMouse::HKL {
    unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None)) }
}

/// Chữ mà phím này gõ ra với các phím đang giữ.
fn typed(key: usize, held: Modifiers, capital: bool) -> Option<char> {
    let mut state = [0u8; 256];
    for (index, down) in [(SHIFT, held.shift), (CONTROL, held.control), (ALT, held.alt)] {
        state[index] = (down as u8) << 7;
    }
    state[CAPITAL] = capital as u8;
    let mut buffer = [0u16; 8];
    // Bit 2: không làm ảnh hưởng tới phím dấu mà người dùng đang gõ dở.
    let count = unsafe { ToUnicodeEx(key as u32, 0, &state, &mut buffer, 4, Some(layout())) };
    let text = char::decode_utf16(buffer[..count.unsigned_abs().min(8) as usize].iter().copied()).next()?.ok()?;
    (!text.is_control() && text != ' ').then_some(text)
}

/// Tên in trên phím, để ghép vào phím tắt.
fn char_name(key: usize) -> Option<String> {
    match key {
        0x30..=0x39 | 0x41..=0x5a => Some(char::from(key as u8).to_string()),
        _ => typed(key, Modifiers::default(), false).map(|c| c.to_uppercase().to_string()),
    }
}

/// Dòng chữ đã vẽ: độ phủ của từng điểm ảnh, kể cả nền bo tròn.
struct Label {
    text: String,
    width: i32,
    height: i32,
    ink: Vec<u8>,
}

impl Label {
    fn render(text: &str, size: i32) -> Result<Label> {
        let wide = HSTRING::from(text);
        unsafe {
            let font = CreateFontW(
                -size, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY,
                DEFAULT_PITCH.0 as u32, w!("Segoe UI"),
            );
            let draw = || -> Result<Label> {
                let probe = Bitmap::new(1, 1)?;
                let previous = SelectObject(probe.dc, font.into());
                let mut extent = SIZE::default();
                let measured = GetTextExtentPoint32W(probe.dc, &wide, &mut extent).as_bool();
                SelectObject(probe.dc, previous);
                ensure!(measured, "cannot measure the text");
                let (side, edge) = (size * 7 / 10, size / 4);
                let mut bitmap = Bitmap::new(extent.cx + side * 2, extent.cy + edge * 2)?;
                bitmap.data_mut().fill(0);
                let previous = SelectObject(bitmap.dc, font.into());
                SetBkMode(bitmap.dc, TRANSPARENT);
                SetTextColor(bitmap.dc, COLORREF(0x00ff_ffff));
                let drawn = TextOutW(bitmap.dc, side, edge, &wide).as_bool();
                SelectObject(bitmap.dc, previous);
                ensure!(drawn, "cannot draw the text");
                let ink = bitmap.data().chunks_exact(4).map(|p| p[1]).collect();
                Ok(Label { text: text.to_owned(), width: bitmap.width, height: bitmap.height, ink })
            };
            let label = draw();
            let _ = DeleteObject(font.into());
            label
        }
    }

    fn draw(&self, frame: &mut [u8], width: i32, height: i32, left: i32, top: i32, alpha: f32) {
        let radius = self.height as f32 * 0.28;
        for y in 0.max(-top)..self.height.min(height - top) {
            for x in 0.max(-left)..self.width.min(width - left) {
                // Khoảng cách tới góc bo tròn gần nhất.
                let dx = (radius - x as f32 - 0.5).max(x as f32 + 0.5 - (self.width as f32 - radius)).max(0.0);
                let dy = (radius - y as f32 - 0.5).max(y as f32 + 0.5 - (self.height as f32 - radius)).max(0.0);
                let cover = (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
                let pixel = &mut frame[(((top + y) * width + left + x) * 4) as usize..][..3];
                blend(pixel, [30, 26, 24], cover * alpha * 0.82);
                blend(pixel, [255, 255, 255], self.ink[(y * self.width + x) as usize] as f32 / 255.0 * alpha);
            }
        }
    }
}

pub struct Keys {
    mode: ShownKeys,
    /// Phím điều khiển của chính bộ quay, không đưa vào video.
    own: Vec<Hotkey>,
    down: [bool; 256],
    polled: Option<Instant>,
    line: Line,
    label: Option<Label>,
}

impl Keys {
    pub fn new(mode: ShownKeys, own: Vec<Hotkey>) -> Keys {
        Keys { mode, own, down: [false; 256], polled: None, line: Line::default(), label: None }
    }

    /// Xem phím nào vừa được bấm, rồi vẽ dòng đang hiện ở giữa, sát đáy khung hình.
    pub fn compose(&mut self, frame: &mut [u8], width: i32, height: i32, time: f64) {
        if self.mode == ShownKeys::Off {
            return;
        }
        self.poll(time);
        self.draw(frame, width, height, time);
    }

    fn poll(&mut self, time: f64) {
        // Khung đầu tiên và ngay sau khi tạm dừng: Windows còn nhớ các phím bấm trước đó, phải bỏ qua.
        let stale = self.polled.is_none_or(|t| t.elapsed() > Duration::from_millis(400));
        self.polled = Some(Instant::now());
        let state: Vec<u16> = (0..256).map(|key| unsafe { GetAsyncKeyState(key) } as u16).collect();
        let is_down = |key: usize| state[key] & 0x8000 != 0;
        let held = Modifiers { control: is_down(CONTROL), shift: is_down(SHIFT), alt: is_down(ALT), windows: WINDOWS.into_iter().any(is_down) };
        let capital = unsafe { GetKeyState(CAPITAL as i32) } & 1 != 0;
        for key in 0..256 {
            // Bit thấp báo cú bấm nhanh nằm gọn giữa hai khung hình.
            let pressed = (is_down(key) || state[key] & 1 != 0) && !self.down[key];
            self.down[key] = is_down(key);
            let own = self.own.iter().any(|h| h.key as usize == key && h.modifiers == held.bits());
            if pressed && !stale && !own && !is_ignored(key) {
                self.line.press(key, held, typed(key, held, capital), self.mode, time);
            }
        }
    }

    fn draw(&mut self, frame: &mut [u8], width: i32, height: i32, time: f64) {
        let alpha = self.line.alpha(time);
        if alpha == 0.0 {
            return;
        }
        let text = self.line.shown();
        if self.label.as_ref().is_none_or(|l| l.text != text) {
            self.label = Label::render(&text, (height / 26).clamp(16, 72)).ok();
        }
        if let Some(label) = &self.label {
            label.draw(frame, width, height, (width - label.width) / 2, height - label.height - height / 18, alpha);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers { control: false, shift: false, alt: false, windows: false };
    const CTRL: Modifiers = Modifiers { control: true, ..NONE };

    #[test]
    fn shortcuts_hide_what_is_typed() {
        let mut line = Line::default();
        for (key, held, typed) in [(0x41, NONE, Some('a')), (0x31, Modifiers { shift: true, ..NONE }, Some('!')), (0x20, NONE, None), (0x0d, NONE, None)] {
            line.press(key, held, typed, ShownKeys::Shortcuts, 1.0);
            assert_eq!(line, Line::default(), "{key:x}");
        }
        // AltGr + E gõ ra chữ €, không phải phím tắt.
        line.press(0x45, Modifiers { control: true, alt: true, ..NONE }, Some('€'), ShownKeys::Shortcuts, 1.0);
        assert_eq!(line, Line::default());

        line.press(0x5a, CTRL, None, ShownKeys::Shortcuts, 1.0);
        assert_eq!(line.shown(), "Ctrl + Z");
        line.press(0x5a, CTRL, None, ShownKeys::Shortcuts, 1.4);
        assert_eq!(line.shown(), "Ctrl + Z  ×2");
        line.press(0x74, Modifiers { shift: true, ..NONE }, None, ShownKeys::Shortcuts, 1.6);
        assert_eq!(line.shown(), "Shift + F5");
        line.press(0x44, Modifiers { windows: true, ..NONE }, Some('d'), ShownKeys::Shortcuts, 1.7);
        assert_eq!(line.shown(), "Win + D");
        // Hiện xong rồi bấm lại thì đếm từ đầu.
        line.press(0x44, Modifiers { windows: true, ..NONE }, Some('d'), ShownKeys::Shortcuts, 9.0);
        assert_eq!(line.shown(), "Win + D");
    }

    #[test]
    fn typing_joins_into_a_line() {
        let mut line = Line::default();
        for (index, c) in "xin chào".chars().enumerate() {
            let typed = (c != ' ').then_some(c);
            line.press(if c == ' ' { 0x20 } else { 0x41 }, NONE, typed, ShownKeys::All, index as f64 * 0.2);
        }
        assert_eq!(line.shown(), "xin chào");
        line.press(0x0d, NONE, None, ShownKeys::All, 2.0);
        assert_eq!(line.shown(), "Enter");
        for i in 0..100 {
            line.press(0x41, NONE, Some('a'), ShownKeys::All, 3.0 + i as f64 * 0.01);
        }
        assert_eq!(line.text.chars().count(), LONGEST);
    }

    #[test]
    fn fades_out() {
        let line = Line { text: "F1".into(), time: 10.0, ..Line::default() };
        assert_eq!((line.alpha(10.5), line.alpha(10.0 + STAY + FADE)), (1.0, 0.0));
        assert!((0.4..0.6).contains(&line.alpha(10.0 + STAY + FADE / 2.0)));
    }

    #[test]
    fn label_stays_inside_the_frame() {
        let (width, height) = (400, 300);
        let mut keys = Keys::new(ShownKeys::All, Vec::new());
        keys.line = Line { text: "Ctrl + Shift + S".into(), ..Line::default() };
        let mut frame = vec![200u8; (width * height * 4) as usize];
        keys.draw(&mut frame, width, height, 0.0);
        let changed: Vec<usize> = frame.chunks_exact(4).enumerate().filter(|(_, p)| p[..3] != [200; 3]).map(|(i, _)| i).collect();
        assert!(changed.len() > 1000);
        assert!(changed.iter().all(|i| i / width as usize > 200 && i / (width as usize) < 290));
        assert!(frame.chunks_exact(4).any(|p| p[0] > 240), "không thấy chữ trắng");
        // Khung quá nhỏ thì phần thừa bị cắt chứ không hỏng.
        keys.draw(&mut vec![0; 64 * 32 * 4], 64, 32, 0.0);
    }
}
