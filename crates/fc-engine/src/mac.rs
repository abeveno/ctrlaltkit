//! CoreFoundation, đủ dùng cho các phần gọi thư viện của macOS.

use std::ffi::c_void;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeArrayCallBacks: c_void;
    fn CFRelease(object: *const c_void);
    fn CFStringCreateWithBytes(allocator: *const c_void, bytes: *const u8, length: isize, encoding: u32, external: u8) -> *const c_void;
    fn CFStringGetLength(string: *const c_void) -> isize;
    fn CFStringGetBytes(string: *const c_void, range: Range, encoding: u32, loss: u8, external: u8, buffer: *mut u8, size: isize, used: *mut isize) -> isize;
    fn CFURLCreateFromFileSystemRepresentation(allocator: *const c_void, path: *const u8, length: isize, folder: u8) -> *const c_void;
    fn CFArrayCreate(allocator: *const c_void, values: *const *const c_void, count: isize, callbacks: *const c_void) -> *const c_void;
    fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
    fn CFDataGetLength(data: *const c_void) -> isize;
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFDictionaryGetValue(dictionary: *const c_void, key: *const c_void) -> *const c_void;
    fn CFNumberGetValue(number: *const c_void, kind: isize, value: *mut c_void) -> u8;
}

// AppKit cần được nạp để có NSPasteboard.
#[link(name = "AppKit", kind = "framework")]
#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {}

#[repr(C)]
struct Range {
    location: isize,
    length: isize,
}

const UTF8: u32 = 0x0800_0100;

/// Đối tượng do ta giữ, được trả lại khi mất đi.
pub struct Cf(*const c_void);

impl Cf {
    /// `pointer` phải là đối tượng mà nơi gọi có quyền sở hữu (từ hàm "Create" hoặc "Copy").
    pub unsafe fn new(pointer: *const c_void) -> Option<Cf> {
        // Không dùng `then_some`: đối tượng rỗng được tạo ra rồi huỷ ngay sẽ làm macOS dừng cả chương trình.
        (!pointer.is_null()).then(|| Cf(pointer))
    }

    pub fn as_ptr(&self) -> *const c_void {
        self.0
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

pub fn string(text: &str) -> Cf {
    unsafe { Cf::new(CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as isize, UTF8, 0)) }.expect("chuỗi UTF-8 luôn hợp lệ")
}

/// Đọc một CFString hoặc NSString.
pub unsafe fn text(string: *const c_void) -> Option<String> {
    if string.is_null() {
        return None;
    }
    unsafe {
        let all = || Range { location: 0, length: CFStringGetLength(string) };
        let mut used = 0;
        CFStringGetBytes(string, all(), UTF8, 0, 0, std::ptr::null_mut(), 0, &mut used);
        let mut bytes = vec![0; used as usize];
        CFStringGetBytes(string, all(), UTF8, 0, 0, bytes.as_mut_ptr(), used, &mut used);
        String::from_utf8(bytes).ok()
    }
}

pub fn file_url(path: &Path) -> Option<Cf> {
    let bytes = path.as_os_str().as_bytes();
    unsafe { Cf::new(CFURLCreateFromFileSystemRepresentation(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize, 0)) }
}

pub fn array(items: &[Cf]) -> Cf {
    let pointers: Vec<_> = items.iter().map(Cf::as_ptr).collect();
    unsafe { Cf::new(CFArrayCreate(std::ptr::null(), pointers.as_ptr(), pointers.len() as isize, &raw const kCFTypeArrayCallBacks)) }.expect("đủ bộ nhớ")
}

pub fn bytes(content: &[u8]) -> Cf {
    unsafe { Cf::new(CFDataCreate(std::ptr::null(), content.as_ptr(), content.len() as isize)) }.expect("đủ bộ nhớ")
}

/// Đọc một CFData hoặc NSData.
pub unsafe fn data(object: *const c_void) -> Vec<u8> {
    unsafe {
        let (pointer, length) = (CFDataGetBytePtr(object), CFDataGetLength(object));
        if pointer.is_null() || length <= 0 { Vec::new() } else { std::slice::from_raw_parts(pointer, length as usize).to_vec() }
    }
}

/// Số nguyên trong một CFDictionary.
pub unsafe fn number(dictionary: &Cf, key: *const c_void) -> Option<i32> {
    unsafe {
        let value = CFDictionaryGetValue(dictionary.0, key);
        let mut number = 0i32;
        // 3 là kCFNumberSInt32Type.
        (!value.is_null() && CFNumberGetValue(value, 3, (&raw mut number).cast()) != 0).then_some(number)
    }
}

/// CoreGraphics: vẽ ảnh và trang PDF vào bộ nhớ.
pub mod graphics {
    use std::ffi::c_void;

    use anyhow::{Context, Result, bail};

    use super::Cf;

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    pub struct Rect {
        pub x: f64,
        pub y: f64,
        pub width: f64,
        pub height: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        static kCGColorSpaceSRGB: *const c_void;
        fn CGColorSpaceCreateWithName(name: *const c_void) -> *const c_void;
        fn CGBitmapContextCreate(data: *mut c_void, width: usize, height: usize, bits: usize, stride: usize, space: *const c_void, info: u32) -> *const c_void;
    }

    pub fn srgb() -> Result<Cf> {
        unsafe { Cf::new(CGColorSpaceCreateWithName(kCGColorSpaceSRGB)) }.context("no color space")
    }

    /// Gọi `draw` với một vùng vẽ RGBA trống và trả về các điểm ảnh, màu đã nhân sẵn với độ trong suốt.
    pub fn paint(width: usize, height: usize, space: &Cf, draw: impl FnOnce(*const c_void)) -> Result<Vec<u8>> {
        if width == 0 || height == 0 || width.saturating_mul(height) > 1 << 30 {
            bail!("invalid image size");
        }
        let mut pixels = vec![0u8; width * height * 4];
        // 1 là kCGImageAlphaPremultipliedLast, 4 << 12 là kCGBitmapByteOrder32Big: đúng thứ tự R, G, B, A.
        let context = unsafe { Cf::new(CGBitmapContextCreate(pixels.as_mut_ptr().cast(), width, height, 8, width * 4, space.as_ptr(), 1 | 4 << 12)) }.context("cannot draw in this color space")?;
        draw(context.as_ptr());
        drop(context);
        Ok(pixels)
    }
}
