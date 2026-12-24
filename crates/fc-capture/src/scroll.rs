//! Chụp cửa sổ cuộn: lăn chuột từng nấc, chụp lại và ghép.

use std::time::{Duration, Instant};

use anyhow::Result;
use image::RgbaImage;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{SetCursorPos, SetForegroundWindow};

use crate::screen::{self, Rect};
use crate::stitch::{Step, Stitcher};

/// Ảnh dài hơn mức này hầu như không chương trình nào mở nổi.
const MAX_HEIGHT: u32 = 60_000;

fn wheel(amount: i32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { mouseData: amount as u32, dwFlags: MOUSEEVENTF_WHEEL, ..Default::default() } },
    };
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

fn frame(rect: Rect) -> Result<RgbaImage> {
    Ok(screen::grab(rect, false)?.to_image())
}

/// Chờ trang vẽ xong: hai lần chụp liên tiếp giống nhau (nhiều trình duyệt cuộn mượt).
fn settled(rect: Rect, before: &RgbaImage) -> Result<RgbaImage> {
    let started = Instant::now();
    let mut last = frame(rect)?;
    let mut moved = last != *before;
    loop {
        std::thread::sleep(Duration::from_millis(45));
        let next = frame(rect)?;
        moved |= next != *before;
        let waited = started.elapsed();
        if next == last && (moved || waited > Duration::from_millis(450)) || waited > Duration::from_millis(1500) {
            return Ok(next);
        }
        last = next;
    }
}

pub struct Outcome {
    pub image: RgbaImage,
    /// Có đoạn không nối được nên ảnh có thể thiếu phần cuối.
    pub incomplete: bool,
}

/// `progress` nhận chiều cao đã ghép; giữ Esc để dừng sớm và lấy phần đã có.
pub fn capture(window: Option<isize>, rect: Rect, progress: impl Fn(u32)) -> Result<Outcome> {
    let mouse = screen::cursor_position();
    unsafe {
        if let Some(window) = window {
            let _ = SetForegroundWindow(HWND(window as _));
        }
        let _ = SetCursorPos((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
    }
    std::thread::sleep(Duration::from_millis(250));
    let result = scroll(rect, progress);
    unsafe {
        let _ = SetCursorPos(mouse.x, mouse.y);
    }
    result
}

fn scroll(rect: Rect, progress: impl Fn(u32)) -> Result<Outcome> {
    let mut last = frame(rect)?;
    let mut stitcher = Stitcher::new(last.clone());
    let mut notches = 1;
    let mut incomplete = false;
    // Lần bấm Esc trước đó (nếu có) không được tính.
    unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) };
    while stitcher.height() < MAX_HEIGHT {
        if unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } != 0 {
            break;
        }
        wheel(-120 * notches);
        let next = settled(rect, &last)?;
        match stitcher.add(next.clone()) {
            Step::Same => break,
            Step::Added(shift) => {
                progress(stitcher.height());
                // Đi nhanh hơn khi còn nhiều phần chồng nhau, nhưng luôn chừa ít nhất 40%.
                let one = (shift as i32 / notches).max(1);
                notches = (rect.height() * 6 / 10 / one).clamp(1, 10);
                last = next;
            }
            Step::Lost if notches > 1 => {
                // Đi quá xa: lùi lại rồi tiến từng nấc.
                wheel(120 * notches);
                last = settled(rect, &next)?;
                notches = 1;
            }
            Step::Lost => {
                incomplete = true;
                break;
            }
        }
    }
    Ok(Outcome { image: stitcher.finish(), incomplete })
}

pub fn center(rect: Rect) -> POINT {
    POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 }
}
