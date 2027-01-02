//! PDF, DjVu, bản vẽ CAD, PostScript.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use cadrender_core::scene::Layout;
use fc_engine::pdf;
use fc_engine::platform::{self, ComGuard, KillOnClose, TemporaryFile, temporary_file};
use fc_model::lang::tr;
use image::RgbaImage;

use crate::{Options, Pages};

/// Trang PDF vẽ sẵn ở 200 DPI; trên màn hình chừng này là vừa.
const SCREEN: f32 = 0.72;

pub struct Pdf {
    document: pdf::Document,
    count: usize,
    /// File trung gian phải còn đó chừng nào tài liệu còn mở.
    _source: Option<TemporaryFile>,
    _com: ComGuard,
}

impl Pdf {
    pub fn open(path: &Path, source: Option<TemporaryFile>) -> Result<Pdf> {
        let com = ComGuard::multithreaded();
        let document = pdf::Document::open(path)?;
        let count = document.page_count()?;
        Ok(Pdf { document, count, _source: source, _com: com })
    }
}

impl Pages for Pdf {
    fn count(&self) -> usize {
        self.count
    }

    fn render(&mut self, index: usize, scale: f32) -> Result<RgbaImage> {
        Ok(self.document.render(index, scale * SCREEN)?.image.into_rgba8())
    }

    fn is_vector(&self) -> bool {
        true
    }
}

struct Djvu(djvu::Document);

impl Pages for Djvu {
    fn count(&self) -> usize {
        self.0.page_count()
    }

    fn render(&mut self, index: usize, scale: f32) -> Result<RgbaImage> {
        let page = self.0.page(index)?;
        // Bản quét thường 300–600 DPI, to gấp nhiều lần màn hình; phóng to thì vẽ lại tới hết độ nét gốc.
        let (width, height) = (page.display_width() as f32, page.display_height() as f32);
        let wanted = (144.0 / page.dpi().max(72) as f32).min(1.0) * scale;
        let factor = wanted.min(1.0);
        let size = |length: f32| (length * factor).round().max(1.0) as u32;
        let map = page.render_to_size(size(width), size(height))?;
        RgbaImage::from_raw(map.width, map.height, map.data).context("DjVu")
    }

    fn is_vector(&self) -> bool {
        true
    }
}

pub fn djvu(path: &Path) -> Result<Box<dyn Pages>> {
    let document = djvu::Document::open(path)?;
    if document.page_count() == 0 {
        bail!("DjVu: no page");
    }
    Ok(Box::new(Djvu(document)))
}

struct Drawing {
    document: cadrender::Document,
    sheets: Vec<String>,
}

impl Pages for Drawing {
    fn count(&self) -> usize {
        self.sheets.len()
    }

    fn name(&self, index: usize) -> Option<String> {
        self.sheets.get(index).cloned()
    }

    fn render(&mut self, index: usize, scale: f32) -> Result<RgbaImage> {
        let mut options = look(&self.sheets[index]);
        options.width = (1800.0 * scale).clamp(200.0, 12_000.0) as u32;
        options.max_height = options.width.saturating_mul(3).min(16_000);
        let prepared = self.document.prepare(&options);
        let sheet = self.document.render_png_isolated(&self.sheets[index], &options, &prepared).map_err(|e| anyhow!(e))?;
        Ok(image::load_from_memory_with_format(&sheet.png, image::ImageFormat::Png)?.into_rgba8())
    }

    fn is_vector(&self) -> bool {
        true
    }
}

const MODEL: &str = "Model";

/// Không gian mô hình không có khổ giấy nên độ dày nét tính bằng milimét là vô nghĩa.
fn look(sheet: &str) -> cadrender::RenderOptions {
    let mut options = cadrender::RenderOptions::default();
    if sheet == MODEL {
        options.lineweight.policy = cadrender_core::LineweightPolicy::Hairline;
    }
    options
}

/// DXF và DWG (từ AutoCAD 2004).
pub fn drawing(path: &Path) -> Result<Box<dyn Pages>> {
    let fonts = cadrender::load_fonts(&cadrender::FontChoice::Auto).map_err(|e| anyhow!(e))?;
    let mut document = cadrender::Document::open(path, fonts).map_err(|e| anyhow!("{e}"))?;
    // Không gian mô hình không nằm trong danh sách trang in, mà nhiều bản vẽ chỉ có nó.
    let model = Layout { name: MODEL.to_owned(), block: document.scene.model, order: 0, handle: 0, viewports: Vec::new(), paper: Default::default() };
    document.scene.layouts.insert(0, model);
    // Bản vẽ hay có sẵn vài trang in còn trống; chỉ giữ trang có nét vẽ.
    let mut sheets: Vec<String> = document.sheets().into_iter().map(str::to_owned).collect();
    let drawn: Vec<String> = sheets.iter().filter(|s| {
        let options = cadrender::RenderOptions { width: 200, ..look(s) };
        document.render_png_isolated(s, &options, &document.prepare(&options)).is_ok_and(|p| !p.empty)
    }).cloned().collect();
    if !drawn.is_empty() {
        sheets = drawn;
    }
    if sheets.is_empty() {
        bail!("no sheet");
    }
    Ok(Box::new(Drawing { document, sheets }))
}

/// Phần PostScript và ảnh xem trước của file EPS có đầu nhị phân của DOS.
pub fn dos_eps(data: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    if !data.starts_with(&[0xc5, 0xd0, 0xd3, 0xc6]) {
        return None;
    }
    let number = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let part = |at: usize| data.get(number(at)?..number(at)?.checked_add(number(at + 4)?)?).filter(|p| !p.is_empty());
    Some((part(4)?, part(20).or_else(|| part(12))))
}

fn ghostscript() -> Option<PathBuf> {
    if cfg!(windows) {
        let roots = ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(|r| PathBuf::from(r).join("gs"));
        let mut found: Vec<PathBuf> = roots.flat_map(|r| std::fs::read_dir(r).into_iter().flatten().flatten()).flat_map(|v| ["gswin64c.exe", "gswin32c.exe"].map(|n| v.path().join("bin").join(n))).filter(|p| p.is_file()).collect();
        found.sort();
        found.pop()
    } else {
        ["/opt/homebrew/bin/gs", "/usr/local/bin/gs", "/usr/bin/gs", "/home/linuxbrew/.linuxbrew/bin/gs"].iter().map(PathBuf::from).find(|p| p.is_file())
    }
}

/// PostScript là một ngôn ngữ lập trình, nên chỉ vẽ được khi máy có Ghostscript.
pub fn postscript(path: &Path, options: &Options) -> Result<Box<dyn Pages>> {
    let Some(program) = ghostscript() else {
        bail!(tr("Install Ghostscript to see PostScript files; this one has no preview inside.", "Cần cài Ghostscript để xem file PostScript; file này không kèm sẵn ảnh xem trước."));
    };
    let output = TemporaryFile(temporary_file("view.pdf"));
    let mut command = Command::new(program);
    // `-dSAFER`: không cho file đọc hay ghi gì khác trên máy.
    command.args(["-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-dEPSCrop", "-sDEVICE=pdfwrite", "-o"]).arg(&output.0).arg(path);
    let mut child = platform::hide_window(&mut command).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().context("Ghostscript")?;
    let _job = KillOnClose::attach(&child);
    while child.try_wait()?.is_none() {
        if (options.canceled)() {
            let _ = child.kill();
            bail!("canceled");
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    if !output.0.is_file() {
        bail!(tr("The file is damaged.", "File bị hỏng."));
    }
    Ok(Box::new(Pdf::open(&output.0.clone(), Some(output))?))
}

/// Truyện tranh: mỗi chương là một trang ảnh.
pub struct Comic {
    book: fc_book::Book,
    pages: Vec<usize>,
}

impl Comic {
    pub fn new(book: fc_book::Book) -> Comic {
        use fc_book::blocks::{Piece, blocks};
        let picture = |chapter| blocks(&book, chapter).into_iter().flat_map(|b| b.pieces).find_map(|p| if let Piece::Image { resource, .. } = p { Some(resource) } else { None });
        let pages = book.chapters.iter().filter_map(picture).collect();
        Comic { book, pages }
    }
}

impl Pages for Comic {
    fn count(&self) -> usize {
        self.pages.len()
    }

    fn render(&mut self, index: usize, _scale: f32) -> Result<RgbaImage> {
        let page = &self.book.resources[self.pages[index]];
        Ok(image::load_from_memory(&page.data)?.into_rgba8())
    }
}
