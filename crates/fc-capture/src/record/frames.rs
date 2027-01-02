//! Lấy khung hình màn hình và vẽ con trỏ, hiệu ứng bấm chuột, webcam, thu phóng lên đó.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use windows::Win32::Foundation::{E_ACCESSDENIED, HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_WAIT_TIMEOUT, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HCURSOR};
use windows::core::Interface;

use super::keys::Keys;
use crate::screen::{self, Bitmap, Rect, ScreenDc};

/// Nguồn hình: Desktop Duplication (nhanh, chạy trên GPU), hoặc GDI khi vùng quay trải trên nhiều màn hình.
pub enum Grabber {
    Gpu(Box<Duplicator>),
    Gdi { bitmap: Bitmap },
}

pub struct Duplicator {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    output: IDXGIOutput1,
    duplication: Option<IDXGIOutputDuplication>,
    /// Màn hình mới nhất, giữ trên GPU.
    latest: ID3D11Texture2D,
    staging: ID3D11Texture2D,
    has_frame: bool,
    bounds: Rect,
    size: (i32, i32),
    /// Mất hình từ lúc nào mà chưa nối lại được.
    lost: Option<Instant>,
}

/// Phải làm gì sau khi thử nối lại với màn hình.
#[derive(Debug, PartialEq)]
enum Next {
    Use,
    Wait,
    /// Card đồ hoạ hoặc độ phân giải đã khác: mở lại từ đầu.
    Reopen,
}

/// `size` là cỡ màn hình lúc mở, `result` là cỡ màn hình vừa nối lại.
fn after_loss(result: &windows::core::Result<(u32, u32)>, size: (u32, u32)) -> Next {
    match result {
        Ok(now) if *now == size => Next::Use,
        // Đang khoá máy, hiện hộp thoại UAC hoặc phiên từ xa bị ngắt: chưa ai xem được màn hình.
        Err(error) if [E_ACCESSDENIED, DXGI_ERROR_SESSION_DISCONNECTED].contains(&error.code()) => Next::Wait,
        _ => Next::Reopen,
    }
}

impl Duplicator {
    fn open(area: Rect) -> Result<Duplicator> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            for adapter_index in 0.. {
                let Ok(adapter): windows::core::Result<IDXGIAdapter1> = factory.EnumAdapters1(adapter_index) else { break };
                for output_index in 0.. {
                    let Ok(output) = adapter.EnumOutputs(output_index) else { break };
                    let description = output.GetDesc()?;
                    let bounds = Rect::from(description.DesktopCoordinates);
                    if bounds.intersect(&area) != area {
                        continue;
                    }
                    if description.Rotation != DXGI_MODE_ROTATION_IDENTITY && description.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED {
                        bail!("rotated monitor");
                    }
                    let (mut device, mut context) = (None, None);
                    D3D11CreateDevice(
                        &adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION,
                        Some(&mut device), None, Some(&mut context),
                    )?;
                    let (device, context) = (device.context("no device")?, context.context("no context")?);
                    let texture = |width: i32, height: i32, staging: bool| -> Result<ID3D11Texture2D> {
                        let description = D3D11_TEXTURE2D_DESC {
                            Width: width as u32,
                            Height: height as u32,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
                            CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
                            ..Default::default()
                        };
                        let mut texture = None;
                        device.CreateTexture2D(&description, None, Some(&mut texture))?;
                        texture.context("no texture")
                    };
                    let output: IDXGIOutput1 = output.cast()?;
                    let duplication = output.DuplicateOutput(&device)?;
                    return Ok(Duplicator {
                        latest: texture(bounds.width(), bounds.height(), false)?,
                        staging: texture(area.width(), area.height(), true)?,
                        device,
                        context,
                        output,
                        duplication: Some(duplication),
                        has_frame: false,
                        bounds,
                        size: (area.width(), area.height()),
                        lost: None,
                    });
                }
            }
        }
        bail!("no monitor contains the whole area")
    }

    fn update(&mut self, area: Rect, wait_ms: u32) -> Result<()> {
        unsafe {
            if self.duplication.is_none() {
                // Bị ngắt khi đổi độ phân giải, khoá máy hoặc hiện hộp thoại UAC: thử nối lại.
                let fresh = self.output.DuplicateOutput(&self.device);
                let size = fresh.as_ref().map(|d| (d.GetDesc().ModeDesc.Width, d.GetDesc().ModeDesc.Height)).map_err(Clone::clone);
                match after_loss(&size, (self.bounds.width() as u32, self.bounds.height() as u32)) {
                    Next::Use => (self.duplication, self.lost) = (fresh.ok(), None),
                    Next::Wait => self.lost = None,
                    Next::Reopen => {
                        drop(fresh);
                        let since = *self.lost.get_or_insert_with(Instant::now);
                        match Duplicator::open(area) {
                            Ok(fresh) => *self = fresh,
                            // Màn hình đang đổi thì cần một lát; lâu hơn nữa là phải quay bằng cách khác, đừng lặp mãi một hình cũ.
                            Err(error) if since.elapsed().as_secs() >= 2 => return Err(error),
                            Err(_) => {}
                        }
                    }
                }
            }
            let Some(duplication) = &self.duplication else { return Ok(()) };
            let (mut info, mut resource) = (Default::default(), None);
            match duplication.AcquireNextFrame(wait_ms, &mut info, &mut resource) {
                Ok(()) => {
                    if let Some(resource) = resource {
                        // Khung chỉ đổi vị trí con trỏ thì không có hình mới.
                        if info.LastPresentTime != 0 || !self.has_frame {
                            self.context.CopyResource(&self.latest, &resource.cast::<ID3D11Texture2D>()?);
                            self.has_frame |= info.LastPresentTime != 0;
                        }
                    }
                    let _ = duplication.ReleaseFrame();
                }
                Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                Err(_) => self.duplication = None,
            }
        }
        Ok(())
    }

    fn read(&mut self, area: Rect, frame: &mut [u8]) -> Result<bool> {
        let started = Instant::now();
        self.update(area, 0)?;
        while !self.has_frame && started.elapsed().as_millis() < 500 {
            self.update(area, 50)?;
        }
        if !self.has_frame {
            return Ok(false);
        }
        let area = area.keep_inside(&self.bounds);
        unsafe {
            let (left, top) = ((area.left - self.bounds.left) as u32, (area.top - self.bounds.top) as u32);
            let region = D3D11_BOX { left, top, front: 0, right: left + self.size.0 as u32, bottom: top + self.size.1 as u32, back: 1 };
            self.context.CopySubresourceRegion(&self.staging, 0, 0, 0, 0, &self.latest, 0, Some(&region));
            let mut mapped = Default::default();
            self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let row = self.size.0 as usize * 4;
            for (y, target) in frame.chunks_exact_mut(row).enumerate() {
                let source = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(source, target.as_mut_ptr(), row);
            }
            self.context.Unmap(&self.staging, 0);
        }
        Ok(true)
    }
}

impl Grabber {
    pub fn open(area: Rect) -> Result<Grabber> {
        match Duplicator::open(area) {
            Ok(duplicator) => Ok(Grabber::Gpu(Box::new(duplicator))),
            Err(_) => Ok(Grabber::Gdi { bitmap: Bitmap::new(area.width(), area.height())? }),
        }
    }

    /// Điền `frame` bằng BGRA của `area`; kích thước vùng phải giữ nguyên trong suốt lần quay.
    pub fn read(&mut self, area: Rect, frame: &mut [u8]) -> Result<()> {
        if let Grabber::Gpu(duplicator) = self {
            // Lỗi của card đồ hoạ cũng không làm hỏng lần quay: GDI vẫn đọc được màn hình.
            if duplicator.read(area, frame).unwrap_or(false) {
                return Ok(());
            }
            *self = Grabber::Gdi { bitmap: Bitmap::new(area.width(), area.height())? };
        }
        if let Grabber::Gdi { bitmap } = self {
            let source = ScreenDc::get();
            bitmap.copy_from(source.0, area.left, area.top);
            frame.copy_from_slice(bitmap.data());
        }
        Ok(())
    }
}

/// Hình con trỏ BGRA nhân sẵn alpha.
struct Sprite {
    data: Vec<u8>,
}

const SPRITE: i32 = 128;

impl Sprite {
    fn render(cursor: HCURSOR) -> Option<Sprite> {
        // Vẽ trên nền đen và nền trắng rồi so sánh, đúng cho mọi loại con trỏ kể cả loại đảo màu.
        let draw = |background: u8| -> Option<Vec<u8>> {
            let mut bitmap = Bitmap::new(SPRITE, SPRITE).ok()?;
            bitmap.data_mut().fill(background);
            unsafe { DrawIconEx(bitmap.dc, 0, 0, cursor.into(), 0, 0, 0, None, DI_NORMAL).ok()? };
            Some(bitmap.data().to_vec())
        };
        let (mut black, white) = (draw(0)?, draw(255)?);
        for (b, w) in black.chunks_exact_mut(4).zip(white.chunks_exact(4)) {
            let difference = (0..3).map(|i| w[i] as i32 - b[i] as i32).max().unwrap_or(255);
            if difference < 0 {
                // Điểm đảo màu (con trỏ nhập chữ): vẽ đen cho dễ thấy trên nền sáng.
                b.copy_from_slice(&[0, 0, 0, 255]);
            } else {
                b[3] = (255 - difference) as u8;
            }
        }
        Some(Sprite { data: black })
    }
}

/// Đặt một điểm màu lên khung hình.
pub fn blend(pixel: &mut [u8], color: [u8; 3], alpha: f32) {
    for (value, c) in pixel.iter_mut().zip(color) {
        *value = (*value as f32 + (c as f32 - *value as f32) * alpha).round() as u8;
    }
}

#[derive(Clone, Copy)]
pub struct Effects {
    pub cursor: bool,
    pub highlight_cursor: bool,
    pub highlight_clicks: bool,
}

pub struct Webcam {
    pub frame: Arc<Mutex<Vec<u8>>>,
    pub width: i32,
    pub height: i32,
    pub corner: usize,
    child: std::process::Child,
    _job: Option<fc_engine::platform::KillOnClose>,
}

impl Webcam {
    /// Đọc webcam bằng ffmpeg; luôn giữ khung mới nhất để ghép vào video.
    pub fn open(ffmpeg: &Path, name: &str, width: i32, corner: usize) -> Result<Webcam> {
        use std::os::windows::process::CommandExt;
        let (width, height) = (width / 2 * 2, width * 3 / 4 / 2 * 2);
        let mut child = std::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-f", "dshow", "-rtbufsize", "64M", "-i"])
            .arg(format!("video={name}"))
            .args(["-vf", &format!("scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height},fps=25")])
            .args(["-f", "rawvideo", "-pix_fmt", "bgra", "-"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn()
            .context("cannot start the webcam")?;
        let job = fc_engine::platform::KillOnClose::attach(&child);
        let frame = Arc::new(Mutex::new(Vec::new()));
        let (shared, mut stdout) = (Arc::clone(&frame), child.stdout.take().context("no output")?);
        std::thread::spawn(move || {
            let mut buffer = vec![0u8; (width * height * 4) as usize];
            while stdout.read_exact(&mut buffer).is_ok() {
                shared.lock().unwrap_or_else(|e| e.into_inner()).clone_from(&buffer);
            }
        });
        Ok(Webcam { frame, width, height, corner, child, _job: job })
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Click {
    at: POINT,
    time: f64,
    right: bool,
}

pub struct Compositor {
    effects: Effects,
    webcam: Option<Webcam>,
    keys: Keys,
    sprites: HashMap<isize, Option<Sprite>>,
    clicks: Vec<Click>,
    down: [bool; 2],
    zoom: f64,
    center: (f64, f64),
    resizer: Resizer,
    zoomed: Vec<u8>,
    scale: f32,
}

impl Compositor {
    pub fn new(effects: Effects, webcam: Option<Webcam>, keys: Keys, scale: f32) -> Compositor {
        Compositor {
            effects,
            webcam,
            keys,
            sprites: HashMap::new(),
            clicks: Vec::new(),
            down: [false; 2],
            zoom: 1.0,
            center: (0.0, 0.0),
            resizer: Resizer::new(),
            zoomed: Vec::new(),
            scale,
        }
    }

    /// Vẽ mọi hiệu ứng. `time` là vị trí trong video; trả về `true` nếu vừa có một cú bấm chuột.
    pub fn compose(&mut self, frame: &mut Vec<u8>, area: Rect, time: f64, zoom_in: bool) -> bool {
        let mouse = screen::cursor_position();
        let clicked = self.watch_buttons(mouse, time);
        let (width, height) = (area.width(), area.height());
        let local = POINT { x: mouse.x - area.left, y: mouse.y - area.top };

        if self.effects.highlight_cursor {
            disc(frame, width, height, local, 26.0 * self.scale, 0.0, [60, 230, 255], 0.38);
        }
        if self.effects.highlight_clicks {
            for click in &self.clicks {
                let age = ((time - click.time) / 0.45).clamp(0.0, 1.0) as f32;
                let at = POINT { x: click.at.x - area.left, y: click.at.y - area.top };
                let radius = (10.0 + 22.0 * age) * self.scale;
                let color = if click.right { [235, 130, 40] } else { [50, 60, 235] };
                disc(frame, width, height, at, radius, radius - 5.0 * self.scale, color, 0.9 * (1.0 - age));
            }
            // Đang giữ nút thì vẫn còn chấm.
            if self.down[0] || self.down[1] {
                disc(frame, width, height, local, 11.0 * self.scale, 0.0, if self.down[0] { [50, 60, 235] } else { [235, 130, 40] }, 0.45);
            }
        }
        if self.effects.cursor {
            self.draw_cursor(frame, area);
        }
        self.apply_zoom(frame, width, height, local, zoom_in);
        // Webcam và phím bấm vẽ sau cùng để không bị phóng theo.
        self.draw_webcam(frame, width, height);
        self.keys.compose(frame, width, height, time);
        clicked
    }

    fn watch_buttons(&mut self, mouse: POINT, time: f64) -> bool {
        let mut clicked = false;
        for (index, key) in [VK_LBUTTON, VK_RBUTTON].into_iter().enumerate() {
            let state = unsafe { GetAsyncKeyState(key.0 as i32) } as u16;
            let down = state & 0x8000 != 0;
            // Bit thấp báo cú bấm nhanh nằm gọn giữa hai khung hình.
            if (down || state & 1 != 0) && !self.down[index] {
                self.clicks.push(Click { at: mouse, time, right: index == 1 });
                clicked = true;
            }
            self.down[index] = down;
        }
        self.clicks.retain(|c| time - c.time < 0.45);
        clicked
    }

    fn draw_cursor(&mut self, frame: &mut [u8], area: Rect) {
        let Some((cursor, position)) = screen::current_cursor() else { return };
        // Con trỏ động có nhiều hình nhưng cùng handle; dùng hình đầu là đủ.
        if self.sprites.len() > 64 {
            self.sprites.clear();
        }
        let Some(sprite) = self.sprites.entry(cursor.0 as isize).or_insert_with(|| Sprite::render(cursor)) else { return };
        let (left, top) = (position.x - area.left, position.y - area.top);
        for y in 0..SPRITE {
            for x in 0..SPRITE {
                let (tx, ty) = (left + x, top + y);
                if tx < 0 || ty < 0 || tx >= area.width() || ty >= area.height() {
                    continue;
                }
                let source = &sprite.data[((y * SPRITE + x) * 4) as usize..][..4];
                if source[3] == 0 {
                    continue;
                }
                let target = &mut frame[((ty * area.width() + tx) * 4) as usize..][..3];
                for i in 0..3 {
                    target[i] = (source[i] as u32 + target[i] as u32 * (255 - source[3] as u32) / 255).min(255) as u8;
                }
            }
        }
    }

    fn apply_zoom(&mut self, frame: &mut Vec<u8>, width: i32, height: i32, mouse: POINT, zoom_in: bool) {
        let target = if zoom_in { 2.0 } else { 1.0 };
        self.zoom += (target - self.zoom) * 0.18;
        if (self.zoom - target).abs() < 0.004 {
            self.zoom = target;
        }
        if self.zoom <= 1.0 {
            self.center = (mouse.x as f64, mouse.y as f64);
            return;
        }
        self.center.0 += (mouse.x as f64 - self.center.0) * 0.15;
        self.center.1 += (mouse.y as f64 - self.center.1) * 0.15;
        let (w, h) = (width as f64 / self.zoom, height as f64 / self.zoom);
        let left = (self.center.0 - w / 2.0).clamp(0.0, width as f64 - w);
        let top = (self.center.1 - h / 2.0).clamp(0.0, height as f64 - h);
        let options = ResizeOptions::new().crop(left, top, w, h).resize_alg(ResizeAlg::Interpolation(FilterType::Bilinear)).use_alpha(false);
        let Ok(source) = ImageRef::new(width as u32, height as u32, frame, PixelType::U8x4) else { return };
        let mut output = Image::from_vec_u8(width as u32, height as u32, {
            let mut buffer = std::mem::take(&mut self.zoomed);
            buffer.resize(frame.len(), 0);
            buffer
        }, PixelType::U8x4)
        .expect("đúng kích thước");
        let resized = self.resizer.resize(&source, &mut output, &options).is_ok();
        self.zoomed = output.into_vec();
        if resized {
            std::mem::swap(frame, &mut self.zoomed);
        }
    }

    fn draw_webcam(&self, frame: &mut [u8], width: i32, height: i32) {
        let Some(webcam) = &self.webcam else { return };
        let picture = webcam.frame.lock().unwrap_or_else(|e| e.into_inner());
        if picture.is_empty() {
            return;
        }
        let margin = (16.0 * self.scale) as i32;
        let left = if webcam.corner % 2 == 0 { margin } else { width - webcam.width - margin };
        let top = if webcam.corner < 2 { margin } else { height - webcam.height - margin };
        for y in 0..webcam.height {
            let (ty, tx) = (top + y, left.max(0));
            if ty < 0 || ty >= height {
                continue;
            }
            let count = (left + webcam.width).min(width) - tx;
            if count <= 0 {
                return;
            }
            let (from, to) = (((y * webcam.width + tx - left) * 4) as usize, ((ty * width + tx) * 4) as usize);
            frame[to..to + count as usize * 4].copy_from_slice(&picture[from..from + count as usize * 4]);
        }
    }
}

/// Hình tròn hoặc vành khăn (khi `inner > 0`) có mép mượt; màu theo thứ tự BGR.
#[allow(clippy::too_many_arguments)]
fn disc(frame: &mut [u8], width: i32, height: i32, center: POINT, radius: f32, inner: f32, color: [u8; 3], alpha: f32) {
    let r = radius.ceil() as i32 + 1;
    for y in (center.y - r).max(0)..(center.y + r + 1).min(height) {
        for x in (center.x - r).max(0)..(center.x + r + 1).min(width) {
            let distance = ((x - center.x) as f32).hypot((y - center.y) as f32);
            let mut cover = (radius - distance + 0.5).clamp(0.0, 1.0);
            if inner > 0.0 {
                cover *= (distance - inner + 0.5).clamp(0.0, 1.0);
            }
            if cover > 0.0 {
                blend(&mut frame[((y * width + x) * 4) as usize..][..3], color, alpha * cover);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ShownKeys;

    #[test]
    fn a_changed_screen_is_opened_again() {
        let error = |code| Err(windows::core::Error::from_hresult(code));
        assert_eq!(after_loss(&Ok((1920, 1080)), (1920, 1080)), Next::Use);
        assert_eq!(after_loss(&Ok((1280, 720)), (1920, 1080)), Next::Reopen);
        assert_eq!(after_loss(&error(windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED), (1, 1)), Next::Reopen);
        // Khoá máy bao lâu cũng chờ.
        assert_eq!(after_loss(&error(E_ACCESSDENIED), (1, 1)), Next::Wait);
    }

    #[test]
    fn discs_are_clipped_to_the_frame() {
        let mut frame = vec![0u8; 40 * 20 * 4];
        for (x, y) in [(-5, -5), (39, 19), (20, 10), (500, 500)] {
            disc(&mut frame, 40, 20, POINT { x, y }, 8.0, 0.0, [255, 255, 255], 1.0);
        }
        assert_eq!(frame[(10 * 40 + 20) * 4], 255);
        assert_eq!(frame[(10 * 40 + 5) * 4], 0);
    }

    #[test]
    fn zoom_keeps_the_frame_size() {
        let (w, h) = (64, 48);
        let mut frame: Vec<u8> = (0..w * h).flat_map(|i| if i % w < 32 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let mut compositor = Compositor::new(Effects { cursor: false, highlight_cursor: false, highlight_clicks: false }, None, Keys::new(ShownKeys::Off, Vec::new()), 1.0);
        for _ in 0..60 {
            let mut copy = frame.clone();
            compositor.apply_zoom(&mut copy, w, h, POINT { x: 60, y: 24 }, true);
            assert_eq!(copy.len(), frame.len());
            if compositor.zoom == 2.0 {
                frame = copy;
                break;
            }
        }
        // Phóng về bên phải nên chỉ còn phần trắng.
        assert_eq!(frame[(24 * w as usize + 4) * 4], 255);
    }
}
