//! ALSA. Thư viện được nạp lúc chạy, nên máy không có nó thì ứng dụng vẫn mở, chỉ là không có tiếng.
//! PipeWire và PulseAudio đều nhận tiếng qua thiết bị "default".

use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::path::Path;
use std::sync::OnceLock;

use fc_tools::system::Library;

use super::{BLOCK, BLOCKS};

type Pcm = *mut c_void;
/// Mỗi khung là hai kênh 16 bit.
const FRAME: usize = 4;

struct Alsa {
    open: unsafe extern "C" fn(*mut Pcm, *const c_char, c_int, c_int) -> c_int,
    set_params: unsafe extern "C" fn(Pcm, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int,
    available: unsafe extern "C" fn(Pcm) -> c_long,
    delay: unsafe extern "C" fn(Pcm, *mut c_long) -> c_int,
    write: unsafe extern "C" fn(Pcm, *const c_void, c_ulong) -> c_long,
    start: unsafe extern "C" fn(Pcm) -> c_int,
    recover: unsafe extern "C" fn(Pcm, c_int, c_int) -> c_int,
    drop: unsafe extern "C" fn(Pcm) -> c_int,
    close: unsafe extern "C" fn(Pcm) -> c_int,
}

fn alsa() -> Option<&'static Alsa> {
    static ALSA: OnceLock<Option<Alsa>> = OnceLock::new();
    ALSA.get_or_init(|| {
        let library = Library::open(Path::new("libasound.so.2")).ok()?;
        // SAFETY: chữ ký của từng hàm chép đúng từ alsa/pcm.h; thư viện được giữ tới khi chương trình tắt.
        unsafe {
            macro_rules! function {
                ($name:literal) => {
                    std::mem::transmute::<*const c_void, _>(library.function($name).ok()?)
                };
            }
            Some(Alsa {
                open: function!(c"snd_pcm_open"),
                set_params: function!(c"snd_pcm_set_params"),
                available: function!(c"snd_pcm_avail_update"),
                delay: function!(c"snd_pcm_delay"),
                write: function!(c"snd_pcm_writei"),
                start: function!(c"snd_pcm_start"),
                recover: function!(c"snd_pcm_recover"),
                drop: function!(c"snd_pcm_drop"),
                close: function!(c"snd_pcm_close"),
            })
        }
    })
    .as_ref()
}

pub struct Speaker {
    alsa: &'static Alsa,
    pcm: Pcm,
    buffer: Vec<u8>,
}

impl Speaker {
    pub fn open() -> Option<Speaker> {
        let alsa = alsa()?;
        let mut pcm = std::ptr::null_mut();
        // SAFETY: `pcm` chỉ được dùng sau khi mở thành công, và được đóng đúng một lần trong `drop`.
        unsafe {
            // Hướng phát (0), không chờ (1).
            if (alsa.open)(&mut pcm, c"default".as_ptr(), 0, 1) < 0 {
                return None;
            }
            let speaker = Speaker { alsa, pcm, buffer: vec![0; BLOCK] };
            // S16_LE (2), xen kẽ hai kênh (3), cho đổi tần số, trễ tính bằng phần triệu giây.
            let latency = (BLOCK * BLOCKS / FRAME) as u64 * 1_000_000 / 48_000;
            ((alsa.set_params)(pcm, 2, 3, 2, 48_000, 1, latency as c_uint) >= 0).then_some(speaker)
        }
    }

    pub fn has_room(&self) -> bool {
        // SAFETY: như trên; lỗi thiếu dữ liệu (underrun) được gỡ rồi hỏi lại.
        unsafe {
            let mut frames = (self.alsa.available)(self.pcm);
            if frames < 0 && (self.alsa.recover)(self.pcm, frames as c_int, 1) >= 0 {
                frames = (self.alsa.available)(self.pcm);
            }
            frames >= (BLOCK / FRAME) as c_long
        }
    }

    pub fn is_silent(&self) -> bool {
        let mut frames = 0;
        // SAFETY: `frames` nhận số khung còn chưa phát; hết tiếng thì ALSA báo lỗi.
        unsafe { (self.alsa.delay)(self.pcm, &mut frames) < 0 || frames <= 0 }
    }

    /// `fill` trả về số byte đã ghi; 0 thì không phát gì. Chỉ gọi khi `has_room`.
    pub fn play(&mut self, fill: impl FnOnce(&mut [u8]) -> usize) -> usize {
        let filled = fill(&mut self.buffer).min(BLOCK);
        let frames = (filled / FRAME) as c_ulong;
        if frames == 0 {
            return filled;
        }
        // SAFETY: `buffer` có ít nhất `frames` khung.
        unsafe {
            let mut written = (self.alsa.write)(self.pcm, self.buffer.as_ptr().cast(), frames);
            if written < 0 && (self.alsa.recover)(self.pcm, written as c_int, 1) >= 0 {
                written = (self.alsa.write)(self.pcm, self.buffer.as_ptr().cast(), frames);
            }
            if written < 0 {
                return 0;
            }
            // Đoạn cuối ngắn hơn ngưỡng tự phát nên phải bảo nó phát; đang phát rồi thì lời gọi này không làm gì.
            (self.alsa.start)(self.pcm);
        }
        filled
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        // SAFETY: thiết bị mở trong `open`, không ai khác giữ.
        unsafe {
            (self.alsa.drop)(self.pcm);
            (self.alsa.close)(self.pcm);
        }
    }
}
