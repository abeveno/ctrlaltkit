//! Tải file qua WinHTTP: tôn trọng proxy của Windows, tải tiếp phần còn thiếu khi rớt mạng.

use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use fc_capture::tr;
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::{Error, HSTRING, PCWSTR, w};

use crate::Control;
use crate::output::size_of;

struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> Result<Handle> {
        if handle.is_null() { Err(Error::from_win32().into()) } else { Ok(Handle(handle)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { _ = WinHttpCloseHandle(self.0) };
    }
}

/// Tải `url` vào `path` cho đủ `size` byte. File đang có một phần thì tải tiếp. `advance` nhận số byte vừa có thêm.
pub fn download(url: &str, path: &Path, size: u64, control: &Control, mut advance: impl FnMut(u64)) -> Result<()> {
    if size_of(path) > size {
        std::fs::remove_file(path)?;
    }
    advance(size_of(path));
    let mut failures = 0;
    while size_of(path) < size {
        control.check()?;
        let before = size_of(path);
        let result = continue_download(url, path, size, control, &mut advance);
        control.check()?;
        let Err(error) = result else { continue };
        // Còn nhích được thì cứ thử tiếp; chỉ bỏ cuộc khi nhiều lần liền không có gì.
        failures = if size_of(path) > before { 1 } else { failures + 1 };
        if failures >= 4 || error.is::<Refused>() {
            return Err(error.context(format!("{} {url}", tr("Cannot download", "Không tải được"))));
        }
        for _ in 0..failures * 10 {
            control.check()?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

/// Máy chủ trả lời dứt khoát là không có; thử lại cũng vô ích.
#[derive(Debug)]
struct Refused(u32);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "HTTP {}", self.0)
    }
}

impl std::error::Error for Refused {}

/// Một yêu cầu đã có trả lời. Các trường được đóng theo đúng thứ tự khai báo.
struct Response {
    request: Handle,
    _connection: Handle,
    _session: Handle,
    status: u32,
}

/// Gửi yêu cầu GET, lấy từ byte thứ `start`.
fn send(url: &str, start: u64) -> Result<Response> {
    let (scheme, rest) = url.split_once("://").context("bad address")?;
    let secure = scheme == "https";
    let (host, object) = rest.split_once('/').context("bad address")?;
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, port.parse()?),
        None => (host, if secure { 443 } else { 80 }),
    };
    unsafe {
        let session = Handle::new(WinHttpOpen(w!("CtrlAltKit"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 20_000, 20_000)?;
        let connection = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let object = HSTRING::from(format!("/{object}"));
        let request = Handle::new(WinHttpOpenRequest(connection.0, w!("GET"), &object, PCWSTR::null(), PCWSTR::null(), null(), flags))?;
        let range: Vec<u16> = format!("Range: bytes={start}-").encode_utf16().collect();
        WinHttpSendRequest(request.0, (start > 0).then_some(&range[..]), None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, null_mut())?;

        let (mut status, mut length) = (0u32, 4u32);
        let query = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        WinHttpQueryHeaders(request.0, query, PCWSTR::null(), Some((&raw mut status).cast()), &mut length, null_mut())?;
        Ok(Response { request, _connection: connection, _session: session, status })
    }
}

impl Response {
    /// Đọc phần tiếp theo vào `buffer`; 0 là hết.
    fn read(&self, buffer: &mut [u8]) -> Result<usize> {
        let mut count = 0u32;
        unsafe { WinHttpReadData(self.request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut count)? };
        Ok(count as usize)
    }
}

/// Lấy một nội dung ngắn vào bộ nhớ, nhiều nhất `limit` byte.
pub fn fetch(url: &str, limit: usize) -> Result<Vec<u8>> {
    let response = send(url, 0)?;
    if response.status != 200 {
        return Err(Refused(response.status).into());
    }
    let mut content = Vec::new();
    let mut buffer = vec![0u8; 64 << 10];
    loop {
        let count = response.read(&mut buffer)?;
        if count == 0 {
            return Ok(content);
        }
        content.extend(&buffer[..count]);
        ensure!(content.len() <= limit, "the answer is too long");
    }
}

fn continue_download(url: &str, path: &Path, size: u64, control: &Control, advance: &mut impl FnMut(u64)) -> Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let start = file.seek(SeekFrom::End(0))?;
    let response = send(url, start)?;
    match response.status {
        206 if start > 0 => {}
        // Máy chủ không tải tiếp được: làm lại từ đầu.
        200 if start > 0 => {
            file.set_len(0)?;
            bail!(tr("The server cannot resume.", "Máy chủ không cho tải tiếp."));
        }
        200 => {}
        status @ 400..=499 if status != 408 && status != 429 => return Err(Refused(status).into()),
        status => bail!("HTTP {status}"),
    }
    let mut done = start;
    let mut buffer = vec![0u8; 256 << 10];
    while done < size {
        control.check()?;
        let count = response.read(&mut buffer)?;
        ensure!(count > 0, tr("The connection was closed early.", "Kết nối bị ngắt giữa chừng."));
        let count = (count as u64).min(size - done);
        file.write_all(&buffer[..count as usize])?;
        done += count;
        advance(count);
    }
    Ok(())
}
