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

/// Lệnh nối gần nhất, và người dùng còn muốn nó không.
#[derive(Default)]
struct Turn {
    number: u64,
    wanted: bool,
}

struct Helper {
    status: Shared,
    stop: Arc<AtomicBool>,
    answers: Mutex<Option<Sender<Answer>>>,
    plans: Sender<(u64, Plan)>,
    turn: Mutex<Turn>,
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
                let mut turn = lock(&self.turn);
                *turn = Turn { number: turn.number + 1, wanted: true };
                self.stop.store(true, Ordering::Relaxed);
                // Đang chặn Internet thì chặn tiếp trong lúc nối lại.
                with(&self.status, |s| *s = Status { phase: Phase::Connecting(String::new()), id: plan.id.clone(), name: plan.name.clone(), protected: s.protected && plan.protect, ..Status::default() });
                let _ = self.plans.send((turn.number, *plan));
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
                let mut turn = lock(&self.turn);
                turn.wanted = false;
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

    fn work(&self, plans: &Receiver<(u64, Plan)>, connect: &Connect) {
        let mut kept: Option<Guard> = None;
        loop {
            let Ok((mut number, mut plan)) = plans.recv_timeout(Duration::from_millis(100)) else {
                // Đang "Connecting" ở đây là lệnh nối sắp tới: chưa được bỏ tường.
                if with(&self.status, |s| s.phase == Phase::Off) {
                    drop(kept.take());
                }
                continue;
            };
            // Bấm nối nhiều lần liền thì chỉ làm lần cuối.
            while let Ok(later) = plans.try_recv() {
                (number, plan) = later;
            }
            {
                let turn = lock(&self.turn);
                if turn.number != number {
                    continue;
                }
                // Bấm ngắt khi lệnh nối còn đang chờ tới lượt.
                if !turn.wanted {
                    with(&self.status, |s| *s = Status { log: std::mem::take(&mut s.log), ..Status::default() });
                    continue;
                }
                self.stop.store(false, Ordering::Relaxed);
                if !with(&self.status, |s| s.protected) {
                    drop(kept.take());
                }
            }
            let (sender, answers) = channel();
            *lock(&self.answers) = Some(sender);
            let result = connect(&plan, &self.status, &self.stop, &answers, &mut kept);
            *lock(&self.answers) = None;
            let turn = lock(&self.turn);
            // Đã có lệnh nối khác: trạng thái là của lệnh đó.
            if turn.number != number {
                continue;
            }
            with(&self.status, |s| {
                let log = std::mem::take(&mut s.log);
                let protected = s.protected;
                *s = Status { log, id: s.id.clone(), name: s.name.clone(), ..Status::default() };
                if let Some(error) = result.err().filter(|_| turn.wanted) {
                    s.phase = Phase::Failed(format!("{error:#}"));
                    // Đứt giữa chừng mà người dùng đã chọn chặn: giữ nguyên tường tới khi họ bấm bỏ.
                    s.protected = protected && kept.is_some();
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
    let helper = Arc::new(Helper { status: Shared::default(), stop: Arc::default(), answers: Mutex::default(), plans, turn: Mutex::default(), heard: Mutex::new(Instant::now()), leaving: AtomicBool::new(false) });
    let worker = helper.clone();
    std::thread::spawn(move || worker.work(&waiting, &*connect));
    let greeter = helper.clone();
    std::thread::spawn(move || {
        let mut missed = 0;
        loop {
            let mut guest = match door.accept() {
                Ok(guest) => guest,
                // Máy thiếu bộ nhớ một lúc thì chờ rồi thử lại.
                Err(_) if door.is_ours() && missed < 50 => {
                    missed += 1;
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
                Err(_) => break,
            };
            missed = 0;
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
    let mut door = Door::new(sid)?;
    // Giữ được tên rồi mới dọn: đang có bản khác chạy thì đường nối là của nó.
    door.open()?;
    crate::engines::tidy(&door.short_name());
    run(door, Box::new(move |plan, shared, stop, answers, kept| connect(plan, &downloads, shared, stop, answers, kept)))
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
        Request::Connect(Box::new(Plan { id: id.into(), name: id.into(), engine: Engine::WireGuard { text: String::new() }, protect: id.starts_with("chặn"), local: true }))
    }

    fn start(connect: Box<Connect>) -> Arc<Helper> {
        let (plans, waiting) = channel();
        let helper = Arc::new(Helper { status: Shared::default(), stop: Arc::default(), answers: Mutex::default(), plans, turn: Mutex::default(), heard: Mutex::new(Instant::now()), leaving: AtomicBool::new(false) });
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

    /// Nối chậm, như khi đang đợi dịch vụ cũ dừng, rồi chạy tới khi bị bảo dừng.
    fn slow(stop: &AtomicBool) {
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    #[test]
    fn stopping_right_after_switching_is_not_lost() {
        let helper = start(Box::new(|_, shared, stop, _, _| {
            with(shared, |s| (s.phase, s.since) = (Phase::On, 1));
            slow(stop);
            Ok(())
        }));
        helper.obey(plan("a"));
        wait(&helper, |s| s.phase == Phase::On);
        // Lệnh nối "b" còn chờ "a" dừng thì người dùng bấm ngắt.
        helper.obey(plan("b"));
        helper.obey(Request::Disconnect);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(helper.obey(Request::Status).phase, Phase::Off);
        // Nối lại đúng cái đang nối thì không bị báo là đã ngắt.
        helper.obey(plan("a"));
        wait(&helper, |s| s.phase == Phase::On);
        helper.obey(plan("a"));
        for _ in 0..20 {
            assert!(helper.obey(Request::Status).is_busy());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn the_internet_stays_blocked_while_connecting_again() {
        let held = Arc::new(Mutex::new(Vec::new()));
        let seen = held.clone();
        let helper = start(Box::new(move |plan, shared, stop, _, kept| {
            lock(&seen).push(kept.is_some());
            if plan.id == "chặn, nối được" {
                *kept = Some(Guard::fake());
                with(shared, |s| (s.phase, s.since, s.protected) = (Phase::On, 1, true));
                std::thread::sleep(Duration::from_millis(50));
                anyhow::bail!("đứt");
            }
            if plan.id == "chặn, chờ" {
                slow(stop);
                anyhow::bail!("lỗi lúc ngắt");
            }
            anyhow::bail!("không nối được")
        }));
        let failed = |s: &Status| matches!(s.phase, Phase::Failed(_));
        helper.obey(plan("chặn, nối được"));
        assert!(wait(&helper, failed).protected);
        // Nối lại mà hỏng thì vẫn chặn.
        for _ in 0..2 {
            assert!(helper.obey(plan("chặn, hỏng")).protected);
            assert!(wait(&helper, failed).protected);
        }
        assert_eq!(*lock(&held), [false, true, true]);
        // Người dùng bấm ngắt thì bỏ chặn, kể cả khi việc ngắt báo lỗi.
        helper.obey(plan("chặn, chờ"));
        std::thread::sleep(Duration::from_millis(50));
        helper.obey(Request::Disconnect);
        let off = wait(&helper, |s| !s.is_busy());
        assert!(off.phase == Phase::Off && !off.protected);
        // Cấu hình không chọn chặn thì không giữ tường.
        helper.obey(plan("chặn, nối được"));
        wait(&helper, failed);
        helper.obey(plan("hỏng"));
        assert!(!wait(&helper, failed).protected);
        assert_eq!(lock(&held).last(), Some(&false));
    }
}
