//! Bản macOS và Linux.

use std::cmp::Ordering;
use std::ffi::{CStr, CString, c_void};
use std::fs::{File, Metadata, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
#[cfg(target_os = "macos")]
use std::os::macos::fs::MetadataExt;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Result, anyhow};

/// Chỗ trống trên ổ đĩa chứa thư mục này.
pub fn free_space(folder: &Path) -> Option<u64> {
    let folder = CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut status: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(folder.as_ptr(), &mut status) } == 0).then(|| status.f_bavail as u64 * status.f_frsize as u64)
}

/// Mở một file mà không ai khác khoá được nữa cho tới khi nó đóng, kể cả vì chương trình bị tắt ngang.
pub fn lock_file(path: &Path, create: bool) -> std::io::Result<File> {
    let file = OpenOptions::new().write(true).create(create).truncate(false).open(path)?;
    // Một chương trình con đang được mở giữ ké khoá vừa nhả trong chốc lát, nên thử lại vài lần rồi mới báo bận.
    for attempt in 0.. {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            break;
        }
        let error = std::io::Error::last_os_error();
        if attempt == 15 || error.kind() != std::io::ErrorKind::WouldBlock {
            return Err(error);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(file)
}

/// So tên như trình quản lý file: "Trang 2" trước "Trang 10", không phân biệt hoa thường.
pub fn natural_order(a: &Path, b: &Path) -> Ordering {
    let (a, b) = (a.to_string_lossy().to_lowercase(), b.to_string_lossy().to_lowercase());
    let (mut a, mut b) = (a.as_str(), b.as_str());
    let number = |text: &str| text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    loop {
        let (x, y) = (number(a), number(b));
        let order = if x > 0 && y > 0 {
            let (left, right) = (a[..x].trim_start_matches('0'), b[..y].trim_start_matches('0'));
            let order = left.len().cmp(&right.len()).then_with(|| left.cmp(right));
            (a, b) = (&a[x..], &b[y..]);
            order
        } else {
            let (left, right) = (a.chars().next(), b.chars().next());
            if left.is_none() && right.is_none() {
                return Ordering::Equal;
            }
            a = &a[left.map_or(0, char::len_utf8)..];
            b = &b[right.map_or(0, char::len_utf8)..];
            left.cmp(&right)
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// Năm, tháng, ngày, giờ, phút theo giờ của máy.
pub fn local_time(time: SystemTime) -> [u16; 5] {
    let seconds = time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as libc::time_t;
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&seconds, &mut local) };
    [(local.tm_year + 1900) as u16, (local.tm_mon + 1) as u16, local.tm_mday as u16, local.tm_hour as u16, local.tm_min as u16]
}

/// Năm, tháng, ngày, giờ, phút, giây theo giờ của máy thành thời điểm.
pub fn from_local_time([year, month, day, hour, minute, second]: [u16; 6]) -> Option<SystemTime> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    local.tm_year = year as i32 - 1900;
    local.tm_mon = month as i32 - 1;
    local.tm_mday = day as i32;
    local.tm_hour = hour as i32;
    local.tm_min = minute as i32;
    local.tm_sec = second as i32;
    // Để hệ thống tự biết lúc ấy có theo giờ mùa hè hay không.
    local.tm_isdst = -1;
    let seconds = unsafe { libc::mktime(&mut local) };
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(u64::try_from(seconds).ok()?))
}

/// Không có bảng mã của máy, nên đoán theo ngôn ngữ của ứng dụng như với file văn bản.
pub fn legacy_name(raw: &[u8]) -> Option<String> {
    Some(crate::text::decode(raw))
}

/// Chưa có phần đổi chữ phồn thể: bảng phiên âm vẫn đọc được từng chữ.
pub fn simplified(text: &str) -> String {
    text.to_owned()
}

/// File chỉ có trên iCloud, mở ra là phải tải về.
#[cfg(target_os = "macos")]
pub fn is_online(metadata: &Metadata) -> bool {
    const SF_DATALESS: u32 = 0x4000_0000;
    metadata.st_flags() & SF_DATALESS != 0
}

/// Linux chỉ ẩn file theo tên.
#[cfg(not(target_os = "macos"))]
pub fn is_hidden(_: &Metadata) -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
pub fn is_online(_: &Metadata) -> bool {
    false
}

#[cfg(target_os = "macos")]
pub fn is_hidden(metadata: &Metadata) -> bool {
    const UF_HIDDEN: u32 = 0x8000;
    metadata.st_flags() & UF_HIDDEN != 0
}

pub fn random(bytes: &mut [u8]) -> Result<()> {
    Ok(File::open("/dev/urandom")?.read_exact(bytes)?)
}

/// Số byte RAM còn dùng được, kể cả phần đệm mà hệ thống sẵn sàng nhả ra.
#[cfg(not(target_os = "macos"))]
pub fn free_memory() -> u64 {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let free = text.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
    free.map_or(u64::MAX, |kilobytes| kilobytes << 10)
}

/// Số byte RAM dùng được. macOS luôn lấp đầy RAM rồi tự nhường lại, nên con số "còn trống" không có nghĩa; tính nửa RAM của máy.
#[cfg(target_os = "macos")]
pub fn free_memory() -> u64 {
    let (mut size, mut length) = (0u64, size_of::<u64>());
    let result = unsafe { libc::sysctlbyname(c"hw.memsize".as_ptr(), (&raw mut size).cast(), &mut length, std::ptr::null_mut(), 0) };
    if result == 0 { size / 2 } else { u64::MAX }
}

/// Một thư viện đã nạp, được giữ tới khi chương trình tắt.
#[derive(Clone, Copy)]
pub struct Library(*mut c_void);

impl Library {
    pub fn open(path: &Path) -> Result<Library> {
        let name = CString::new(path.as_os_str().as_bytes())?;
        let library = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if library.is_null() { Err(anyhow!("{}: {}", path.display(), last_error())) } else { Ok(Library(library)) }
    }

    pub fn function(self, name: &CStr) -> Result<*const c_void> {
        let address = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        if address.is_null() { Err(anyhow!("{} is missing", name.to_string_lossy())) } else { Ok(address.cast_const()) }
    }
}

fn last_error() -> String {
    let error = unsafe { libc::dlerror() };
    if error.is_null() { "cannot be loaded".into() } else { unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned() }
}
