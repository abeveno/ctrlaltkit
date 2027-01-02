//! Việc chạy ở nền (chép, chuyển, xoá, giải nén, đồng bộ), nhiều việc cùng lúc được.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Instant;

use eframe::egui;
use fc_files::transfer::Ask;
use fc_files::{Choice, Clash, Progress, Report};

pub struct Question {
    pub clash: Clash,
    answer: Sender<(Choice, bool)>,
}

impl Question {
    pub fn answer(&self, choice: Choice, always: bool) {
        let _ = self.answer.send((choice, always));
    }
}

pub struct Job {
    pub title: String,
    pub progress: Arc<Progress>,
    pub question: Option<Question>,
    pub started: Instant,
    questions: Receiver<Question>,
    thread: Option<JoinHandle<Report>>,
}

impl Job {
    pub fn start(context: &egui::Context, title: String, work: impl FnOnce(&Progress, Ask) -> Report + Send + 'static) -> Job {
        let progress = Arc::new(Progress::default());
        let (sender, questions) = channel();
        let thread = {
            let (progress, context) = (Arc::clone(&progress), context.clone());
            std::thread::spawn(move || {
                let _com = fc_engine::platform::ComGuard::multithreaded();
                let ask = |clash: &Clash| {
                    let (answer, answers) = channel();
                    let sent = sender.send(Question { clash: clash.clone(), answer });
                    context.request_repaint();
                    // Cửa sổ đã đóng thì không ai trả lời: dừng lại là an toàn nhất.
                    sent.ok().and_then(|()| answers.recv().ok()).unwrap_or((Choice::Cancel, false))
                };
                let report = work(&progress, &ask);
                context.request_repaint();
                report
            })
        };
        Job { title, progress, question: None, started: Instant::now(), questions, thread: Some(thread) }
    }

    /// Kết quả, đúng một lần, khi việc đã xong.
    pub fn poll(&mut self) -> Option<Report> {
        if self.question.is_none() {
            self.question = self.questions.try_recv().ok();
        }
        if !self.thread.as_ref().is_some_and(|t| t.is_finished()) {
            return None;
        }
        let report = self.thread.take()?.join();
        Some(report.unwrap_or_else(|_| Report { errors: vec!["panic".into()], ..Report::default() }))
    }

    /// Huỷ và chờ dọn file dở.
    pub fn stop(&mut self) {
        self.progress.cancel();
        self.question = None;
        // Câu hỏi đang treo được trả lời bằng việc đóng đầu nhận.
        self.questions = channel().1;
        if let Some(thread) = self.thread.take() {
            // Máy chủ không trả lời thì không bắt cửa sổ chờ mãi.
            let since = Instant::now();
            while !thread.is_finished() && since.elapsed().as_secs() < 8 {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}
