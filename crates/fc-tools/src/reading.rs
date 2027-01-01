//! Đọc chữ trong ảnh: bộ OCR của Windows, hoặc Tesseract cho tiếng mà Windows không có hay máy chưa cài.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use fc_capture::ocr::Word;
use fc_capture::ocr;
use fc_model::lang::{self, Language};
use image::RgbaImage;

use crate::components::{self, State};
use crate::system::Library;

/// Bộ chữ Tesseract của một thứ tiếng.
pub struct Script {
    /// Giá trị của ô ngôn ngữ.
    pub id: &'static str,
    pub component: &'static str,
    data: &'static CStr,
    pub language: Language,
    /// Cách chia trang: 3 tự tìm các khối chữ, 6 coi cả trang là một khối.
    mode: c_int,
    /// Phóng ảnh nhỏ lên mấy lần.
    zoom: u32,
    space: f32,
}

const fn script(id: &'static str, component: &'static str, data: &'static CStr, language: Language) -> Script {
    Script { id, component, data, language, mode: 3, zoom: 2, space: 0.25 }
}

const SCRIPTS: &[Script] = &[
    // Dấu thanh của chữ nhỏ cần phóng to hơn.
    Script { zoom: 3, ..script("vietnamese", "reading", c"vie", Language::Vietnamese) },
    // Bộ chữ Indonesia hay đọc "%" thành "96"; bộ Bồ Đào Nha đọc đúng.
    script("indonesian", "reading-id", c"por+ind", Language::Indonesian),
    script("portuguese", "reading-pt", c"por", Language::Portuguese),
    script("japanese", "reading-ja", c"jpn", Language::Japanese),
    // Tự chia trang thì nét chữ Hàn bị tưởng là dấu rồi mất chữ; bộ chữ Hàn cũng không đọc được chữ Latinh.
    Script { mode: 6, space: 0.35, ..script("korean", "reading-ko", c"kor+por", Language::Korean) },
    script("chinese-simplified", "reading-zh-hans", c"chi_sim", Language::SimplifiedChinese),
    script("chinese-traditional", "reading-zh-hant", c"chi_tra", Language::TraditionalChinese),
];

impl Script {
    pub fn find(id: &str) -> Option<&'static Script> {
        SCRIPTS.iter().find(|s| s.id == id)
    }

    /// Bộ chữ của ngôn ngữ giao diện; tiếng Anh thì Windows luôn đọc được.
    pub fn own() -> Option<&'static Script> {
        SCRIPTS.iter().find(|s| s.language == lang::current())
    }

    /// Bộ chữ của ngôn ngữ giao diện đứng đầu, rồi tới các bộ khác đã tải.
    pub fn offered() -> impl Iterator<Item = &'static Script> {
        Script::own().into_iter().chain(SCRIPTS.iter().filter(|s| s.language != lang::current() && s.is_ready()))
    }

    pub fn is_ready(&self) -> bool {
        components::find(self.component).is_some_and(|c| components::state(c) == State::Ready)
    }
}

/// Bộ đọc nên chọn sẵn. Đã tải bộ chữ riêng thì dùng nó; chưa tải mà Windows đọc được tiếng này thì khỏi phải tải gì.
/// Riêng tiếng Hàn thì bộ của Windows đọc dấu cách đúng hơn.
pub fn usual(windows: &[String]) -> String {
    let own_windows = windows.iter().find(|l| Language::from_code(l) == Some(lang::current()));
    match (Script::own(), own_windows) {
        (Some(own), Some(windows)) if !own.is_ready() || own.language == Language::Korean => windows.clone(),
        (Some(own), _) => own.id.to_owned(),
        (None, _) => String::new(),
    }
}

pub enum Reader {
    Windows(String),
    Tesseract(Tesseract),
}

impl Reader {
    pub fn new(language: &str) -> Result<Reader> {
        Ok(match Script::find(language) {
            Some(script) => Reader::Tesseract(Tesseract::open(&components::require(script.component)?, script)?),
            None => Reader::Windows(language.to_owned()),
        })
    }

    pub fn lines(&self, image: &RgbaImage) -> Result<Vec<Vec<Word>>> {
        match self {
            Reader::Windows(language) => ocr::lines(image, language),
            Reader::Tesseract(tesseract) => tesseract.lines(image),
        }
    }
}

pub fn text(lines: &[Vec<Word>]) -> String {
    lines.iter().map(|line| ocr::join(line)).collect::<Vec<_>>().join("\n")
}

/// Cho phần chụp màn hình dùng bộ chữ của tiếng đang dùng khi đã tải; chưa tải thì nó vẫn dùng bộ của Windows.
pub fn serve_capture() {
    ocr::set_reader(|image| {
        let script = Script::find(&usual(&ocr::languages())).filter(|s| s.is_ready())?;
        Some(Reader::new(script.id).and_then(|reader| reader.lines(image)))
    });
}

type Handle = *mut c_void;

/// Các hàm C của Tesseract. DLL được trả lại khi đọc xong, để thành phần này xoá được dù thanh chụp vẫn đang chạy.
pub struct Tesseract {
    library: Library,
    handle: Handle,
    zoom: u32,
    space: f32,
}

impl Tesseract {
    fn open(folder: &Path, script: &Script) -> Result<Tesseract> {
        let library = Library::open(&folder.join("tesseract50.dll"))?;
        let mut result = Tesseract { library, handle: std::ptr::null_mut(), zoom: script.zoom, space: script.space };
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
            let failed = init(result.handle, data.as_ptr(), script.data.as_ptr());
            if let (None, Ok(before)) = (path, before) {
                let _ = std::env::set_current_dir(before);
            }
            ensure!(failed == 0, "Tesseract cannot read {}.traineddata", script.data.to_string_lossy());
            mode(result.handle, script.mode);
        }
        Ok(result)
    }

    /// SAFETY: người gọi phải đưa đúng kiểu của hàm.
    unsafe fn function<T: Copy>(&self, name: &CStr) -> Result<T> {
        const { assert!(size_of::<T>() == size_of::<usize>()) };
        let address = self.library.function(name)?;
        Ok(unsafe { std::mem::transmute_copy(&address) })
    }

    fn lines(&self, image: &RgbaImage) -> Result<Vec<Vec<Word>>> {
        const LINE: c_int = 2;
        const WORD: c_int = 3;
        // Chữ trên màn hình chỉ cao chừng 10 điểm ảnh, Tesseract cần khoảng 30.
        let longest = image.width().max(image.height());
        let zoom = if longest <= 1300 { self.zoom } else if longest <= 2200 { 2 } else { 1 };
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
        Ok(lines.into_iter().map(|line| close_gaps(line, self.space)).collect())
    }
}

/// Chữ Hàn, Nhật, Trung hay bị tách thành từng chữ rời ("서 울", "35 度"): hai phần gần nhau hơn một dấu cách thì là một.
/// `space`: dấu cách hẹp nhất, so với chiều cao của dòng.
fn close_gaps(line: Vec<Word>, space: f32) -> Vec<Word> {
    let height = line.iter().map(|w| w.height).fold(0.0, f32::max);
    let mut joined: Vec<Word> = Vec::new();
    for word in line {
        if let Some(last) = joined.last_mut() {
            let gap = word.x - (last.x + last.width);
            let asian = last.text.chars().next_back().is_some_and(ocr::is_asian) || word.text.chars().next().is_some_and(ocr::is_asian);
            if asian && gap < height * space {
                let bottom = (last.y + last.height).max(word.y + word.height);
                last.width = (word.x + word.width - last.x).max(last.width);
                last.y = last.y.min(word.y);
                last.height = bottom - last.y;
                last.text.push_str(&word.text);
                continue;
            }
        }
        joined.push(word);
    }
    joined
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
            self.library.free();
        }
    }
}
