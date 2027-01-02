//! Phím gõ và phím tắt, theo thói quen của Notepad++.

use eframe::egui::{self, Event, ImeEvent, Key, Modifiers};
use fc_text::{Case, Command, LineJob};

use super::dialogs::Dialog;
use super::find::Scope;
use super::Notepad;

/// Phím của cả cửa sổ: dùng được cả khi đang gõ trong ô tìm.
fn is_global(key: Key, held: Modifiers) -> bool {
    match key {
        Key::F1 | Key::F3 | Key::F11 | Key::Escape => true,
        Key::S | Key::F | Key::H | Key::G | Key::O | Key::N | Key::W | Key::T | Key::Tab => held.command,
        _ => false,
    }
}

impl Notepad {
    pub fn keys(&mut self, context: &egui::Context, active: bool) {
        let events: Vec<Event> = context.input_mut(|input| {
            let mut taken = Vec::new();
            input.events.retain(|event| {
                let take = match event {
                    Event::Key { key, pressed: true, modifiers, .. } => active || is_global(*key, *modifiers),
                    Event::Text(_) | Event::Ime(_) | Event::Copy | Event::Cut | Event::Paste(_) => active,
                    _ => false,
                };
                if take {
                    taken.push(event.clone());
                }
                !take
            });
            taken
        });
        let side = self.side;
        for event in events {
            match event {
                Event::Text(text) => {
                    // Alt + chữ là phím tắt, Windows vẫn gửi kèm chữ.
                    let alt = context.input(|i| i.modifiers.alt && !i.modifiers.ctrl);
                    if !(cfg!(windows) && alt) {
                        self.type_text(text);
                    }
                }
                Event::Ime(ImeEvent::Commit(text)) => {
                    self.compose(side, String::new());
                    self.type_text(text);
                }
                Event::Ime(ImeEvent::Preedit(text)) => self.compose(side, text),
                Event::Ime(_) => self.compose(side, String::new()),
                Event::Copy | Event::Cut => {
                    let cut = matches!(event, Event::Cut);
                    self.copy(context, cut);
                }
                Event::Paste(text) => self.act(Command::Paste(text)),
                Event::Key { key, modifiers, .. } => self.key(context, key, modifiers),
                _ => {}
            }
        }
    }

    fn compose(&mut self, side: usize, text: String) {
        if let Some(tab) = self.tab() {
            tab.panes[side].composing = text;
        }
    }

    fn type_text(&mut self, text: String) {
        let word = text.chars().all(|c| c.is_alphanumeric() || c == '_');
        self.act(Command::Type(text));
        if word {
            self.suggest(false);
        } else {
            self.suggestion = None;
        }
    }

    /// Không chọn gì thì chép hoặc cắt cả dòng.
    pub fn copy(&mut self, context: &egui::Context, cut: bool) {
        let Some(tab) = self.tab() else { return };
        if tab.document.carets().iter().all(|c| c.is_empty()) {
            let line = tab.document.line_of(tab.document.caret().head);
            context.copy_text(format!("{}\n", tab.document.line(line)));
            if cut {
                self.act(Command::DeleteLines);
            }
            return;
        }
        context.copy_text(tab.document.selected());
        if cut {
            self.act(Command::Type(String::new()));
        }
    }

    fn key(&mut self, context: &egui::Context, key: Key, held: Modifiers) {
        let (ctrl, shift, alt) = (held.command, held.shift, held.alt);
        let side = self.side;
        if let Some(suggestion) = self.suggestion.as_mut().filter(|_| !ctrl && !alt) {
            let count = suggestion.list.len();
            match key {
                Key::ArrowDown => return suggestion.at = (suggestion.at + 1) % count,
                Key::ArrowUp => return suggestion.at = (suggestion.at + count - 1) % count,
                Key::Enter | Key::Tab if !shift => return self.accept(),
                Key::Escape => return self.suggestion = None,
                Key::Backspace => {
                    self.act(Command::Erase { back: true, word: false });
                    return self.suggest(false);
                }
                _ => {}
            }
        }
        let typing = matches!(key, Key::Enter | Key::Tab | Key::Backspace | Key::Delete);
        if key.name().len() > 1 && !typing {
            self.suggestion = None;
        }
        let arrow = match key {
            Key::ArrowUp => Some((-1, 0)),
            Key::ArrowDown => Some((1, 0)),
            Key::ArrowLeft => Some((0, -1)),
            Key::ArrowRight => Some((0, 1)),
            _ => None,
        };
        if let Some((down, across)) = arrow {
            let up_down = down != 0;
            return match (ctrl, shift, alt) {
                (false, true, true) => {
                    if let Some(tab) = self.tab() {
                        tab.panes[side].stretch_block(&mut tab.document, down, across);
                        tab.panes[side].reveal(&tab.document);
                    }
                }
                (true, false, true) if up_down => self.act(Command::AddCaret { down: down > 0 }),
                (true, true, false) | (false, false, true) if up_down => self.act(Command::MoveLines { down: down > 0 }),
                // Ctrl + lên xuống: cuộn mà không dời con trỏ.
                (true, false, false) if up_down => {
                    if let Some(tab) = self.tab() {
                        let top = &mut tab.panes[side].scroller.top;
                        *top = (*top + down as f64).max(0.0);
                    }
                }
                _ if up_down => self.climb(down, shift),
                _ if across < 0 => self.act(Command::Left { word: ctrl, extend: shift }),
                _ => self.act(Command::Right { word: ctrl, extend: shift }),
            };
        }
        match key {
            Key::PageUp | Key::PageDown if ctrl => self.turn(key == Key::PageUp),
            Key::PageUp | Key::PageDown => {
                let page = self.tab().map_or(20, |t| t.panes[side].page());
                if let Some(tab) = self.tab() {
                    let top = &mut tab.panes[side].scroller.top;
                    *top = (*top + if key == Key::PageUp { -page } else { page } as f64).max(0.0);
                }
                self.climb(if key == Key::PageUp { -page } else { page }, shift);
            }
            Key::Home if ctrl => self.act(Command::Top { extend: shift }),
            Key::End if ctrl => self.act(Command::Bottom { extend: shift }),
            Key::Home => self.act(Command::LineStart { extend: shift }),
            Key::End => self.act(Command::LineEnd { extend: shift }),
            Key::Enter if ctrl => self.act(Command::EmptyLine { below: !shift }),
            Key::Enter => self.act(Command::NewLine),
            Key::Tab if ctrl => self.turn(shift),
            Key::Tab if shift => self.act(Command::Untab),
            Key::Tab => self.act(Command::Tab),
            Key::Backspace => self.act(Command::Erase { back: true, word: ctrl }),
            Key::Delete => self.act(Command::Erase { back: false, word: ctrl }),
            Key::Escape => {
                let several = self.tab().is_some_and(|t| t.document.carets().len() > 1);
                if several {
                    self.act(Command::OneCaret);
                } else if self.search.open {
                    self.search.open = false;
                    context.memory_mut(|m| m.request_focus(super::keys_id()));
                } else {
                    self.search.hits = None;
                }
            }
            Key::Space if ctrl => self.suggest(true),
            Key::Z if ctrl && !alt => self.act(if shift { Command::Redo } else { Command::Undo }),
            Key::Y if ctrl => self.act(Command::Redo),
            Key::A if ctrl && shift => self.act(Command::SelectSame),
            Key::A if ctrl => self.act(Command::SelectAll),
            Key::D if ctrl && shift => self.act(Command::SelectNext),
            Key::D if ctrl => self.act(Command::Duplicate),
            Key::L if ctrl && shift => self.act(Command::DeleteLines),
            Key::L if ctrl => self.act(Command::SelectLine),
            Key::J if ctrl => self.act(Command::Lines(LineJob::Join)),
            Key::U if ctrl => self.act(Command::Case(if shift { Case::Upper } else { Case::Lower })),
            Key::Slash if ctrl => self.act(Command::Comment),
            Key::Q if ctrl => self.act(if shift { Command::BlockComment } else { Command::Comment }),
            Key::B if ctrl => self.to_bracket(shift),
            Key::G if ctrl => self.dialog = Some(Dialog::Go(String::new())),
            Key::F2 if ctrl => {
                if let Some(tab) = self.tab() {
                    let line = tab.document.line_of(tab.document.caret().head);
                    tab.document.toggle_mark(line);
                }
            }
            Key::F2 => {
                let next = self.tab().and_then(|t| t.document.next_mark(t.document.line_of(t.document.caret().head), shift));
                if let Some(line) = next {
                    self.go(line);
                }
            }
            Key::F3 if ctrl => {
                // Tìm từ đang đứng hoặc đang chọn.
                let word = self.tab().map(|t| {
                    let range = if t.document.caret().is_empty() { t.document.word_at(t.document.caret().head) } else { t.document.caret().range() };
                    t.document.slice(range).into_owned()
                });
                if let Some(word) = word.filter(|w| !w.trim().is_empty()) {
                    self.search.query = word;
                    self.search.refresh();
                    self.seek(shift);
                }
            }
            Key::F3 => self.seek(shift),
            Key::F if ctrl => self.start_search(if shift { Scope::Folder } else { Scope::Here }),
            Key::H if ctrl => self.start_search(Scope::Here),
            Key::S if ctrl && shift => self.save_all(),
            Key::S if ctrl && alt => _ = self.save_as(self.shown[side]),
            Key::S if ctrl => _ = self.save(self.shown[side]),
            Key::O if ctrl => self.choose(context),
            Key::N if ctrl => self.blank(),
            Key::W if ctrl => {
                let id = self.tab().map(|t| t.id);
                self.close(id.into_iter().collect());
            }
            Key::T if ctrl && shift => {
                if let Some(path) = self.closed.pop() {
                    self.open(context, path, None);
                }
            }
            Key::R if ctrl && shift => self.record(),
            Key::P if ctrl && shift => self.play_last(),
            Key::Plus | Key::Equals if ctrl => self.look.size = (self.look.size + 1.0).min(48.0),
            Key::Minus if ctrl => self.look.size = (self.look.size - 1.0).max(8.0),
            Key::Num0 if ctrl => self.look.size = super::Look::default().size,
            Key::Num0 if alt => self.fold_all(!shift),
            Key::Z if alt => self.look.wrap = !self.look.wrap,
            Key::F1 => self.dialog = Some(Dialog::Keys),
            Key::F11 => {
                self.full = !self.full;
                context.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.full));
            }
            _ => {}
        }
    }

    /// Sang tab bên cạnh.
    fn turn(&mut self, back: bool) {
        let count = self.tabs.len();
        let here = self.shown[self.side];
        self.show(if back { here + count - 1 } else { here + 1 } % count);
    }

    /// Tới dấu ngoặc khớp; `select`: chọn luôn phần ở giữa.
    pub fn to_bracket(&mut self, select: bool) {
        if let Some(tab) = self.tab() {
            if let Some((at, Some(other))) = tab.document.matching_bracket(tab.document.caret().head) {
                let caret = if select { fc_text::Caret { anchor: at.min(other) + 1, head: at.max(other), column: None } } else { fc_text::Caret::at(other) };
                tab.document.set_carets(vec![caret]);
            }
        }
        self.reveal();
    }

    pub fn fold_all(&mut self, close: bool) {
        let side = self.side;
        if let Some(tab) = self.tab() {
            tab.panes[side].rows.fold_all(&tab.document, close);
            if close {
                // Con trỏ nằm trong đoạn vừa gấp thì đứng ở dòng còn thấy được.
                let (row, _) = tab.panes[side].rows.place(&tab.document, tab.document.caret().head);
                let place = tab.panes[side].rows.row(&tab.document, row).chars.start;
                tab.document.set_carets(vec![fc_text::Caret::at(place)]);
            }
        }
    }

    pub fn record(&mut self) {
        match self.recording.take() {
            None => self.recording = Some(Vec::new()),
            Some(steps) if steps.is_empty() => {}
            Some(steps) => {
                let name = fc_capture::tr("Last macro", "Macro vừa ghi").to_owned();
                self.session.macros.retain(|m| m.name != name);
                self.session.macros.insert(0, super::Macro { name, steps });
            }
        }
    }

    pub fn play_last(&mut self) {
        if self.recording.is_some() {
            self.record();
        }
        match self.session.macros.first().cloned() {
            Some(last) => self.play(&last.steps, 1),
            None => self.say(fc_capture::tr("No macro yet. Press Ctrl+Shift+R to record one.", "Chưa có macro. Nhấn Ctrl+Shift+R để ghi."), false),
        }
    }
}
