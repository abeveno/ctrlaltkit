//! Phần chạy bằng quyền quản trị. Nó sống tới khi VPN đã ngắt và không còn cửa sổ nào hỏi tới.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::firewall::Guard;
use crate::pipe::Door;
use crate::plan::{Answer, Phase, Plan, Request, Status};
use crate::tunnel::{Shared, connect, with};

/// Không ai hỏi tới trong chừng này thời gian thì tự tắt.
const PATIENCE: Duration = Duration::from_secs(20);

/// Cách nối thật, hoặc giả khi thử.
type Connect = dyn Fn(&Plan, &Shared, &AtomicBool, &Receiver<Answer>, &mut Option<Guard>) -> Result<()> + Send + Sync;

struct Helper {
    status: Shared,
    stop: Arc<AtomicBool>,
    answers: Mutex<Option<Sender<Answer>>>,
    plans: Sender<Plan>,
    heard: Mutex<Instant>,
    leaving: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Helper {
    fn obey(&self, request: Request) -> Status {
        *lock(&self.heard) = Instant::now();
        match request {
            Request::Status => {}
            // Đang nối cái khác thì ngắt trước, rồi tới lượt cái mới.
            Request::Connect(plan) => {
                self.stop.store(true, Ordering::Relaxed);
                with(&self.status, |s| *s = Status { phase: Phase::Connecting(String::new()), id: plan.id.clone(), name: plan.name.clone(), ..Status::default() });
                let _ = self.plans.send(*plan);
            }
            Request::Answer(answer) => {
                if let Some(answers) = &*lock(&self.answers) {
                    let _ = answers.send(answer);
                }
            }
            Request::Disconnect | Request::Leave => {
                if matches!(request, Request::Leave) {
                    self.leaving.store(true, Ordering::Relaxed);
                }
                self.stop.store(true, Ordering::Relaxed);
                // Bỏ luôn tường chặn đang giữ sau khi VPN đứt.
                with(&self.status, |s| {
                    if matches!(s.phase, Phase::Failed(_)) {
                        *s = Status { log: std::mem::take(&mut s.log), ..Status::default() };
                    }
                });
            }
        }
        with(&self.status, |s| s.clone())
    }

    fn work(&self, plans: &Receiver<Plan>, connect: &Connect) {
        let mut kept: Option<Guard> = None;
        loop {
            let Ok(mut plan) = plans.recv_timeout(Duration::from_millis(100)) else {
                if !with(&self.status, |s| matches!(s.phase, Phase::Failed(_))) {
                    drop(kept.take());
                }
                continue;
            };
            // Bấm nối nhiều lần liền thì chỉ làm lần cuối.
            while let Ok(later) = plans.try_recv() {
                plan = later;
            }
            drop(kept.take());
            self.stop.store(false, Ordering::Relaxed);
            let (sender, answers) = channel();
            *lock(&self.answers) = Some(sender);
            let result = connect(&plan, &self.status, &self.stop, &answers, &mut kept);
            *lock(&self.answers) = None;
            with(&self.status, |s| {
                if s.id != plan.id || !s.is_busy() {
                    return;
                }
                let log = std::mem::take(&mut s.log);
                let (protected, was_on) = (s.protected, s.since > 0);
                *s = Status { log, id: s.id.clone(), name: s.name.clone(), ..Status::default() };
                if let Err(error) = result {
                    s.phase = Phase::Failed(format!("{error:#}"));
                    // Đứt giữa chừng mà người dùng đã chọn chặn: giữ nguyên tường tới khi họ bấm bỏ.
                    s.protected = protected && was_on;
                }
            });
            if !with(&self.status, |s| s.protected) {
                drop(kept.take());
            }
        }
    }
}

fn run(mut door: Door, connect: Box<Connect>) -> Result<()> {
    let (plans, waiting) = channel();
    let helper = Arc::new(Helper { status: Shared::default(), stop: Arc::default(), answers: Mutex::default(), plans, heard: Mutex::new(Instant::now()), leaving: AtomicBool::new(false) });
    let worker = helper.clone();
    std::thread::spawn(move || worker.work(&waiting, &*connect));
    let greeter = helper.clone();
    std::thread::spawn(move || {
        while let Ok(mut guest) = door.accept() {
            let helper = greeter.clone();
            std::thread::spawn(move || {
                while let Some(request) = guest.hear() {
                    if guest.answer(&helper.obey(request)).is_err() {
                        break;
                    }
                }
            });
        }
        // Không mở được cửa thì ở lại cũng vô ích, trừ khi đang giữ một đường nối.
        *lock(&greeter.heard) = Instant::now() - PATIENCE;
    });
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let quiet = with(&helper.status, |s| !s.is_busy() && !s.protected);
        if quiet && (helper.leaving.load(Ordering::Relaxed) || lock(&helper.heard).elapsed() > PATIENCE) {
            return Ok(());
        }
    }
}

/// `sid`: người dùng được ra lệnh. `downloads`: thư mục các thành phần đã tải của họ.
pub fn serve(sid: &str, downloads: PathBuf) -> Result<()> {
    run(Door::new(sid)?, Box::new(move |plan, shared, stop, answers, kept| connect(plan, &downloads, shared, stop, answers, kept)))
}

/// Gỡ hết phần VPN đã đặt vào máy.
pub fn remove() -> Result<()> {
    crate::engines::remove()
}

pub fn is_installed() -> bool {
    crate::engines::home().is_ok_and(|h: PathBuf| Path::new(&h).exists())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{Engine, Question};

    fn plan(id: &str) -> Request {
        Request::Connect(Box::new(Plan { id: id.into(), name: id.into(), engine: Engine::WireGuard { text: String::new() }, protect: false, local: true }))
    }

    fn start(connect: Box<Connect>) -> Arc<Helper> {
        let (plans, waiting) = channel();
        let helper = Arc::new(Helper { status: Shared::default(), stop: Arc::default(), answers: Mutex::default(), plans, heard: Mutex::new(Instant::now()), leaving: AtomicBool::new(false) });
        let worker = helper.clone();
        std::thread::spawn(move || worker.work(&waiting, &*connect));
        helper
    }

    fn wait(helper: &Helper, wanted: impl Fn(&Status) -> bool) -> Status {
        for _ in 0..200 {
            let status = helper.obey(Request::Status);
            if wanted(&status) {
                return status;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("{:?}", helper.obey(Request::Status));
    }

    #[test]
    fn connecting_asking_switching_and_stopping() {
        let helper = start(Box::new(|plan, shared, stop, answers, _| {
            if plan.id == "hỏng" {
                anyhow::bail!("không nối được");
            }
            with(shared, |s| s.phase = Phase::Asking(Question::Login { again: false }));
            while !stop.load(Ordering::Relaxed) {
                if let Ok(Answer::Code(_)) = answers.recv_timeout(Duration::from_millis(20)) {
                    with(shared, |s| (s.phase, s.since) = (Phase::On, 1));
                }
            }
            Ok(())
        }));
        helper.obey(plan("a"));
        wait(&helper, |s| s.id == "a" && matches!(s.phase, Phase::Asking(_)));
        helper.obey(Request::Answer(Answer::Code("1".into())));
        wait(&helper, |s| s.phase == Phase::On);
        // Nối cái khác khi đang nối.
        helper.obey(plan("b"));
        wait(&helper, |s| s.id == "b" && matches!(s.phase, Phase::Asking(_)));
        helper.obey(Request::Disconnect);
        assert_eq!(wait(&helper, |s| !s.is_busy()).phase, Phase::Off);
        helper.obey(plan("hỏng"));
        let failed = wait(&helper, |s| matches!(s.phase, Phase::Failed(_)));
        assert!(!failed.protected && failed.name == "hỏng");
        assert_eq!(helper.obey(Request::Disconnect).phase, Phase::Off);
    }
}
