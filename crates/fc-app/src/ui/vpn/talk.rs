//! Nói chuyện với phần chạy bằng quyền quản trị, ở luồng riêng để cửa sổ không bao giờ đứng.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use eframe::egui;
use fc_model::lang::tr;
use fc_vpn::plan::{Plan, Request, Status};
use fc_vpn::{Link, user_sid};

/// Người dùng có thể để hộp hỏi quyền đó khá lâu.
const PATIENCE: Duration = Duration::from_secs(90);

pub enum Order {
    /// Chuẩn bị kế hoạch có thể phải tải danh sách máy chủ nên làm ở luồng này.
    Connect(Box<dyn FnOnce() -> Result<Plan> + Send>),
    Say(Request),
}

#[derive(Clone, Default)]
pub struct Seen {
    pub status: Status,
    /// Mã của cấu hình đang chuẩn bị, trước khi phần quản trị lên tiếng.
    pub preparing: Option<String>,
    pub error: Option<String>,
}

pub struct Talk {
    orders: Sender<Order>,
    seen: Arc<Mutex<Seen>>,
}

fn change(seen: &Mutex<Seen>, change: impl FnOnce(&mut Seen)) {
    change(&mut seen.lock().unwrap_or_else(|e| e.into_inner()));
}

impl Talk {
    pub fn new(context: &egui::Context) -> Talk {
        let (orders, waiting) = channel();
        let seen: Arc<Mutex<Seen>> = Arc::default();
        #[cfg(feature = "screenshots")]
        if let Some(status) = std::env::var("FC_VPN_STATUS").ok().and_then(|t| serde_json::from_str(&t).ok()) {
            change(&seen, |s| s.status = status);
            std::mem::forget(waiting);
            return Talk { orders, seen };
        }
        let (shared, context) = (seen.clone(), context.clone());
        std::thread::spawn(move || run(&waiting, &shared, &context));
        Talk { orders, seen }
    }

    pub fn seen(&self) -> Seen {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn connect(&self, id: &str, plan: impl FnOnce() -> Result<Plan> + Send + 'static) {
        change(&self.seen, |s| (s.preparing, s.error) = (Some(id.to_owned()), None));
        let _ = self.orders.send(Order::Connect(Box::new(plan)));
    }

    pub fn say(&self, request: Request) {
        let _ = self.orders.send(Order::Say(request));
    }

    pub fn forget_error(&self) {
        change(&self.seen, |s| s.error = None);
    }
}

fn run(orders: &Receiver<Order>, seen: &Mutex<Seen>, context: &egui::Context) {
    let Ok(sid) = user_sid() else { return };
    let mut link: Option<Link> = None;
    let mut first = true;
    loop {
        let wait = if std::mem::take(&mut first) { Duration::ZERO } else { Duration::from_millis(500) };
        let request = match orders.recv_timeout(wait) {
            Ok(Order::Say(request)) => request,
            Ok(Order::Connect(plan)) => match plan().and_then(|plan| {
                if link.is_none() {
                    link = Some(reach(&sid)?);
                }
                Ok(plan)
            }) {
                Ok(plan) => Request::Connect(Box::new(plan)),
                Err(error) => {
                    change(seen, |s| (s.preparing, s.error) = (None, Some(format!("{error:#}"))));
                    context.request_repaint();
                    continue;
                }
            },
            Err(RecvTimeoutError::Timeout) => Request::Status,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let connecting = matches!(request, Request::Connect(_));
        if link.is_none() {
            link = Link::open(&sid).ok();
        }
        let answer = link.as_mut().map(|l| l.ask(&request));
        let status = match answer {
            Some(Ok(status)) => Some(status),
            Some(Err(_)) => {
                link = None;
                None
            }
            None => None,
        };
        let mut changed = false;
        change(seen, |s| {
            if connecting {
                s.preparing = None;
                if status.is_none() {
                    s.error = Some(tr("The VPN part stopped. Connect again.", "Phần VPN vừa tắt mất. Hãy bấm nối lại.").to_owned());
                }
            }
            let status = status.unwrap_or_default();
            changed = connecting || s.status != status;
            s.status = status;
        });
        if connecting {
            let _ = crate::launch::launch(["--vpn-tray"]);
        }
        if changed {
            context.request_repaint();
        }
    }
}

/// Nối tới phần đang chạy; chưa có thì mở, Windows sẽ hỏi quyền quản trị.
fn reach(sid: &str) -> Result<Link> {
    if let Ok(link) = Link::open(sid) {
        return Ok(link);
    }
    let downloads = fc_tools::components::folder()?;
    crate::elevate::open(&["--vpn-service", sid, &downloads.display().to_string(), fc_model::lang::current().code()])?;
    let begun = Instant::now();
    while begun.elapsed() < PATIENCE {
        if let Ok(link) = Link::open(sid) {
            return Ok(link);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!(tr("The VPN part did not start.", "Phần VPN không chạy lên được."))
}
