//! Chạy bộ gỡ của ứng dụng và biết khi nào nó xong thật.
//!
//! Nhiều bộ gỡ tự chép mình sang thư mục tạm rồi thoát ngay, nên phải theo cả những tiến trình chúng mở ra.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{GetExitCodeProcess, GetProcessId, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR};

use crate::list::Program;

/// File chạy có thật, hoặc là lệnh của Windows như `MsiExec.exe`.
pub(crate) fn is_there(program: &Path) -> bool {
    if program.is_absolute() {
        return program.is_file();
    }
    let name = program.to_string_lossy().to_lowercase();
    let name = if name.ends_with(".exe") { name } else { format!("{name}.exe") };
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|p| p.join(&name).is_file()))
}

/// Tách lệnh gỡ thành file chạy và tham số. Nhiều bộ cài quên dấu nháy quanh đường dẫn có khoảng trắng.
pub(crate) fn split(command: &str) -> Option<(PathBuf, String)> {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        let (program, arguments) = rest.split_once('"')?;
        return (!program.is_empty()).then(|| (program.into(), arguments.trim().to_owned()));
    }
    let ends: Vec<usize> = command.match_indices(' ').map(|(at, _)| at).chain([command.len()]).collect();
    let whole = ends.iter().copied().find(|end| {
        let path = Path::new(&command[..*end]);
        path.is_absolute() && path.is_file()
    });
    // Không có file nào đúng: lấy tới hết chữ ".exe" đầu tiên, không thì tới khoảng trắng.
    let end = whole.or_else(|| command.to_ascii_lowercase().find(".exe").map(|at| at + 4)).or(ends.first().copied())?;
    (end > 0).then(|| (command[..end].into(), command[end..].trim().to_owned()))
}

/// Bộ cài loại nào, để biết tham số gỡ không hỏi.
fn silent_switch(program: &Path) -> Option<&'static str> {
    let name = program.file_name()?.to_string_lossy().to_lowercase();
    if name.starts_with("unins") && name[5..].trim_end_matches(".exe").bytes().all(|b| b.is_ascii_digit()) && name.len() > 9 {
        return Some("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART");
    }
    // Bộ cài NSIS ghi tên mình trong phần đầu file.
    let mut head = Vec::new();
    std::fs::File::open(program).ok()?.take(1 << 20).read_to_end(&mut head).ok()?;
    let has = |mark: &[u8]| head.windows(mark.len()).any(|w| w == mark);
    (has(b"Nullsoft.NSIS") || has(b"NullsoftInst")).then_some("/S")
}

fn command(program: &Program, silent: bool) -> Result<(PathBuf, String)> {
    let plain_msi = program.product.as_ref().filter(|_| program.uninstall.is_empty() || program.uninstall.to_lowercase().trim_start_matches('"').contains("msiexec"));
    if let Some(product) = plain_msi {
        // Nhiều mục ghi "/I" là cửa sổ sửa chữa; ở đây ai cũng chỉ muốn gỡ.
        return Ok(("msiexec.exe".into(), format!("/x {product}{}", if silent { " /qb /norestart" } else { "" })));
    }
    let quiet = program.quiet.as_ref().filter(|_| silent).and_then(|q| split(q)).filter(|(p, _)| is_there(p));
    if let Some(quiet) = quiet {
        return Ok(quiet);
    }
    let (file, mut arguments) = split(&program.uninstall).filter(|(p, _)| is_there(p)).with_context(|| tr("The uninstaller of this app is missing.", "Bộ gỡ của ứng dụng này không còn."))?;
    if let Some(switch) = silent_switch(&file).filter(|_| silent) {
        arguments = format!("{arguments} {switch}").trim().to_owned();
    }
    Ok((file, arguments))
}

/// Gỡ được mà không hỏi gì, trừ quyền quản trị.
pub fn can_be_silent(program: &Program) -> bool {
    program.is_store() || program.product.is_some() || program.quiet.is_some() || split(&program.uninstall).is_some_and(|(file, _)| silent_switch(&file).is_some())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Removed,
    /// Bộ gỡ đã đóng mà ứng dụng vẫn còn: người dùng bấm huỷ, hoặc nó báo lỗi.
    Stayed,
    /// Xong nhưng phải khởi động lại máy.
    NeedsRestart,
}

struct Handle(HANDLE);

unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub struct Running {
    program: Program,
    process: Option<Handle>,
    /// Bộ gỡ và mọi tiến trình nó mở ra: số và tên file chạy.
    family: HashMap<u32, String>,
    alone_since: Option<Instant>,
    looked: Instant,
}

/// Bắt đầu gỡ. `silent`: không hỏi gì nếu bộ gỡ làm được vậy.
pub fn start(program: &Program, silent: bool) -> Result<Running> {
    let (file, arguments) = command(program, silent)?;
    let folder = file.parent().filter(|p| p.is_dir()).map(|p| HSTRING::from(p));
    let (path, arguments) = (HSTRING::from(file.as_path()), HSTRING::from(arguments));
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpFile: PCWSTR(path.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        lpDirectory: folder.as_ref().map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut request) } {
        if error.code() == ERROR_CANCELLED.to_hresult() {
            bail!(tr("Administrator permission was not given.", "Bạn chưa cho phép quyền quản trị."));
        }
        return Err(error).with_context(|| file.display().to_string());
    }
    let mut family = HashMap::new();
    let process = (!request.hProcess.is_invalid()).then(|| Handle(request.hProcess));
    if let Some(process) = &process {
        family.insert(unsafe { GetProcessId(process.0) }, file.file_name().unwrap_or_default().to_string_lossy().to_lowercase());
    }
    Ok(Running { program: program.clone(), process, family, alone_since: None, looked: Instant::now() - Duration::from_secs(1) })
}

/// Mọi tiến trình đang chạy: số, số của tiến trình mở ra nó, tên file chạy.
fn processes() -> Vec<(u32, u32, String)> {
    let mut list = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return list };
        let snapshot = Handle(snapshot);
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot.0, &mut entry).is_ok();
        while more {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            list.push((entry.th32ProcessID, entry.th32ParentProcessID, String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase()));
            more = Process32NextW(snapshot.0, &mut entry).is_ok();
        }
    }
    list
}

/// Chương trình không thuộc về việc gỡ dù do bộ gỡ mở: trang khảo sát, Explorer.
fn is_bystander(name: &str) -> bool {
    matches!(name, "explorer.exe" | "chrome.exe" | "msedge.exe" | "firefox.exe" | "iexplore.exe" | "brave.exe" | "vivaldi.exe" | "opera.exe" | "conhost.exe" | "svchost.exe" | "notepad.exe")
}

impl Running {
    fn exit_code(&self) -> Option<u32> {
        let process = self.process.as_ref()?;
        let mut code = 0;
        (unsafe { WaitForSingleObject(process.0, 0) } == WAIT_OBJECT_0 && unsafe { GetExitCodeProcess(process.0, &mut code) }.is_ok()).then_some(code)
    }

    /// Cập nhật họ tiến trình; trả về còn ai trong đó đang chạy không.
    fn is_busy(&mut self, now: &[(u32, u32, String)]) -> bool {
        loop {
            let found: Vec<_> = now.iter().filter(|(id, parent, name)| *id != 0 && !self.family.contains_key(id) && self.family.contains_key(parent) && !is_bystander(name)).map(|(id, _, name)| (*id, name.clone())).collect();
            if found.is_empty() {
                break;
            }
            self.family.extend(found);
        }
        now.iter().any(|(id, _, name)| self.family.get(id) == Some(name))
    }

    /// Gọi đều đặn tới khi có kết quả. Nên gọi vài lần mỗi giây để không lỡ tiến trình chạy rất ngắn.
    pub fn poll(&mut self) -> Option<Outcome> {
        if self.looked.elapsed() < Duration::from_millis(100) {
            return None;
        }
        self.looked = Instant::now();
        if self.is_busy(&processes()) {
            self.alone_since = None;
            return None;
        }
        // Chờ thêm chút: có bộ gỡ giao phần còn lại cho dịch vụ rồi mới xoá mục của mình.
        let since = *self.alone_since.get_or_insert_with(Instant::now);
        let listed = self.program.is_listed();
        if listed && since.elapsed() < Duration::from_secs(3) {
            return None;
        }
        // 3010 và 1641: Windows Installer xong nhưng cần khởi động lại.
        Some(match self.exit_code() {
            Some(3010 | 1641) => Outcome::NeedsRestart,
            _ if listed => Outcome::Stayed,
            _ => Outcome::Removed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::{Kind, desktop};
    use crate::registry::{Hive, trial::Trial};

    #[test]
    fn commands_with_and_without_quotes() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("có khoảng trắng").join("uninst.exe");
        std::fs::create_dir(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"MZ....Nullsoft.NSIS.exehead").unwrap();
        let path = file.to_str().unwrap();
        for text in [path.to_owned(), format!("\"{path}\"")] {
            assert_eq!(split(&text), Some((file.clone(), String::new())));
        }
        assert_eq!(split(&format!("{path} /a \"b c\"")), Some((file.clone(), "/a \"b c\"".into())));
        assert_eq!(split("MsiExec.exe /X{1}"), Some(("MsiExec.exe".into(), "/X{1}".into())));
        assert_eq!(split(r"C:\Program Files\mất\u.exe -x"), Some((r"C:\Program Files\mất\u.exe".into(), "-x".into())));
        assert_eq!(split("winget uninstall x"), Some(("winget".into(), "uninstall x".into())));
        assert_eq!((split(""), split("\"\" x")), (None, None));
        assert_eq!(silent_switch(&file), Some("/S"));
        assert_eq!(silent_switch(Path::new("unins000.exe")), Some("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART"));
        assert_eq!(silent_switch(Path::new("uninstall.exe")), None);
        assert!(is_there(Path::new("MsiExec.exe")) && !is_there(Path::new("khong-co-lenh-nay")));
    }

    fn one(trial: &Trial) -> Program {
        desktop(&[(Hive::User, &trial.0)]).remove(0)
    }

    #[test]
    fn repair_entries_become_removals() {
        let trial = Trial::new("msi");
        let id = "{11111111-2222-3333-4444-555555555555}";
        trial.text(&format!("\\{id}"), "DisplayName", "X");
        trial.set(&format!("\\{id}"), "WindowsInstaller", windows::Win32::System::Registry::REG_DWORD, &1u32.to_le_bytes());
        trial.text(&format!("\\{id}"), "UninstallString", &format!("MsiExec.exe /I{id}"));
        let program = one(&trial);
        assert_eq!(command(&program, false).unwrap(), ("msiexec.exe".into(), format!("/x {id}")));
        assert_eq!(command(&program, true).unwrap().1, format!("/x {id} /qb /norestart"));
    }

    /// Bộ gỡ giả: tiến trình đầu thoát ngay, tiến trình con mới là thứ xoá mục trong danh sách.
    #[test]
    fn waits_for_what_the_uninstaller_starts() {
        let trial = Trial::new("run");
        let folder = tempfile::tempdir().unwrap();
        let child = folder.path().join("con.cmd");
        std::fs::write(&child, format!("ping -n 3 127.0.0.1 >nul\r\nreg delete \"HKCU\\{}\\app\" /f\r\n", trial.0)).unwrap();
        let cmd = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32\\cmd.exe");
        trial.text("\\app", "DisplayName", "Ứng dụng thử");
        trial.text("\\app", "UninstallString", &format!("\"{}\" /c start \"\" /min cmd /c \"{}\"", cmd.display(), child.display()));
        let began = Instant::now();
        let mut running = start(&one(&trial), false).unwrap();
        let outcome = loop {
            if let Some(outcome) = running.poll() {
                break outcome;
            }
            assert!(began.elapsed() < Duration::from_secs(40));
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(outcome, Outcome::Removed);
        assert!(began.elapsed() > Duration::from_secs(1));
    }

    #[test]
    fn notices_when_nothing_was_removed() {
        let trial = Trial::new("stay");
        trial.text("\\app", "DisplayName", "Ứng dụng thử");
        trial.text("\\app", "UninstallString", "cmd.exe /c exit 2");
        let mut running = start(&one(&trial), false).unwrap();
        let began = Instant::now();
        while running.poll().is_none_or(|o| o != Outcome::Stayed) {
            assert!(began.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(50));
        }
        trial.text("\\app", "UninstallString", r"C:\mất rồi\u.exe");
        let program = one(&trial);
        assert!(program.is_broken() && start(&program, false).is_err() && matches!(program.kind, Kind::Desktop { .. }));
    }
}
