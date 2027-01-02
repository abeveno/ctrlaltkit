//! Lớp mỏng quanh cửa sổ Win32: xử lý thông điệp bằng closure và cửa sổ trong suốt vẽ từ SVG.

use std::cell::{Cell, RefCell};
use std::sync::Once;

use anyhow::Result;
use resvg::tiny_skia::Pixmap;
use windows::Win32::Foundation::{CloseHandle, COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EndMenu, GWLP_USERDATA,
    GetMessageW, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, LoadIconW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE,
    SetWindowDisplayAffinity, SetWindowLongPtrW, ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow,
    WDA_EXCLUDEFROMCAPTURE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CANCELMODE, WM_CLOSE, WM_NCDESTROY, WNDCLASSEXW, WS_EX_LAYERED,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::screen::{Bitmap, Rect, ScreenDc};

type Handler = Box<dyn FnMut(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT>>;

struct Slot {
    handler: RefCell<Handler>,
    /// Cửa sổ đang được dựng, chưa xử lý được gì.
    held: Cell<bool>,
    /// Có người xin đóng trong lúc chưa đóng được.
    closing: Cell<bool>,
}

impl Slot {
    /// Xin đóng lại lần nữa, lần này qua hàng đợi để `handler` nhận được.
    fn close_again(&self, window: HWND) {
        if !self.held.get() && self.closing.take() {
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }
}

const CLASS: PCWSTR = w!("FileConverterCapture");

unsafe extern "system" fn procedure(window: HWND, message: u32, wide: WPARAM, long: LPARAM) -> LRESULT {
    unsafe {
        let pointer = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Slot;
        if pointer.is_null() {
            return DefWindowProcW(window, message, wide, long);
        }
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            // Có thể đang ở trong chính closure này (nó tự huỷ cửa sổ), khi đó không được giải phóng.
            if (*pointer).handler.try_borrow_mut().is_ok() {
                drop(Box::from_raw(pointer.cast_mut()));
            }
            return DefWindowProcW(window, message, wide, long);
        }
        // Xử lý mặc định của WM_CLOSE là huỷ cửa sổ. Đang mở menu, kéo cửa sổ hay hiện thông báo mà để vậy thì cửa sổ mất nhưng chương
        // trình vẫn chạy mãi, không ai tìm ra để tắt nữa; nên nhớ lại, và thôi menu với việc kéo cho nhanh tới lượt nó.
        if message == WM_CLOSE && ((*pointer).held.get() || (*pointer).handler.try_borrow_mut().is_err()) {
            (*pointer).closing.set(true);
            let _ = EndMenu();
            return DefWindowProcW(window, WM_CANCELMODE, WPARAM(0), LPARAM(0));
        }
        // Lời gọi lồng nhau (vd. SetWindowPos bên trong closure) dùng xử lý mặc định.
        let result = match (*pointer).handler.try_borrow_mut() {
            Ok(mut handler) => {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(window, message, wide, long))).unwrap_or(None);
                drop(handler);
                // Closure vừa chạy có thể đã huỷ chính cửa sổ này; khi đó `Slot` vẫn còn vì không được giải phóng.
                (*pointer).close_again(window);
                result
            }
            Err(_) => None,
        };
        result.unwrap_or_else(|| DefWindowProcW(window, message, wide, long))
    }
}

/// Cửa sổ thuộc về luồng đã tạo ra nó và bị huỷ khi giá trị này ra khỏi phạm vi.
pub struct Window(pub HWND);

impl Window {
    pub fn new(
        title: &str,
        extended: WINDOW_EX_STYLE,
        style: WINDOW_STYLE,
        rect: Rect,
        handler: impl FnMut(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT> + 'static,
    ) -> Result<Window> {
        static REGISTER: Once = Once::new();
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            REGISTER.call_once(|| {
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(procedure),
                    hInstance: instance,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    // Biểu tượng ứng dụng do winresource nhúng với số hiệu 1.
                    hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
                    lpszClassName: CLASS,
                    ..Default::default()
                };
                RegisterClassExW(&class);
            });
            let window = CreateWindowExW(
                extended,
                CLASS,
                &HSTRING::from(title),
                style,
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                None,
                None,
                Some(instance),
                None,
            )?;
            let slot = Box::new(Slot { handler: RefCell::new(Box::new(handler)), held: Cell::new(false), closing: Cell::new(false) });
            SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(slot) as isize);
            Ok(Window(window))
        }
    }

    fn slot(&self) -> Option<&Slot> {
        // SAFETY: cửa sổ của lớp này chỉ giữ con trỏ tới `Slot` còn sống, hoặc không giữ gì.
        unsafe { (GetWindowLongPtrW(self.0, GWLP_USERDATA) as *const Slot).as_ref() }
    }

    /// Từ giờ tới `ready`, ai xin đóng thì chỉ nhớ lại: phần xử lý còn chưa dựng xong.
    pub fn hold(&self) {
        if let Some(slot) = self.slot() {
            slot.held.set(true);
        }
    }

    pub fn ready(&self) {
        if let Some(slot) = self.slot() {
            slot.held.set(false);
            slot.close_again(self.0);
        }
    }

    pub fn show(&self, visible: bool) {
        unsafe {
            let _ = ShowWindow(self.0, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }

    /// Người dùng vẫn thấy, nhưng không lọt vào ảnh chụp và video. Trả `false` nếu Windows không hỗ trợ.
    pub fn hide_from_capture(&self) -> bool {
        unsafe { SetWindowDisplayAffinity(self.0, WDA_EXCLUDEFROMCAPTURE).is_ok() }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// Chỗ của một chương trình thường trú: mỗi tên chỉ một tiến trình giữ được, kể cả khi cửa sổ của nó chưa kịp hiện ra.
pub struct Seat(HANDLE);

impl Seat {
    /// Ai đó đang giữ thì gọi `tell` để nhắn cho họ; nhắn được là xong, trả `None`. Họ đang mở lên hoặc đang thoát thì chờ một lát.
    pub fn take(name: &str, tell: impl Fn() -> bool) -> Option<Seat> {
        // Tên không được có dấu gạch chéo ngược, mà `name` có thể là đường dẫn.
        let name = format!("Local\\{}", name.replace('\\', "/"));
        let Ok(mutex) = (unsafe { CreateMutexW(None, false, &HSTRING::from(name)) }) else { return Some(Seat(HANDLE::default())) };
        let seat = Seat(mutex);
        for _ in 0..100 {
            if matches!(unsafe { WaitForSingleObject(mutex, 0) }, WAIT_OBJECT_0 | WAIT_ABANDONED) {
                return Some(seat);
            }
            if tell() {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        None
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                // Chưa giữ được thì lời gọi này không làm gì.
                let _ = ReleaseMutex(self.0);
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Lưu nội dung vừa vẽ ra `<FC_SCREENSHOT>-<tiêu đề>.png`, vì PrintWindow không đọc được cửa sổ trong suốt.
#[cfg(feature = "screenshots")]
fn save_painted(window: HWND, bitmap: &Bitmap) {
    let Ok(path) = std::env::var("FC_SCREENSHOT") else { return };
    let mut title = [0u16; 64];
    let length = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(window, &mut title) } as usize;
    let title = String::from_utf16_lossy(&title[..length]).replace(|c: char| !c.is_alphanumeric(), "");
    let data: Vec<u8> = bitmap.data().chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
    let _ = image::save_buffer(path.replace(".png", &format!("-{title}.png")), &data, bitmap.width as u32, bitmap.height as u32, image::ColorType::Rgba8);
}

/// Vẽ nội dung và đặt vị trí cửa sổ trong suốt (`WS_EX_LAYERED`).
pub fn paint_layered(window: HWND, position: POINT, pixmap: &Pixmap, opacity: u8) -> Result<()> {
    let mut bitmap = Bitmap::new(pixmap.width() as i32, pixmap.height() as i32)?;
    for (target, source) in bitmap.data_mut().chunks_exact_mut(4).zip(pixmap.data().chunks_exact(4)) {
        target.copy_from_slice(&[source[2], source[1], source[0], source[3]]);
    }
    paint_layered_bitmap(window, position, &bitmap, opacity)
}

/// Như trên, nhưng `bitmap` đã là BGRA nhân sẵn alpha.
pub fn paint_layered_bitmap(window: HWND, position: POINT, bitmap: &Bitmap, opacity: u8) -> Result<()> {
    #[cfg(feature = "screenshots")]
    save_painted(window, bitmap);
    let screen = ScreenDc::get();
    let size = SIZE { cx: bitmap.width, cy: bitmap.height };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        SourceConstantAlpha: opacity,
        AlphaFormat: AC_SRC_ALPHA as u8,
        ..Default::default()
    };
    unsafe {
        UpdateLayeredWindow(
            window,
            Some(screen.0),
            Some(&position),
            Some(&size),
            Some(bitmap.dc),
            Some(&POINT::default()),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )?;
    }
    Ok(())
}

pub fn layered() -> WINDOW_EX_STYLE {
    WS_EX_LAYERED
}

/// Chạy vòng lặp thông điệp của luồng tới khi có `quit`.
pub fn run_loop() {
    unsafe {
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

pub fn quit() {
    unsafe { PostQuitMessage(0) };
}

/// Toạ độ chuột trong `lParam`, có dấu.
pub fn mouse_point(long: LPARAM) -> POINT {
    POINT { x: (long.0 & 0xffff) as i16 as i32, y: (long.0 >> 16 & 0xffff) as i16 as i32 }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SendMessageW, WM_APP, WS_POPUP};

    use super::*;

    fn window(handler: impl FnMut(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT> + 'static) -> Window {
        Window::new("", WINDOW_EX_STYLE(0), WS_POPUP, Rect::new(0, 0, 1, 1), handler).unwrap()
    }

    fn exists(window: &Window) -> bool {
        unsafe { IsWindow(Some(window.0)) }.as_bool()
    }

    /// Như khi bộ cài xin đóng đúng lúc menu ở khay đang mở.
    #[test]
    fn closing_waits_until_the_handler_is_free() {
        let closed = Rc::new(Cell::new(0));
        let seen = Rc::clone(&closed);
        let window = window(move |window, message, _, _| match message {
            WM_APP => {
                unsafe { SendMessageW(window, WM_CLOSE, None, None) };
                Some(LRESULT(7))
            }
            WM_CLOSE => {
                seen.set(seen.get() + 1);
                quit();
                Some(LRESULT(0))
            }
            _ => None,
        });
        assert_eq!(unsafe { SendMessageW(window.0, WM_APP, None, None) }.0, 7);
        assert!(exists(&window) && closed.get() == 0);
        run_loop();
        assert!(exists(&window) && closed.get() == 1);
    }

    #[test]
    fn only_one_takes_the_seat() {
        let name = format!(r"ghế thử C:\x {}", std::process::id());
        let first = Seat::take(&name, || panic!("chưa có ai")).unwrap();
        let other = |answers: bool| {
            let name = name.clone();
            std::thread::spawn(move || Seat::take(&name, || answers).is_some())
        };
        assert!(!other(true).join().unwrap());
        // Người giữ đang thoát: không trả lời nữa, nhưng rồi nhường chỗ.
        let waiting = other(false);
        std::thread::sleep(std::time::Duration::from_millis(120));
        drop(first);
        assert!(waiting.join().unwrap());
    }

    #[test]
    fn closing_waits_until_the_window_is_ready() {
        let closed = Rc::new(Cell::new(0));
        let seen = Rc::clone(&closed);
        let window = window(move |_, message, _, _| {
            (message == WM_CLOSE).then(|| {
                seen.set(seen.get() + 1);
                quit();
                LRESULT(0)
            })
        });
        window.hold();
        unsafe { SendMessageW(window.0, WM_CLOSE, None, None) };
        assert!(exists(&window) && closed.get() == 0);
        window.ready();
        run_loop();
        assert!(exists(&window) && closed.get() == 1);
    }
}
