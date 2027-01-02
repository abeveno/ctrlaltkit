//! Ghép, tách, nén, khoá và nhận dạng chữ cho PDF.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_capture::{effects, tr};
use image::{DynamicImage, GrayImage, ImageFormat, RgbImage};
use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use crate::Control;
use crate::output::{Draft, beside};

pub fn open(path: &Path) -> Result<Document> {
    let document = Document::load(path).with_context(|| format!("{} {}", tr("Cannot read", "Không đọc được"), path.display()))?;
    // lopdf mở được PDF chỉ khoá quyền sửa, nhưng đọc sót nội dung trang mà không báo lỗi.
    if document.is_encrypted() || document.was_encrypted() {
        bail!("{}: {}", path.display(), tr("the PDF is protected (password or editing restrictions)", "PDF bị khoá (có mật khẩu hoặc cấm chỉnh sửa)"));
    }
    Ok(document)
}

/// Dựng PDF mới bằng cách chép trang từ các PDF khác, kèm mọi thứ trang ấy dùng tới.
pub struct Builder {
    document: Document,
    pages_id: ObjectId,
    pages: Vec<ObjectId>,
    fields: Vec<Object>,
    form: Option<Dictionary>,
    bookmarks: Vec<(String, ObjectId)>,
}

impl Default for Builder {
    fn default() -> Self {
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        Builder { document, pages_id, pages: Vec::new(), fields: Vec::new(), form: None, bookmarks: Vec::new() }
    }
}

struct Copier<'a> {
    source: &'a Document,
    target: &'a mut Document,
    known: HashMap<ObjectId, ObjectId>,
    /// Trang không được chọn: liên kết tới chúng thành rỗng, không kéo cả tài liệu theo.
    foreign: Vec<ObjectId>,
    /// Đã cấp số mới nhưng chưa chép: số cũ, số mới.
    waiting: Vec<(ObjectId, ObjectId)>,
}

impl Copier<'_> {
    fn copy(&mut self, object: &Object) -> Object {
        match object {
            Object::Reference(id) => {
                if self.foreign.binary_search(id).is_ok() {
                    return Object::Null;
                }
                if let Some(known) = self.known.get(id) {
                    return Object::Reference(*known);
                }
                if self.source.get_object(*id).is_err() {
                    return Object::Null;
                }
                let new = self.target.new_object_id();
                self.known.insert(*id, new);
                // Chép sau chứ không đi sâu ngay: chuỗi tham chiếu dài làm tràn ngăn xếp.
                self.waiting.push((*id, new));
                Object::Reference(new)
            }
            Object::Array(items) => Object::Array(items.iter().map(|o| self.copy(o)).collect()),
            Object::Dictionary(dictionary) => Object::Dictionary(self.dictionary(dictionary)),
            Object::Stream(stream) => {
                let mut copy = stream.clone();
                copy.dict = self.dictionary(&stream.dict);
                Object::Stream(copy)
            }
            other => other.clone(),
        }
    }

    fn dictionary(&mut self, dictionary: &Dictionary) -> Dictionary {
        let mut copy = Dictionary::new();
        dictionary.iter().for_each(|(key, value)| copy.set(key.clone(), self.copy(value)));
        copy
    }

    /// Chép mọi đối tượng đã được nhắc tới, kể cả những cái chúng nhắc tới.
    fn finish(&mut self) {
        while let Some((old, new)) = self.waiting.pop() {
            let copy = self.source.get_object(old).map_or(Object::Null, |object| self.copy(object));
            self.target.objects.insert(new, copy);
        }
    }
}

/// Thuộc tính mà trang được thừa hưởng từ các nút cha.
fn inherited(document: &Document, page: &Dictionary, key: &[u8]) -> Option<Object> {
    let mut node = page;
    for _ in 0..64 {
        if let Ok(value) = node.get(key) {
            return Some(value.clone());
        }
        node = document.get_dictionary(node.get(b"Parent").ok()?.as_reference().ok()?).ok()?;
    }
    None
}

impl Builder {
    pub fn add(&mut self, source: &Document, pages: &[ObjectId], title: Option<String>) -> Result<()> {
        let mut foreign: Vec<ObjectId> = source.page_iter().filter(|p| !pages.contains(p)).collect();
        foreign.sort();
        let mut copier = Copier { source, target: &mut self.document, known: HashMap::new(), foreign, waiting: Vec::new() };
        // Cấp số cho mọi trang trước để liên kết giữa các trang được chọn vẫn chạy.
        let ids: Vec<ObjectId> = pages.iter().map(|page| *copier.known.entry(*page).or_insert_with(|| copier.target.new_object_id())).collect();
        for (page, id) in pages.iter().zip(&ids) {
            let original = source.get_dictionary(*page)?;
            let mut content = original.clone();
            content.remove(b"Parent");
            // Cây cấu trúc của tài liệu gốc không đi theo.
            content.remove(b"StructParents");
            for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
                if !content.has(key) {
                    if let Some(value) = inherited(source, original, key) {
                        content.set(key.to_vec(), value);
                    }
                }
            }
            let mut copy = copier.dictionary(&content);
            copy.set("Parent", self.pages_id);
            copier.target.objects.insert(*id, Object::Dictionary(copy));
            copier.finish();
        }
        // Ô điền của biểu mẫu: chỉ giữ những ô nằm trên trang đã chép.
        let form = source.catalog().ok().and_then(|c| c.get_deref(b"AcroForm", source).ok()).and_then(|f| f.as_dict().ok());
        if let Some(form) = form {
            let mut roots = Vec::new();
            for old in copier.known.keys().copied().collect::<Vec<_>>() {
                let Ok(dictionary) = source.get_dictionary(old) else { continue };
                if dictionary.has(b"Kids") && dictionary.has_type(b"Pages") {
                    continue;
                }
                if dictionary.has(b"FT") && !dictionary.has(b"Parent") {
                    roots.push(copier.known[&old]);
                }
            }
            roots.sort();
            if !roots.is_empty() {
                self.fields.extend(roots.into_iter().map(Object::Reference));
                if self.form.is_none() {
                    let mut form = form.clone();
                    form.remove(b"Fields");
                    form.remove(b"XFA");
                    self.form = Some(copier.dictionary(&form));
                    copier.finish();
                }
            }
        }
        if let (Some(title), Some(first)) = (title, ids.first()) {
            self.bookmarks.push((title, *first));
        }
        self.pages.extend(ids);
        Ok(())
    }

    pub fn finish(mut self, path: &Path) -> Result<()> {
        if self.pages.is_empty() {
            bail!(tr("There are no pages.", "Không có trang nào."));
        }
        let kids: Vec<Object> = self.pages.iter().map(|id| Object::Reference(*id)).collect();
        let pages = dictionary! { "Type" => "Pages", "Count" => kids.len() as i64, "Kids" => kids };
        self.document.objects.insert(self.pages_id, pages.into());
        let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => self.pages_id };
        if let Some(mut form) = self.form {
            form.set("Fields", self.fields);
            catalog.set("AcroForm", self.document.add_object(form));
        }
        if self.bookmarks.len() > 1 {
            let root = self.document.new_object_id();
            let ids: Vec<ObjectId> = self.bookmarks.iter().map(|_| self.document.new_object_id()).collect();
            for (index, (title, page)) in self.bookmarks.iter().enumerate() {
                let mut item = dictionary! {
                    "Title" => utf16(title), "Parent" => root,
                    "Dest" => vec![Object::Reference(*page), "Fit".into()],
                };
                if index > 0 {
                    item.set("Prev", ids[index - 1]);
                }
                if let Some(next) = ids.get(index + 1) {
                    item.set("Next", *next);
                }
                self.document.objects.insert(ids[index], item.into());
            }
            let outline = dictionary! { "Type" => "Outlines", "First" => ids[0], "Last" => ids[ids.len() - 1], "Count" => ids.len() as i64 };
            self.document.objects.insert(root, outline.into());
            catalog.set("Outlines", root);
        }
        let catalog = self.document.add_object(catalog);
        self.document.trailer.set("Root", catalog);
        write(&mut self.document, path)
    }
}

fn utf16(text: &str) -> Object {
    let bytes = [0xfe, 0xff].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect::<Vec<u8>>();
    Object::string_literal(bytes)
}

pub fn write(document: &mut Document, path: &Path) -> Result<()> {
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    document.save_modern(&mut file)?;
    std::io::Write::flush(&mut file)?;
    Ok(())
}

pub fn page_ids(document: &Document) -> Vec<ObjectId> {
    document.page_iter().collect()
}

/// `1-3, 5, 8-` thành các nhóm trang, đánh số từ 0.
pub fn parse_ranges(text: &str, count: usize) -> Result<Vec<Vec<usize>>> {
    let mut groups = Vec::new();
    for part in text.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let number = |t: &str, empty: usize| if t.trim().is_empty() { Some(empty) } else { t.trim().parse().ok() };
        let range = match part.split_once('-') {
            Some((from, to)) => number(from, 1).zip(number(to, count)),
            None => number(part, 0).map(|n| (n, n)),
        };
        match range {
            Some((from, to)) if from >= 1 && from <= to && to <= count => groups.push((from - 1..to).collect()),
            _ => bail!("{} \"{part}\" ({} {count} {})", tr("Invalid pages", "Số trang không hợp lệ"), tr("the document has", "tài liệu có"), tr("pages", "trang")),
        }
    }
    if groups.is_empty() {
        bail!(tr("Enter the pages, for example 1-3, 5, 8-", "Hãy nhập số trang, ví dụ 1-3, 5, 8-"));
    }
    Ok(groups)
}

/// Mã hoá AES-256; ai mở cũng phải nhập mật khẩu.
pub fn encrypt(document: &mut Document, password: &str) -> Result<()> {
    use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
    use lopdf::{EncryptionState, EncryptionVersion, Permissions};
    use std::sync::Arc;

    let mut key = [0u8; 32];
    crate::system::random(&mut key)?;
    let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    let version = EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]),
        file_encryption_key: &key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: password,
        user_password: password,
        permissions: Permissions::all(),
    };
    let state = EncryptionState::try_from(version).map_err(|e| anyhow::anyhow!("{e}"))?;
    document.encrypt(&state)?;
    Ok(())
}

/// Thu nhỏ ảnh trong PDF. `dpi` tính theo cả bề rộng trang, nên ảnh nhỏ trên trang vẫn còn thừa nét.
pub fn compress(document: &mut Document, dpi: f64, quality: u8, control: &Control) -> Result<usize> {
    let mut limits: HashMap<ObjectId, f64> = HashMap::new();
    for page in page_ids(document) {
        let Ok(dictionary) = document.get_dictionary(page) else { continue };
        let numbers: Vec<f64> = inherited(document, dictionary, b"MediaBox")
            .and_then(|b| document.dereference(&b).ok().map(|(_, o)| o.clone()))
            .and_then(|b| b.as_array().ok().map(|a| a.iter().filter_map(|n| n.as_float().ok()).map(f64::from).collect()))
            .unwrap_or_default();
        let long = if let [a, b, c, d] = numbers[..] { (c - a).abs().max((d - b).abs()) } else { 842.0 };
        for id in images_of(document, page) {
            let limit = limits.entry(id).or_default();
            *limit = limit.max(long / 72.0 * dpi);
        }
    }
    let mut changed = 0;
    let total = limits.len().max(1);
    for (done, (id, limit)) in limits.into_iter().enumerate() {
        control.check()?;
        control.set_progress(done as f64 / total as f64 * 0.9);
        let smaller = document.get_object(id).ok().and_then(|o| o.as_stream().ok()).and_then(|stream| recompress(document, stream, limit, quality));
        if let Some(stream) = smaller {
            document.objects.insert(id, stream.into());
            changed += 1;
        }
    }
    document.prune_objects();
    document.compress();
    Ok(changed)
}

/// Ảnh dùng trên một trang, kể cả ảnh nằm trong khối lồng (Form XObject).
fn images_of(document: &Document, page: ObjectId) -> Vec<ObjectId> {
    let mut found = Vec::new();
    let mut seen = Vec::new();
    let mut waiting: Vec<&Dictionary> = Vec::new();
    if let Ok((own, others)) = document.get_page_resources(page) {
        waiting.extend(own);
        waiting.extend(others.iter().filter_map(|id| document.get_dictionary(*id).ok()));
    }
    while let Some(resources) = waiting.pop() {
        let Some(objects) = resources.get_deref(b"XObject", document).ok().and_then(|o| o.as_dict().ok()) else { continue };
        for (_, object) in objects.iter() {
            let Ok(id) = object.as_reference() else { continue };
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            let Some(stream) = document.get_object(id).ok().and_then(|o| o.as_stream().ok()) else { continue };
            match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                Ok(b"Image") => found.push(id),
                Ok(b"Form") => waiting.extend(stream.dict.get_deref(b"Resources", document).ok().and_then(|r| r.as_dict().ok())),
                _ => {}
            }
        }
    }
    found
}

fn recompress(document: &Document, stream: &Stream, limit: f64, quality: u8) -> Option<Stream> {
    let dict = &stream.dict;
    let value = |key: &[u8]| dict.get_deref(key, document).ok();
    // Mặt nạ, bảng màu đảo và màu trong suốt cần giá trị điểm ảnh chính xác.
    if value(b"ImageMask").is_some_and(|m| m.as_bool().unwrap_or(true)) || dict.has(b"Decode") || value(b"Mask").is_some_and(|m| m.as_array().is_ok()) {
        return None;
    }
    if value(b"BitsPerComponent")?.as_i64().ok()? != 8 || stream.content.len() < 20_000 {
        return None;
    }
    let (width, height) = (u32::try_from(value(b"Width")?.as_i64().ok()?).ok()?, u32::try_from(value(b"Height")?.as_i64().ok()?).ok()?);
    let channels = match value(b"ColorSpace")? {
        Object::Name(name) if name == b"DeviceRGB" || name == b"CalRGB" => 3,
        Object::Name(name) if name == b"DeviceGray" || name == b"CalGray" => 1,
        Object::Array(items) if items.first()?.as_name().ok()? == b"ICCBased" => {
            let (_, profile) = document.dereference(items.get(1)?).ok()?;
            profile.as_stream().ok()?.dict.get(b"N").ok()?.as_i64().ok()?
        }
        _ => return None,
    };
    if channels != 1 && channels != 3 {
        return None;
    }
    let filters = stream.filters().unwrap_or_default();
    let image: DynamicImage = match filters[..] {
        [b"DCTDecode"] => {
            let image = image::load_from_memory_with_format(&stream.content, ImageFormat::Jpeg).ok()?;
            if image.color().channel_count() as i64 != channels {
                return None;
            }
            image
        }
        [b"FlateDecode"] | [b"LZWDecode"] => {
            let size = usize::try_from(width as u64 * height as u64).ok()?.checked_mul(channels as usize).filter(|s| *s <= 1 << 30)?;
            // Thêm một byte đầu mỗi dòng cho kiểu nén của PNG, và một ít đệm ở cuối.
            let mut raw = stream.decompressed_content_with_limit(size + height as usize + (64 << 10)).ok()?;
            if raw.len() < size {
                return None;
            }
            raw.truncate(size);
            if channels == 1 { GrayImage::from_raw(width, height, raw)?.into() } else { RgbImage::from_raw(width, height, raw)?.into() }
        }
        _ => return None,
    };
    let scale = (limit / width.max(height) as f64).min(1.0);
    let (new_width, new_height) = (((width as f64 * scale).round() as u32).max(1), ((height as f64 * scale).round() as u32).max(1));
    let image = if scale < 0.95 {
        let small = DynamicImage::from(effects::resize(&image.to_rgba8(), new_width, new_height));
        if channels == 1 { small.into_luma8().into() } else { small.into_rgb8().into() }
    } else {
        image
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality).encode_image(&image).ok()?;
    let bytes = bytes.into_inner();
    if bytes.len() as f64 > stream.content.len() as f64 * 0.9 {
        return None;
    }
    let mut dict = dict.clone();
    dict.remove(b"DecodeParms");
    dict.set("Filter", "DCTDecode");
    dict.set("Width", image.width() as i64);
    dict.set("Height", image.height() as i64);
    dict.set("Length", bytes.len() as i64);
    Some(Stream::new(dict, bytes).with_compression(false))
}

/// Chữ có sẵn trong từng trang; trang quét thì trả chuỗi rỗng.
pub fn page_texts(document: &Document) -> Vec<String> {
    let count = page_ids(document).len() as u32;
    (1..=count).map(|page| document.extract_text(&[page]).unwrap_or_default()).collect()
}

/// Nhận dạng chữ từng trang. Khi `searchable`, ghi bản sao PDF có lớp chữ ẩn đúng chỗ.
pub fn recognize(path: &Path, language: &str, searchable: bool, share: (f64, f64), control: &Control) -> Result<(String, Option<PathBuf>)> {
    let pictures = fc_engine::pdf::Document::open(path)?;
    let count = pictures.page_count()?;
    let mut document = if searchable { Some(open(path)?) } else { None };
    let pages = document.as_ref().map(page_ids).unwrap_or_default();
    let font = document.as_mut().map(invisible_font);
    let mut text = String::new();
    let reader = crate::reading::Reader::new(language)?;
    for index in 0..count {
        control.check()?;
        let image = pictures.render(index, 1.25)?.image.to_rgba8();
        let lines = reader.lines(&image)?;
        if count > 1 {
            text.push_str(&format!("{}--- {} {} ---\n", if index > 0 { "\n" } else { "" }, tr("Page", "Trang"), index + 1));
        }
        for line in &lines {
            text.push_str(&fc_capture::ocr::join(line));
            text.push('\n');
        }
        if let (Some(document), Some(font), Some(page)) = (&mut document, font, pages.get(index)) {
            // Trang đã có chữ thật thì không thêm lớp thứ hai.
            if document.extract_text(&[index as u32 + 1]).is_ok_and(|t| t.chars().filter(|c| c.is_alphanumeric()).count() > 10) {
                continue;
            }
            add_text_layer(document, *page, font, &lines, (image.width() as f64, image.height() as f64))?;
        }
        control.set_progress(share.0 + (share.1 - share.0) * (index + 1) as f64 / count as f64);
    }
    let written = match &mut document {
        Some(document) => {
            let draft = Draft::new(beside(path, "_ocr", "pdf"));
            write(document, &draft.temporary)?;
            Some(draft.keep()?)
        }
        None => None,
    };
    Ok((text.trim().to_owned(), written))
}

/// Phông không cần nhúng: chữ không được vẽ ra, chỉ dùng để tìm và chép. Mã ký tự chính là mã Unicode.
fn invisible_font(document: &mut Document) -> ObjectId {
    let map = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Unicode def /CMapType 2 def \
        1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <0000> <FFFF> <0000> endbfrange \
        endcmap CMapName currentdict /CMap defineresource pop end end";
    let map = document.add_object(Stream::new(Dictionary::new(), map.as_bytes().to_vec()));
    let descriptor = document.add_object(dictionary! {
        "Type" => "FontDescriptor", "FontName" => "Invisible", "Flags" => 4, "FontBBox" => vec![0.into(), 0.into(), 500.into(), 1000.into()],
        "ItalicAngle" => 0, "Ascent" => 1000, "Descent" => 0, "CapHeight" => 1000, "StemV" => 80,
    });
    let descendant = document.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "Invisible", "CIDToGIDMap" => "Identity", "DW" => 500, "FontDescriptor" => descriptor,
        "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
    });
    document.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Invisible", "Encoding" => "Identity-H", "DescendantFonts" => vec![descendant.into()], "ToUnicode" => map,
    })
}

fn add_text_layer(document: &mut Document, page: ObjectId, font: ObjectId, lines: &[Vec<fc_capture::ocr::Word>], size: (f64, f64)) -> Result<()> {
    use lopdf::content::Operation;

    let dictionary = document.get_dictionary(page)?.clone();
    let rectangle = |key: &[u8]| -> Option<[f64; 4]> {
        let value = inherited(document, &dictionary, key)?;
        let (_, value) = document.dereference(&value).ok()?;
        let n: Vec<f64> = value.as_array().ok()?.iter().filter_map(|n| n.as_float().ok()).map(f64::from).collect();
        let [a, b, c, d] = n[..] else { return None };
        Some([a.min(c), b.min(d), a.max(c), b.max(d)])
    };
    let area = rectangle(b"CropBox").or_else(|| rectangle(b"MediaBox")).unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let rotation = inherited(document, &dictionary, b"Rotate").and_then(|r| r.as_i64().ok()).unwrap_or(0).rem_euclid(360);
    let (width, height) = (area[2] - area[0], area[3] - area[1]);
    // Từ điểm ảnh của trang đã xoay về toạ độ gốc của trang.
    let (cos, sin) = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][(rotation / 90) as usize % 4];
    let place = |x: f64, y: f64| {
        let (u, v) = (x / size.0, y / size.1);
        match rotation {
            90 => (area[0] + v * width, area[1] + u * height),
            180 => (area[2] - u * width, area[1] + v * height),
            270 => (area[2] - v * width, area[3] - u * height),
            _ => (area[0] + u * width, area[3] - v * height),
        }
    };
    let (shown_width, shown_height) = if rotation % 180 == 90 { (height, width) } else { (width, height) };
    let mut operations = vec![Operation::new("q", vec![]), Operation::new("BT", vec![]), Operation::new("Tr", vec![3.into()])];
    for word in lines.iter().flatten() {
        let codes: Vec<u16> = word.text.encode_utf16().chain([b' ' as u16]).collect();
        let letters = (codes.len() - 1).max(1) as f64;
        let (w, h) = (word.width as f64 / size.0 * shown_width, word.height as f64 / size.1 * shown_height);
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let (x, y) = place(word.x as f64, (word.y + word.height) as f64);
        // Mỗi ký tự rộng nửa cỡ chữ, nên kéo giãn để từ vừa đúng bề ngang của nó trên ảnh.
        let stretch = w / (letters * h * 0.5);
        let number = |v: f64| Object::Real(v);
        operations.push(Operation::new("Tf", vec!["RkOcr".into(), number(h)]));
        operations.push(Operation::new("Tm", vec![number(cos * stretch), number(sin * stretch), number(-sin), number(cos), number(x), number(y)]));
        operations.push(Operation::new("Tj", vec![Object::String(codes.iter().flat_map(|c| c.to_be_bytes()).collect(), lopdf::StringFormat::Hexadecimal)]));
    }
    operations.extend([Operation::new("ET", vec![]), Operation::new("Q", vec![])]);

    let mut resources = match inherited(document, &dictionary, b"Resources") {
        Some(value) => document.dereference(&value)?.1.as_dict().cloned().unwrap_or_default(),
        None => Dictionary::new(),
    };
    let mut fonts = resources.get_deref(b"Font", document).ok().and_then(|f| f.as_dict().ok()).cloned().unwrap_or_default();
    fonts.set("RkOcr", font);
    resources.set("Font", fonts);
    // Bao nội dung cũ bằng q/Q để hệ toạ độ nó đổi không ảnh hưởng lớp chữ.
    let contents = document.get_page_contents(page);
    let before = document.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let after = document.add_object(Stream::new(Dictionary::new(), [b"\nQ\n".to_vec(), Content { operations }.encode()?].concat()));
    let list: Vec<Object> = [before].into_iter().chain(contents).chain([after]).map(Object::Reference).collect();
    let page = document.get_dictionary_mut(page)?;
    page.set("Resources", resources);
    page.set("Contents", list);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PDF có `count` trang, mỗi trang ghi số của nó; cỡ trang nằm ở nút cha.
    pub fn sample(count: usize) -> Document {
        let mut document = Document::with_version("1.5");
        let pages_id = document.new_object_id();
        let font = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
        let kids: Vec<Object> = (1..=count)
            .map(|n| {
                let content = document.add_object(Stream::new(Dictionary::new(), format!("BT /F1 24 Tf 72 700 Td (Page number {n}) Tj ET").into_bytes()));
                document.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => content }).into()
            })
            .collect();
        document.objects.insert(
            pages_id,
            dictionary! {
                "Type" => "Pages", "Count" => count as i64, "Kids" => kids, "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
            }
            .into(),
        );
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        document.trailer.set("Root", catalog);
        document
    }

    #[test]
    fn pages_move_between_documents() {
        let folder = tempfile::tempdir().unwrap();
        let (a, b) = (sample(3), sample(5));
        let mut builder = Builder::default();
        builder.add(&a, &page_ids(&a), Some("Tài liệu A".into())).unwrap();
        builder.add(&b, &page_ids(&b)[3..], Some("B".into())).unwrap();
        let path = folder.path().join("ghép.pdf");
        builder.finish(&path).unwrap();
        let merged = open(&path).unwrap();
        let texts = page_texts(&merged);
        assert_eq!(texts.iter().map(|t| t.trim().to_owned()).collect::<Vec<_>>(), [1, 2, 3, 4, 5].map(|n| format!("Page number {n}")));
        // Trang bị bỏ lại không được đi theo.
        assert!(merged.objects.len() < 25, "{}", merged.objects.len());
        let rendered = fc_engine::platform::ComGuard::multithreaded();
        assert_eq!(fc_engine::pdf::Document::open(&path).unwrap().page_count().unwrap(), 5);
        drop(rendered);
    }

    #[test]
    fn a_long_chain_is_copied() {
        let mut document = sample(1);
        let mut last = document.add_object(Object::Null);
        for _ in 0..100_000 {
            last = document.add_object(dictionary! { "Next" => last });
        }
        let page = page_ids(&document)[0];
        document.get_dictionary_mut(page).unwrap().set("PieceInfo", last);
        let mut builder = Builder::default();
        builder.add(&document, &[page], None).unwrap();
        assert!(builder.document.objects.len() > 100_000);
    }

    #[test]
    fn password() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("khoá.pdf");
        let mut document = sample(2);
        document.trailer.set("ID", vec![Object::string_literal("0123456789abcdef"), Object::string_literal("0123456789abcdef")]);
        encrypt(&mut document, "mật khẩu").unwrap();
        document.save(&path).unwrap();
        assert!(open(&path).is_err());
        let _com = fc_engine::platform::ComGuard::multithreaded();
        assert!(fc_engine::pdf::Document::open(&path).is_err());
        assert!(Document::load_with_password(&path, "sai").is_err());
        assert!(Document::load_with_password(&path, "mật khẩu").is_ok());
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(11).any(|w| w == b"Page number"));

        // Mật khẩu mở để trống, chỉ khoá quyền sửa: phải từ chối chứ không ra trang trắng.
        let mut restricted = sample(1);
        restricted.trailer.set("ID", vec![Object::string_literal("0123456789abcdef"), Object::string_literal("0123456789abcdef")]);
        encrypt(&mut restricted, "").unwrap();
        restricted.save(&path).unwrap();
        assert!(open(&path).is_err());
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_ranges("1-3, 5; 8-", 9).unwrap(), [vec![0, 1, 2], vec![4], vec![7, 8]]);
        assert!(parse_ranges("0-2", 9).is_err() && parse_ranges("4-10", 9).is_err() && parse_ranges("", 9).is_err() && parse_ranges("x", 9).is_err());
    }
}
