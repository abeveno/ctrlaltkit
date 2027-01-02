//! Phím và chuột thành chuỗi ký tự điều khiển kiểu xterm.

use alacritty_terminal::term::TermMode;
use eframe::egui::{Key, Modifiers};

/// Mã của một phím không phải chữ, hoặc chữ đi với Ctrl. Chữ thường đi bằng đường khác.
pub fn encode(key: Key, modifiers: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    let (shift, alt, ctrl) = (modifiers.shift, modifiers.alt, modifiers.ctrl);
    let number = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    // Phím di chuyển: có phím bổ trợ thì kèm số của chúng.
    let letter = |end: char| {
        Some(if number > 1 {
            format!("\x1b[1;{number}{end}")
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{end}")
        } else {
            format!("\x1b[{end}")
        })
    };
    let tilde = |code: u8| Some(if number > 1 { format!("\x1b[{code};{number}~") } else { format!("\x1b[{code}~") });
    let function = |end: char| Some(if number > 1 { format!("\x1b[1;{number}{end}") } else { format!("\x1bO{end}") });
    let text = match key {
        Key::ArrowUp => letter('A'),
        Key::ArrowDown => letter('B'),
        Key::ArrowRight => letter('C'),
        Key::ArrowLeft => letter('D'),
        Key::End => letter('F'),
        Key::Home => letter('H'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => function('P'),
        Key::F2 => function('Q'),
        Key::F3 => function('R'),
        Key::F4 => function('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ => None,
    };
    if let Some(text) = text {
        return Some(text.into_bytes());
    }
    let escape = |byte: u8| Some(if alt { vec![0x1b, byte] } else { vec![byte] });
    match key {
        Key::Enter => escape(b'\r'),
        Key::Tab if shift => Some(b"\x1b[Z".to_vec()),
        Key::Tab => escape(b'\t'),
        Key::Escape => escape(0x1b),
        Key::Backspace => escape(if ctrl { 0x08 } else { 0x7f }),
        _ if ctrl => escape(control(key)?),
        _ => None,
    }
}

/// Ctrl+A là 1, Ctrl+Z là 26, và vài dấu.
fn control(key: Key) -> Option<u8> {
    let name = key.name().as_bytes();
    if let [letter @ b'A'..=b'Z'] = name {
        return Some(letter - b'A' + 1);
    }
    match key {
        Key::Space | Key::Num2 => Some(0),
        Key::OpenBracket | Key::Num3 => Some(0x1b),
        Key::Backslash | Key::Num4 => Some(0x1c),
        Key::CloseBracket | Key::Num5 => Some(0x1d),
        Key::Num6 => Some(0x1e),
        Key::Minus | Key::Slash | Key::Num7 => Some(0x1f),
        Key::Num8 => Some(0x7f),
        _ => None,
    }
}

/// Báo chuột cho chương trình đang chạy trên máy chủ (mc, htop, tmux). `button`: 0 trái, 1 giữa, 2 phải, 64 và 65 là con lăn.
pub fn mouse(mode: TermMode, button: u8, column: usize, line: usize, pressed: bool, moving: bool, modifiers: Modifiers) -> Option<Vec<u8>> {
    let extra = 4 * u8::from(modifiers.shift) + 8 * u8::from(modifiers.alt) + 16 * u8::from(modifiers.ctrl) + 32 * u8::from(moving);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{};{};{}{end}", button + extra, column + 1, line + 1).into_bytes());
    }
    // Kiểu cũ không diễn tả được chỗ quá xa.
    let button = if pressed { button } else { 3 };
    let place = |at: usize| u8::try_from(at + 33).ok();
    Some(vec![0x1b, b'[', b'M', 32 + button + extra, place(column)?, place(line)?])
}

/// Chữ dán vào: bỏ ký tự điều khiển để nội dung chép từ web không tự chạy lệnh được.
pub fn pasted(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    let clean: String = text.chars().filter(|c| matches!(c, '\r' | '\t') || !c.is_control()).collect();
    if mode.contains(TermMode::BRACKETED_PASTE) { format!("\x1b[200~{clean}\x1b[201~").into_bytes() } else { clean.into_bytes() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_become_sequences() {
        let show = |key, modifiers, mode| encode(key, modifiers, mode).map(|b| String::from_utf8(b).unwrap().replace('\x1b', "^"));
        let (none, plain) = (Modifiers::NONE, TermMode::NONE);
        assert_eq!(show(Key::ArrowUp, none, plain).unwrap(), "^[A");
        assert_eq!(show(Key::ArrowUp, none, TermMode::APP_CURSOR).unwrap(), "^OA");
        assert_eq!(show(Key::ArrowLeft, Modifiers::CTRL, TermMode::APP_CURSOR).unwrap(), "^[1;5D");
        assert_eq!(show(Key::Delete, Modifiers::SHIFT, plain).unwrap(), "^[3;2~");
        assert_eq!(show(Key::F5, none, plain).unwrap(), "^[15~");
        assert_eq!(show(Key::Tab, Modifiers::SHIFT, plain).unwrap(), "^[Z");
        assert_eq!(encode(Key::D, Modifiers::CTRL, plain), Some(vec![4]));
        assert_eq!(encode(Key::Space, Modifiers::CTRL, plain), Some(vec![0]));
        assert_eq!(encode(Key::Backspace, none, plain), Some(vec![0x7f]));
        assert_eq!(encode(Key::Enter, Modifiers::ALT, plain), Some(b"\x1b\r".to_vec()));
        assert_eq!(encode(Key::A, none, plain), None);
    }

    #[test]
    fn mouse_and_paste() {
        let none = Modifiers::NONE;
        assert_eq!(mouse(TermMode::SGR_MOUSE, 0, 9, 4, false, false, none).unwrap(), b"\x1b[<0;10;5m");
        assert_eq!(mouse(TermMode::NONE, 0, 0, 0, true, false, none).unwrap(), b"\x1b[M !!");
        assert_eq!(mouse(TermMode::NONE, 0, 300, 0, true, false, none), None);
        assert_eq!(pasted("a\r\nb\x1b[201~rm\n", TermMode::BRACKETED_PASTE), b"\x1b[200~a\rb[201~rm\r\x1b[201~");
        assert_eq!(pasted("đ\tx", TermMode::NONE), "đ\tx".as_bytes());
    }
}
