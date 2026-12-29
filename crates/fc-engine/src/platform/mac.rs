//! Bản macOS.

use std::ffi::c_void;
use std::os::macos::fs::FileTimesExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};
use fc_model::paths::{DateTime, TemplateContext};
use objc2::rc::{Retained, autoreleasepool};
use objc2::encode::{Encode, Encoding};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};

use crate::mac::{self, Cf};

/// macOS không mở cửa sổ dòng lệnh cho chương trình con.
pub fn hide_window(command: &mut Command) -> &mut Command {
    command
}

/// Nhường máy cho các chương trình khác.
pub fn run_quietly(command: &mut Command) -> &mut Command {
    // SAFETY: `nice` gọi được giữa fork và exec.
    unsafe {
        command.pre_exec(|| {
            libc::nice(5);
            Ok(())
        })
    }
}

/// Chỉ Windows mới cần khởi tạo COM.
pub struct ComGuard(());

impl ComGuard {
    pub fn multithreaded() -> Self {
        ComGuard(())
    }

    pub fn apartment() -> Self {
        ComGuard(())
    }
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(kind: *const c_void, level: u32, name: *const c_void, id: *mut u32) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

/// Giữ máy không tự ngủ trong lúc làm việc dài, tới khi giá trị này mất đi.
pub struct KeepAwake(Option<u32>);

impl KeepAwake {
    /// `screen` giữ cả màn hình sáng.
    pub fn new(screen: bool) -> KeepAwake {
        let kind = mac::string(if screen { "PreventUserIdleDisplaySleep" } else { "PreventUserIdleSystemSleep" });
        let name = mac::string("Ctrl-Alt-Kit");
        let mut id = 0;
        // 255 là kIOPMAssertionLevelOn.
        let result = unsafe { IOPMAssertionCreateWithName(kind.as_ptr(), 255, name.as_ptr(), &mut id) };
        KeepAwake((result == 0).then_some(id))
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if let Some(id) = self.0 {
            unsafe { IOPMAssertionRelease(id) };
        }
    }
}

/// macOS không có cách buộc tiến trình con dừng theo; nơi gọi vẫn tự dừng nó khi huỷ.
pub struct KillOnClose(());

impl KillOnClose {
    pub fn attach(_: &std::process::Child) -> Option<Self> {
        Some(KillOnClose(()))
    }
}

pub fn template_context() -> TemplateContext {
    let home = std::env::var("HOME").unwrap_or_default();
    // Tên thật trên đĩa luôn là tiếng Anh; Finder chỉ dịch khi hiện.
    let folder = |name: &str| if home.is_empty() { String::new() } else { format!("{home}/{name}") };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    let seconds = now.as_secs() as libc::time_t;
    unsafe { libc::localtime_r(&seconds, &mut local) };
    TemplateContext {
        documents: folder("Documents"),
        music: folder("Music"),
        videos: folder("Movies"),
        pictures: folder("Pictures"),
        now: DateTime {
            year: (local.tm_year + 1900) as u16,
            month: (local.tm_mon + 1) as u16,
            day: local.tm_mday as u16,
            hour: local.tm_hour as u16,
            minute: local.tm_min as u16,
            second: local.tm_sec as u16,
            millisecond: now.subsec_millis() as u16,
        },
    }
}

/// Chép ngày tạo/sửa/truy cập của file gốc sang file đích.
pub fn copy_timestamps(from: &std::fs::Metadata, to: &Path) -> std::io::Result<()> {
    let times = std::fs::FileTimes::new().set_created(from.created()?).set_modified(from.modified()?).set_accessed(from.accessed()?);
    std::fs::OpenOptions::new().write(true).open(to)?.set_times(times)
}

/// Đưa file vào Thùng rác. Nơi không có Thùng rác thì báo lỗi và giữ nguyên file.
pub fn recycle(path: &Path) -> Result<()> {
    let absolute = std::path::absolute(path)?;
    let Some(url) = mac::file_url(&absolute) else { bail!("invalid path {}", path.display()) };
    let moved = autoreleasepool(|_| unsafe {
        let manager: Retained<AnyObject> = msg_send![class!(NSFileManager), defaultManager];
        let nothing = std::ptr::null_mut::<*mut AnyObject>();
        let moved: bool = msg_send![&*manager, trashItemAtURL: url.as_object(), resultingItemURL: nothing, error: nothing];
        moved
    });
    if !moved || path.exists() {
        bail!("cannot move {} to the Trash", path.display());
    }
    Ok(())
}

/// Đặt danh sách file vào clipboard, như khi bấm Copy trong Finder.
pub fn copy_files_to_clipboard(files: &[PathBuf]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let mut urls = Vec::new();
    for file in files {
        let Some(url) = mac::file_url(&std::path::absolute(file)?) else { bail!("invalid path {}", file.display()) };
        urls.push(url);
    }
    let list = mac::array(&urls);
    let written = autoreleasepool(|_| unsafe {
        let board: Retained<AnyObject> = msg_send![class!(NSPasteboard), generalPasteboard];
        let _: isize = msg_send![&*board, clearContents];
        let written: bool = msg_send![&*board, writeObjects: list.as_object()];
        written
    });
    if !written {
        bail!("cannot write to the clipboard");
    }
    Ok(())
}

/// `kind` là tên loại dữ liệu của Apple, ví dụ "public.png".
pub fn put_on_clipboard(kind: &str, content: &[u8]) -> Result<()> {
    let (kind, content) = (mac::string(kind), mac::bytes(content));
    let written = autoreleasepool(|_| unsafe {
        let board: Retained<AnyObject> = msg_send![class!(NSPasteboard), generalPasteboard];
        let _: isize = msg_send![&*board, clearContents];
        let written: bool = msg_send![&*board, setData: content.as_object(), forType: kind.as_object()];
        written
    });
    if !written {
        bail!("cannot write to the clipboard");
    }
    Ok(())
}

pub fn take_from_clipboard(kind: &str) -> Option<Vec<u8>> {
    let kind = mac::string(kind);
    autoreleasepool(|_| unsafe {
        let board: Retained<AnyObject> = msg_send![class!(NSPasteboard), generalPasteboard];
        let content: Option<Retained<AnyObject>> = msg_send![&*board, dataForType: kind.as_object()];
        content.map(|content| mac::data((&raw const *content).cast()))
    })
}

/// Các file đang nằm trong clipboard.
pub fn files_from_clipboard() -> Vec<PathBuf> {
    autoreleasepool(|_| unsafe {
        let board: Retained<AnyObject> = msg_send![class!(NSPasteboard), generalPasteboard];
        let kind = mac::string("public.file-url");
        let items: Option<Retained<AnyObject>> = msg_send![&*board, pasteboardItems];
        let Some(items) = items else { return Vec::new() };
        let count: usize = msg_send![&*items, count];
        (0..count)
            .filter_map(|index| {
                let item: Retained<AnyObject> = msg_send![&*items, objectAtIndex: index];
                let text: Option<Retained<AnyObject>> = msg_send![&*item, stringForType: kind.as_object()];
                let url: Option<Retained<AnyObject>> = msg_send![class!(NSURL), URLWithString: &*text?];
                let path: Option<Retained<AnyObject>> = msg_send![&*url?, path];
                let path = path?;
                mac::text((&raw const *path).cast()).map(PathBuf::from)
            })
            .collect()
    })
}

#[repr(C)]
struct TextRange {
    location: usize,
    length: usize,
}

// SAFETY: giống hệt NSRange.
unsafe impl Encode for TextRange {
    const ENCODING: Encoding = Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
}

/// Đúng chính tả tiếng Anh hay không, theo bộ kiểm lỗi của macOS.
pub fn is_english_word(word: &str) -> bool {
    let (word, language) = (mac::string(word), mac::string("en"));
    autoreleasepool(|_| unsafe {
        let checker: Option<Retained<AnyObject>> = msg_send![class!(NSSpellChecker), sharedSpellChecker];
        let Some(checker) = checker else { return true };
        let count = std::ptr::null_mut::<isize>();
        let wrong: TextRange = msg_send![&*checker, checkSpellingOfString: word.as_object(), startingAt: 0isize, language: language.as_object(), wrap: false, inSpellDocumentWithTag: 0isize, wordCount: count];
        wrong.length == 0
    })
}

pub fn similar_english_words(word: &str) -> Vec<String> {
    let range = TextRange { location: 0, length: word.encode_utf16().count() };
    let (word, language) = (mac::string(word), mac::string("en"));
    autoreleasepool(|_| unsafe {
        let checker: Option<Retained<AnyObject>> = msg_send![class!(NSSpellChecker), sharedSpellChecker];
        let Some(checker) = checker else { return Vec::new() };
        let list: Option<Retained<AnyObject>> = msg_send![&*checker, guessesForWordRange: range, inString: word.as_object(), language: language.as_object(), inSpellDocumentWithTag: 0isize];
        let Some(list) = list else { return Vec::new() };
        let count: usize = msg_send![&*list, count];
        (0..count)
            .filter_map(|index| {
                let guess: Retained<AnyObject> = msg_send![&*list, objectAtIndex: index];
                mac::text((&raw const *guess).cast())
            })
            .collect()
    })
}

/// Một đối tượng CoreFoundation cũng là đối tượng Objective-C tương ứng.
impl Cf {
    fn as_object(&self) -> &AnyObject {
        // SAFETY: CFString, CFURL và CFArray dùng chung vùng nhớ với NSString, NSURL và NSArray.
        unsafe { &*self.as_ptr().cast::<AnyObject>() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_go_to_the_clipboard_and_the_trash() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();
        let file = folder.join("Ctrl-Alt-Kit thử & dấu 1.txt");
        std::fs::write(&file, "x").unwrap();
        copy_files_to_clipboard(&[file.clone()]).unwrap();
        assert_eq!(files_from_clipboard(), [file.clone()]);
        recycle(&file).unwrap();
        assert!(!file.exists());
        assert!(recycle(&file).is_err());
    }

    #[test]
    fn dates_are_copied() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = (folder.path().join("a"), folder.path().join("b"));
        std::fs::write(&from, "a").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(&to, "b").unwrap();
        let source = std::fs::metadata(&from).unwrap();
        copy_timestamps(&source, &to).unwrap();
        let copy = std::fs::metadata(&to).unwrap();
        assert_eq!(copy.created().unwrap(), source.created().unwrap());
        assert_eq!(copy.modified().unwrap(), source.modified().unwrap());
        let _awake = KeepAwake::new(true);
        assert!(template_context().now.year > 2025);
    }
}
