//! Mã phím ảo của Windows: tên để hiện, phím bổ trợ, và danh sách cho chọn.

use fc_model::lang::tr;

pub const SHIFT: [u32; 2] = [0xa0, 0xa1];
pub const CTRL: [u32; 2] = [0xa2, 0xa3];
pub const ALT: [u32; 2] = [0xa4, 0xa5];
pub const WIN: [u32; 2] = [0x5b, 0x5c];

/// Theo thứ tự hay viết: Ctrl, Shift, Alt, Win.
pub const MODIFIERS: [(u32, &str); 4] = [(2, "Ctrl"), (4, "Shift"), (1, "Alt"), (8, "Win")];

/// Bit `MOD_*` của một phím bổ trợ; 0 nếu là phím thường.
pub fn modifier(key: u32) -> u32 {
    match key {
        0xa0 | 0xa1 | 0x10 => 4,
        0xa2 | 0xa3 | 0x11 => 2,
        0xa4 | 0xa5 | 0x12 => 1,
        0x5b | 0x5c => 8,
        _ => 0,
    }
}

pub fn is_modifier(key: u32) -> bool {
    modifier(key) != 0
}

/// Hai phím trái và phải của một bit.
pub fn sides(bit: u32) -> [u32; 2] {
    match bit {
        1 => ALT,
        2 => CTRL,
        4 => SHIFT,
        _ => WIN,
    }
}

/// Phím gõ ra chữ.
pub fn types_text(key: u32) -> bool {
    matches!(key, 0x20 | 0x30..=0x39 | 0x41..=0x5a | 0x60..=0x6f | 0xba..=0xc0 | 0xdb..=0xdf | 0xe2)
}

/// Phím phải gửi kèm cờ "mở rộng", không thì Windows hiểu thành phím của cụm số.
pub fn is_extended(key: u32) -> bool {
    matches!(key, 0x21..=0x28 | 0x2c..=0x2e | 0x03 | 0x5b..=0x5d | 0x6f | 0x90 | 0xa3 | 0xa5 | 0xa6..=0xb7)
}

/// Ký tự in trên phím theo bàn phím đang dùng.
#[cfg(windows)]
fn printed(key: u32) -> Option<char> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_CHAR, MapVirtualKeyW};
    // Bit cao nhất báo đây là phím dấu.
    char::from_u32(unsafe { MapVirtualKeyW(key, MAPVK_VK_TO_CHAR) } & 0xffff).filter(|c| !c.is_control() && *c != ' ')
}

#[cfg(not(windows))]
fn printed(_key: u32) -> Option<char> {
    None
}

pub fn name(key: u32) -> String {
    let left = |name: &str| tr("Left {}", "{} trái").replace("{}", name);
    let right = |name: &str| tr("Right {}", "{} phải").replace("{}", name);
    let text = match key {
        0 => "...",
        0x03 => "Break",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0d => "Enter",
        0x10 => "Shift",
        0x11 => "Ctrl",
        0x12 => "Alt",
        0x13 => "Pause",
        0x14 => "Caps Lock",
        0x15 => "Hangul / Kana",
        0x19 => "Hanja / Kanji",
        0x1b => "Esc",
        0x1c => "変換",
        0x1d => "無変換",
        0x20 => tr("Space", "Phím cách"),
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "←",
        0x26 => "↑",
        0x27 => "→",
        0x28 => "↓",
        0x2c => "Print Screen",
        0x2d => "Insert",
        0x2e => "Delete",
        0x30..=0x39 | 0x41..=0x5a => return char::from(key as u8).to_string(),
        0x5b => return left("Win"),
        0x5c => return right("Win"),
        0x5d => tr("Menu key", "Phím menu"),
        0x5f => tr("Sleep", "Ngủ"),
        0x60..=0x69 => return format!("Num {}", key - 0x60),
        0x6a => "Num *",
        0x6b => "Num +",
        0x6c => "Num ,",
        0x6d => "Num -",
        0x6e => "Num .",
        0x6f => "Num /",
        0x70..=0x87 => return format!("F{}", key - 0x6f),
        0x90 => "Num Lock",
        0x91 => "Scroll Lock",
        0xa0 => return left("Shift"),
        0xa1 => return right("Shift"),
        0xa2 => return left("Ctrl"),
        0xa3 => return right("Ctrl"),
        0xa4 => return left("Alt"),
        0xa5 => return right("Alt"),
        0xa6 => tr("Browser: back", "Trình duyệt: quay lại"),
        0xa7 => tr("Browser: forward", "Trình duyệt: đi tới"),
        0xa8 => tr("Browser: refresh", "Trình duyệt: tải lại"),
        0xaa => tr("Browser: search", "Trình duyệt: tìm kiếm"),
        0xac => tr("Browser: home page", "Trình duyệt: trang chủ"),
        0xad => tr("Mute", "Tắt tiếng"),
        0xae => tr("Volume down", "Giảm âm lượng"),
        0xaf => tr("Volume up", "Tăng âm lượng"),
        0xb0 => tr("Next track", "Bài tiếp theo"),
        0xb1 => tr("Previous track", "Bài trước"),
        0xb2 => tr("Stop the music", "Dừng nhạc"),
        0xb3 => tr("Play / pause", "Phát / tạm dừng"),
        0xb4 => tr("Open the mail program", "Mở chương trình email"),
        0xb7 => tr("Open the calculator", "Mở máy tính bỏ túi"),
        _ => return printed(key).map_or_else(|| format!("0x{key:02X}"), |c| c.to_string()),
    };
    text.to_owned()
}

/// Các phím cho chọn từ danh sách, xếp theo nhóm.
pub fn all() -> impl Iterator<Item = u32> {
    let modifiers = [0xa2, 0xa3, 0xa0, 0xa1, 0xa4, 0xa5, 0x5b, 0x5c, 0x5d];
    let common = [0x1b, 0x09, 0x14, 0x20, 0x0d, 0x08, 0x2d, 0x2e, 0x24, 0x23, 0x21, 0x22, 0x25, 0x26, 0x27, 0x28, 0x2c, 0x91, 0x13, 0x90];
    let media = [0xad, 0xae, 0xaf, 0xb3, 0xb1, 0xb0, 0xb2, 0xa6, 0xa7, 0xa8, 0xaa, 0xac, 0xb4, 0xb7, 0x5f];
    let marks = [0xc0, 0xbd, 0xbb, 0xdb, 0xdd, 0xdc, 0xba, 0xde, 0xbc, 0xbe, 0xbf, 0xe2];
    modifiers.into_iter().chain(common).chain(0x41..=0x5a).chain(0x30..=0x39).chain(0x70..=0x87).chain(media).chain(marks).chain(0x60..=0x6f).chain([0x15, 0x19, 0x1c, 0x1d])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_key_has_its_own_name() {
        let names: Vec<String> = all().filter(|k| !matches!(k, 0xba..=0xe2)).map(name).collect();
        let different: std::collections::HashSet<&String> = names.iter().collect();
        assert_eq!(different.len(), names.len());
        assert!(names.iter().all(|n| !n.starts_with("0x")), "{names:?}");
        assert_eq!(name(0xa4), "Left Alt");
    }

    #[test]
    fn sides_match_their_bit() {
        for (bit, _) in MODIFIERS {
            assert!(sides(bit).iter().all(|k| modifier(*k) == bit));
        }
    }
}
