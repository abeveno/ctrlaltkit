//! egui không báo phím dán khi clipboard chỉ có ảnh hoặc file, nên phải tự nhận ra.

use eframe::egui;

#[derive(Default)]
pub struct PasteKey {
    held: bool,
}

impl PasteKey {
    /// Vừa bấm phím dán trong khung hình này; giá trị là có giữ Shift hay không.
    #[cfg(windows)]
    pub fn pressed(&mut self, context: &egui::Context) -> Option<bool> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_SHIFT, VK_V};
        let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0 as i32) } < 0;
        let held = context.input(|i| i.focused) && down(VK_CONTROL) && down(VK_V);
        let pressed = held && !self.held;
        self.held = held;
        pressed.then(|| down(VK_SHIFT))
    }

    /// egui nuốt lần nhấn ⌘V nhưng vẫn báo lần thả phím V, nên phím V được thả mà chưa hề nhấn chính là ⌘V.
    #[cfg(not(windows))]
    pub fn pressed(&mut self, context: &egui::Context) -> Option<bool> {
        context.input(|input| {
            let mut found = None;
            for event in &input.events {
                if let egui::Event::Key { key: egui::Key::V, pressed, modifiers, .. } = event {
                    if !pressed && !self.held {
                        found = Some(modifiers.shift);
                    }
                    self.held = *pressed;
                }
            }
            found
        })
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn a_release_without_a_press_is_a_paste() {
        let context = egui::Context::default();
        let mut key = PasteKey::default();
        let mut frame = |pressed: Option<bool>| {
            let event = pressed.map(|pressed| egui::Event::Key { key: egui::Key::V, physical_key: None, pressed, repeat: false, modifiers: Default::default() });
            let mut result = None;
            let _ = context.run(egui::RawInput { events: event.into_iter().collect(), ..Default::default() }, |c| result = key.pressed(c));
            result
        };
        assert_eq!([frame(Some(true)), frame(None), frame(Some(false)), frame(None), frame(Some(false)), frame(None)], [None, None, None, None, Some(false), None]);
    }
}
