//! Ghi PDF: Microsoft Edge (có sẵn trong Windows) hoặc Chrome dàn trang, sau đó thêm mục lục và thông tin sách.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary, text_string};

use crate::epub::first_picture;
use crate::html::{MOST_EMBEDDED, POLICY, contents, cover_is_shown, cover_page, internal_link, whole};
use crate::markup::escape;
use crate::model::plain_image;
use crate::{Book, BookError, Control, PageOptions};

/// Dàn trang một cuốn sách dày mất chừng nửa phút; quá mức này là trình duyệt bị treo.
const LIMIT: Duration = Duration::from_secs(600);

pub fn write(book: &Book, output: &Path, pages: &PageOptions, control: &Control) -> Result<()> {
    let mut document = if book.comic {
        comic(book, control)?
    } else {
        let folder = Folder::new()?;
        let printed = print(book, &folder.0, pages, control)?;
        Document::load(&printed).context("cannot read the printed PDF")?
    };
    control.step(0.92)?;
    describe(&mut document, book);
    outline(&mut document, book);
    document.save(output).with_context(|| format!("cannot write {}", output.display()))?;
    Ok(())
}

/// Thư mục tạm, tự xoá khi xong.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Result<Folder> {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("CtrlAltKit-book-{}-{unique:x}", std::process::id()));
        std::fs::create_dir(&path)?;
        Ok(Folder(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // Trình duyệt vừa thoát có thể còn giữ vài file trong chốc lát.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Safari không in ra file từ dòng lệnh được, nên trên máy Mac phải có một trình duyệt họ Chromium.
#[cfg(target_os = "macos")]
fn browser(_: &Path) -> Option<Command> {
    let home = std::env::var_os("HOME").map(|h| Path::new(&h).join("Applications"));
    let folders: Vec<PathBuf> = [Some(PathBuf::from("/Applications")), home].into_iter().flatten().collect();
    ["Google Chrome", "Microsoft Edge", "Chromium", "Brave Browser"]
        .iter()
        .flat_map(|name| folders.iter().map(move |f| f.join(format!("{name}.app/Contents/MacOS/{name}"))))
        .find(|p| p.is_file())
        .map(Command::new)
}

/// Firefox không in ra file từ dòng lệnh được, nên phải có một trình duyệt họ Chromium; trên Bazzite nó thường là Flatpak.
#[cfg(not(any(windows, target_os = "macos")))]
fn browser(folder: &Path) -> Option<Command> {
    let program = fc_model::programs::find(&["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "microsoft-edge", "brave-browser", "brave", "vivaldi"]);
    let packages = ["com.google.Chrome", "org.chromium.Chromium", "com.microsoft.Edge", "com.brave.Browser", "io.github.ungoogled_software.ungoogled_chromium", "com.vivaldi.Vivaldi"];
    program.map(Command::new).or_else(|| packages.iter().find_map(|id| fc_model::programs::flatpak(id, folder)))
}

#[cfg(windows)]
fn browser(_: &Path) -> Option<Command> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    for name in ["msedge.exe", "chrome.exe"] {
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            let key = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{name}");
            if let Some(path) = registry(root, &key).map(|p| PathBuf::from(p.trim_matches('"'))).filter(|p| p.is_file()) {
                return Some(Command::new(path));
            }
        }
    }
    let folders = ["ProgramFiles(x86)", "ProgramFiles"].iter().filter_map(std::env::var_os);
    folders.map(|f| Path::new(&f).join(r"Microsoft\Edge\Application\msedge.exe")).find(|p| p.is_file()).map(Command::new)
}

#[cfg(windows)]
fn registry(root: windows::Win32::System::Registry::HKEY, key: &str) -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::{HSTRING, w};
    let mut buffer = [0u16; 1024];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: `size` là số byte của `buffer`.
    let result = unsafe { RegGetValueW(root, &HSTRING::from(key), w!(""), RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size)) };
    (result == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1)]))
}

fn page_css(pages: &PageOptions) -> String {
    let (width, height) = pages.size;
    let margin = pages.margin;
    // `:where` có độ ưu tiên bằng không, nên kiểu chữ của sách luôn thắng.
    format!(
        "@page {{ size: {width}mm {height}mm; margin: {margin}mm; @bottom-center {{ content: counter(page); font: 8pt 'Segoe UI', sans-serif; color: #777; }} }}
@page cover {{ margin: 0; @bottom-center {{ content: none; }} }}
html {{ font-size: {size}pt; }} body {{ margin: 0; font-family: Cambria, 'Times New Roman', serif; font-size: {size}pt; line-height: 1.4; }}
:where(p) {{ text-align: justify; hyphens: auto; }} p {{ orphans: 2; widows: 2; }}
h1, h2, h3, h4, h5, h6 {{ break-after: avoid; break-inside: avoid; }} :where(h1, h2, h3, h4, h5, h6) {{ line-height: 1.25; }}
.fc-chapter {{ break-before: page; }} .fc-chapter:first-child {{ break-before: auto; }}
img, svg {{ max-width: 100% !important; max-height: {limit}mm !important; object-fit: contain; break-inside: avoid; }}
.fc-cover {{ page: cover; width: {width}mm; height: {full}mm; text-align: center; }} .fc-cover * {{ margin: 0 !important; padding: 0 !important; }} .fc-cover img, .fc-cover svg {{ display: block; width: {width}mm !important; height: {full}mm !important; max-height: none !important; object-fit: contain; }}
.fc-toc {{ break-before: page; }} .fc-toc ol {{ list-style: none; margin: 0; padding-left: 1.4em; }} .fc-toc > ol {{ padding: 0; }} .fc-toc li {{ margin: 0.25em 0; }}
a {{ color: #1a4f8b; text-decoration: none; }} table {{ border-collapse: collapse; }} tr {{ break-inside: avoid; }} :where(td, th) {{ padding: 0.15em 0.6em; vertical-align: top; text-align: left; }} pre {{ white-space: pre-wrap; }}",
        size = pages.text_size,
        limit = (height - 2.0 * margin - 2.0).max(20.0),
        full = height - 0.5,
    )
}

fn print(book: &Book, folder: &Path, pages: &PageOptions, control: &Control) -> Result<PathBuf> {
    let mut browser = browser(folder).ok_or(BookError::BrowserNotFound)?;
    let whole = whole(book, &|index| (index < book.resources.len()).then(|| format!("{PLACE}{index}.")));
    // Mục lục đứng ngay sau bìa.
    let has_cover = book.cover.is_some_and(|c| !cover_is_shown(book, c)) || cover_page(book);
    let end = whole.body.find("\n<div class=\"fc-chapter").filter(|_| has_cover).map_or(0, |at| at + 1);
    let (cover, chapters) = whole.body.split_at(end);
    let toc = if book.toc.len() > 1 {
        let title = crate::model::contents_title(&book.meta.language);
        format!("<div class=\"fc-toc\"><h2>{title}</h2>{}</div>\n", contents(book, &internal_link))
    } else {
        String::new()
    };
    let direction = if book.right_to_left { " dir=\"rtl\"" } else { "" };
    let page = format!(
        "<!DOCTYPE html>\n<html lang=\"{}\"{direction}><head><meta charset=\"utf-8\"/>\n{POLICY}\n<title>{}</title>\n<style>\n{}\n{}\n</style></head>\n<body>\n{cover}{toc}{chapters}</body></html>\n",
        escape(&book.meta.language),
        escape(&book.meta.title),
        page_css(pages),
        whole.css.replace("</", "<\\/"),
    );
    let source = folder.join("book.html");
    fill(&page, book, &mut std::io::BufWriter::new(std::fs::File::create(&source)?))?;
    let target = folder.join("book.pdf");
    control.step(0.55)?;

    let mut child = browser
        .args(["--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync", "--disable-background-networking", "--disable-component-update"])
        .args(["--no-pdf-header-footer", "--host-resolver-rules=MAP * ~NOTFOUND"])
        .arg(format!("--user-data-dir={}", folder.join("profile").display()))
        .arg(format!("--print-to-pdf={}", target.display()))
        .arg(&source)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("cannot start the browser")?;
    let started = Instant::now();
    // Không biết trước số trang, nên tiến độ chỉ tiến chậm dần về đích.
    let guess = 3.0 + book.chapters.iter().map(|c| c.body.content().len()).sum::<usize>() as f32 / 150_000.0;
    let mut finished: Option<Instant> = None;
    loop {
        let progress = 0.55 + 0.35 * (1.0 - (-started.elapsed().as_secs_f32() / guess).exp());
        if let Err(error) = control.step(progress) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        if finished.is_none() && child.try_wait()?.is_some() {
            finished = Some(Instant::now());
        }
        if finished.is_some() && is_complete(&target) {
            return Ok(target);
        }
        // Tiến trình đầu có khi chỉ khởi động tiến trình khác rồi thoát.
        if finished.is_some_and(|f| f.elapsed() > Duration::from_secs(20)) {
            bail!("the browser did not make a PDF");
        }
        if started.elapsed() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("the browser took too long");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Chỗ sẽ đặt ảnh hoặc phông chữ trong trang, theo sau là số thứ tự và dấu chấm.
const PLACE: &str = "fc-resource-";

/// Ghi trang với ảnh và phông chữ nhúng thẳng vào. Để chúng thành file riêng thì phải cho trang đọc `file:`, mà như vậy
/// là cho đọc cả ổ đĩa lẫn máy khác trong mạng. Ghi dần ra file nên sách nhiều ảnh không tốn thêm bộ nhớ.
fn fill(page: &str, book: &Book, target: &mut impl std::io::Write) -> Result<()> {
    let mut rest = page;
    let mut room = MOST_EMBEDDED;
    while let Some(start) = rest.find(PLACE) {
        target.write_all(&rest.as_bytes()[..start])?;
        rest = &rest[start + PLACE.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if let Some(resource) = rest[..digits].parse::<usize>().ok().and_then(|i| book.resources.get(i)).filter(|_| rest[digits..].starts_with('.')) {
            room = room.checked_sub(resource.data.len()).context("the pictures of this book are too large for one page")?;
            target.write_all(format!("data:{};base64,{}", resource.media_type, crate::encoding::to_base64(&resource.data)).as_bytes())?;
            rest = &rest[digits + 1..];
        }
    }
    target.write_all(rest.as_bytes())?;
    target.flush()?;
    Ok(())
}

fn is_complete(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|data| data.starts_with(b"%PDF") && data[data.len().saturating_sub(32)..].windows(5).any(|w| w == b"%%EOF"))
}

/// Truyện tranh: mỗi trang đúng bằng một ảnh, không cần dàn trang.
fn comic(book: &Book, control: &Control) -> Result<Document> {
    let mut document = Document::with_version("1.5");
    let parent = document.new_object_id();
    let mut kids: Vec<Object> = Vec::new();
    for (number, chapter) in book.chapters.iter().enumerate() {
        control.step(0.5 + 0.4 * number as f32 / book.chapters.len() as f32)?;
        let Some((data, media_type)) = first_picture(chapter).and_then(|r| plain_image(&book.resources[r])) else { continue };
        let Ok(picture) = image::load_from_memory(&data) else { continue };
        let (width, height) = (picture.width(), picture.height());
        let gray = !picture.color().has_color();
        let mut content = dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => i64::from(width), "Height" => i64::from(height), "BitsPerComponent" => 8 };
        // JPEG đưa nguyên vào PDF; ảnh khác thì nén không mất chất lượng.
        let stream = if media_type == "image/jpeg" && picture.color().channel_count() != 4 {
            content.set("ColorSpace", if gray { "DeviceGray" } else { "DeviceRGB" });
            content.set("Filter", "DCTDecode");
            Stream::new(content, data).with_compression(false)
        } else {
            content.set("ColorSpace", if gray { "DeviceGray" } else { "DeviceRGB" });
            let mut stream = Stream::new(content, if gray { picture.into_luma8().into_raw() } else { flat(picture) });
            stream.compress()?;
            stream
        };
        let image = document.add_object(stream);
        // Rộng cỡ trang A5 để mở ra là vừa mắt, tỉ lệ giữ nguyên.
        let (w, h) = (420.0, 420.0 * height as f32 / width as f32);
        let drawing = document.add_object(Stream::new(dictionary! {}, format!("q {w} 0 0 {h} 0 0 cm /I Do Q").into_bytes()));
        let page = dictionary! { "Type" => "Page", "Parent" => parent, "MediaBox" => vec![0.into(), 0.into(), w.into(), h.into()], "Contents" => drawing, "Resources" => dictionary! { "XObject" => dictionary! { "I" => image } } };
        kids.push(document.add_object(page).into());
    }
    let count = kids.len() as i64;
    document.objects.insert(parent, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }.into());
    let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => parent };
    if book.right_to_left {
        catalog.set("ViewerPreferences", dictionary! { "Direction" => "R2L" });
    }
    let root = document.add_object(catalog);
    document.trailer.set("Root", root);
    Ok(document)
}

/// Chỗ trong suốt thành màu trắng.
fn flat(picture: image::DynamicImage) -> Vec<u8> {
    picture.into_rgba8().pixels().flat_map(|p| [p[0], p[1], p[2]].map(|v| ((u32::from(v) * u32::from(p[3]) + 255 * (255 - u32::from(p[3]))) / 255) as u8)).collect()
}

fn describe(document: &mut Document, book: &Book) {
    let meta = &book.meta;
    let mut info = dictionary! { "Creator" => text_string("Ctrl-Alt-Kit") };
    for (key, value) in [("Title", &meta.title), ("Author", &meta.authors.join("; ")), ("Subject", &meta.description), ("Keywords", &meta.subjects.join(", "))] {
        if !value.is_empty() {
            info.set(key, text_string(value));
        }
    }
    let info = document.add_object(info);
    document.trailer.set("Info", info);
    if let Ok(catalog) = document.catalog_mut() {
        catalog.set("Lang", text_string(&meta.language));
    }
}

/// Mục lục ở khung bên trái trình đọc PDF, trỏ tới các điểm neo mà trình duyệt đã ghi.
fn outline(document: &mut Document, book: &Book) {
    if book.toc.is_empty() {
        return;
    }
    let pages: Vec<ObjectId> = document.page_iter().collect();
    let names = destinations(document);
    let mut items: Vec<(usize, String, Object)> = Vec::new();
    for entry in &book.toc {
        let target = if book.comic {
            pages.get(entry.chapter).map(|p| Object::Array(vec![(*p).into(), "Fit".into()]))
        } else {
            names.get(internal_link(entry)[1..].as_bytes()).cloned()
        };
        if let Some(target) = target {
            items.push((entry.level, entry.title.clone(), target));
        }
    }
    if items.is_empty() {
        return;
    }
    let root = document.new_object_id();
    let ids: Vec<ObjectId> = items.iter().map(|_| document.new_object_id()).collect();
    let mut parents: Vec<Option<usize>> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let mut parent = index.checked_sub(1);
        while let Some(candidate) = parent.filter(|p| items[*p].0 >= item.0) {
            parent = parents[candidate];
        }
        parents.push(parent);
    }
    let mut children: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
    parents.iter().enumerate().for_each(|(i, p)| children.entry(*p).or_default().push(i));
    let family = |of: Option<usize>, target: &mut Dictionary, open: bool| {
        if let Some(list) = children.get(&of) {
            target.set("First", ids[list[0]]);
            target.set("Last", ids[list[list.len() - 1]]);
            // Số âm: nhánh con đang gập lại.
            target.set("Count", if open { list.len() as i64 } else { -(list.len() as i64) });
        }
    };
    let mut top = dictionary! { "Type" => "Outlines" };
    family(None, &mut top, true);
    document.objects.insert(root, top.into());
    for (index, (_, title, target)) in items.into_iter().enumerate() {
        let mut item = dictionary! { "Title" => text_string(&title), "Parent" => parents[index].map_or(root, |p| ids[p]), "Dest" => target };
        let siblings = &children[&parents[index]];
        let place = siblings.iter().position(|s| *s == index).unwrap_or(0);
        if place > 0 {
            item.set("Prev", ids[siblings[place - 1]]);
        }
        if let Some(next) = siblings.get(place + 1) {
            item.set("Next", ids[*next]);
        }
        family(Some(index), &mut item, false);
        document.objects.insert(ids[index], item.into());
    }
    if let Ok(catalog) = document.catalog_mut() {
        catalog.set("Outlines", root);
        catalog.set("PageMode", "UseOutlines");
    }
}

fn destinations(document: &Document) -> BTreeMap<Vec<u8>, Object> {
    let mut names = BTreeMap::new();
    let Ok(catalog) = document.catalog() else { return names };
    let mut add = |name: &[u8], value: &Object| {
        let value = document.dereference(value).map_or(value, |(_, v)| v);
        let value = value.as_dict().ok().and_then(|d| d.get(b"D").ok()).unwrap_or(value);
        names.insert(name.to_vec(), value.clone());
    };
    if let Some(old) = catalog.get_deref(b"Dests", document).ok().and_then(|d| d.as_dict().ok()) {
        old.iter().for_each(|(name, value)| add(name, value));
    }
    let tree = catalog.get_deref(b"Names", document).ok().and_then(|n| n.as_dict().ok()?.get_deref(b"Dests", document).ok()?.as_dict().ok());
    let mut waiting: Vec<&Dictionary> = tree.into_iter().collect();
    let mut steps = 0;
    while let Some(node) = waiting.pop().filter(|_| steps < 100_000) {
        steps += 1;
        for pair in node.get_deref(b"Names", document).ok().and_then(|n| n.as_array().ok()).into_iter().flat_map(|n| n.chunks_exact(2)) {
            if let Ok(name) = pair[0].as_str() {
                add(name, &pair[1]);
            }
        }
        let kids = node.get_deref(b"Kids", document).ok().and_then(|k| k.as_array().ok());
        waiting.extend(kids.into_iter().flatten().filter_map(|k| document.dereference(k).ok()?.1.as_dict().ok()));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::tests::{reread, sample};
    use crate::markup::{find, parse_html, to_xhtml};

    #[test]
    fn printed_book_reads_back() {
        if browser(&std::env::temp_dir()).is_none() {
            eprintln!("no browser, skipped");
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("sách.pdf");
        let control = Control { progress: &|_| {}, canceled: &|| false };
        let mut book = sample();
        book.chapters[2].body.children.extend(parse_html("<p><img src=\"http://127.0.0.1:9/x.png\"/>x</p>"));
        write(&book, &path, &PageOptions::default(), &control).unwrap();
        let again = reread(crate::pdf::read(&path, &control).unwrap());
        assert_eq!((&again.meta.title, &again.meta.authors, again.meta.language.as_str()), (&book.meta.title, &book.meta.authors, "vi"));
        assert_eq!(again.toc.iter().map(|e| (e.level, e.title.as_str())).collect::<Vec<_>>(), book.toc.iter().map(|e| (e.level, e.title.as_str())).collect::<Vec<_>>());
        let text: String = again.chapters.iter().map(|c| to_xhtml(&c.body.children)).collect();
        for wanted in ["Đoạn thứ nhất, có số H<sub>2</sub>O và x<sup>2</sup>.", "<b>chào</b>", "日本語", "Trích dẫn", "https://example.com/?a=1&amp;b=2", ">Chương hai</h"] {
            assert!(text.contains(wanted), "{wanted}: {text}");
        }
        assert!(again.cover.is_some() || again.chapters.iter().any(|c| find(&c.body.children, "img").is_some()));
    }

    #[test]
    fn the_page_holds_its_pictures() {
        let book = sample();
        let mut page = Vec::new();
        fill("<img src=\"fc-resource-0.\"/>fc-resource-x fc-resource-99.", &book, &mut page).unwrap();
        let page = String::from_utf8(page).unwrap();
        assert!(page.starts_with("<img src=\"data:image/") && page.ends_with("\"/>x 99."), "{page}");
        // Một ảnh lớn được nhắc lại hàng nghìn lần thì không được ghi đầy ổ đĩa.
        let mut book = book;
        book.resources[0].data = vec![0; MOST_EMBEDDED + 1];
        assert!(fill("fc-resource-0.", &book, &mut std::io::sink()).is_err());
        assert!(crate::html::write(&book).is_err());
    }

    #[test]
    fn printing_stops_when_canceled() {
        let folder = tempfile::tempdir().unwrap();
        let control = Control { progress: &|_| {}, canceled: &|| true };
        let error = write(&sample(), &folder.path().join("x.pdf"), &PageOptions::default(), &control).unwrap_err();
        assert!(matches!(error.downcast_ref(), Some(BookError::Canceled | BookError::BrowserNotFound)));
    }
}
