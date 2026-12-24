//! Đọc chữ trong ảnh: bộ OCR của Windows, hoặc Tesseract cho tiếng Việt vì Windows không có tiếng Việt.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow, ensure};
use fc_capture::ocr::Word;
use fc_capture::ocr;
use fc_model::lang::{self, Language};
use image::RgbaImage;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::GetProcAddress;
use windows::core::PCSTR;

use crate::components::{self, State};
use crate::neural::load_library;

/// Giá trị của ô ngôn ngữ khi chọn bộ đọc tiếng Việt.
pub const VIETNAMESE: &str = "vietnamese";
const COMPONENT: &str = "reading";

pub enum Reader {
    Windows(String),
    Tesseract(Tesseract),
}

impl Reader {
    pub fn new(language: &str) -> Result<Reader> {
        if language == VIETNAMESE { Ok(Reader::Tesseract(Tesseract::open(&components::require(COMPONENT)?)?)) } else { Ok(Reader::Windows(language.to_owned())) }
    }

    pub fn lines(&self, image: &RgbaImage) -> Result<Vec<Vec<Word>>> {
        match self {
            Reader::Windows(language) => ocr::lines(image, language),
            Reader::Tesseract(tesseract) => tesseract.lines(image),
        }
    }
}

pub fn text(lines: &[Vec<Word>]) -> String {
    lines.iter().map(|line| line.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n")
}

/// Cho phần chụp màn hình dùng bộ đọc tiếng Việt khi đã tải; chưa tải thì nó vẫn dùng bộ của Windows.
pub fn serve_capture() {
    ocr::set_reader(|image| {
        let ready = lang::current() == Language::Vietnamese && components::find(COMPONENT).is_some_and(|c| components::state(c) == State::Ready);
        ready.then(|| Reader::new(VIETNAMESE)?.lines(image))
    });
}

type Handle = *mut c_void;

/// Các hàm C của Tesseract. DLL được trả lại khi đọc xong, để thành phần này xoá được dù thanh chụp vẫn đang chạy.
pub struct Tesseract {
    library: HMODULE,
    handle: Handle,
}

impl Tesseract {
    fn open(folder: &Path) -> Result<Tesseract> {
        let library = load_library(&folder.join("tesseract50.dll"))?;
        let mut result = Tesseract { library, handle: std::ptr::null_mut() };
        // SAFETY: kiểu của mỗi hàm chép từ capi.h của Tesseract 5.
        unsafe {
            let create: unsafe extern "C" fn() -> Handle = result.function(c"TessBaseAPICreate")?;
            let init: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int = result.function(c"TessBaseAPIInit3")?;
            let mode: unsafe extern "C" fn(Handle, c_int) = result.function(c"TessBaseAPISetPageSegMode")?;
            result.handle = create();
            ensure!(!result.handle.is_null(), "Tesseract did not start");
            // Tesseract mở file bằng đường dẫn ANSI, nên đường dẫn có dấu phải đi vòng qua thư mục hiện hành.
            static FOLDER: Mutex<()> = Mutex::new(());
            let _turn = FOLDER.lock().unwrap_or_else(|e| e.into_inner());
            let path = folder.to_str().filter(|p| p.is_ascii()).map(str::to_owned);
            let before = std::env::current_dir();
            if path.is_none() {
                std::env::set_current_dir(folder)?;
            }
            let data = CString::new(path.as_deref().unwrap_or("."))?;
            let failed = init(result.handle, data.as_ptr(), c"vie".as_ptr());
            if let (None, Ok(before)) = (path, before) {
                let _ = std::env::set_current_dir(before);
            }
            ensure!(failed == 0, "Tesseract cannot read vie.traineddata");
            // 3: tự chia trang thành các khối chữ.
            mode(result.handle, 3);
        }
        Ok(result)
    }

    /// SAFETY: người gọi phải đưa đúng kiểu của hàm.
    unsafe fn function<T: Copy>(&self, name: &CStr) -> Result<T> {
        const { assert!(size_of::<T>() == size_of::<usize>()) };
        let address = unsafe { GetProcAddress(self.library, PCSTR(name.as_ptr().cast())) }.ok_or_else(|| anyhow!("{} is missing", name.to_string_lossy()))?;
        Ok(unsafe { std::mem::transmute_copy(&address) })
    }

    fn lines(&self, image: &RgbaImage) -> Result<Vec<Vec<Word>>> {
        const LINE: c_int = 2;
        const WORD: c_int = 3;
        // Chữ trên màn hình chỉ cao chừng 10 điểm ảnh, Tesseract cần khoảng 30.
        let longest = image.width().max(image.height());
        let zoom = if longest <= 1300 { 3 } else if longest <= 2200 { 2 } else { 1 };
        let mut gray: Vec<u8> = image
            .pixels()
            .map(|p| {
                let light = (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000;
                ((light * p[3] as u32 + 255 * (255 - p[3] as u32)) / 255) as u8
            })
            .collect();
        // Chữ sáng trên nền tối thì đảo lại: Tesseract hay bỏ sót dòng khi phải tự đoán.
        if gray.iter().map(|v| *v as u64).sum::<u64>() < gray.len() as u64 * 110 {
            gray.iter_mut().for_each(|v| *v = 255 - *v);
        }
        remove_specks(&mut gray, image.width() as usize);
        let (width, height) = (image.width() * zoom, image.height() * zoom);
        if zoom > 1 {
            let small = image::GrayImage::from_raw(image.width(), image.height(), gray).context("wrong size")?;
            gray = image::imageops::resize(&small, width, height, image::imageops::FilterType::Lanczos3).into_raw();
        }
        let (width, height) = (width as c_int, height as c_int);
        let mut lines: Vec<Vec<Word>> = Vec::new();
        // SAFETY: như trên; `gray` còn sống tới hết khối này và mọi con trỏ nhận về đều được trả lại.
        unsafe {
            let set_image: unsafe extern "C" fn(Handle, *const u8, c_int, c_int, c_int, c_int) = self.function(c"TessBaseAPISetImage")?;
            let resolution: unsafe extern "C" fn(Handle, c_int) = self.function(c"TessBaseAPISetSourceResolution")?;
            let recognize: unsafe extern "C" fn(Handle, Handle) -> c_int = self.function(c"TessBaseAPIRecognize")?;
            let iterator: unsafe extern "C" fn(Handle) -> Handle = self.function(c"TessBaseAPIGetIterator")?;
            let page: unsafe extern "C" fn(Handle) -> Handle = self.function(c"TessResultIteratorGetPageIterator")?;
            let is_first: unsafe extern "C" fn(Handle, c_int) -> c_int = self.function(c"TessPageIteratorIsAtBeginningOf")?;
            let bounds: unsafe extern "C" fn(Handle, c_int, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> c_int = self.function(c"TessPageIteratorBoundingBox")?;
            let read: unsafe extern "C" fn(Handle, c_int) -> *mut c_char = self.function(c"TessResultIteratorGetUTF8Text")?;
            let confidence: unsafe extern "C" fn(Handle, c_int) -> f32 = self.function(c"TessResultIteratorConfidence")?;
            let next: unsafe extern "C" fn(Handle, c_int) -> c_int = self.function(c"TessResultIteratorNext")?;
            let free_text: unsafe extern "C" fn(*mut c_char) = self.function(c"TessDeleteText")?;
            let free_iterator: unsafe extern "C" fn(Handle) = self.function(c"TessResultIteratorDelete")?;
            let clear: unsafe extern "C" fn(Handle) = self.function(c"TessBaseAPIClear")?;

            set_image(self.handle, gray.as_ptr(), width, height, 1, width);
            resolution(self.handle, 300);
            ensure!(recognize(self.handle, std::ptr::null_mut()) == 0, "Tesseract failed");
            let words = iterator(self.handle);
            while !words.is_null() {
                let place = page(words);
                if is_first(place, LINE) != 0 || lines.is_empty() {
                    lines.push(Vec::new());
                }
                let pointer = read(words, WORD);
                if !pointer.is_null() {
                    let text = CStr::from_ptr(pointer).to_string_lossy().trim().to_owned();
                    free_text(pointer);
                    let (mut left, mut top, mut right, mut bottom) = (0, 0, 0, 0);
                    let placed = bounds(place, WORD, &mut left, &mut top, &mut right, &mut bottom) != 0;
                    // Nét vẽ và vết bẩn hay bị đọc thành dấu câu lạc lõng.
                    let sure = confidence(words, WORD) >= if text.chars().any(char::is_alphanumeric) { 15.0 } else { 50.0 };
                    if placed && sure && !text.is_empty() {
                        let zoom = zoom as f32;
                        let word = Word { text, x: left as f32 / zoom, y: top as f32 / zoom, width: (right - left) as f32 / zoom, height: (bottom - top) as f32 / zoom };
                        lines.last_mut().context("no line")?.push(word);
                    }
                }
                if next(words, WORD) == 0 {
                    free_iterator(words);
                    break;
                }
            }
            clear(self.handle);
        }
        lines.retain(|l| !l.is_empty());
        Ok(lines)
    }
}

/// Bỏ hạt bụi của bản scan: điểm nào đậm hơn hẳn mọi điểm quanh nó thì thay bằng điểm đậm nhất trong số đó.
/// Điểm nằm sát nét khác có thể là dấu nặng của chữ nhỏ, nên chỉ xoá khi cả trang rõ ràng nhiều bụi.
fn remove_specks(gray: &mut [u8], width: usize) {
    let mut found = Vec::new();
    let mut alone = 0;
    for y in 3..(gray.len() / width).saturating_sub(3) {
        for i in y * width + 3..((y + 1) * width).saturating_sub(3) {
            let around = [i - width - 1, i - width, i - width + 1, i - 1, i + 1, i + width - 1, i + width, i + width + 1];
            let darkest = around.iter().map(|n| gray[*n]).min().unwrap_or(255);
            let is_alone = || {
                let rows = (i - 3 * width..=i + 3 * width).step_by(width);
                rows.flat_map(|row| row - 3..=row + 3).filter(|n| gray[*n] < gray[i].saturating_add(40)).count() == 1
            };
            if gray[i] as u32 + 60 < darkest as u32 {
                found.push((i, darkest));
                alone += is_alone() as usize;
            }
        }
    }
    if alone > gray.len() / 5000 {
        found.iter().for_each(|(i, value)| gray[*i] = *value);
    }
}

impl Drop for Tesseract {
    fn drop(&mut self) {
        // SAFETY: tay cầm chỉ được trả một lần, và sau đó không còn ai gọi vào DLL.
        unsafe {
            if !self.handle.is_null() {
                if let Ok(delete) = self.function::<unsafe extern "C" fn(Handle)>(c"TessBaseAPIDelete") {
                    delete(self.handle);
                }
            }
            let _ = FreeLibrary(self.library);
        }
    }
}
