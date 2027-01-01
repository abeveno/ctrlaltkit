//! Các file đang được chọn ở cửa sổ mà người dùng đang làm việc, để ô lệnh biết phải làm với file nào.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use eframe::egui;

use crate::ipc::{self, Item};

fn listener_name(process: u32) -> String {
    format!("CtrlAltKitChosen-{process}")
}

/// Cửa sổ của chính ứng dụng (quản lý file, trình xem) nhận lời hỏi "đang chọn gì" qua đây, rồi tự mở ô lệnh.
pub struct Asked(Receiver<Vec<Item>>);

impl Asked {
    pub fn new(context: &egui::Context) -> Asked {
        let context = context.clone();
        // Một lần cho mỗi cửa sổ.
        Asked(ipc::listen(listener_name(std::process::id()).leak(), move || context.request_repaint()))
    }

    /// Vừa có người bấm Ctrl+Alt+K. Khi chương trình chạy nền không giữ phím đó thì cửa sổ tự nhận phím.
    pub fn now(&self, context: &egui::Context) -> bool {
        self.0.try_recv().is_ok() || context.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::ALT, egui::Key::K))
    }
}

/// Mở ô lệnh cho những file này. Không có file thì dặn nó đừng hỏi ngược lại cửa sổ này.
pub fn open_command(files: &[PathBuf]) -> anyhow::Result<()> {
    crate::ui::launch_with(if files.is_empty() { &["--command", "--clipboard"] } else { &["--command"] }, files)
}

/// Nhờ cửa sổ đang dùng, nếu nó là của ứng dụng này, tự mở ô lệnh với các file nó đang chọn.
#[cfg(windows)]
pub fn hand_over() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process)) };
    process != 0 && process != std::process::id() && ipc::send(&listener_name(process), &[])
}

#[cfg(not(windows))]
pub fn hand_over() -> bool {
    false
}

#[cfg(not(windows))]
pub fn in_explorer() -> Vec<PathBuf> {
    Vec::new()
}

/// File đang chọn trong cửa sổ Explorer phía trước, hoặc trên màn hình nền. Explorer treo thì thôi, không chờ mãi.
#[cfg(windows)]
pub fn in_explorer() -> Vec<PathBuf> {
    let Some(place) = explorer::front() else { return Vec::new() };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _com = fc_engine::platform::ComGuard::apartment();
        let _ = sender.send(explorer::chosen(place).unwrap_or_default());
    });
    receiver.recv_timeout(std::time::Duration::from_millis(1500)).unwrap_or_default()
}

#[cfg(windows)]
mod explorer {
    use std::path::PathBuf;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree, IDispatch, IServiceProvider};
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        IShellBrowser, IShellItemArray, IShellWindows, SID_STopLevelBrowser, SIGDN_FILESYSPATH, SVGIO_SELECTION, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
    };
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GA_ROOT, GetAncestor, GetForegroundWindow};
    use windows::core::{Interface, PCWSTR, Result, w};

    #[derive(Clone, Copy)]
    pub enum Place {
        Desktop,
        /// Mã của cửa sổ Explorer.
        Window(isize),
    }

    pub fn front() -> Option<Place> {
        let window = unsafe { GetForegroundWindow() };
        match fc_capture::screen::class_name(window).as_str() {
            "Progman" | "WorkerW" => Some(Place::Desktop),
            "CabinetWClass" | "ExploreWClass" => Some(Place::Window(window.0 as isize)),
            _ => None,
        }
    }

    pub fn chosen(place: Place) -> Result<Vec<PathBuf>> {
        unsafe {
            let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let browser = |item: IDispatch| item.cast::<IServiceProvider>()?.QueryService::<IShellBrowser>(&SID_STopLevelBrowser);
            let Place::Window(front) = place else {
                let (desktop, nothing) = (VARIANT::from(0), VARIANT::default());
                let mut found = 0;
                return selected(&browser(windows.FindWindowSW(&desktop, &nothing, SWC_DESKTOP, &mut found, SWFO_NEEDDISPATCH)?)?);
            };
            let front = HWND(front as _);
            // Windows 11 có nhiều thẻ trong một cửa sổ; thẻ đang hiện là cửa sổ con đứng đầu.
            let tab = FindWindowExW(Some(front), None, w!("ShellTabWindowClass"), PCWSTR::null()).ok();
            for index in 0..windows.Count()? {
                let Ok(browser) = windows.Item(&VARIANT::from(index)).and_then(browser) else { continue };
                let Ok(window) = browser.GetWindow() else { continue };
                if GetAncestor(window, GA_ROOT) == front && tab.is_none_or(|t| t == window) {
                    return selected(&browser);
                }
            }
        }
        Ok(Vec::new())
    }

    unsafe fn selected(browser: &IShellBrowser) -> Result<Vec<PathBuf>> {
        unsafe {
            // Không chọn gì thì Explorer báo lỗi; coi như danh sách rỗng.
            let items: IShellItemArray = browser.QueryActiveShellView()?.GetItemObject(SVGIO_SELECTION)?;
            let mut paths = Vec::new();
            for index in 0..items.GetCount()? {
                // Thùng rác, máy in... không có đường dẫn.
                let Ok(name) = items.GetItemAt(index)?.GetDisplayName(SIGDN_FILESYSPATH) else { continue };
                paths.push(PathBuf::from(name.to_string().unwrap_or_default()));
                CoTaskMemFree(Some(name.0.cast()));
            }
            Ok(paths)
        }
    }
}
