//! WinHTTP: tôn trọng proxy của Windows.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use anyhow::{Context, Result};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::{Error, HSTRING, PCWSTR, w};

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

/// Một yêu cầu đã có trả lời. Các trường được đóng theo đúng thứ tự khai báo.
pub struct Response {
    request: Handle,
    _connection: Handle,
    _session: Handle,
    pub status: u32,
}

/// Gửi yêu cầu GET, lấy từ byte thứ `start`.
pub fn send(url: &str, start: u64) -> Result<Response> {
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
    pub fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let mut count = 0u32;
        unsafe { WinHttpReadData(self.request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut count)? };
        Ok(count as usize)
    }
}
