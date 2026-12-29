//! Audio Queue của macOS.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{BLOCK, BLOCKS};

#[repr(C)]
struct Format {
    rate: f64,
    kind: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

/// Phần đầu của `AudioQueueBuffer`; các trường sau không dùng tới.
#[repr(C)]
struct Buffer {
    capacity: u32,
    data: *mut u8,
    length: u32,
    user: *const AtomicBool,
}

type Queue = *mut c_void;

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(format: *const Format, done: extern "C" fn(*mut c_void, Queue, *mut Buffer), user: *mut c_void, run_loop: *mut c_void, mode: *mut c_void, flags: u32, queue: *mut Queue) -> i32;
    fn AudioQueueAllocateBuffer(queue: Queue, size: u32, buffer: *mut *mut Buffer) -> i32;
    fn AudioQueueEnqueueBuffer(queue: Queue, buffer: *mut Buffer, packets: u32, descriptions: *const c_void) -> i32;
    fn AudioQueueStart(queue: Queue, time: *const c_void) -> i32;
    fn AudioQueueDispose(queue: Queue, immediate: u8) -> i32;
}

pub struct Speaker {
    queue: Queue,
    buffers: Vec<*mut Buffer>,
    /// Khối nào đã phát xong; loa ghi vào đây từ luồng của nó.
    done: Box<[AtomicBool; BLOCKS]>,
    next: usize,
}

extern "C" fn finished(_: *mut c_void, _: Queue, buffer: *mut Buffer) {
    // SAFETY: `user` trỏ vào `Speaker::done`, chỉ mất sau khi hàng đợi đã bị huỷ.
    unsafe { (*(*buffer).user).store(true, Ordering::SeqCst) };
}

impl Speaker {
    pub fn open() -> Option<Speaker> {
        // "lpcm", số nguyên có dấu, xếp liền nhau.
        let format = Format { rate: 48_000.0, kind: 0x6c70_636d, flags: 4 | 8, bytes_per_packet: 4, frames_per_packet: 1, bytes_per_frame: 4, channels: 2, bits: 16, reserved: 0 };
        let mut queue = null_mut();
        if unsafe { AudioQueueNewOutput(&format, finished, null_mut(), null_mut(), null_mut(), 0, &mut queue) } != 0 {
            return None;
        }
        let mut speaker = Speaker { queue, buffers: Vec::new(), done: Box::new([const { AtomicBool::new(true) }; BLOCKS]), next: 0 };
        for index in 0..BLOCKS {
            let mut buffer = null_mut();
            unsafe {
                if AudioQueueAllocateBuffer(queue, BLOCK as u32, &mut buffer) != 0 {
                    return None;
                }
                (*buffer).user = &speaker.done[index];
            }
            speaker.buffers.push(buffer);
        }
        (unsafe { AudioQueueStart(queue, std::ptr::null()) } == 0).then_some(speaker)
    }

    pub fn has_room(&self) -> bool {
        self.done[self.next].load(Ordering::SeqCst)
    }

    pub fn is_silent(&self) -> bool {
        self.done.iter().all(|d| d.load(Ordering::SeqCst))
    }

    /// `fill` trả về số byte đã ghi; 0 thì không phát gì. Chỉ gọi khi `has_room`.
    pub fn play(&mut self, fill: impl FnOnce(&mut [u8]) -> usize) -> usize {
        let buffer = self.buffers[self.next];
        // SAFETY: khối này đã phát xong nên không ai khác đang đọc nó.
        unsafe {
            let filled = fill(std::slice::from_raw_parts_mut((*buffer).data, BLOCK));
            if filled > 0 {
                (*buffer).length = filled as u32;
                self.done[self.next].store(false, Ordering::SeqCst);
                if AudioQueueEnqueueBuffer(self.queue, buffer, 0, std::ptr::null()) != 0 {
                    self.done[self.next].store(true, Ordering::SeqCst);
                    return 0;
                }
                self.next = (self.next + 1) % BLOCKS;
            }
            filled
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        // Dừng ngay và chờ xong; các khối được trả lại cùng hàng đợi.
        unsafe { AudioQueueDispose(self.queue, 1) };
    }
}
