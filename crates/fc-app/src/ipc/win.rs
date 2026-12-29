//! WM_COPYDATA tới một cửa sổ ẩn.

use std::sync::mpsc::{Receiver, channel};

use fc_capture::screen::Rect;
use fc_capture::window::{Window, run_loop};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WINDOW_EX_STYLE, WM_COPYDATA, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR};

use super::Item;

const TAG: usize = 0x4643_4544;

/// Trả `false` nếu không có cửa sổ nào nhận.
pub fn send(name: &str, items: &[Item]) -> bool {
    let Ok(data) = serde_json::to_vec(items) else { return false };
    unsafe {
        let Ok(window) = FindWindowW(PCWSTR::null(), &HSTRING::from(name)) else { return false };
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        // Cho phép cửa sổ kia tự đưa mình lên trước.
        let _ = AllowSetForegroundWindow(process);
        let copy = COPYDATASTRUCT { dwData: TAG, cbData: data.len() as u32, lpData: data.as_ptr().cast_mut().cast() };
        let mut result = 0;
        SendMessageTimeoutW(window, WM_COPYDATA, WPARAM(0), LPARAM(&raw const copy as isize), SMTO_ABORTIFHUNG | SMTO_BLOCK, 3000, Some(&mut result));
        result == 1
    }
}

/// Mở cửa sổ ẩn nhận danh sách file. `wake` được gọi sau mỗi lần nhận.
pub fn listen(name: &'static str, wake: impl Fn() + Send + 'static) -> Receiver<Vec<Item>> {
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let window = Window::new(name, WINDOW_EX_STYLE(0), WS_POPUP, Rect::new(0, 0, 0, 0), move |_, message, _, long| {
            if message != WM_COPYDATA {
                return None;
            }
            let items: Option<Vec<Item>> = unsafe {
                let copy = &*(long.0 as *const COPYDATASTRUCT);
                if copy.dwData != TAG || copy.lpData.is_null() {
                    return Some(LRESULT(0));
                }
                serde_json::from_slice(std::slice::from_raw_parts(copy.lpData.cast::<u8>(), copy.cbData as usize)).ok()
            };
            let accepted = items.is_some_and(|items| sender.send(items).is_ok());
            wake();
            Some(LRESULT(accepted as isize))
        });
        if window.is_ok() {
            run_loop();
        }
    });
    receiver
}
