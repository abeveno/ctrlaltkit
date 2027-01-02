//! Chú thích trên ảnh: mô tả bằng dữ liệu, vẽ qua SVG nên hình xem trước và hình lưu ra giống hệt nhau.

use std::fmt::Write;
use std::sync::{Arc, OnceLock};

use image::{Rgba, RgbaImage, imageops};
use resvg::{tiny_skia, usvg};
use serde::{Deserialize, Serialize};

pub type Point = [f32; 2];
pub type Color = [u8; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Rectangle,
    Rounded,
    Ellipse,
    Line,
    Arrow,
    DoubleArrow,
    Pencil,
    Polyline,
    Polygon,
    Bracket,
    /// Bút dạ quang vẽ tay.
    Marker,
    /// Ô dạ quang chữ nhật.
    Highlight,
    Text,
    /// Hộp thoại có đuôi; đuôi chỉ tới `points[0]`.
    Callout,
    Step,
    Blur,
    Pixelate,
    Image,
}

impl Kind {
    /// Hình được xác định bằng danh sách điểm thay vì khung chữ nhật.
    pub fn has_points(self) -> bool {
        matches!(self, Kind::Pencil | Kind::Polyline | Kind::Polygon | Kind::Marker)
    }

    pub fn is_line(self) -> bool {
        matches!(self, Kind::Line | Kind::Arrow | Kind::DoubleArrow)
    }

    pub fn has_text(self) -> bool {
        matches!(self, Kind::Text | Kind::Callout | Kind::Step)
    }

    /// Kết quả phụ thuộc vào ảnh nằm dưới.
    pub fn reads_background(self) -> bool {
        matches!(self, Kind::Marker | Kind::Highlight | Kind::Blur | Kind::Pixelate)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dash {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub color: Color,
    pub fill: Option<Color>,
    pub width: f32,
    pub dash: Dash,
    /// Viền trắng quanh nét để nổi trên mọi nền.
    pub outline: bool,
    pub shadow: bool,
    pub opacity: f32,
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    /// Cường độ làm mờ hoặc cỡ ô vuông.
    pub strength: f32,
}

/// Font không chân có sẵn của từng hệ điều hành.
const SANS: &str = if cfg!(windows) { "Segoe UI" } else if cfg!(target_os = "macos") { "Helvetica Neue" } else { "Noto Sans" };

impl Default for Style {
    fn default() -> Self {
        Style {
            color: [0xe5, 0x2b, 0x2b, 255],
            fill: None,
            width: 4.0,
            dash: Dash::Solid,
            outline: false,
            shadow: false,
            opacity: 1.0,
            font: SANS.into(),
            size: 24.0,
            bold: false,
            italic: false,
            strength: 10.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub kind: Kind,
    pub a: Point,
    pub b: Point,
    #[serde(default)]
    pub points: Vec<Point>,
    pub style: Style,
    #[serde(default)]
    pub text: String,
    /// PNG của ảnh chèn vào.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "png_text")]
    pub image: Option<Arc<Vec<u8>>>,
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    Arc::clone(FONTS.get_or_init(|| {
        let mut database = usvg::fontdb::Database::new();
        database.load_system_fonts();
        // Bản Linux mang theo font của mình, vì mỗi bản phân phối cài một bộ font khác nhau.
        #[cfg(not(any(windows, target_os = "macos")))]
        if let Some(folder) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("fonts"))) {
            database.load_fonts_dir(folder);
        }
        database.set_sans_serif_family(SANS);
        Arc::new(database)
    }))
}

/// Nạp trước font ở luồng nền, để lần gõ chữ đầu tiên không bị khựng.
pub fn preload_fonts() {
    std::thread::spawn(fonts);
}

pub fn font_families() -> Vec<String> {
    let mut names: Vec<String> =
        fonts().faces().filter_map(|f| f.families.first().map(|(name, _)| name.clone())).collect();
    names.sort();
    names.dedup();
    names
}

fn escape(text: &str) -> String {
    text.chars()
        .filter(|c| *c >= ' ' || *c == '\t')
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            c => c.to_string(),
        })
        .collect()
}

fn paint(name: &str, color: Color) -> String {
    let [r, g, b, a] = color;
    format!("{name}=\"rgb({r},{g},{b})\" {name}-opacity=\"{:.3}\"", a as f32 / 255.0)
}

/// Chữ đen hay trắng dễ đọc hơn trên nền này.
pub fn contrast(color: Color) -> Color {
    let light = 0.299 * color[0] as f32 + 0.587 * color[1] as f32 + 0.114 * color[2] as f32;
    if light > 150.0 { [20, 20, 20, 255] } else { [255, 255, 255, 255] }
}

fn text_svg(text: &str, x: f32, y: f32, anchor: &str, color: Color, style: &Style) -> String {
    let mut out = String::new();
    let halo = if style.outline {
        let [r, g, b, _] = contrast(color);
        format!("stroke=\"rgb({r},{g},{b})\" stroke-width=\"{}\" stroke-linejoin=\"round\" paint-order=\"stroke\"", style.size * 0.14)
    } else {
        String::new()
    };
    for (index, line) in text.lines().enumerate() {
        let _ = write!(
            out,
            "<text xml:space=\"preserve\" x=\"{x}\" y=\"{}\" text-anchor=\"{anchor}\" font-family=\"'{}', 'Segoe UI', 'Segoe UI Emoji', 'Apple Color Emoji', sans-serif\" font-size=\"{}\" font-weight=\"{}\" font-style=\"{}\" {} {halo}>{}</text>",
            y + style.size * (0.92 + index as f32 * LINE),
            escape(&style.font),
            style.size,
            if style.bold { 700 } else { 400 },
            if style.italic { "italic" } else { "normal" },
            paint("fill", color),
            escape(line),
        );
    }
    out
}

const LINE: f32 = 1.3;

/// Kích thước khối chữ.
pub fn measure(text: &str, style: &Style) -> (f32, f32) {
    let height = text.lines().count().max(1) as f32 * style.size * LINE;
    // Chữ cuối dòng có dấu cách vẫn phải tính, nên thêm một dấu chấm vô hình rồi trừ đi thì phức tạp hơn lợi ích.
    let svg = document(4096.0, 4096.0, &text_svg(text, 0.0, 0.0, "start", [0, 0, 0, 255], &Style { outline: false, ..style.clone() }));
    let width = usvg::Tree::from_str(&svg, &options()).map_or(0.0, |tree| tree.root().abs_bounding_box().right().min(4096.0));
    (width.max(style.size * 0.4), height)
}

fn options() -> usvg::Options<'static> {
    usvg::Options { fontdb: fonts(), ..Default::default() }
}

fn document(width: f32, height: f32, body: &str) -> String {
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{width}\" height=\"{height}\">{body}</svg>")
}

/// Vẽ SVG ra điểm ảnh nhân sẵn alpha.
pub fn render_svg(width: u32, height: u32, scale: f32, body: &str) -> Option<tiny_skia::Pixmap> {
    let mut pixmap = tiny_skia::Pixmap::new(width.max(1), height.max(1))?;
    let tree = usvg::Tree::from_str(&document(width as f32 / scale, height as f32 / scale, body), &options()).ok()?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(pixmap)
}

pub fn to_image(pixmap: &tiny_skia::Pixmap) -> RgbaImage {
    let mut rgba = Vec::with_capacity(pixmap.data().len());
    for pixel in pixmap.pixels() {
        let c = pixel.demultiply();
        rgba.extend([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    RgbaImage::from_raw(pixmap.width(), pixmap.height(), rgba).expect("đúng kích thước")
}

fn list(points: &[Point]) -> String {
    points.iter().map(|p| format!("{:.2},{:.2} ", p[0], p[1])).collect()
}

/// Đường cong mượt qua các điểm vẽ tay.
fn smooth(points: &[Point]) -> String {
    let Some(first) = points.first() else { return String::new() };
    let mut path = format!("M{:.2} {:.2}", first[0], first[1]);
    if points.len() == 1 {
        path.push_str("h0.01");
    }
    for pair in points.windows(2) {
        let middle = [(pair[0][0] + pair[1][0]) / 2.0, (pair[0][1] + pair[1][1]) / 2.0];
        let _ = write!(path, " Q{:.2} {:.2} {:.2} {:.2}", pair[0][0], pair[0][1], middle[0], middle[1]);
    }
    let last = points[points.len() - 1];
    let _ = write!(path, " L{:.2} {:.2}", last[0], last[1]);
    path
}

impl Object {
    pub fn new(kind: Kind, a: Point, style: Style) -> Self {
        Object { kind, a, b: a, points: Vec::new(), style, text: String::new(), image: None }
    }

    /// Khung chữ nhật đã sắp thứ tự: trái, trên, phải, dưới.
    pub fn frame(&self) -> [f32; 4] {
        if self.kind.has_points() && !self.points.is_empty() {
            let mut frame = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for p in &self.points {
                frame = [frame[0].min(p[0]), frame[1].min(p[1]), frame[2].max(p[0]), frame[3].max(p[1])];
            }
            return frame;
        }
        [self.a[0].min(self.b[0]), self.a[1].min(self.b[1]), self.a[0].max(self.b[0]), self.a[1].max(self.b[1])]
    }

    /// Vùng thật sự có nét vẽ, gồm bề dày, mũi tên, bóng và đuôi.
    fn extent(&self) -> [f32; 4] {
        let [mut l, mut t, mut r, mut b] = self.frame();
        if self.kind == Kind::Callout {
            if let Some(p) = self.points.first() {
                (l, t, r, b) = (l.min(p[0]), t.min(p[1]), r.max(p[0]), b.max(p[1]));
            }
        }
        if self.kind.reads_background() && self.kind != Kind::Marker {
            return [l, t, r, b];
        }
        let mut margin = self.style.width * if self.kind.is_line() { 4.5 } else { 1.0 } + 3.0;
        if self.kind.has_text() {
            margin += self.style.size * 0.4;
        }
        if self.style.shadow {
            margin += 12.0;
        }
        [l - margin, t - margin, r + margin, b + margin]
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        for p in [&mut self.a, &mut self.b].into_iter().chain(&mut self.points) {
            p[0] += dx;
            p[1] += dy;
        }
    }

    /// Đưa khung sang vị trí mới, kéo giãn các điểm theo.
    pub fn set_frame(&mut self, frame: [f32; 4]) {
        let old = self.frame();
        let map = |p: Point| {
            let axis = |v: f32, i: usize| {
                let size = old[i + 2] - old[i];
                let ratio = if size.abs() < 0.001 { 0.0 } else { (v - old[i]) / size };
                frame[i] + ratio * (frame[i + 2] - frame[i])
            };
            [axis(p[0], 0), axis(p[1], 1)]
        };
        self.a = map(self.a);
        self.b = map(self.b);
        if self.kind.has_points() {
            self.points.iter_mut().for_each(|p| *p = map(*p));
        }
    }

    /// Chữ, hộp thoại và số thứ tự tự tính kích thước theo nội dung.
    pub fn fit_text(&mut self) {
        let size = self.style.size;
        match self.kind {
            Kind::Text | Kind::Callout => {
                let (width, height) = measure(&self.text, &self.style);
                let pad = self.padding();
                self.b = [self.a[0] + width + pad * 2.0, self.a[1] + height + pad];
            }
            Kind::Step => {
                let diameter = (size * 1.7).max(measure(&self.text, &self.style).0 + size * 0.7);
                self.b = [self.a[0] + diameter, self.a[1] + diameter];
            }
            _ => {}
        }
    }

    fn padding(&self) -> f32 {
        if self.kind == Kind::Callout || self.style.fill.is_some() { self.style.size * 0.45 } else { 0.0 }
    }

    /// Con trỏ có chạm vào hình không.
    pub fn hit(&self, p: Point, tolerance: f32) -> bool {
        let [l, t, r, b] = self.frame();
        let near = tolerance + self.style.width / 2.0;
        let to_segment = |a: Point, b: Point| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let length = dx * dx + dy * dy;
            let k = if length == 0.0 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0.0, 1.0) };
            (p[0] - a[0] - k * dx).hypot(p[1] - a[1] - k * dy)
        };
        if self.kind.is_line() {
            return to_segment(self.a, self.b) <= near;
        }
        if self.kind.has_points() {
            if self.points.len() == 1 {
                return to_segment(self.points[0], self.points[0]) <= near;
            }
            return self.points.windows(2).any(|w| to_segment(w[0], w[1]) <= near)
                || (self.kind == Kind::Polygon && self.style.fill.is_some() && p[0] >= l && p[0] <= r && p[1] >= t && p[1] <= b);
        }
        let inside = p[0] >= l - near && p[0] <= r + near && p[1] >= t - near && p[1] <= b + near;
        let hollow = matches!(self.kind, Kind::Rectangle | Kind::Rounded | Kind::Ellipse | Kind::Bracket) && self.style.fill.is_none();
        // Hình rỗng chỉ bắt ở viền, để bấm được vào hình nằm bên trong.
        inside && !(hollow && p[0] > l + near && p[0] < r - near && p[1] > t + near && p[1] < b - near)
    }

    fn svg(&self) -> String {
        let style = &self.style;
        let [l, t, r, b] = self.frame();
        let (w, h) = (r - l, b - t);
        let width = style.width.max(0.0);
        let dash = match style.dash {
            Dash::Solid => String::new(),
            Dash::Dashed => format!("stroke-dasharray=\"{} {}\"", width * 3.0, width * 2.2),
            Dash::Dotted => format!("stroke-dasharray=\"0.01 {}\"", width * 2.0),
        };
        let fill = style.fill.map_or("fill=\"none\"".to_owned(), |c| paint("fill", c));
        let stroke_with = |color: Color, width: f32| format!("{} stroke-width=\"{width}\" stroke-linecap=\"round\" stroke-linejoin=\"round\" {dash}", paint("stroke", color));
        let stroke = stroke_with(style.color, width);

        let shape = |stroke: &str, fill: &str| -> String {
            match self.kind {
                Kind::Rectangle => format!("<rect x=\"{l}\" y=\"{t}\" width=\"{w}\" height=\"{h}\" {fill} {}/>", stroke.replace("stroke-linejoin=\"round\"", "")),
                Kind::Rounded => format!("<rect x=\"{l}\" y=\"{t}\" width=\"{w}\" height=\"{h}\" rx=\"{}\" {fill} {stroke}/>", (w.min(h) * 0.2).min(24.0)),
                Kind::Ellipse => format!("<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\" {fill} {stroke}/>", l + w / 2.0, t + h / 2.0, w / 2.0, h / 2.0),
                Kind::Pencil => format!("<path d=\"{}\" fill=\"none\" {stroke}/>", smooth(&self.points)),
                Kind::Polyline => format!("<polyline points=\"{}\" fill=\"none\" {stroke}/>", list(&self.points)),
                Kind::Polygon => format!("<polygon points=\"{}\" {fill} {stroke}/>", list(&self.points)),
                Kind::Bracket => {
                    let arm = (w * 0.5).min(h * 0.25).max(2.0);
                    // Kéo sang trái thì ngoặc mở về bên trái.
                    let (spine, end) = if self.b[0] >= self.a[0] { (l, l + arm) } else { (r, r - arm) };
                    format!("<path d=\"M{end} {t} H{spine} V{b} H{end}\" fill=\"none\" {stroke}/>")
                }
                _ => String::new(),
            }
        };

        let body = match self.kind {
            Kind::Line | Kind::Arrow | Kind::DoubleArrow => {
                let halo = contrast(style.color);
                let mut out = String::new();
                if style.outline {
                    out += &self.line_svg(&stroke_with(halo, width + 4.0), &format!("{} {}", paint("fill", halo), stroke_with(halo, 4.0)));
                }
                out + &self.line_svg(&stroke, &paint("fill", style.color))
            }
            Kind::Text => {
                let mut out = String::new();
                if let Some(color) = style.fill {
                    let _ = write!(out, "<rect x=\"{l}\" y=\"{t}\" width=\"{w}\" height=\"{h}\" rx=\"4\" {}/>", paint("fill", color));
                }
                let pad = self.padding();
                out + &text_svg(&self.text, l + pad, t + pad / 2.0, "start", style.color, style)
            }
            Kind::Callout => {
                let color = style.fill.unwrap_or([255, 255, 255, 255]);
                let pad = self.padding();
                format!(
                    "<path d=\"{}\" {} {stroke}/>{}",
                    self.callout_path(),
                    paint("fill", color),
                    text_svg(&self.text, l + pad, t + pad / 2.0, "start", contrast(color), &Style { outline: false, ..style.clone() })
                )
            }
            Kind::Step => {
                let text = Style { bold: true, outline: false, ..style.clone() };
                format!(
                    "<circle cx=\"{0}\" cy=\"{1}\" r=\"{2}\" {3} stroke=\"white\" stroke-width=\"{4}\"/>{5}",
                    l + w / 2.0,
                    t + h / 2.0,
                    w / 2.0,
                    paint("fill", style.color),
                    (style.size * 0.09).max(1.0),
                    text_svg(&self.text, l + w / 2.0, t + h / 2.0 - style.size * 0.56, "middle", contrast(style.color), &text)
                )
            }
            Kind::Image => {
                use std::fmt::Write;
                let mut data = String::new();
                if let Some(png) = &self.image {
                    let _ = write!(data, "data:image/png;base64,{}", base64(png));
                }
                format!("<image x=\"{l}\" y=\"{t}\" width=\"{w}\" height=\"{h}\" preserveAspectRatio=\"none\" xlink:href=\"{data}\"/>")
            }
            Kind::Marker => format!("<path d=\"{}\" fill=\"none\" stroke=\"black\" stroke-width=\"{width}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>", smooth(&self.points)),
            Kind::Highlight | Kind::Blur | Kind::Pixelate => String::new(),
            _ => {
                let mut out = String::new();
                if style.outline {
                    out += &shape(&stroke_with(contrast(style.color), width + 4.0), "fill=\"none\"");
                }
                out + &shape(&stroke, &fill)
            }
        };
        let filter = if style.shadow {
            "<filter id=\"s\" x=\"-50%\" y=\"-50%\" width=\"200%\" height=\"200%\"><feDropShadow dx=\"2\" dy=\"3\" stdDeviation=\"2.5\" flood-opacity=\"0.55\"/></filter>"
        } else {
            ""
        };
        // Nét thẳng đứng hoặc nằm ngang có khung rộng 0, khiến bộ lọc tính theo khung bị bỏ qua: thêm hình trong suốt.
        let anchor = if style.shadow { format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"black\" fill-opacity=\"0.001\"/>", l - 1.0, t - 1.0, w + 2.0, h + 2.0) } else { String::new() };
        let reference = if style.shadow { "filter=\"url(#s)\"" } else { "" };
        format!("{filter}<g opacity=\"{:.3}\" {reference}>{anchor}{body}</g>", style.opacity.clamp(0.0, 1.0))
    }

    fn line_svg(&self, stroke: &str, fill: &str) -> String {
        let (a, b) = (self.a, self.b);
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        let head = (self.style.width * 4.5).max(14.0).min(length * 0.9);
        let mut out = String::new();
        let (mut from, mut to) = (a, b);
        if length > 0.5 {
            let u = [(b[0] - a[0]) / length, (b[1] - a[1]) / length];
            let mut tip = |tip: Point, direction: f32| {
                let base = [tip[0] - u[0] * head * direction, tip[1] - u[1] * head * direction];
                let notch = [tip[0] - u[0] * head * 0.78 * direction, tip[1] - u[1] * head * 0.78 * direction];
                let side = head * 0.42;
                let _ = write!(
                    out,
                    "<polygon points=\"{}\" {fill}/>",
                    list(&[tip, [base[0] - u[1] * side, base[1] + u[0] * side], notch, [base[0] + u[1] * side, base[1] - u[0] * side]])
                );
                notch
            };
            if self.kind != Kind::Line {
                to = tip(b, 1.0);
            }
            if self.kind == Kind::DoubleArrow {
                from = tip(a, -1.0);
            }
        }
        let _ = write!(out, "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" {stroke}/>", from[0], from[1], to[0], to[1]);
        out
    }

    fn callout_path(&self) -> String {
        let [l, t, r, b] = self.frame();
        let radius = 8f32.min((r - l) / 2.0).min((b - t) / 2.0);
        let center = [(l + r) / 2.0, (t + b) / 2.0];
        let tail = self.points.first().copied().unwrap_or(center);
        let inside = tail[0] >= l && tail[0] <= r && tail[1] >= t && tail[1] <= b;
        let (w, h) = ((r - l).max(1.0), (b - t).max(1.0));
        let (dx, dy) = ((tail[0] - center[0]) / w, (tail[1] - center[1]) / h);
        let half = (w.min(h) * 0.18).clamp(4.0, 16.0);
        let along_x = |x: f32| x.clamp(l + radius + half, (r - radius - half).max(l + radius + half));
        let along_y = |y: f32| y.clamp(t + radius + half, (b - radius - half).max(t + radius + half));
        let spike = |side: u8| -> String {
            if inside {
                return String::new();
            }
            let vertical = dy.abs() >= dx.abs();
            let (x, y) = (along_x(tail[0]), along_y(tail[1]));
            match side {
                0 if vertical && dy < 0.0 => format!("L{} {t} L{} {} L{} {t}", x - half, tail[0], tail[1], x + half),
                1 if !vertical && dx > 0.0 => format!("L{r} {} L{} {} L{r} {}", y - half, tail[0], tail[1], y + half),
                2 if vertical && dy >= 0.0 => format!("L{} {b} L{} {} L{} {b}", x + half, tail[0], tail[1], x - half),
                3 if !vertical && dx <= 0.0 => format!("L{l} {} L{} {} L{l} {}", y + half, tail[0], tail[1], y - half),
                _ => String::new(),
            }
        };
        format!(
            "M{} {t} {} L{} {t} Q{r} {t} {r} {} {} L{r} {} Q{r} {b} {} {b} {} L{} {b} Q{l} {b} {l} {} {} L{l} {} Q{l} {t} {} {t} Z",
            l + radius, spike(0), r - radius, t + radius, spike(1), b - radius, r - radius, spike(2), l + radius, b - radius, spike(3), t + radius, l + radius
        )
    }

    /// Mảnh ảnh cần chồng lên `background`: vị trí và điểm ảnh.
    pub fn patch(&self, background: &RgbaImage) -> Option<(i32, i32, RgbaImage)> {
        let [l, t, r, b] = self.extent();
        let clamp = |v: f32, max: u32| (v as i64).clamp(0, max as i64) as i32;
        let (x0, y0) = (clamp(l.floor(), background.width()), clamp(t.floor(), background.height()));
        let (x1, y1) = (clamp(r.ceil(), background.width()), clamp(b.ceil(), background.height()));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (width, height) = ((x1 - x0) as u32, (y1 - y0) as u32);
        let crop = || imageops::crop_imm(background, x0 as u32, y0 as u32, width, height).to_image();
        let multiply = |image: &mut RgbaImage| {
            let color = self.style.color;
            for pixel in image.pixels_mut() {
                for i in 0..3 {
                    pixel[i] = (pixel[i] as u32 * color[i] as u32 / 255) as u8;
                }
            }
        };
        let image = match self.kind {
            Kind::Blur => crate::effects::blur(&crop(), self.style.strength.max(1.0)),
            Kind::Pixelate => crate::effects::pixelate(&crop(), self.style.strength.max(2.0) as u32),
            Kind::Highlight => {
                let mut image = crop();
                multiply(&mut image);
                image
            }
            _ => {
                let body = format!("<g transform=\"translate({} {})\">{}</g>", -x0, -y0, self.svg());
                let drawn = to_image(&render_svg(width, height, 1.0, &body)?);
                if self.kind != Kind::Marker {
                    drawn
                } else {
                    let mut image = crop();
                    multiply(&mut image);
                    for (pixel, mask) in image.pixels_mut().zip(drawn.pixels()) {
                        pixel[3] = (pixel[3] as u32 * mask[3] as u32 / 255) as u8;
                    }
                    image
                }
            }
        };
        Some((x0, y0, image))
    }
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let value = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= chunk.len() { TABLE[(value >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut value, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        let digit = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        value = value << 6 | digit as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((value >> bits) as u8);
        }
    }
    Some(out)
}

/// Ảnh chèn được lưu dạng base64 trong JSON.
mod png_text {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(image: &Option<Arc<Vec<u8>>>, serializer: S) -> Result<S::Ok, S::Error> {
        image.as_ref().map(|data| base64(data)).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Arc<Vec<u8>>>, D::Error> {
        let text = Option::<String>::deserialize(deserializer)?;
        text.map(|t| unbase64(&t).map(Arc::new).ok_or_else(|| D::Error::custom("invalid image"))).transpose()
    }
}

/// Gộp mọi chú thích vào ảnh.
pub fn flatten(base: &RgbaImage, objects: &[Object]) -> RgbaImage {
    let mut image = base.clone();
    for object in objects {
        if let Some((x, y, patch)) = object.patch(&image) {
            if object.kind.reads_background() && object.kind != Kind::Marker {
                imageops::replace(&mut image, &patch, x as i64, y as i64);
            } else {
                imageops::overlay(&mut image, &patch, x as i64, y as i64);
            }
        }
    }
    image
}

/// SVG của riêng một hình, để ghép vào giao diện nổi.
pub fn object_svg(object: &Object) -> String {
    object.svg()
}

/// Lớp chú thích trong suốt, dùng để phủ lên video.
pub fn layer(width: u32, height: u32, objects: &[Object]) -> RgbaImage {
    flatten(&RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 0])), objects)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> RgbaImage {
        RgbaImage::from_fn(200, 120, |x, _| if x % 2 == 0 { Rgba([255, 255, 255, 255]) } else { Rgba([0, 0, 0, 255]) })
    }

    fn object(kind: Kind) -> Object {
        let mut object = Object::new(kind, [40.0, 30.0], Style::default());
        object.b = [140.0, 90.0];
        object
    }

    #[test]
    fn every_kind_draws_something() {
        let base = canvas();
        let png = {
            let mut bytes = std::io::Cursor::new(Vec::new());
            RgbaImage::from_pixel(8, 8, Rgba([0, 200, 0, 255])).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            bytes.into_inner()
        };
        use Kind::*;
        for kind in [Rectangle, Rounded, Ellipse, Line, Arrow, DoubleArrow, Pencil, Polyline, Polygon, Bracket, Marker, Highlight, Text, Callout, Step, Blur, Pixelate, Image] {
            for shadow in [false, true] {
                let mut item = object(kind);
                item.style.shadow = shadow;
                item.style.outline = shadow;
                item.points = vec![[50.0, 40.0], [90.0, 80.0], [130.0, 50.0]];
                item.text = "7 Chữ Việt <&>".into();
                item.image = Some(Arc::new(png.clone()));
                item.fit_text();
                let result = flatten(&base, &[item]);
                assert_eq!(result.dimensions(), base.dimensions());
                let changed = result.pixels().zip(base.pixels()).filter(|(a, b)| a != b).count();
                assert!(changed > 100, "{kind:?} shadow={shadow}: {changed}");
            }
        }
    }

    #[test]
    fn vertical_line_keeps_its_shadow() {
        let mut line = object(Kind::Line);
        line.b = [40.0, 90.0];
        line.style.shadow = true;
        assert!(flatten(&canvas(), &[line]).get_pixel(40, 60)[0] > 200);
    }

    #[test]
    fn objects_outside_are_ignored() {
        let mut far = object(Kind::Rectangle);
        far.translate(5000.0, -9000.0);
        assert_eq!(flatten(&canvas(), &[far]), canvas());
    }

    #[test]
    fn frames_and_hits() {
        let mut pencil = object(Kind::Pencil);
        pencil.points = vec![[0.0, 0.0], [10.0, 20.0]];
        pencil.set_frame([100.0, 100.0, 120.0, 140.0]);
        assert_eq!(pencil.points, [[100.0, 100.0], [120.0, 140.0]]);
        let hollow = object(Kind::Rectangle);
        assert!(hollow.hit([41.0, 60.0], 3.0));
        assert!(!hollow.hit([90.0, 60.0], 3.0));
        let filled = Object { style: Style { fill: Some([0, 0, 0, 255]), ..Style::default() }, ..hollow };
        assert!(filled.hit([90.0, 60.0], 3.0));
        assert!(object(Kind::Arrow).hit([90.0, 60.0], 3.0));
        assert!(!object(Kind::Arrow).hit([50.0, 85.0], 3.0));
    }

    #[test]
    fn text_size_follows_the_content() {
        let style = Style::default();
        let (short, one) = measure("a", &style);
        let (long, two) = measure("a much longer line\nb", &style);
        assert!(long > short * 4.0 && two > one * 1.9);
    }

    #[test]
    fn base64_padding() {
        for length in 0..9u8 {
            let data: Vec<u8> = (0..length).map(|v| v.wrapping_mul(77)).collect();
            assert_eq!(unbase64(&base64(&data)).unwrap(), data);
        }
        assert_eq!((base64(b"a"), base64(b"ab"), base64(b"abc")), ("YQ==".into(), "YWI=".into(), "YWJj".into()));
    }
}
