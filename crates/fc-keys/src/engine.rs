//! Quyết định mỗi phím bấm xuống, nhả ra thành gì. Không gọi Windows, nên thử được bằng test.
//!
//! Hai bước: phím thật thành phím mới (`keys`), rồi phím mới cùng các phím bổ trợ đang giữ được so với phím tắt
//! (`shortcuts`). `held` là phím bổ trợ người dùng đang giữ, `system` là phím bổ trợ mà Windows đang thấy; hai danh sách
//! chỉ khác nhau khi một phím tắt đang chạy, và `sync` đưa chúng về khớp nhau.

use crate::config::{Combo, Config, Remap, Shortcut, Target};
use crate::keys;

/// Phím không có thật. Bấm nó xen giữa để nhả Win không mở menu Start, nhả Alt không mở thanh menu.
pub const DUMMY: u32 = 0xff;
const TAB: u32 = 0x09;
const RIGHT_ALT: u32 = 0xa5;

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Key { key: u32, down: bool },
    Text(String),
    Open { path: String, arguments: String },
    App(String),
    /// Bảng chọn chữ của bộ gõ vừa đổi, hoặc đóng lại.
    Panel(Option<fc_typing::convert::Panel>),
    /// Bộ gõ vừa được bật, tắt bằng phím, trong chương trình này.
    Turned { on: bool, app: String },
    /// Những lựa chọn bộ gõ đã nhớ, để lưu.
    Learned(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub key: u32,
    pub down: bool,
    /// Ctrl trái do bàn phím có AltGr tự bấm kèm theo Alt phải.
    pub fake_ctrl: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct Answer {
    /// Không cho phím gốc đi tiếp.
    pub swallow: bool,
    /// Gửi đi trước khi phím gốc đi tiếp.
    pub acts: Vec<Act>,
}

/// Một phím thật đang giữ đã gửi gì, để lúc nhả thì nhả đúng thứ đó dù thiết lập vừa đổi.
#[derive(Clone, Debug, PartialEq)]
enum Sent {
    Key(u32),
    /// Phím bổ trợ đã bấm thêm, và phím chính.
    Combo(Vec<u32>, u32),
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
struct Active {
    trigger: u32,
    /// Phím chính còn đang giữ.
    down: bool,
    /// Phím gửi đi; không có là việc chỉ làm một lần.
    key: Option<u32>,
    from: Combo,
}

#[derive(Default)]
pub struct Engine {
    keys: Vec<Remap>,
    shortcuts: Vec<Shortcut>,
    pressed: Vec<(u32, Sent)>,
    held: Vec<u32>,
    system: Vec<u32>,
    active: Option<Active>,
    /// Phím thường đã gửi cho Windows lúc bấm: nó lặp lại thì vẫn là nó, dù Ctrl vừa được giữ thêm.
    typed: Vec<u32>,
    alt_gr: bool,
    /// Ctrl đi kèm AltGr đã bị chặn lúc bấm.
    alt_gr_hidden: bool,
    /// Đã nhả khi màn hình khoá hay hộp quyền quản trị hiện ra; nhả lại lần nữa khi quay về.
    released: Vec<u32>,
}

fn mask(held: &[u32]) -> u32 {
    held.iter().fold(0, |bits, key| bits | keys::modifier(*key))
}

/// Win hoặc Alt bấm rồi nhả một mình thì mở menu.
fn opens_menu(list: &[u32]) -> bool {
    mask(list) & (1 | 8) != 0
}

fn tap(acts: &mut Vec<Act>, key: u32) {
    acts.extend([true, false].map(|down| Act::Key { key, down }));
}

impl Engine {
    pub fn set(&mut self, config: &Config) {
        let on = config.enabled;
        self.keys = config.keys.iter().filter(|k| on && k.enabled).cloned().collect();
        self.shortcuts = config.shortcuts.iter().filter(|s| on && s.enabled).cloned().collect();
    }

    /// Phím bổ trợ người dùng đang giữ.
    pub fn modifiers(&self) -> u32 {
        mask(&self.held) | if self.alt_gr { 1 | 2 } else { 0 }
    }

    /// Có phím tắt nào chỉ dùng trong một chương trình không; không thì khỏi hỏi chương trình nào đang ở trước.
    fn find(&self, from: Combo, app: &dyn Fn() -> String) -> Option<&Shortcut> {
        let fits = || self.shortcuts.iter().filter(|s| s.from == from);
        if fits().any(|s| !s.app.is_empty()) {
            let app = app().to_lowercase();
            if let Some(found) = fits().find(|s| !s.app.is_empty() && s.app.trim().to_lowercase() == app) {
                return Some(found);
            }
        }
        fits().find(|s| s.app.is_empty())
    }

    /// Làm cho phím bổ trợ mà Windows thấy khớp với `wanted`.
    fn sync(&mut self, wanted: &[u32], acts: &mut Vec<Act>) {
        let release: Vec<u32> = self.system.iter().rev().copied().filter(|k| !wanted.contains(k)).collect();
        let press: Vec<u32> = wanted.iter().copied().filter(|k| !self.system.contains(k)).collect();
        if opens_menu(&release) {
            tap(acts, DUMMY);
        }
        acts.extend(release.iter().map(|key| Act::Key { key: *key, down: false }));
        acts.extend(press.iter().map(|key| Act::Key { key: *key, down: true }));
        self.system = wanted.to_vec();
    }

    /// Kết thúc phím tắt đang chạy, trả lại đúng những phím người dùng còn giữ.
    fn finish(&mut self, acts: &mut Vec<Act>) {
        let Some(active) = self.active.take() else { return };
        if let Some(key) = active.key.filter(|_| active.down) {
            acts.push(Act::Key { key, down: false });
        }
        let held = self.held.clone();
        let restored: Vec<u32> = held.iter().copied().filter(|k| !self.system.contains(k)).collect();
        self.sync(&held, acts);
        if opens_menu(&restored) {
            tap(acts, DUMMY);
        }
    }

    /// Phím bổ trợ cần cho một tổ hợp, dùng lại bên trái hay phải đang giữ.
    fn concrete(&self, modifiers: u32) -> Vec<u32> {
        let side = |bit: u32| {
            let sides = keys::sides(bit);
            sides.into_iter().find(|k| self.system.contains(k)).or(sides.into_iter().find(|k| self.held.contains(k))).unwrap_or(sides[0])
        };
        keys::MODIFIERS.iter().filter(|(bit, _)| modifiers & bit != 0).map(|(bit, _)| side(*bit)).collect()
    }

    pub fn handle(&mut self, event: Event, app: &dyn Fn() -> String) -> Answer {
        let Event { key, down, fake_ctrl } = event;
        self.released.clear();
        if fake_ctrl {
            if down && !self.alt_gr {
                // Alt phải đã thành phím khác thì Ctrl đi kèm cũng không được lọt ra.
                self.alt_gr_hidden = self.keys.iter().any(|k| k.from == RIGHT_ALT);
            }
            self.alt_gr = down;
            return Answer { swallow: self.alt_gr_hidden, ..Answer::default() };
        }
        let mut acts = Vec::new();
        let swallow = match self.pressed.iter().position(|(k, _)| *k == key) {
            Some(index) => {
                let sent = if down { self.pressed[index].1.clone() } else { self.pressed.remove(index).1 };
                match sent {
                    Sent::Key(new) => self.logical(new, down, false, app, &mut acts),
                    Sent::Combo(added, main) => {
                        acts.push(Act::Key { key: main, down });
                        if !down {
                            let wanted: Vec<u32> = self.system.iter().copied().filter(|k| !added.contains(k) || self.held.contains(k)).collect();
                            self.sync(&wanted, &mut acts);
                        }
                        true
                    }
                    Sent::Nothing => true,
                }
            }
            None => match self.keys.iter().find(|k| down && k.from == key).map(|k| k.to.clone()) {
                None => self.logical(key, down, true, app, &mut acts),
                Some(to) => self.press(key, to, app, &mut acts),
            },
        };
        Answer { swallow, acts }
    }

    /// Phím có trong danh sách đổi vừa được bấm xuống.
    fn press(&mut self, key: u32, to: Target, app: &dyn Fn() -> String, acts: &mut Vec<Act>) -> bool {
        let sent = match to {
            Target::Keys(combo) if combo.modifiers == 0 => {
                // Windows đã kịp thấy Alt, Ctrl, Shift gốc; nhả nó ra để phím mới không dính theo.
                if keys::modifier(key) & 7 != 0 && !keys::is_modifier(combo.key) {
                    acts.push(Act::Key { key, down: false });
                }
                self.pressed.push((key, Sent::Key(combo.key)));
                return self.logical(combo.key, true, false, app, acts);
            }
            Target::Keys(combo) => {
                self.finish(acts);
                let added: Vec<u32> = self.concrete(combo.modifiers).into_iter().filter(|k| !self.system.contains(k)).collect();
                let wanted: Vec<u32> = self.system.iter().chain(&added).copied().collect();
                self.sync(&wanted, acts);
                acts.push(Act::Key { key: combo.key, down: true });
                Sent::Combo(added, combo.key)
            }
            other => {
                self.once(other, acts);
                Sent::Nothing
            }
        };
        self.pressed.push((key, sent));
        true
    }

    /// Việc chỉ làm một lần cho mỗi lần bấm.
    fn once(&mut self, to: Target, acts: &mut Vec<Act>) {
        match to {
            Target::Text(text) => {
                // Ctrl còn giữ thì chữ gõ ra lại thành phím tắt.
                self.sync(&[], acts);
                acts.push(Act::Text(text));
            }
            Target::Open { path, arguments } => acts.push(Act::Open { path, arguments }),
            Target::App(action) => acts.push(Act::App(action)),
            Target::Nothing | Target::Keys(_) => {}
        }
    }

    /// Xử lý phím sau bước đổi phím. `native`: phím gốc còn nguyên nên cứ để nó đi tiếp. Trả về `true` nếu phải chặn phím gốc.
    fn logical(&mut self, key: u32, down: bool, native: bool, app: &dyn Fn() -> String, acts: &mut Vec<Act>) -> bool {
        if keys::is_modifier(key) { self.modifier(key, down, native, acts) } else { self.ordinary(key, down, native, app, acts) }
    }

    fn modifier(&mut self, key: u32, down: bool, native: bool, acts: &mut Vec<Act>) -> bool {
        if down {
            if self.held.contains(&key) {
                return !native || !self.system.contains(&key);
            }
            self.finish(acts);
            self.held.push(key);
            if self.system.contains(&key) {
                return true;
            }
            self.system.push(key);
        } else {
            self.held.retain(|k| *k != key);
            if let Some(active) = &mut self.active {
                if active.key.is_none() && self.system.is_empty() {
                    // Chữ có thể còn đang được gõ: chưa bấm lại phím bổ trợ nào.
                    if self.held.is_empty() {
                        self.active = None;
                    }
                } else {
                    self.finish(acts);
                }
                return true;
            }
            if !self.system.contains(&key) {
                // Bị chặn từ lúc bấm, hoặc đã giữ từ trước khi chương trình chạy.
                return !native;
            }
            self.system.retain(|k| *k != key);
        }
        if !native {
            acts.push(Act::Key { key, down });
        }
        !native
    }

    fn ordinary(&mut self, key: u32, down: bool, native: bool, app: &dyn Fn() -> String, acts: &mut Vec<Act>) -> bool {
        if let Some(active) = self.active.as_mut().filter(|a| a.trigger == key && a.down) {
            let send = active.key;
            active.down = down;
            acts.extend(send.map(|key| Act::Key { key, down }));
            // Alt+Tab, Ctrl+Tab cần phím bổ trợ giữ nguyên để chọn tiếp; còn lại thì trả phím ngay.
            if !down && send.is_some_and(|k| k != TAB) {
                self.finish(acts);
            }
            return true;
        }
        if down {
            let from = Combo { modifiers: mask(&self.held), key };
            if let Some(active) = self.active.as_mut().filter(|a| a.key.is_some() && a.from == from) {
                active.down = true;
                acts.extend(active.key.map(|key| Act::Key { key, down }));
                return true;
            }
            let found = if self.alt_gr || self.typed.contains(&key) { None } else { self.find(from, app).map(|s| s.to.clone()) };
            self.finish(acts);
            if let Some(to) = found {
                let mut active = Active { trigger: key, down: true, key: None, from };
                if let Target::Keys(combo) = to {
                    let wanted = self.concrete(combo.modifiers);
                    self.sync(&wanted, acts);
                    acts.push(Act::Key { key: combo.key, down: true });
                    active.key = Some(combo.key);
                } else {
                    if opens_menu(&self.held) {
                        tap(acts, DUMMY);
                    }
                    self.once(to, acts);
                }
                self.active = Some(active);
                return true;
            }
        }
        self.typed.retain(|k| *k != key);
        if down {
            self.typed.push(key);
        }
        if !native {
            acts.push(Act::Key { key, down });
        }
        !native
    }

    /// Bỏ những phím bổ trợ đã nhả mà chương trình không hay biết, ví dụ khi một cửa sổ quyền quản trị đang ở trước.
    /// Chỉ xét phím đi thẳng tới Windows, vì chỉ với chúng trạng thái của Windows mới là trạng thái bàn phím.
    pub fn forget_released(&mut self, is_down: &dyn Fn(u32) -> bool) {
        if self.active.is_some() {
            return;
        }
        let gone: Vec<u32> = self.held.iter().copied().filter(|k| !self.pressed.iter().any(|(_, sent)| *sent == Sent::Key(*k)) && !is_down(*k)).collect();
        self.held.retain(|k| !gone.contains(k));
        self.system.retain(|k| !gone.contains(k));
    }

    /// Quên mọi phím đang giữ và nhả những gì Windows còn thấy. Gọi khi màn hình khoá hay hộp quyền quản trị hiện ra,
    /// vì lúc đó phím được nhả mà chương trình không hay biết.
    pub fn reset(&mut self) -> Vec<Act> {
        let mut keys = std::mem::take(&mut self.released);
        keys.extend(self.system.drain(..));
        for (_, sent) in self.pressed.drain(..) {
            if let Sent::Key(key) | Sent::Combo(_, key) = sent {
                keys.push(key);
            }
        }
        keys.extend(self.active.take().and_then(|a| a.key.filter(|_| a.down)));
        keys.sort();
        keys.dedup();
        self.held.clear();
        self.typed.clear();
        self.alt_gr = false;
        self.released = keys.clone();
        let mut acts = Vec::new();
        if opens_menu(&keys) {
            tap(&mut acts, DUMMY);
        }
        acts.extend(keys.into_iter().map(|key| Act::Key { key, down: false }));
        acts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LWIN: u32 = 0x5b;
    const LALT: u32 = 0xa4;
    const LCTRL: u32 = 0xa2;
    const LSHIFT: u32 = 0xa0;
    const CAPS: u32 = 0x14;

    fn to(modifiers: u32, key: u32) -> Target {
        Target::Keys(Combo { modifiers, key })
    }

    fn engine(keys: &[(u32, Target)], shortcuts: &[(u32, char, Target)]) -> Engine {
        let config = Config {
            keys: keys.iter().map(|(from, to)| Remap { from: *from, to: to.clone(), enabled: true }).collect(),
            shortcuts: shortcuts.iter().map(|(modifiers, key, to)| Shortcut { from: Combo { modifiers: *modifiers, key: *key as u32 }, to: to.clone(), app: String::new(), enabled: true }).collect(),
            ..Config::default()
        };
        let mut engine = Engine::default();
        engine.set(&config);
        engine
    }

    /// Chạy một chuỗi phím như "+a2 +43 -43 -a2" và viết ra những gì Windows nhận được theo cùng kiểu, bỏ phím giả.
    /// Cuối cùng không phím nào được kẹt lại.
    fn play(engine: &mut Engine, input: &str) -> String {
        play_in(engine, input, "")
    }

    fn play_in(engine: &mut Engine, input: &str, app: &str) -> String {
        let mut output: Vec<String> = Vec::new();
        for word in input.split_whitespace() {
            let event = Event { key: u32::from_str_radix(&word[1..], 16).unwrap(), down: word.starts_with('+'), fake_ctrl: false };
            let answer = engine.handle(event, &|| app.to_owned());
            for act in answer.acts {
                match act {
                    Act::Key { key: DUMMY, down } => output.extend(down.then(|| "!".to_owned())),
                    Act::Key { key, down } => output.push(format!("{}{key:x}", if down { '+' } else { '-' })),
                    Act::Text(text) => output.push(format!("\"{text}\"")),
                    Act::Open { path, .. } => output.push(format!("<{path}>")),
                    Act::App(action) => output.push(format!("[{action}]")),
                    Act::Panel(_) | Act::Turned { .. } | Act::Learned(_) => unreachable!("đổi phím không dính tới bộ gõ"),
                }
            }
            if !answer.swallow {
                output.push(word.to_owned());
            }
        }
        let mut stuck: Vec<&str> = Vec::new();
        for word in &output {
            if let Some(key) = word.strip_prefix('+') {
                if !stuck.contains(&key) {
                    stuck.push(key);
                }
            } else if let Some(key) = word.strip_prefix('-') {
                stuck.retain(|k| *k != key);
            }
        }
        // Chuỗi kết thúc khi mọi phím đã nhả.
        let open = input.split_whitespace().filter(|w| w.starts_with('+')).any(|w| !input.contains(&format!("-{}", &w[1..])));
        assert!(open || stuck.is_empty(), "phím kẹt {stuck:?} trong {output:?}");
        output.join(" ")
    }

    #[test]
    fn untouched_keys_pass_through() {
        let mut engine = engine(&[(CAPS, to(0, LCTRL))], &[(6, '0', Target::Text("x".into()))]);
        let input = "+41 +41 -41 +a2 +43 -43 -a2 +5b -5b +a4 +9 -9 -a4";
        assert_eq!(play(&mut engine, input), input);
    }

    #[test]
    fn keys_change_places() {
        // Đúng bố trí hay gặp: Home và Page Up đổi cho nhau, Alt trái và Win trái đổi cho nhau.
        let mut engine = engine(&[(0x21, to(0, 0x24)), (0x24, to(0, 0x21)), (LALT, to(0, LWIN)), (LWIN, to(0, LALT))], &[]);
        assert_eq!(play(&mut engine, "+21 +21 -21 +24 -24"), "+24 +24 -24 +21 -21");
        // Nhấn một mình thì vẫn mở Start như phím Win thật.
        assert_eq!(play(&mut engine, "+a4 -a4"), "+5b -5b");
        assert_eq!(play(&mut engine, "+5b +9 -9 +9 -9 -5b"), "+a4 +9 -9 +9 -9 -a4");
        // Nhả chéo thứ tự.
        assert_eq!(play(&mut engine, "+a4 +45 -a4 -45"), "+5b +45 -5b -45");
    }

    #[test]
    fn modifier_as_an_ordinary_key() {
        let mut engine = engine(&[(0xa5, to(0, 0x41)), (CAPS, Target::Nothing)], &[]);
        assert_eq!(play(&mut engine, "+a5 +a5 -a5"), "-a5 +41 +41 -41");
        assert_eq!(play(&mut engine, "+14 +14 -14"), "");
    }

    #[test]
    fn a_key_becomes_a_shortcut() {
        let mut engine = engine(&[(0x77, to(2, 0x43)), (CAPS, Target::Text("chào".into()))], &[]);
        assert_eq!(play(&mut engine, "+77 +77 -77"), "+a2 +43 +43 -43 -a2");
        // Shift đang giữ được thêm vào, rồi vẫn còn đó.
        assert_eq!(play(&mut engine, "+a0 +77 -77 +41 -41 -a0"), "+a0 +a2 +43 -43 -a2 +41 -41 -a0");
        assert_eq!(play(&mut engine, "+14 +14 -14"), "\"chào\"");
    }

    #[test]
    fn a_shortcut_becomes_another() {
        let mut engine = engine(&[], &[(2, 'J', to(4, 0x28)), (1, 'K', to(2, 0x43)), (2, 'M', to(0, 0xad))]);
        // Ctrl+J giữ lâu: Shift+↓ lặp lại; nhả J thì Ctrl trở về cho phím sau.
        assert_eq!(play(&mut engine, "+a2 +4a +4a -4a +56 -56 -a2"), "+a2 -a2 +a0 +28 +28 -28 -a0 +a2 +56 -56 -a2");
        // Nhả Ctrl trước J.
        assert_eq!(play(&mut engine, "+a2 +4a -a2 -4a"), "+a2 -a2 +a0 +28 -28 -a0 -4a");
        // Alt bị nhả giữa chừng rồi trả lại: có phím giả nên thanh menu không mở.
        assert_eq!(play(&mut engine, "+a4 +4b -4b -a4"), "+a4 ! -a4 +a2 +43 -43 -a2 +a4 ! -a4");
        assert_eq!(play(&mut engine, "+a2 +4d -4d -a2"), "+a2 -a2 +ad -ad +a2 -a2");
        // Thừa một phím bổ trợ thì không phải phím tắt này.
        assert_eq!(play(&mut engine, "+a2 +a0 +4a -4a -a0 -a2"), "+a2 +a0 +4a -4a -a0 -a2");
    }

    #[test]
    fn window_switching_keeps_alt_down() {
        let mut engine = engine(&[], &[(2, 'J', to(1, TAB))]);
        assert_eq!(play(&mut engine, "+a2 +4a -4a +4a -4a -a2"), "+a2 -a2 +a4 +9 -9 +9 -9 ! -a4");
        // Phím khác xen vào thì trở lại Ctrl.
        assert_eq!(play(&mut engine, "+a2 +4a -4a +43 -43 -a2"), "+a2 -a2 +a4 +9 -9 ! -a4 +a2 +43 -43 -a2");
    }

    #[test]
    fn another_key_interrupts() {
        let mut engine = engine(&[], &[(2, 'J', to(4, 0x28))]);
        assert_eq!(play(&mut engine, "+a2 +4a +43 -43 -4a -a2"), "+a2 -a2 +a0 +28 -28 -a0 +a2 +43 -43 -4a -a2");
        assert_eq!(play(&mut engine, "+a2 +4a +a0 -4a -a0 -a2"), "+a2 -a2 +a0 +28 -28 -a0 +a2 +a0 -4a -a0 -a2");
    }

    #[test]
    fn text_is_typed_once_without_modifiers() {
        let mut engine = engine(&[], &[(6, '0', Target::Text("xin chào".into())), (8, 'E', Target::Text("w".into()))]);
        assert_eq!(play(&mut engine, "+a2 +a0 +30 +30 +30 -30 -a0 -a2"), "+a2 +a0 -a0 -a2 \"xin chào\"");
        // Vẫn giữ Ctrl+Shift và bấm tiếp.
        assert_eq!(play(&mut engine, "+a2 +a0 +30 -30 +30 -30 -a2 -a0"), "+a2 +a0 -a0 -a2 \"xin chào\" +a2 +a0 -a0 -a2 \"xin chào\"");
        assert_eq!(play(&mut engine, "+5b +45 -45 -5b"), "+5b ! ! -5b \"w\"");
        assert_eq!(play(&mut engine, "+a2 +43 -43 -a2"), "+a2 +43 -43 -a2");
    }

    #[test]
    fn programs_open_once() {
        let open = Target::Open { path: "calc".into(), arguments: String::new() };
        let mut engine = engine(&[], &[(3, 'T', open), (8, 'Q', Target::App("--files".into())), (8, 'H', Target::Nothing)]);
        assert_eq!(play(&mut engine, "+a2 +a4 +54 +54 -54 -a4 -a2"), "+a2 +a4 ! <calc> ! -a4 -a2");
        // Win+Q, Win+H không được mở menu Start.
        assert_eq!(play(&mut engine, "+5b +51 -51 -5b"), "+5b ! [--files] ! -5b");
        assert_eq!(play(&mut engine, "+5b +48 -48 -5b"), "+5b ! ! -5b");
    }

    #[test]
    fn changed_keys_work_in_shortcuts() {
        // Caps Lock thành Ctrl, rồi Ctrl+J là phím tắt.
        let mut engine = engine(&[(CAPS, to(0, LCTRL))], &[(2, 'J', to(0, 0x28))]);
        assert_eq!(play(&mut engine, "+14 +4a -4a -14"), "+a2 -a2 +28 -28 +a2 -a2");
        assert_eq!(play(&mut engine, "+14 +43 -43 -14"), "+a2 +43 -43 -a2");
    }

    #[test]
    fn only_in_one_program() {
        let mut engine = engine(&[], &[(2, 'J', to(0, 0x28))]);
        engine.shortcuts[0].app = "Chrome.exe".into();
        assert_eq!(play_in(&mut engine, "+a2 +4a -4a -a2", "chrome.exe"), "+a2 -a2 +28 -28 +a2 -a2");
        assert_eq!(play_in(&mut engine, "+a2 +4a -4a -a2", "notepad.exe"), "+a2 +4a -4a -a2");
        // Có bản chung thì bản riêng vẫn được ưu tiên.
        engine.shortcuts.insert(0, Shortcut { app: String::new(), to: to(0, 0x26), ..engine.shortcuts[0].clone() });
        assert_eq!(play_in(&mut engine, "+a2 +4a -4a -a2", "chrome.exe"), "+a2 -a2 +28 -28 +a2 -a2");
        assert_eq!(play_in(&mut engine, "+a2 +4a -4a -a2", "notepad.exe"), "+a2 -a2 +26 -26 +a2 -a2");
    }

    #[test]
    fn right_side_modifiers_are_kept() {
        let mut engine = engine(&[], &[(2, 'J', to(2 | 4, 0x25))]);
        assert_eq!(play(&mut engine, "+a3 +4a -4a -a3"), "+a3 +a0 +25 -25 -a0 -a3");
    }

    #[test]
    fn alt_gr_still_types_letters() {
        let mut engine = engine(&[], &[(3, 'E', to(0, 0x28)), (1, 'E', to(0, 0x28))]);
        let send = |engine: &mut Engine, key, down, fake_ctrl| engine.handle(Event { key, down, fake_ctrl }, &String::new);
        assert!(!send(&mut engine, LCTRL, true, true).swallow);
        assert!(!send(&mut engine, 0xa5, true, false).swallow);
        assert!(!send(&mut engine, 0x45, true, false).swallow);
        for (key, fake) in [(0x45, false), (LCTRL, true), (0xa5, false)] {
            assert!(!send(&mut engine, key, false, fake).swallow);
        }
        assert!(send(&mut engine, LALT, true, false).acts.is_empty());
        assert!(send(&mut engine, 0x45, true, false).swallow);
    }

    #[test]
    fn nothing_stays_down_after_locking() {
        let mut engine = engine(&[(LALT, to(0, LWIN))], &[]);
        assert_eq!(play(&mut engine, "+a4 +4c"), "+5b +4c");
        let up = Act::Key { key: LWIN, down: false };
        assert!(engine.reset().contains(&up));
        // Lần đầu màn hình khoá có thể chặn mất, nên mở khoá xong thì nhả lại.
        assert!(engine.reset().contains(&up));
        assert_eq!(play(&mut engine, "+41 -41"), "+41 -41");
        assert!(engine.reset().is_empty());
    }

    #[test]
    fn modifiers_released_elsewhere_are_forgotten() {
        let mut engine = engine(&[(CAPS, to(0, 0xa3))], &[(2, 'J', to(0, 0x28))]);
        play(&mut engine, "+a2");
        engine.forget_released(&|_| false);
        assert_eq!(play(&mut engine, "+4a -4a"), "+4a -4a");
        // Ctrl do Caps Lock tạo ra thì Windows không biết gì để hỏi.
        play(&mut engine, "+14");
        engine.forget_released(&|_| false);
        assert_eq!(play(&mut engine, "+4a -4a -14"), "-a3 +28 -28 +a3 -a3");
    }

    #[test]
    fn a_held_letter_does_not_become_a_shortcut() {
        let mut engine = engine(&[], &[(2, 'J', to(0, 0x28))]);
        assert_eq!(play(&mut engine, "+4a +a2 +4a -4a -a2"), "+4a +a2 +4a -4a -a2");
    }

    #[test]
    fn settings_can_change_while_a_key_is_down() {
        let mut engine = engine(&[(CAPS, to(0, LCTRL))], &[(6, '0', Target::Nothing)]);
        assert_eq!(play(&mut engine, "+14"), "+a2");
        engine.set(&Config::default());
        assert_eq!(play(&mut engine, "-14"), "-a2");
        assert_eq!(play(&mut engine, "+14 -14"), "+14 -14");
        let _ = LSHIFT;
    }

    /// Gõ lung tung rất lâu: nhả hết phím thì Windows không được thấy phím nào còn giữ.
    #[test]
    fn random_typing_never_leaves_a_key_down() {
        let keys = [(CAPS, to(0, LCTRL)), (LALT, to(0, LWIN)), (LWIN, to(0, LALT)), (0x77, to(6, 0x43)), (0x78, Target::Text("a".into()))];
        let shortcuts = [(2, 'J', to(1, TAB)), (6, '0', Target::Text("b".into())), (8, 'E', to(2, 0x45)), (1, 'K', to(8 | 4, 0x53)), (2, 'L', to(0, 0x28))];
        let mut engine = engine(&keys, &shortcuts);
        let usable = [CAPS, LALT, LWIN, 0x77, 0x78, LCTRL, LSHIFT, 0xa1, 0x4a, 0x30, 0x45, 0x4b, 0x4c, 0x41];
        let mut seed = 7u64;
        let mut next = |limit: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % limit
        };
        for round in 0..20_000 {
            let mut physical: Vec<u32> = Vec::new();
            let mut seen: std::collections::BTreeSet<u32> = Default::default();
            let mut log = Vec::new();
            let mut send = |engine: &mut Engine, key: u32, down: bool| {
                log.push(format!("{}{key:x}", if down { '+' } else { '-' }));
                let answer = engine.handle(Event { key, down, fake_ctrl: false }, &String::new);
                let passed = (!answer.swallow).then_some(Act::Key { key, down });
                for act in answer.acts.into_iter().chain(passed) {
                    if let Act::Key { key, down } = act {
                        if down { seen.insert(key) } else { seen.remove(&key) };
                    }
                }
            };
            for _ in 0..next(12) + 1 {
                let key = usable[next(usable.len())];
                if let Some(index) = physical.iter().position(|k| *k == key) {
                    // Một nửa là lặp phím khi giữ.
                    let down = next(2) == 0;
                    if !down {
                        physical.remove(index);
                    }
                    send(&mut engine, key, down);
                } else {
                    physical.push(key);
                    send(&mut engine, key, true);
                }
            }
            while !physical.is_empty() {
                let key = physical.remove(next(physical.len()));
                send(&mut engine, key, false);
            }
            assert!(seen.is_empty(), "lượt {round}: còn giữ {seen:x?} sau {log:?}");
            assert!(engine.held.is_empty() && engine.system.is_empty() && engine.typed.is_empty() && engine.pressed.is_empty() && engine.active.is_none(), "lượt {round}: {log:?}");
        }
    }
}
