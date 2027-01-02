//! Biểu tượng VPN ở khay: cho biết còn nối không và cho ngắt khi cửa sổ đã đóng. Hết VPN thì tự thoát.

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

use fc_capture::screen::{self, Rect};
use fc_capture::tools::{Menu, toast};
use fc_capture::tr;
use fc_capture::window::{Window, quit, run_loop};
use fc_vpn::plan::{Phase, Request, Status};
use fc_vpn::{Link, user_sid};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, LoadIconW, PostMessageW, RegisterWindowMessageW, SetTimer, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_ENDSESSION, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WS_POPUP};
use windows::core::{HSTRING, PCWSTR, w};

const MESSAGE_TRAY: u32 = WM_APP + 31;
const TITLE: &str = "CtrlAltKitVpnTray";
/// Số lần hỏi không ai trả lời thì coi như phần VPN đã tắt.
const PATIENCE: u32 = 5;

struct Tray {
    window: HWND,
    orders: Sender<Request>,
    news: Receiver<Option<Status>>,
    last: Option<Phase>,
    shown: bool,
    silence: u32,
    taskbar_created: u32,
}

/// Hỏi ở luồng riêng: phần VPN trả lời chậm cũng không làm menu đứng.
fn ask(orders: &Receiver<Request>, news: &Sender<Option<Status>>) {
    let Ok(sid) = user_sid() else { return };
    let mut link = None;
    while let Ok(request) = orders.recv() {
        if link.is_none() {
            link = Link::open(&sid).ok();
        }
        let answer = link.as_mut().and_then(|l| l.ask(&request).ok());
        if answer.is_none() {
            link = None;
        }
        if news.send(answer).is_err() {
            return;
        }
    }
}

impl Tray {
    fn show(&mut self, tip: Option<&str>) {
        let action = match (tip, self.shown) {
            (None, false) => return,
            (None, true) => NIM_DELETE,
            (Some(_), true) => NIM_MODIFY,
            (Some(_), false) => NIM_ADD,
        };
        self.shown = tip.is_some();
        unsafe {
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.window,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: MESSAGE_TRAY,
                hIcon: GetModuleHandleW(None).and_then(|m| LoadIconW(Some(m.into()), PCWSTR(1 as _))).unwrap_or_default(),
                ..Default::default()
            };
            for (target, source) in data.szTip.iter_mut().zip(tip.unwrap_or_default().encode_utf16().take(127)) {
                *target = source;
            }
            let _ = Shell_NotifyIconW(action, &data);
        }
    }

    fn tick(&mut self) {
        while let Ok(answer) = self.news.try_recv() {
            let Some(status) = answer else {
                self.silence += 1;
                continue;
            };
            self.silence = 0;
            let text = match &status.phase {
                Phase::On => tr("connected", "đã nối"),
                Phase::Connecting(_) => tr("connecting...", "đang nối..."),
                Phase::Asking(_) => tr("needs your answer", "đang chờ bạn trả lời"),
                Phase::Failed(_) if status.protected => tr("dropped, the internet is blocked", "bị đứt, đang chặn Internet"),
                Phase::Failed(_) | Phase::Off => "",
            };
            // Chỉ nhắc khi đang nối mà đứt; lỗi lúc mới nối đã hiện trong cửa sổ.
            if matches!(status.phase, Phase::Failed(_)) && matches!(self.last, Some(Phase::On)) {
                toast(tr("The VPN connection was lost.", "VPN đã bị đứt."), 6000);
            }
            self.last = Some(status.phase.clone());
            if text.is_empty() {
                // Để lại một lúc phòng khi người dùng nối tiếp cái khác.
                self.silence = PATIENCE;
            } else {
                self.show(Some(&format!("VPN: {text}\n{}", status.name)));
            }
        }
        if self.silence >= PATIENCE {
            quit();
        }
        let _ = self.orders.send(Request::Status);
    }

    fn message(&mut self, message: u32, wide: WPARAM, long: LPARAM) -> Option<LRESULT> {
        match message {
            WM_TIMER => self.tick(),
            MESSAGE_TRAY => match long.0 as u32 & 0xffff {
                WM_LBUTTONUP => open(),
                WM_RBUTTONUP => {
                    let menu = Menu::new();
                    menu.item(1, tr("Open the VPN window", "Mở cửa sổ VPN"), false);
                    let blocked = matches!(self.last, Some(Phase::Failed(_)));
                    menu.item(2, if blocked { tr("Unblock the internet", "Bỏ chặn Internet") } else { tr("Disconnect", "Ngắt") }, false);
                    match menu.show(self.window) {
                        1 => open(),
                        2 => _ = self.orders.send(Request::Disconnect),
                        _ => {}
                    }
                }
                _ => return None,
            },
            WM_CLOSE => quit(),
            WM_ENDSESSION if wide.0 != 0 => quit(),
            other if other == self.taskbar_created && other != 0 => self.shown = false,
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

fn open() {
    let _ = crate::launch::launch(["--vpn"]);
}

fn existing() -> Option<HWND> {
    unsafe { FindWindowW(PCWSTR::null(), &HSTRING::from(TITLE)) }.ok().filter(|w| !w.is_invalid())
}

/// Ngắt VPN và tắt mọi phần đang chạy của nó; chờ tới khi tắt hẳn.
pub fn exit() -> bool {
    if let Some(window) = existing() {
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
    let Ok(sid) = user_sid() else { return false };
    for _ in 0..60 {
        let Ok(mut link) = Link::open(&sid) else { return existing().is_none() };
        let _ = link.ask(&Request::Leave);
        drop(link);
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    false
}

pub fn run() -> ExitCode {
    if existing().is_some() {
        return ExitCode::SUCCESS;
    }
    screen::enable_dpi_awareness();
    let shared: Rc<RefCell<Option<Tray>>> = Rc::default();
    let handler = Rc::clone(&shared);
    let window = Window::new(TITLE, WINDOW_EX_STYLE(0), WS_POPUP, Rect::new(0, 0, 1, 1), move |_, message, wide, long| handler.try_borrow_mut().ok()?.as_mut()?.message(message, wide, long));
    let window = match window {
        Ok(window) => window,
        Err(error) => {
            crate::print_error(&format!("{error:#}"));
            return ExitCode::FAILURE;
        }
    };
    let ((orders, waiting), (answers, news)) = (channel(), channel());
    std::thread::spawn(move || ask(&waiting, &answers));
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    *shared.borrow_mut() = Some(Tray { window: window.0, orders, news, last: None, shown: false, silence: 0, taskbar_created });
    unsafe { SetTimer(Some(window.0), 1, 1000, None) };
    run_loop();
    if let Some(mut tray) = shared.borrow_mut().take() {
        tray.show(None);
    }
    ExitCode::SUCCESS
}
