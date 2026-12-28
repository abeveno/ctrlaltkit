//! Các lời gọi Windows API dùng trong bộ chuyển đổi.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::FileTimesExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use fc_model::paths::{DateTime, TemplateContext};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::{
    COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{
    DROPFILES, FO_DELETE, FOF_ALLOWUNDO, FOF_NO_UI, FOLDERID_Documents, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos, KF_FLAG_DEFAULT, SHFILEOPSTRUCTW, SHFileOperationW, SHGetKnownFolderPath,
};
use windows::core::{GUID, PCWSTR};

/// Khởi tạo COM cho luồng hiện tại và giải phóng khi ra khỏi phạm vi.
pub struct ComGuard(bool);

impl ComGuard {
    pub fn multithreaded() -> Self {
        Self::new(COINIT_MULTITHREADED)
    }

    /// Office yêu cầu mô hình đơn luồng (STA).
    pub fn apartment() -> Self {
        Self::new(COINIT_APARTMENTTHREADED)
    }

    fn new(mode: COINIT) -> Self {
        // Thư viện `windows` nhớ sẵn các factory WinRT suốt đời tiến trình. Nếu COM tắt hẳn giữa hai lần dùng thì DLL
        // chứa chúng bị gỡ, và lần gọi sau trỏ vào vùng nhớ đã mất; nên giữ COM sống từ lần đầu.
        static ALIVE: std::sync::Once = std::sync::Once::new();
        ALIVE.call_once(|| unsafe { drop(CoIncrementMTAUsage()) });
        ComGuard(unsafe { CoInitializeEx(None, mode) }.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Giữ máy không tự ngủ trong lúc làm việc dài. Chỉ có tác dụng tới khi giá trị này mất đi, trên chính luồng đã tạo nó.
pub struct KeepAwake(std::marker::PhantomData<*const ()>);

impl KeepAwake {
    /// `screen` giữ cả màn hình sáng, cần khi đang quay.
    pub fn new(screen: bool) -> KeepAwake {
        let flags = ES_CONTINUOUS | ES_SYSTEM_REQUIRED;
        unsafe { SetThreadExecutionState(if screen { flags | ES_DISPLAY_REQUIRED } else { flags }) };
        KeepAwake(std::marker::PhantomData)
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// Tiến trình con bị dừng khi handle này đóng, kể cả khi ứng dụng bị tắt ngang.
pub struct KillOnClose(HANDLE);

// Handle của job dùng được từ mọi luồng.
unsafe impl Send for KillOnClose {}

impl KillOnClose {
    pub fn attach(child: &std::process::Child) -> Option<Self> {
        unsafe {
            let job = KillOnClose(CreateJobObjectW(None, None).ok()?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
            .ok()?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())).ok()?;
            Some(job)
        }
    }
}

impl Drop for KillOnClose {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn known_folder(id: &GUID) -> String {
    unsafe {
        let Ok(path) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) else {
            return String::new();
        };
        let text = path.to_string().unwrap_or_default();
        CoTaskMemFree(Some(path.0.cast()));
        text
    }
}

pub fn template_context() -> TemplateContext {
    let now = unsafe { GetLocalTime() };
    TemplateContext {
        documents: known_folder(&FOLDERID_Documents),
        music: known_folder(&FOLDERID_Music),
        videos: known_folder(&FOLDERID_Videos),
        pictures: known_folder(&FOLDERID_Pictures),
        now: DateTime {
            year: now.wYear,
            month: now.wMonth,
            day: now.wDay,
            hour: now.wHour,
            minute: now.wMinute,
            second: now.wSecond,
            millisecond: now.wMilliseconds,
        },
    }
}

/// Đường dẫn tạm chưa tồn tại, không trùng giữa các luồng và các tiến trình.
pub fn temporary_file(suffix: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("fileconverter-{}-{nanos:08x}-{id}-{suffix}", std::process::id()))
}

/// Xoá file tạm khi ra khỏi phạm vi.
pub struct TemporaryFile(pub PathBuf);

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Chép ngày tạo/sửa/truy cập của file gốc sang file đích.
pub fn copy_timestamps(from: &std::fs::Metadata, to: &Path) -> std::io::Result<()> {
    let times = std::fs::FileTimes::new()
        .set_created(from.created()?)
        .set_modified(from.modified()?)
        .set_accessed(from.accessed()?);
    std::fs::OpenOptions::new().write(true).open(to)?.set_times(times)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().collect()
}

/// Ổ mạng và USB không có Thùng rác: Windows sẽ xoá hẳn file ở đó mà không báo.
fn has_recycle_bin(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let Some(Component::Prefix(prefix)) = path.components().next() else { return false };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else { return false };
    let root: Vec<u16> = format!("{}:\\\0", letter as char).encode_utf16().collect();
    // 2 là ổ tháo rời, 4 là ổ mạng.
    !matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 4)
}

/// Đưa file vào Thùng rác. Nơi không có Thùng rác thì báo lỗi và giữ nguyên file.
pub fn recycle(path: &Path) -> Result<()> {
    if !has_recycle_bin(path) {
        bail!("{} {}", tr("This drive has no Recycle Bin, so the file was kept:", "Ổ đĩa này không có Thùng rác nên file được giữ lại:"), path.display());
    }
    let mut from = wide(path);
    from.extend([0, 0]);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NO_UI).0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 || operation.fAnyOperationsAborted.as_bool() || path.exists() {
        bail!("cannot delete {} (code {code})", path.display());
    }
    Ok(())
}

/// Đặt danh sách file vào clipboard, như khi bấm Copy trong Explorer.
pub fn copy_files_to_clipboard(files: &[PathBuf]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let mut names: Vec<u16> = Vec::new();
    for file in files {
        names.extend(wide(file));
        names.push(0);
    }
    names.push(0);

    let header = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: true.into(), ..Default::default() };
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, size_of::<DROPFILES>() + names.len() * 2)?;
        let pointer = GlobalLock(memory).cast::<u8>();
        if pointer.is_null() {
            bail!("cannot allocate clipboard memory");
        }
        pointer.cast::<DROPFILES>().write_unaligned(header);
        std::ptr::copy_nonoverlapping(
            names.as_ptr().cast::<u8>(),
            pointer.add(size_of::<DROPFILES>()),
            names.len() * 2,
        );
        let _ = GlobalUnlock(memory);

        // Clipboard có thể đang bị ứng dụng khác giữ trong giây lát.
        let opened = (0..10).any(|_| {
            OpenClipboard(None).is_ok() || {
                std::thread::sleep(std::time::Duration::from_millis(30));
                false
            }
        });
        if !opened {
            bail!("the clipboard is busy");
        }
        let result = EmptyClipboard()
            .and_then(|_| SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(memory.0))).map(|_| ()));
        let _ = CloseClipboard();
        result.context("cannot write to the clipboard")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_folders_have_no_recycle_bin() {
        assert!(has_recycle_bin(&std::env::temp_dir()));
        assert!(!has_recycle_bin(Path::new(r"\\máy khác\chung\a.txt")));
        assert!(recycle(Path::new(r"\\máy khác\chung\a.txt")).unwrap_err().to_string().contains("a.txt"));
    }
}
