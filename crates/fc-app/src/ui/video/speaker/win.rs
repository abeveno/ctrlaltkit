//! waveOut.

use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE, waveOutClose, waveOutOpen, waveOutPrepareHeader,
    waveOutReset, waveOutUnprepareHeader, waveOutWrite,
};

use super::{BLOCK, BLOCKS};

pub struct Speaker {
    device: HWAVEOUT,
    /// Bộ đệm và phần đầu của nó phải nằm yên một chỗ cho tới khi loa phát xong.
    blocks: Vec<(Box<WAVEHDR>, Vec<u8>)>,
    next: usize,
}

/// Loa đổi cờ này từ luồng khác, nên phải đọc lại từ bộ nhớ mỗi lần.
fn is_done(header: &WAVEHDR) -> bool {
    unsafe { std::ptr::read_volatile(header) }.dwFlags & WHDR_DONE != 0
}

impl Speaker {
    pub fn open() -> Option<Speaker> {
        let format = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: 48_000, nAvgBytesPerSec: 192_000, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
        let mut device = HWAVEOUT::default();
        if unsafe { waveOutOpen(Some(&mut device), WAVE_MAPPER, &format, None, None, CALLBACK_NULL) } != 0 {
            return None;
        }
        let mut blocks: Vec<(Box<WAVEHDR>, Vec<u8>)> = (0..BLOCKS).map(|_| (Box::default(), vec![0u8; BLOCK])).collect();
        for (header, data) in &mut blocks {
            **header = WAVEHDR { lpData: windows::core::PSTR(data.as_mut_ptr()), dwBufferLength: BLOCK as u32, ..Default::default() };
            unsafe { waveOutPrepareHeader(device, &mut **header, size_of::<WAVEHDR>() as u32) };
            header.dwFlags |= WHDR_DONE;
        }
        Some(Speaker { device, blocks, next: 0 })
    }

    pub fn has_room(&self) -> bool {
        is_done(&self.blocks[self.next].0)
    }

    pub fn is_silent(&self) -> bool {
        self.blocks.iter().all(|(header, _)| is_done(header))
    }

    /// `fill` trả về số byte đã ghi; 0 thì không phát gì. Chỉ gọi khi `has_room`.
    pub fn play(&mut self, fill: impl FnOnce(&mut [u8]) -> usize) -> usize {
        let (header, data) = &mut self.blocks[self.next];
        let filled = fill(data);
        if filled > 0 {
            header.dwBufferLength = filled as u32;
            header.dwFlags &= !WHDR_DONE;
            unsafe { waveOutWrite(self.device, &mut **header, size_of::<WAVEHDR>() as u32) };
            self.next = (self.next + 1) % BLOCKS;
        }
        filled
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        unsafe {
            waveOutReset(self.device);
            for (header, _) in &mut self.blocks {
                waveOutUnprepareHeader(self.device, &mut **header, size_of::<WAVEHDR>() as u32);
            }
            waveOutClose(self.device);
        }
    }
}
