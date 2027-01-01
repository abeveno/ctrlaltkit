//! Bản Windows.

use std::ffi::{CStr, c_void};
use std::fs::{File, Metadata, OpenOptions};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Result, anyhow};
use fc_capture::tr;
use windows::Win32::Foundation::{ERROR_MOD_NOT_FOUND, FILETIME, FreeLibrary, HMODULE, SYSTEMTIME};
use windows::Win32::Globalization::{CP_OEMCP, LCMAP_SIMPLIFIED_CHINESE, LCMapStringEx, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime};
use windows::core::{HSTRING, PCSTR, w};

/// Chỗ trống trên ổ đĩa chứa thư mục này.
pub fn free_space(folder: &Path) -> Option<u64> {
    let mut free = 0u64;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None) }.is_ok().then_some(free)
}

/// Mở một file mà không ai khác mở được nữa cho tới khi nó đóng, kể cả vì chương trình bị tắt ngang.
pub fn lock_file(path: &Path, create: bool) -> std::io::Result<File> {
    OpenOptions::new().write(true).create(create).truncate(false).share_mode(0).open(path)
}

/// So tên như Explorer: "Trang 2" trước "Trang 10".
pub fn natural_order(a: &Path, b: &Path) -> std::cmp::Ordering {
    use windows::Win32::UI::Shell::StrCmpLogicalW;
    unsafe { StrCmpLogicalW(&windows::core::HSTRING::from(a), &windows::core::HSTRING::from(b)) }.cmp(&0)
}

/// Năm, tháng, ngày, giờ, phút theo giờ của máy.
pub fn local_time(time: SystemTime) -> [u16; 5] {
    let ticks = time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64 / 100) + 116_444_736_000_000_000;
    let file_time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file_time, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut local);
    }
    [local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute]
}

/// Năm, tháng, ngày, giờ, phút, giây theo giờ của máy thành thời điểm.
pub fn from_local_time([year, month, day, hour, minute, second]: [u16; 6]) -> Option<SystemTime> {
    let local = SYSTEMTIME { wYear: year, wMonth: month, wDay: day, wHour: hour, wMinute: minute, wSecond: second, ..Default::default() };
    let (mut utc, mut filetime) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut filetime).ok()?;
    }
    let ticks = (filetime.dwHighDateTime as u64) << 32 | filetime.dwLowDateTime as u64;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_nanos(ticks.checked_sub(116_444_736_000_000_000)?.checked_mul(100)?))
}

/// Tên file theo bảng mã của máy.
pub fn legacy_name(raw: &[u8]) -> Option<String> {
    let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
    let count = unsafe { MultiByteToWideChar(CP_OEMCP, flags, raw, None) };
    let mut wide = vec![0u16; count.max(0) as usize];
    let count = unsafe { MultiByteToWideChar(CP_OEMCP, flags, raw, Some(&mut wide)) };
    (count > 0).then(|| String::from_utf16_lossy(&wide[..count as usize]))
}

/// Chữ Hán phồn thể thành giản thể, từng chữ một; chữ khác giữ nguyên.
pub fn simplified(text: &str) -> String {
    let wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return String::new();
    }
    let mut output = vec![0u16; wide.len()];
    let count = unsafe { LCMapStringEx(w!("zh-CN"), LCMAP_SIMPLIFIED_CHINESE, &wide, Some(&mut output), None, None, windows::Win32::Foundation::LPARAM(0)) };
    if count as usize == wide.len() { String::from_utf16_lossy(&output) } else { text.to_owned() }
}

/// File chỉ có trên mây, mở ra là phải tải về.
pub fn is_online(metadata: &Metadata) -> bool {
    const ONLINE: u32 = 0x0040_0000 | 0x0004_0000 | 0x1000;
    metadata.file_attributes() & ONLINE != 0
}

pub fn is_hidden(metadata: &Metadata) -> bool {
    const HIDDEN: u32 = 0x2 | 0x4;
    metadata.file_attributes() & HIDDEN != 0
}

pub fn random(bytes: &mut [u8]) -> Result<()> {
    use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
    unsafe { BCryptGenRandom(None, bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok()? };
    Ok(())
}

/// Số byte RAM còn trống.
pub fn free_memory() -> u64 {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) => status.ullAvailPhys.min(status.ullAvailPageFile),
        Err(_) => u64::MAX,
    }
}

/// Một thư viện đã nạp, được giữ tới khi chương trình tắt trừ khi gọi `free`.
#[derive(Clone, Copy)]
pub struct Library(HMODULE);

impl Library {
    /// Nạp một DLL cùng các DLL nằm cạnh nó.
    pub fn open(path: &Path) -> Result<Library> {
        unsafe { LoadLibraryExW(&HSTRING::from(path), None, LOAD_WITH_ALTERED_SEARCH_PATH) }.map(Library).map_err(|error| {
            if error.code() == ERROR_MOD_NOT_FOUND.to_hresult() {
                anyhow!("{} https://aka.ms/vs/17/release/vc_redist.x64.exe", tr("This computer needs Microsoft Visual C++ Redistributable (free, from Microsoft):", "Máy cần cài Microsoft Visual C++ Redistributable (miễn phí, của Microsoft):"))
            } else {
                anyhow!("{}: {error}", path.display())
            }
        })
    }

    pub fn function(self, name: &CStr) -> Result<*const c_void> {
        let address = unsafe { GetProcAddress(self.0, PCSTR(name.as_ptr().cast())) };
        address.map(|a| a as *const c_void).ok_or_else(|| anyhow!("{} is missing", name.to_string_lossy()))
    }

    /// SAFETY: sau đó không ai được gọi vào thư viện nữa.
    pub unsafe fn free(self) {
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}
