//! Nối thư viện chụp và quay với phần còn lại của ứng dụng.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use fc_capture::config::{Config, Mode};
use fc_capture::panel::{self, Actions, EXTRA};
use fc_capture::{output, record, screen, tools, tr};
use image::RgbaImage;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows::core::{HSTRING, w};

use crate::ipc::{self, Item};
use crate::launch::{is_video, launch, start};
use crate::ui::editor;

fn launch_or_tell(arguments: &[&str]) {
    if let Err(error) = launch(arguments) {
        tools::toast(&format!("{error:#}"), 4000);
    }
}

/// Đưa ảnh vừa chụp sang trình chỉnh sửa.
fn edit(image: &RgbaImage, title: &str) {
    let result = output::temporary_png(image).and_then(|path| {
        let item = Item { path: path.clone(), captured: true, title: title.to_owned() };
        if ipc::send(editor::WINDOW, &[item]) {
            return Ok(());
        }
        launch([Path::new("--edit-captured"), &path, Path::new("--title"), Path::new(title)])
    });
    if let Err(error) = result {
        tools::toast(&format!("{error:#}"), 4000);
    }
}

fn actions() -> Actions {
    Actions {
        edit: Arc::new(edit),
        open_files: Arc::new(|files| {
            let (videos, pictures): (Vec<PathBuf>, Vec<PathBuf>) = files.iter().cloned().partition(|f| is_video(f));
            let mut arguments = vec![PathBuf::from("--edit")];
            arguments.extend(pictures);
            let mut result = if arguments.len() > 1 { launch(&arguments) } else { Ok(()) };
            for video in videos {
                result = result.and(launch([Path::new("--edit-video"), &video]));
            }
            if let Err(error) = result {
                tools::toast(&format!("{error:#}"), 4000);
            }
        }),
        open_editor: Arc::new(|| launch_or_tell(&["--edit"])),
        settings: Arc::new(|| launch_or_tell(&["--capture-settings"])),
        // Bấm phím quay lần nữa trong lúc đang quay là dừng.
        record: Arc::new(|| {
            if !record::stop_running() {
                launch_or_tell(&["--recorder"]);
            }
        }),
        converter: Arc::new(|| launch_or_tell(&[])),
        command: Arc::new(|| {
            // Chương trình nhận phím tắt được quyền đưa cửa sổ lên trước; trao quyền đó cho ô lệnh.
            match start(&["--command"]) {
                Ok(child) => _ = unsafe { AllowSetForegroundWindow(child.id()) },
                Err(error) => tools::toast(&format!("{error:#}"), 4000),
            }
        }),
        extra_menu: Arc::new(|menu| crate::service::fill(menu, EXTRA)),
        extra_command: Arc::new(|id| crate::service::command(id - EXTRA)),
    }
}

/// Thanh công cụ đang chạy là của bản này, không phải của một bản khác trên máy.
pub fn panel_is_ours() -> bool {
    panel::process().is_some_and(runs_this_program)
}

pub fn runs_this_program(process: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    let mut buffer = vec![0u16; 1024];
    let mut length = buffer.len() as u32;
    let found = unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else { return false };
        let found = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, windows::core::PWSTR(buffer.as_mut_ptr()), &mut length);
        let _ = CloseHandle(handle);
        found
    };
    let path = String::from_utf16_lossy(&buffer[..length as usize]).to_lowercase();
    found.is_ok() && std::env::current_exe().is_ok_and(|exe| exe.to_string_lossy().to_lowercase() == path)
}

/// Đóng thanh công cụ và chờ nó thoát hẳn, cho bộ cài thay file. `false` nếu nó không chạy.
pub fn exit_panel() -> bool {
    panel::process().is_some_and(|process| {
        close_and_wait(process, || {
            panel::close();
            true
        })
    })
}

/// Xin tiến trình đóng rồi chờ chính nó thoát hẳn. Cửa sổ mất chưa có nghĩa là file exe đã được buông ra.
pub fn close_and_wait(process: u32, close: impl FnOnce() -> bool) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) else { return false };
        // Nó có thể đang hiện một thông báo vài giây rồi mới tới lượt đóng.
        let ended = close() && WaitForSingleObject(handle, 12_000) == WAIT_OBJECT_0;
        let _ = CloseHandle(handle);
        ended
    }
}

/// Kết quả của các chế độ không có cửa sổ egui: lỗi được báo ngay trên màn hình.
fn finish(result: Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            crate::print_error(&format!("{error:#}"));
            tools::toast(&format!("{error:#}"), 5000);
            ExitCode::FAILURE
        }
    }
}

pub fn run_panel(background: bool) -> ExitCode {
    screen::enable_dpi_awareness();
    if !panel::is_running() {
        crate::watch::start();
    }
    let result = panel::run(actions(), background);
    crate::watch::stop();
    finish(result)
}

pub fn capture_now(mode: Mode) -> ExitCode {
    if panel::request(mode) {
        return ExitCode::SUCCESS;
    }
    screen::enable_dpi_awareness();
    if mode == Mode::Record {
        (actions().record)();
        return ExitCode::SUCCESS;
    }
    if mode == Mode::TogglePanel {
        return run_panel(false);
    }
    if mode == Mode::Command {
        return crate::ui::command::run(Vec::new(), true);
    }
    let result = panel::perform(mode, &Config::load(), &actions());
    // Ảnh ghim chạy ở luồng riêng của tiến trình này.
    tools::wait_for_pins();
    finish(result)
}

pub fn pin(path: &Path, title: String) -> ExitCode {
    screen::enable_dpi_awareness();
    let result = output::open(path).and_then(|image| {
        output::remove_temporary(path);
        tools::pin(Arc::new(image), title, None, Arc::new(edit))
    });
    finish(result)
}

/// Lần tới mà đồng hồ chỉ giờ này.
pub fn next_time(hour: u16, minute: u16) -> SystemTime {
    let now = fc_engine::platform::template_context().now;
    let seconds = |h: u16, m: u16, s: u16| h as i64 * 3600 + m as i64 * 60 + s as i64;
    let wait = (seconds(hour, minute, 0) - seconds(now.hour as u16, now.minute as u16, now.second as u16)).rem_euclid(86400);
    SystemTime::now() + Duration::from_secs(wait as u64)
}

pub fn record(start_at: Option<(u16, u16)>) -> ExitCode {
    screen::enable_dpi_awareness();
    fc_capture::annotate::preload_fonts();
    let config = Config::load();
    let edit_when_done = config.recorder.edit_when_done;
    let result = record::run(config, start_at.map(|(h, m)| next_time(h, m))).and_then(|path| {
        let Some(path) = path else { return Ok(()) };
        if edit_when_done && is_video(&path) {
            return launch([Path::new("--edit-video"), &path]);
        }
        tools::toast(&format!("{} {}", tr("Saved:", "Đã lưu:"), path.display()), 3500);
        Ok(())
    });
    finish(result)
}

/// Mục tự chạy cùng Windows: (tên trong Registry, tham số).
type Startup = (windows::core::PCWSTR, &'static str);
const RUN_KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const TOOLBAR: Startup = (w!("FileConverterCapture"), "--capture --background");
pub const SERVICE: Startup = (w!("CtrlAltKitService"), "--service");

pub fn starts_with_windows() -> bool {
    runs_at_startup(TOOLBAR)
}

pub fn start_with_windows(enable: bool) -> Result<()> {
    run_at_startup(TOOLBAR, enable)
}

pub fn runs_at_startup((name, _): Startup) -> bool {
    let mut buffer = vec![0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, name, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size)) };
    // Mục của bản cài khác hoặc đã dời chỗ thì coi như chưa bật.
    let command = String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1).min(buffer.len())]);
    status.is_ok() && std::env::current_exe().is_ok_and(|exe| command.to_lowercase().contains(&exe.to_string_lossy().to_lowercase()))
}

pub fn run_at_startup((name, arguments): Startup, enable: bool) -> Result<()> {
    unsafe {
        if !enable {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, name);
            return Ok(());
        }
        let command = HSTRING::from(format!("\"{}\" {arguments}", std::env::current_exe()?.display()));
        let bytes = (command.len() + 1) * 2;
        RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, name, REG_SZ.0, Some(command.as_ptr().cast()), bytes as u32).ok()?;
    }
    Ok(())
}
