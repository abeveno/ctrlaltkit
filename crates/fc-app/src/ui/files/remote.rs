//! Việc của khung đang xem máy chủ.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use eframe::egui::{self, Key, Modifiers, RichText};
use fc_capture::{output, tr};
use fc_files::{Item, Progress, Report};
use fc_model::paths::extension_of;
use fc_remote::{Protocol, files, transfer};

use super::{Command, Manager, Place, Source, edit_text, is_video};
use crate::launch::launch;
use crate::ui::tools::{finished, work};
use crate::ui::viewer::view::inside_folder;
use crate::ui::{FAILURE, primary_button};

pub enum Dialog {
    NewFolder { server: String, folder: String, text: String },
    Rename { server: String, path: PathBuf, text: String },
    Delete { server: String, items: Vec<Item> },
    Permissions { server: String, items: Vec<Item>, mode: u32, text: String },
    SendBack(Edited),
}

/// Kết quả của một việc ngắn.
pub enum Small {
    Done { select: Option<PathBuf> },
    Mode { server: String, items: Vec<Item>, mode: u32 },
}

/// File đã tải về để sửa; lưu lại thì hỏi có gửi trả không.
#[derive(Clone)]
pub struct Edited {
    server: String,
    path: String,
    local: PathBuf,
    seen: SystemTime,
}

fn changed_at(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

fn failed(error: &anyhow::Error) -> Report {
    Report { errors: vec![format!("{error:#}")], ..Report::default() }
}

fn edit(path: &Path) -> Result<()> {
    if ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"].contains(&extension_of(path).as_str()) {
        launch([Path::new("--edit"), path])
    } else if is_video(path) {
        launch([Path::new("--edit-video"), path])
    } else {
        edit_text(path)
    }
}

impl Manager {
    /// Làm lệnh này cho khung đang xem máy chủ; `false` nếu lệnh không có gì riêng ở đó.
    pub(super) fn run_remote(&mut self, context: &egui::Context, command: &Command) -> bool {
        let Place::Remote { server, path } = self.panes[self.active].here().place.clone() else { return false };
        let chosen = self.panes[self.active].here().chosen();
        match command {
            Command::Open => match self.panes[self.active].here().current().cloned() {
                None => return false,
                Some(item) if item.folder => self.pane().tab().go(context, Place::Remote { server, path: files::remote(&item.path) }, None),
                Some(item) => self.fetch(context, server, vec![item], false),
            },
            Command::View => self.fetch(context, server, chosen, false),
            Command::Edit => self.fetch(context, server, chosen, true),
            Command::NewFolder => self.dialog = Some(super::Dialog::Remote(Dialog::NewFolder { server, folder: path, text: String::new() })),
            Command::Rename if chosen.len() == 1 => {
                let item = &chosen[0];
                self.dialog = Some(super::Dialog::Remote(Dialog::Rename { server, path: item.path.clone(), text: item.name.clone() }));
            }
            Command::Delete | Command::DeleteForever => {
                if !chosen.is_empty() {
                    self.dialog = Some(super::Dialog::Remote(Dialog::Delete { server, items: chosen }));
                }
            }
            Command::Permissions => {
                let Some(first) = chosen.first().map(|i| files::remote(&i.path)) else { return true };
                self.small(context, server.clone(), move |files| {
                    let mode = files.mode(&first).ok_or_else(|| anyhow::anyhow!("{}", tr("This server does not tell the permissions.", "Máy chủ này không cho biết quyền.")))?;
                    Ok(Small::Mode { server, items: chosen, mode: mode & 0o777 })
                });
            }
            Command::Paste => {
                let files = output::clipboard_files();
                if !files.is_empty() {
                    let target = format!("{}/", path.trim_end_matches('/'));
                    self.cut.clear();
                    self.start_transfer(context, Source::Files(files), false, &target, 2, Some(server));
                }
            }
            Command::Go(to) if to.to_string_lossy().starts_with('/') => self.pane().tab().go(context, Place::Remote { server, path: files::remote(to) }, None),
            Command::Terminal => match self.accounts.known(&server) {
                Some(known) if known.protocol == Protocol::Ssh => self.report(launch(["--ssh".to_owned(), self.accounts.link(&server)])),
                _ => self.tell(tr("Only SSH servers have a terminal.", "Chỉ máy chủ SSH mới có cửa sổ dòng lệnh."), true),
            },
            Command::Rename | Command::RenameMany | Command::Search | Command::Synchronize | Command::Pack | Command::Unpack | Command::ToClipboard | Command::CutToClipboard | Command::Explorer => {
                self.tell(tr("This works with files on this computer. Copy them here first (F5).", "Việc này làm với file trên máy này. Hãy chép về trước (F5)."), true);
            }
            #[cfg(windows)]
            Command::Properties => return self.run_remote(context, &Command::Permissions),
            _ => return false,
        }
        true
    }

    /// Nối tới máy chủ ở khung đang dùng.
    pub(super) fn connect(&mut self, context: &egui::Context, server: String) {
        self.pane().tab().go(context, Place::Remote { server, path: String::new() }, None);
    }

    pub(super) fn disconnect(&mut self, context: &egui::Context) {
        let Some(server) = self.pane().server().map(str::to_owned) else { return };
        for pane in &mut self.panes {
            for tab in pane.tabs.iter_mut().filter(|t| matches!(&t.place, Place::Remote { server: s, .. } if *s == server)) {
                tab.leave(context, super::home());
            }
        }
        fc_remote::forget(&server);
    }

    /// Một việc ngắn trên máy chủ, mỗi lúc một việc.
    fn small(&mut self, context: &egui::Context, server: String, run: impl FnOnce(&mut dyn fc_remote::Files) -> Result<Small> + Send + 'static) {
        if self.small.is_some() {
            self.tell(tr("The server is still busy with the last request.", "Máy chủ còn đang làm việc trước."), true);
            return;
        }
        let accounts = self.accounts.clone();
        self.small = Some(work(context, move || {
            let mut lease = accounts.lease(&server)?;
            let result = run(&mut *lease);
            lease.doubt = result.is_err();
            result
        }));
    }

    /// Tải về thư mục tạm rồi mở để xem hay sửa.
    fn fetch(&mut self, context: &egui::Context, server: String, items: Vec<Item>, editing: bool) {
        let items: Vec<Item> = items.into_iter().filter(|i| !i.folder).take(8).collect();
        let Some(first) = items.first() else { return };
        let title = format!("{} {}", tr("Fetching", "Đang lấy"), first.name);
        let (accounts, edits) = (self.accounts.clone(), self.edits.clone());
        self.start(context, title, move |progress: &Progress, _| {
            let mut report = Report::default();
            progress.total.store(items.iter().filter_map(|i| i.size).sum(), Ordering::Relaxed);
            let mut lease = match accounts.lease(&server) {
                Ok(lease) => lease,
                Err(error) => return failed(&error),
            };
            for item in &items {
                let folder = inside_folder();
                let target = folder.join(files::local_name(&item.name));
                let result = std::fs::create_dir_all(&folder).map_err(Into::into).and_then(|()| transfer::fetch(&mut *lease, item, &target, progress));
                let result = result.and_then(|()| {
                    if !editing {
                        return launch([Path::new("--view"), &target]);
                    }
                    if let Some(seen) = changed_at(&target) {
                        let edited = Edited { server: server.clone(), path: files::remote(&item.path), local: target.clone(), seen };
                        edits.lock().unwrap_or_else(|e| e.into_inner()).push(edited);
                    }
                    edit(&target)
                });
                match result {
                    Ok(()) => report.done += 1,
                    Err(_) if progress.is_canceled() => break,
                    Err(error) => report.errors.push(format!("{}: {error:#}", item.name)),
                }
            }
            report.canceled = progress.is_canceled();
            if report.canceled {
                lease.close();
            } else {
                lease.doubt = !report.errors.is_empty();
            }
            report
        });
    }

    pub(super) fn poll_remote(&mut self, context: &egui::Context) {
        match finished(&mut self.small) {
            Some(Ok(Small::Done { select })) => {
                self.refresh(context);
                if let Some(path) = select {
                    self.pane().tab().select(&path);
                }
            }
            Some(Ok(Small::Mode { server, items, mode })) => self.dialog = Some(super::Dialog::Remote(Dialog::Permissions { server, items, mode, text: format!("{mode:03o}") })),
            Some(Err(error)) => self.report(Err(error)),
            None => {}
        }
        if self.dialog.is_some() {
            return;
        }
        let mut edits = self.edits.lock().unwrap_or_else(|e| e.into_inner());
        // Đợi trình sửa ghi xong hẳn rồi mới hỏi.
        let settled = |time: SystemTime| time.elapsed().is_ok_and(|e| e > Duration::from_millis(1200));
        let ready = edits.iter_mut().find_map(|e| {
            let now = changed_at(&e.local).filter(|t| *t != e.seen && settled(*t))?;
            e.seen = now;
            Some(e.clone())
        });
        drop(edits);
        if let Some(edited) = ready {
            self.dialog = Some(super::Dialog::Remote(Dialog::SendBack(edited)));
        }
    }

    /// Chép hay chuyển mà ít nhất một đầu là máy chủ.
    pub(super) fn start_remote(&mut self, context: &egui::Context, source: Source, moving: bool, target: &str, count: usize, to: Option<String>) {
        let verb = if moving { tr("Moving to", "Đang chuyển tới") } else { tr("Copying to", "Đang chép tới") };
        let accounts = self.accounts.clone();
        let Some(to) = to else {
            let Source::Remote { server, items } = source else { return };
            let Some((folder, name)) = self.local_target(target, count) else { return };
            self.pane().tab().clear_marks();
            self.start(context, format!("{verb} {}", folder.display()), move |progress, ask| match accounts.lease(&server) {
                Ok(lease) => transfer::download(lease, &items, &folder, name.as_deref(), moving, progress, ask),
                Err(error) => failed(&error),
            });
            return;
        };
        if !target.starts_with('/') {
            self.tell(tr("Type a folder on the server, starting with /.", "Hãy gõ thư mục trên máy chủ, bắt đầu bằng /."), true);
            return;
        }
        let (folder, name) = match target.trim_end_matches('/') {
            "" => ("/".to_owned(), None),
            whole if target.ends_with('/') || count > 1 => (whole.to_owned(), None),
            whole => {
                let (folder, name) = files::split(whole);
                (folder.to_owned(), Some(name.to_owned()))
            }
        };
        let title = format!("{verb} {}:{folder}", accounts.title(&to));
        match source {
            Source::Files(paths) => {
                self.pane().tab().clear_marks();
                if moving {
                    self.release();
                }
                self.start(context, title, move |progress, ask| match accounts.lease(&to) {
                    Ok(lease) => transfer::upload(lease, &paths, &folder, name.as_deref(), moving, progress, ask),
                    Err(error) => failed(&error),
                });
            }
            Source::Remote { server, items } => {
                self.pane().tab().clear_marks();
                self.start(context, title, move |progress, ask| {
                    let leases = accounts.lease(&server).and_then(|from| Ok((from, accounts.lease(&to)?)));
                    match leases {
                        Ok((from, into)) => transfer::between(from, into, &items, &folder, name.as_deref(), moving, server == to, progress, ask),
                        Err(error) => failed(&error),
                    }
                });
            }
            Source::Archive { .. } => self.tell(tr("Copy these files to this computer first, then to the server.", "Hãy chép những file này ra máy này trước, rồi mới lên máy chủ."), true),
        }
    }

    /// Vẽ hộp thoại; trả lại nó nếu còn phải hiện tiếp.
    pub(super) fn remote_dialog(&mut self, context: &egui::Context, mut dialog: Dialog) -> Option<Dialog> {
        let (mut accept, mut cancel) = (false, context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)));
        let enter = context.input(|i| i.key_pressed(Key::Enter));
        egui::Modal::new(egui::Id::new("remote-dialog")).show(context, |ui| {
            ui.set_width(520.0);
            let (title, button) = match &dialog {
                Dialog::NewFolder { .. } => (tr("New folder", "Thư mục mới"), tr("Create", "Tạo")),
                Dialog::Rename { .. } => (tr("Rename", "Đổi tên"), tr("Rename", "Đổi tên")),
                Dialog::Delete { .. } => (tr("Delete from the server", "Xoá trên máy chủ"), tr("Delete for good", "Xoá hẳn")),
                Dialog::Permissions { .. } => (tr("Permissions", "Quyền truy cập"), tr("Change", "Đổi")),
                Dialog::SendBack(_) => (tr("Send the changed file back?", "Gửi trả file vừa sửa?"), tr("Send", "Gửi")),
            };
            ui.heading(title);
            ui.add_space(6.0);
            match &mut dialog {
                Dialog::NewFolder { text, .. } | Dialog::Rename { text, .. } => {
                    let edit = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
                    if !edit.has_focus() && !edit.lost_focus() {
                        edit.request_focus();
                    }
                }
                Dialog::Delete { items, .. } => {
                    ui.colored_label(FAILURE, tr("Servers have no Recycle Bin. These cannot be brought back:", "Máy chủ không có Thùng rác. Những mục này không lấy lại được:"));
                    for item in items.iter().take(8) {
                        ui.add(egui::Label::new(RichText::new(files::remote(&item.path)).weak()).truncate());
                    }
                    if items.len() > 8 {
                        ui.weak(format!("... (+{})", items.len() - 8));
                    }
                }
                Dialog::Permissions { items, mode, text, .. } => {
                    for item in items.iter().take(4) {
                        ui.add(egui::Label::new(RichText::new(files::remote(&item.path)).weak()).truncate());
                    }
                    permissions(ui, mode, text);
                }
                Dialog::SendBack(edited) => {
                    ui.label(RichText::new(&edited.path).strong());
                    ui.add(egui::Label::new(tr("You saved your copy of this file. Sending it replaces the one on the server.", "Bạn vừa lưu bản sao của file này. Gửi đi sẽ thay bản trên máy chủ.")).wrap());
                }
            }
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Xoá thì phải bấm chuột, không nhận phím Enter.
                let careful = matches!(dialog, Dialog::Delete { .. });
                accept = ui.add(primary_button(button)).clicked() || enter && !careful;
                cancel |= ui.button(tr("Cancel", "Huỷ")).clicked();
            });
        });
        if !accept {
            return (!cancel).then_some(dialog);
        }
        match dialog {
            Dialog::NewFolder { server, folder, text } => self.small(context, server, move |files| {
                let path = transfer::create_folder(files, &folder, &text)?;
                Ok(Small::Done { select: Some(path.into()) })
            }),
            Dialog::Rename { server, path, text } => self.small(context, server, move |files| {
                let path = transfer::rename(files, &files::remote(&path), &text)?;
                Ok(Small::Done { select: Some(path.into()) })
            }),
            Dialog::Permissions { server, items, mode, .. } => self.small(context, server, move |files| {
                for item in &items {
                    files.set_mode(&files::remote(&item.path), mode)?;
                }
                Ok(Small::Done { select: None })
            }),
            Dialog::Delete { server, items } => {
                let accounts = self.accounts.clone();
                self.start(context, tr("Deleting", "Đang xoá").to_owned(), move |progress, _| match accounts.lease(&server) {
                    Ok(lease) => transfer::delete(lease, &items, progress),
                    Err(error) => failed(&error),
                });
            }
            Dialog::SendBack(edited) => {
                let accounts = self.accounts.clone();
                let title = format!("{} {}", tr("Sending", "Đang gửi"), edited.path);
                self.start(context, title, move |progress, _| {
                    let result = (|| -> Result<()> {
                        let metadata = edited.local.metadata()?;
                        progress.total.store(metadata.len(), Ordering::Relaxed);
                        let mut lease = accounts.lease(&edited.server)?;
                        let result = transfer::send(&mut *lease, &edited.local, &edited.path, metadata.len(), metadata.modified().ok(), true, progress);
                        lease.doubt = result.is_err();
                        result
                    })();
                    result.map_or_else(|error| failed(&error), |()| Report { done: 1, ..Report::default() })
                });
            }
        }
        None
    }
}

fn permissions(ui: &mut egui::Ui, mode: &mut u32, text: &mut String) {
    let people = [(tr("Owner", "Chủ sở hữu"), 6), (tr("Group", "Nhóm"), 3), (tr("Everyone else", "Người khác"), 0)];
    let rights = [(tr("read", "đọc"), 4), (tr("write", "ghi"), 2), (tr("run or enter", "chạy hoặc vào"), 1)];
    egui::Grid::new("mode").num_columns(4).spacing([18.0, 6.0]).show(ui, |ui| {
        for (who, shift) in people {
            ui.label(who);
            for (what, bit) in rights {
                let mut on = *mode >> shift & bit != 0;
                if ui.checkbox(&mut on, what).changed() {
                    *mode ^= bit << shift;
                    *text = format!("{mode:03o}");
                }
            }
            ui.end_row();
        }
    });
    ui.horizontal(|ui| {
        ui.label("chmod");
        if ui.add(egui::TextEdit::singleline(text).desired_width(60.0).char_limit(3)).changed() {
            if let Ok(value) = u32::from_str_radix(text, 8) {
                *mode = value & 0o777;
            }
        }
    });
}
