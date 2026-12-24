//! Lớp mỏng quanh cửa sổ Win32: xử lý thông điệp bằng closure và cửa sổ trong suốt vẽ từ SVG.

use std::cell::RefCell;
use std::sync::Once;

use anyhow::Result;
use resvg::tiny_skia::Pixmap;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetMessageW, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, LoadIconW, MSG, PostQuitMessage, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE,
    SetWindowDisplayAffinity, SetWindowLongPtrW, ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow,
    WDA_EXCLUDEFROMCAPTURE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_NCDESTROY, WNDCLASSEXW, WS_EX_LAYERED,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::screen::{Bitmap, Rect, ScreenDc};

type Handler = Box<dyn FnMut(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT>>;

const CLASS: PCWSTR = w!("FileConverterCapture");

unsafe extern "system" fn procedure(window: HWND, message: u32, wide: WPARAM, long: LPARAM) -> LRESULT {
    unsafe {
        let pointer = GetWindowLongPtrW(window, GWLP_USERDATA) as *const RefCell<Handler>;
        if pointer.is_null() {
            return DefWindowProcW(window, message, wide, long);
        }
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            // Có thể đang ở trong chính closure này (nó tự huỷ cửa sổ), khi đó không được giải phóng.
            if (*pointer).try_borrow_mut().is_ok() {
                drop(Box::from_raw(pointer.cast_mut()));
            }
            return DefWindowProcW(window, message, wide, long);
        }
        // Lời gọi lồng nhau (vd. SetWindowPos bên trong closure) dùng xử lý mặc định.
        let result = match (*pointer).try_borrow_mut() {
            Ok(mut handler) => {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(window, message, wide, long))).unwrap_or(None)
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
            let handler: Box<RefCell<Handler>> = Box::new(RefCell::new(Box::new(handler)));
            SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(handler) as isize);
            Ok(Window(window))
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
