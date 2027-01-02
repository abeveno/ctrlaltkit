//! Biết khi nào con trỏ đang ở ô mật khẩu, để bộ gõ không sửa, không hiện và không nhớ gì ở đó.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation2};
use windows::Win32::UI::WindowsAndMessaging::{ES_PASSWORD, GUITHREADINFO, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW};
use windows::core::Result;

/// Ô đang nhận phím của chương trình phía trước.
fn focused() -> HWND {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    let found = unsafe { GetGUIThreadInfo(0, &mut info) }.is_ok() && !info.hwndFocus.is_invalid();
    if found { info.hwndFocus } else { unsafe { GetForegroundWindow() } }
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 128];
    let length = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..length as usize])
}

/// Ô nhập thường của Windows, kể cả của WinForms ("WindowsForms10.EDIT...") và Delphi ("TEdit"). Chỉ đọc thuộc tính cửa sổ nên
/// không phải chờ chương trình kia trả lời.
fn is_password_box(window: HWND) -> bool {
    let style = unsafe { GetWindowLongW(window, GWL_STYLE) };
    style & ES_PASSWORD != 0 && class_of(window).to_lowercase().contains("edit")
}

/// WPF và WinUI vẽ mọi ô trong một cửa sổ, nên phải hỏi qua UI Automation. Trình duyệt thì không hỏi: hỏi là chúng bật phần trợ
/// năng cho mọi trang và chậm hẳn đi.
fn answers(class: &str) -> bool {
    ["HwndWrapper[", "Windows.UI.", "Microsoft.UI.", "WinUIDesktopWin32WindowClass", "ApplicationFrameWindow"].iter().any(|start| class.starts_with(start))
}

pub struct Secret {
    moved: Sender<()>,
    found: Arc<AtomicBool>,
}

impl Secret {
    pub fn watch() -> Secret {
        let (moved, waiting) = channel();
        let found = Arc::new(AtomicBool::new(false));
        let shared = Arc::clone(&found);
        std::thread::spawn(move || ask(&waiting, &shared));
        Secret { moved, found }
    }

    /// Con trỏ vừa, hoặc sắp, sang ô khác. Trả lời tới sau, từ luồng riêng, để phím không phải chờ.
    pub fn moved(&self) {
        self.found.store(false, Ordering::Relaxed);
        let _ = self.moved.send(());
    }

    pub fn is_here(&self) -> bool {
        self.found.load(Ordering::Relaxed) || is_password_box(focused())
    }
}

fn automation() -> Result<IUIAutomation2> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        // Chương trình đang treo thì bỏ qua, đừng chờ.
        automation.SetConnectionTimeout(500)?;
        automation.SetTransactionTimeout(500)?;
        Ok(automation)
    }
}

fn ask(moved: &Receiver<()>, found: &AtomicBool) {
    let mut client = None;
    while moved.recv().is_ok() {
        'moving: loop {
            // Bấm chuột hay phím Tab xong một lát con trỏ mới sang ô mới; chương trình chậm thì lâu hơn.
            for wait in [30, 250] {
                match moved.recv_timeout(Duration::from_millis(wait)) {
                    Ok(()) => continue 'moving,
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                found.store(answers(&class_of(focused())) && is_password_element(&mut client), Ordering::Relaxed);
            }
            break;
        }
    }
}

fn is_password_element(client: &mut Option<IUIAutomation2>) -> bool {
    if client.is_none() {
        *client = automation().ok();
    }
    client.as_ref().is_some_and(|c| unsafe { c.GetFocusedElement().and_then(|e| e.CurrentIsPassword()) }.is_ok_and(|p| p.as_bool()))
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WS_POPUP};
    use windows::core::{PCWSTR, w};

    use super::*;

    #[test]
    fn password_boxes_are_recognized() {
        let check = |class: PCWSTR, style: i32| unsafe {
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), class, PCWSTR::null(), WS_POPUP | WINDOW_STYLE(style as u32), 0, 0, 10, 10, None, None, None, None).unwrap();
            let found = is_password_box(window);
            DestroyWindow(window).unwrap();
            found
        };
        assert!(check(w!("EDIT"), ES_PASSWORD));
        assert!(!check(w!("EDIT"), 0));
        // Ở loại cửa sổ khác thì bit ấy mang nghĩa khác.
        assert!(!check(w!("STATIC"), ES_PASSWORD));
    }

    #[test]
    fn browsers_are_left_alone() {
        assert!(answers("HwndWrapper[App.exe;;1]") && answers("Windows.UI.Core.CoreWindow"));
        assert!(!answers("Chrome_RenderWidgetHostHWND") && !answers("MozillaWindowClass") && !answers(""));
    }
}
