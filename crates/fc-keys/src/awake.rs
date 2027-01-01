//! Xin Windows đừng ngủ.

use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

use crate::config::Awake;

/// Có tác dụng chừng nào luồng gọi hàm này còn sống, nên phải gọi từ luồng chính của chương trình nền.
pub fn apply(awake: &Awake) {
    let mut state = ES_CONTINUOUS;
    if awake.is_on() {
        state |= ES_SYSTEM_REQUIRED;
        if awake.screen {
            state |= ES_DISPLAY_REQUIRED;
        }
    }
    unsafe { SetThreadExecutionState(state) };
}
