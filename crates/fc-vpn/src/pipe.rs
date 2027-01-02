//! Đường nói chuyện giữa cửa sổ và phần chạy bằng quyền quản trị: hỏi một dòng, trả lời một dòng.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT};
use windows::Win32::Security::{GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, FlushFileBuffers, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION};
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PWSTR};

use crate::plan::{Request, Status};

/// Một câu dài nhất: cấu hình kèm khoá và chứng chỉ.
const LONGEST: u64 = 16 << 20;

pub const NAME: &str = "CtrlAltKitVpn-";

fn name_for(sid: &str) -> String {
    format!(r"\\.\pipe\{NAME}{sid}")
}

/// Mã của tài khoản Windows đang chạy chương trình.
pub fn user_sid() -> Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut size = 0;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
        // u64 để vùng nhớ thẳng hàng cho cấu trúc bên trong.
        let mut data = vec![0u64; size as usize / 8 + 1];
        let result = GetTokenInformation(token, TokenUser, Some(data.as_mut_ptr().cast()), size, &mut size);
        CloseHandle(token)?;
        result?;
        let mut text = PWSTR::null();
        ConvertSidToStringSidW((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text)?;
        let sid = text.to_string();
        LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(sid?)
    }
}

pub fn is_sid(text: &str) -> bool {
    text.starts_with("S-1-") && text.len() < 190 && text[4..].bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

/// Đầu phía cửa sổ.
pub struct Link {
    reader: BufReader<File>,
}

impl Link {
    pub fn open(sid: &str) -> Result<Link> {
        let link = Link::reach(sid)?;
        // Chương trình nào cũng mở được tên này trước ta; mật khẩu VPN chỉ được gửi cho phần chạy bằng quyền quản trị.
        ensure!(link.is_trusted()?, "the VPN helper is not run by an administrator");
        Ok(link)
    }

    fn reach(sid: &str) -> Result<Link> {
        // Bên kia chỉ được biết ta là ai, không được mượn quyền của ta.
        let file = OpenOptions::new().read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION.0).open(name_for(sid))?;
        Ok(Link { reader: BufReader::new(file) })
    }

    /// Chủ của đường nói chuyện có phải quản trị viên hoặc hệ thống không.
    fn is_trusted(&self) -> Result<bool> {
        let handle = HANDLE(self.reader.get_ref().as_raw_handle());
        let (mut owner, mut descriptor) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
        unsafe {
            GetSecurityInfo(handle, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, Some(&mut owner), None, None, None, Some(&mut descriptor)).ok()?;
            let trusted = !owner.is_invalid() && [WinBuiltinAdministratorsSid, WinLocalSystemSid].into_iter().any(|kind| IsWellKnownSid(owner, kind).as_bool());
            LocalFree(Some(HLOCAL(descriptor.0)));
            Ok(trusted)
        }
    }

    pub fn ask(&mut self, request: &Request) -> Result<Status> {
        let mut line = serde_json::to_vec(request)?;
        line.push(b'\n');
        self.reader.get_mut().write_all(&line)?;
        let mut answer = String::new();
        self.reader.by_ref().take(LONGEST).read_line(&mut answer)?;
        serde_json::from_str(&answer).context("the VPN helper answered strangely")
    }
}

/// Đầu phía phần chạy bằng quyền quản trị. Chỉ người dùng `sid`, quản trị viên và hệ thống được nối vào, và chỉ từ máy này.
pub struct Door {
    name: HSTRING,
    descriptor: PSECURITY_DESCRIPTOR,
    first: bool,
    /// Chỗ đã mở sẵn mà chưa ai nối vào.
    ready: Option<File>,
}

// SAFETY: vùng nhớ của mô tả bảo mật chỉ đọc sau khi tạo.
unsafe impl Send for Door {}

impl Drop for Door {
    fn drop(&mut self) {
        unsafe { LocalFree(Some(HLOCAL(self.descriptor.0))) };
    }
}

impl Door {
    pub fn new(sid: &str) -> Result<Door> {
        Door::owned_by("BA", sid)
    }

    fn owned_by(owner: &str, sid: &str) -> Result<Door> {
        ensure!(is_sid(sid), "wrong user id");
        let rules = HSTRING::from(format!("O:{owner}D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{sid})S:(ML;;NW;;;ME)"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&rules, SDDL_REVISION_1, &mut descriptor, None)? };
        Ok(Door { name: HSTRING::from(name_for(sid)), descriptor, first: true, ready: None })
    }

    /// Đã từng mở được cửa chưa: chưa thì là có kẻ khác, hoặc một bản khác của ta, đang giữ tên này.
    pub fn is_ours(&self) -> bool {
        !self.first
    }

    /// Tên trên danh sách đường nói chuyện của máy.
    pub fn short_name(&self) -> String {
        self.name.to_string().rsplit('\\').next().unwrap_or_default().to_owned()
    }

    /// Chờ một cửa sổ nối vào. Chỉ lỗi khi không mở được cửa; khách bỏ đi giữa chừng thì chờ người sau.
    pub fn accept(&mut self) -> Result<Guest> {
        loop {
            self.open()?;
            let Some(file) = self.ready.take() else { continue };
            match unsafe { ConnectNamedPipe(HANDLE(file.as_raw_handle()), None) } {
                Err(error) if error.code() != ERROR_PIPE_CONNECTED.to_hresult() => {}
                _ => return Ok(Guest { reader: BufReader::new(file) }),
            }
        }
    }

    pub fn open(&mut self) -> Result<()> {
        if self.ready.is_some() {
            return Ok(());
        }
        let attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.descriptor.0, bInheritHandle: false.into() };
        // Lần đầu phải là người mở tên này, kẻo nói chuyện với kẻ đã chiếm chỗ trước.
        let mode = if self.first { PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE } else { PIPE_ACCESS_DUPLEX };
        unsafe {
            let handle = CreateNamedPipeW(&self.name, mode, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 64 << 10, 64 << 10, 0, Some(&attributes));
            if handle == INVALID_HANDLE_VALUE {
                return Err(windows::core::Error::from_win32().into());
            }
            self.first = false;
            self.ready = Some(File::from_raw_handle(handle.0));
        }
        Ok(())
    }
}

pub struct Guest {
    reader: BufReader<File>,
}

impl Guest {
    /// `None` khi cửa sổ đã đóng hoặc nói điều không hiểu được.
    pub fn hear(&mut self) -> Option<Request> {
        let mut line = String::new();
        let count = self.reader.by_ref().take(LONGEST).read_line(&mut line).ok()?;
        (count > 0).then(|| serde_json::from_str(&line).ok()).flatten()
    }

    pub fn answer(&mut self, status: &Status) -> Result<()> {
        let mut line = serde_json::to_vec(status)?;
        line.push(b'\n');
        self.reader.get_mut().write_all(&line)?;
        Ok(())
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let handle = HANDLE(self.reader.get_ref().as_raw_handle());
        unsafe {
            let _ = FlushFileBuffers(handle);
            let _ = DisconnectNamedPipe(handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Phase;

    #[test]
    fn questions_cross_the_pipe() {
        let sid = user_sid().unwrap();
        assert!(is_sid(&sid) && !is_sid("S-1-5)(A;;GA;;;WD") && Door::new("x").is_err());
        // Thêm đuôi số để không đụng vào bản đang chạy thật.
        let mut door = Door::owned_by(&sid, &sid).unwrap();
        door.name = HSTRING::from(name_for(&format!("{sid}-{}", std::process::id())));
        let name = format!("{sid}-{}", std::process::id());
        let server = std::thread::spawn(move || {
            let mut heard = 0;
            for _ in 0..2 {
                let mut guest = door.accept().unwrap();
                while let Some(request) = guest.hear() {
                    heard += 1;
                    let phase = if matches!(request, Request::Disconnect) { Phase::Off } else { Phase::Failed("lỗi".into()) };
                    guest.answer(&Status { phase, ..Status::default() }).unwrap();
                }
            }
            heard
        });
        for _ in 0..2 {
            let mut link = (0..100).find_map(|_| Link::reach(&name).ok().or_else(|| { std::thread::sleep(std::time::Duration::from_millis(20)); None })).unwrap();
            assert_eq!(link.ask(&Request::Status).unwrap().phase, Phase::Failed("lỗi".into()));
            assert_eq!(link.ask(&Request::Disconnect).unwrap().phase, Phase::Off);
        }
        assert_eq!(server.join().unwrap(), 4);
    }

    /// Một chương trình thường chiếm tên trước thì cửa sổ không nói gì với nó.
    #[test]
    fn a_pipe_of_an_ordinary_program_is_not_trusted() {
        let sid = user_sid().unwrap();
        let name = format!("{sid}-{}1", std::process::id());
        let mut door = Door::owned_by(&sid, &sid).unwrap();
        door.name = HSTRING::from(name_for(&name));
        door.open().unwrap();
        assert!(door.is_ours() && door.short_name() == format!("{NAME}{name}"));
        assert!(Link::open(&name).is_err());
    }

    /// Khách nối rồi đi ngay, trước khi ta kịp chờ, không làm phần quản trị điếc luôn.
    #[test]
    fn a_guest_who_leaves_at_once_does_not_close_the_door() {
        let sid = user_sid().unwrap();
        let name = format!("{sid}-{}2", std::process::id());
        let mut door = Door::owned_by(&sid, &sid).unwrap();
        door.name = HSTRING::from(name_for(&name));
        door.open().unwrap();
        drop(Link::reach(&name).unwrap());
        let asking = std::thread::spawn(move || (0..200).find_map(|_| Link::reach(&name).ok().or_else(|| { std::thread::sleep(std::time::Duration::from_millis(10)); None })).unwrap().ask(&Request::Status).unwrap());
        loop {
            let mut guest = door.accept().unwrap();
            if guest.hear().is_some() {
                guest.answer(&Status::default()).unwrap();
                break;
            }
        }
        assert_eq!(asking.join().unwrap(), Status::default());
    }
}
