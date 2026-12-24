//! Thu âm bằng WASAPI: tiếng của máy (loopback) và micro, mỗi nguồn một file PCM.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{HSTRING, PWSTR};

use super::Clock;

pub const RATE: u64 = 48_000;
/// Stereo 16 bit.
pub const FRAME: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Speakers,
    /// Mã thiết bị; rỗng là micro mặc định.
    Microphone(String),
}

unsafe fn text(value: PWSTR) -> String {
    unsafe {
        let text = value.to_string().unwrap_or_default();
        CoTaskMemFree(Some(value.0.cast()));
        text
    }
}

/// Danh sách micro: mã và tên.
pub fn microphones() -> Vec<(String, String)> {
    let _com = fc_engine::platform::ComGuard::multithreaded();
    let list = || -> windows::core::Result<Vec<(String, String)>> {
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let devices = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            (0..devices.GetCount()?)
                .map(|index| {
                    let device = devices.Item(index)?;
                    let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                    Ok((text(device.GetId()?), name))
                })
                .collect()
        }
    };
    list().unwrap_or_default()
}

struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    /// Để phát hiện người dùng chuyển sang loa khác giữa chừng.
    id: String,
}

fn device(enumerator: &IMMDeviceEnumerator, source: &Source) -> windows::core::Result<IMMDevice> {
    unsafe {
        match source {
            Source::Speakers => enumerator.GetDefaultAudioEndpoint(eRender, eConsole),
            Source::Microphone(id) if id.is_empty() => enumerator.GetDefaultAudioEndpoint(eCapture, eConsole),
            // Micro đã chọn có thể đã rút ra: dùng micro mặc định.
            Source::Microphone(id) => {
                enumerator.GetDevice(&HSTRING::from(id.as_str())).or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eConsole))
            }
        }
    }
}

fn open(enumerator: &IMMDeviceEnumerator, source: &Source) -> windows::core::Result<Stream> {
    unsafe {
        let device = device(enumerator, source)?;
        let id = text(device.GetId()?);
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * FRAME as u32,
            nBlockAlign: FRAME as u16,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if *source == Source::Speakers {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        // Đệm 0,3 giây (đơn vị 100 ns).
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 3_000_000, 0, &format, None)?;
        let capture = client.GetService()?;
        client.Start()?;
        Ok(Stream { client, capture, id })
    }
}

/// Ghi một nguồn âm vào `path` tới khi `stop`. Vị trí trong file luôn khớp đồng hồ của lần quay,
/// kể cả khi máy im lặng (loopback không gửi gì) hoặc khi tạm dừng.
pub fn record(source: Source, path: PathBuf, clock: Arc<Clock>, level: Arc<AtomicU32>, stop: Arc<AtomicBool>) -> Result<()> {
    let _com = fc_engine::platform::ComGuard::multithreaded();
    let enumerator: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let mut stream = Some(open(&enumerator, &source)?);
    let mut writer = Track { file: BufWriter::new(File::create(path)?), written: 0 };
    let mut checked = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            // Đang dùng thiết bị mặc định mà mặc định đổi thì chuyển theo.
            let current = device(&enumerator, &source).and_then(|d| unsafe { d.GetId() }).map(|id| unsafe { text(id) });
            if let (Some(open), Ok(current)) = (&stream, current) {
                if open.id != current {
                    unsafe {
                        let _ = open.client.Stop();
                    }
                    stream = None;
                }
            }
            if stream.is_none() {
                stream = open(&enumerator, &source).ok();
            }
        }
        if let Some(active) = &stream {
            if read(active, &mut writer, &clock, &level).is_err() {
                stream = None;
            }
        }
    }
    writer.pad(clock.position())?;
    writer.file.flush()?;
    Ok(())
}

struct Track {
    file: BufWriter<File>,
    /// Số mẫu (cặp trái phải) đã ghi.
    written: u64,
}

impl Track {
    fn silence(&mut self, frames: u64) -> std::io::Result<()> {
        const ZERO: [u8; 4096] = [0; 4096];
        let mut left = frames as usize * FRAME;
        while left > 0 {
            let part = left.min(ZERO.len());
            self.file.write_all(&ZERO[..part])?;
            left -= part;
        }
        self.written += frames;
        Ok(())
    }

    fn pad(&mut self, seconds: f64) -> std::io::Result<()> {
        let wanted = (seconds * RATE as f64) as u64;
        self.silence(wanted.saturating_sub(self.written))
    }

    /// Gói âm thanh vừa thu xong ở thời điểm `seconds`.
    fn add(&mut self, data: &[u8], seconds: f64) -> std::io::Result<()> {
        let frames = (data.len() / FRAME) as u64;
        let end = (seconds * RATE as f64) as u64;
        let start = end.saturating_sub(frames);
        if start > self.written + RATE / 20 {
            self.silence(start - self.written)?;
        } else if self.written > end + RATE / 8 {
            // Đồng hồ của loa chạy nhanh hơn đồng hồ máy: bỏ một gói để không lệch tiếng.
            return Ok(());
        }
        self.file.write_all(data)?;
        self.written += frames;
        Ok(())
    }
}

fn read(stream: &Stream, track: &mut Track, clock: &Clock, level: &AtomicU32) -> Result<()> {
    unsafe {
        while stream.capture.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            stream.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let bytes = frames as usize * FRAME;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
            let packet = if silent { vec![0; bytes] } else { std::slice::from_raw_parts(data, bytes).to_vec() };
            stream.capture.ReleaseBuffer(frames)?;
            let peak = packet.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).max().unwrap_or(0);
            level.fetch_max(peak as u32, Ordering::Relaxed);
            if !clock.is_paused() {
                track.add(&packet, clock.position())?;
            }
        }
    }
    Ok(())
}

/// Rãnh tiếng bấm chuột: tiếng "tách" ngắn ở mỗi thời điểm.
pub fn write_clicks(path: &std::path::Path, times: &[f64], length: f64) -> Result<()> {
    let click: Vec<u8> = (0..RATE as usize / 40)
        .flat_map(|i| {
            let t = i as f32 / RATE as f32;
            let value = ((t * 2600.0 * std::f32::consts::TAU).sin() * (-t * 260.0).exp() * 9000.0) as i16;
            [value.to_le_bytes(), value.to_le_bytes()].concat()
        })
        .collect();
    let mut track = Track { file: BufWriter::new(File::create(path)?), written: 0 };
    for time in times {
        track.pad(*time)?;
        track.file.write_all(&click)?;
        track.written += (click.len() / FRAME) as u64;
    }
    track.pad(length)?;
    Ok(track.file.flush()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_become_silence() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.pcm");
        let mut track = Track { file: BufWriter::new(File::create(&path).unwrap()), written: 0 };
        let packet = vec![1u8; 480 * FRAME];
        track.add(&packet, 0.01).unwrap();
        track.add(&packet, 0.02).unwrap();
        // Im lặng một giây rồi có tiếng lại.
        track.add(&packet, 1.03).unwrap();
        track.pad(2.0).unwrap();
        track.file.flush().unwrap();
        let data = std::fs::read(path).unwrap();
        assert_eq!(data.len(), 2 * RATE as usize * FRAME);
        assert_eq!(data[(1.025 * RATE as f64) as usize * FRAME], 1);
        assert_eq!(data[RATE as usize / 2 * FRAME], 0);
    }
}
