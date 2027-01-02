use lopdf::content::{Content, Operation};
use lopdf::{Stream, dictionary};

use super::*;
use crate::markup::to_xhtml;

struct Maker {
    document: Document,
    pages: Vec<Object>,
    parent: ObjectId,
}

/// Dựng PDF nhỏ bằng phông chuẩn: mỗi dòng là vị trí, cỡ chữ, chữ.
impl Maker {
    fn new() -> Maker {
        let mut document = Document::with_version("1.5");
        let parent = document.new_object_id();
        Maker { document, pages: Vec::new(), parent }
    }

    fn page(&mut self, lines: &[(f32, f32, f32, &str)]) -> ObjectId {
        let mut operations = vec![Operation::new("BT", vec![])];
        for (x, y, size, text) in lines {
            let (font, text) = text.strip_prefix('*').map_or(("F1", *text), |t| ("F2", t));
            let bytes = encoding_rs::WINDOWS_1252.encode(text).0.into_owned();
            operations.push(Operation::new("Tf", vec![font.into(), (*size).into()]));
            operations.push(Operation::new("Tm", vec![1.into(), 0.into(), 0.into(), 1.into(), (*x).into(), (*y).into()]));
            operations.push(Operation::new("Tj", vec![Object::string_literal(bytes)]));
        }
        operations.push(Operation::new("ET", vec![]));
        let content = self.document.add_object(Stream::new(dictionary! {}, Content { operations }.encode().unwrap()));
        let font = |name: &str| dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => name, "Encoding" => "WinAnsiEncoding" };
        let resources = dictionary! { "Font" => dictionary! { "F1" => font("Courier"), "F2" => font("Courier-Bold") } };
        let page = self.document.add_object(dictionary! { "Type" => "Page", "Parent" => self.parent, "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()], "Contents" => content, "Resources" => resources });
        self.pages.push(page.into());
        page
    }

    fn read(mut self) -> Result<Book> {
        let count = self.pages.len() as i64;
        self.document.objects.insert(self.parent, dictionary! { "Type" => "Pages", "Kids" => self.pages, "Count" => count }.into());
        if !self.document.trailer.has(b"Root") {
            let root = self.document.add_object(dictionary! { "Type" => "Catalog", "Pages" => self.parent });
            self.document.trailer.set("Root", root);
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("x.pdf");
        self.document.save(&path).unwrap();
        let mut book = read(&path, &Control { progress: &|_| {}, canceled: &|| false })?;
        book.finish("x");
        Ok(book)
    }
}

fn html(book: &Book) -> String {
    book.chapters.iter().map(|c| to_xhtml(&c.body.children)).collect::<Vec<_>>().join("\n")
}

/// 60 chữ cỡ 10 của Courier rộng đúng 360.
const LONG: &str = "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll,";

#[test]
fn lines_become_paragraphs() {
    let mut maker = Maker::new();
    maker.page(&[
        (100.0, 700.0, 20.0, "Big Title"),
        (112.0, 660.0, 10.0, &LONG[..58]),
        (100.0, 648.0, 10.0, "the under-"),
        (100.0, 636.0, 10.0, "water boat. Short end."),
        (112.0, 624.0, 10.0, "Second paragraph, indented, is right here today friends"),
        (100.0, 612.0, 10.0, LONG),
        (100.0, 600.0, 10.0, LONG),
        (100.0, 588.0, 10.0, LONG),
    ]);
    maker.page(&[(100.0, 700.0, 10.0, "and goes on over the page."), (112.0, 688.0, 10.0, "Third one with some more words in it to be long enough yes"), (100.0, 676.0, 10.0, LONG), (100.0, 664.0, 10.0, "end.")]);
    let book = maker.read().unwrap();
    let html = html(&book);
    assert!(html.contains(">Big Title</h1>"), "{html}");
    assert!(html.contains("llll, and goes on over the page.</p>"), "{html}");
    assert_eq!(html.matches("<p").count(), 3, "{html}");
    assert!(html.contains("underwater boat."), "{html}");
}

#[test]
fn columns_are_read_one_after_the_other() {
    let mut maker = Maker::new();
    let mut lines = vec![(180.0, 740.0, 18.0, "Two Columns Here".to_owned())];
    for index in 0..12 {
        let y = 700.0 - 12.0 * index as f32;
        lines.push((50.0, y, 10.0, format!("left {index:02} words fill the line to its end")));
        lines.push((320.0, y, 10.0, format!("right {index:02} words fill the line to the end")));
    }
    let lines: Vec<_> = lines.iter().map(|(x, y, s, t)| (*x, *y, *s, t.as_str())).collect();
    maker.page(&lines);
    let text = maker.read().unwrap().chapters.iter().map(|c| c.body.content()).collect::<String>();
    let place = |word: &str| text.find(word).unwrap_or_else(|| panic!("{word}: {text}"));
    assert!(place("Two Columns") < place("left 00") && place("left 11") < place("right 00") && place("right 00") < place("right 11"), "{text}");
}

#[test]
fn headers_and_page_numbers_are_dropped() {
    let mut maker = Maker::new();
    for number in 1..=6 {
        let (header, footer, body) = (format!("{number} My Book Title"), format!("- {number} -"), format!("Page text number {number} ends here."));
        maker.page(&[(100.0, 770.0, 8.0, &header), (100.0, 600.0, 10.0, &body), (100.0, 588.0, 10.0, "And 1999 stays."), (290.0, 30.0, 8.0, &footer)]);
    }
    let text = html(&maker.read().unwrap());
    assert!(!text.contains("My Book") && !text.contains("- 3 -"), "{text}");
    assert_eq!((text.matches("Page text number").count(), text.matches("1999").count()), (6, 6));
}

#[test]
fn outline_links_and_lists() {
    let mut maker = Maker::new();
    let first = maker.page(&[(100.0, 700.0, 10.0, "see the end of this book"), (100.0, 660.0, 10.0, "1. first thing"), (100.0, 648.0, 10.0, "2. second thing"), (100.0, 620.0, 10.0, "\u{2022} dot"), (100.0, 608.0, 10.0, "\u{2022} dot two")]);
    let last = maker.page(&[(100.0, 700.0, 10.0, "*The End"), (100.0, 680.0, 10.0, "Goodbye, dear reader.")]);
    let target = Object::Array(vec![last.into(), "XYZ".into(), 0.into(), 712.into(), 0.into()]);
    let link = maker.document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![90.into(), 695.into(), 400.into(), 712.into()], "Dest" => target.clone() });
    maker.document.get_dictionary_mut(first).unwrap().set("Annots", vec![link.into()]);
    let (root, one) = (maker.document.new_object_id(), maker.document.new_object_id());
    maker.document.objects.insert(one, dictionary! { "Title" => Object::string_literal("The End"), "Parent" => root, "Dest" => target }.into());
    maker.document.objects.insert(root, dictionary! { "First" => one, "Last" => one, "Count" => 1 }.into());
    let catalog = maker.document.add_object(dictionary! { "Type" => "Catalog", "Pages" => maker.parent, "Outlines" => root });
    maker.document.trailer.set("Root", catalog);
    let book = maker.read().unwrap();
    let html = html(&book);
    assert!(html.contains("<ol><li>") && html.contains("<ul><li>"), "{html}");
    assert_eq!(book.toc.last().map(|e| (e.title.as_str(), e.chapter)), Some(("The End", 1)), "{html}");
    assert!(html.contains("<a href=\"book:1#"), "{html}");
}

#[test]
fn tables_keep_their_cells() {
    let mut maker = Maker::new();
    maker.page(&[(100.0, 700.0, 10.0, "A table follows this line."), (100.0, 670.0, 10.0, "Name"), (300.0, 670.0, 10.0, "Price"), (100.0, 656.0, 10.0, "Pen"), (300.0, 656.0, 10.0, "5"), (100.0, 642.0, 10.0, "Paper"), (300.0, 642.0, 10.0, "12")]);
    let html = html(&maker.read().unwrap());
    assert!(html.contains("<tr><td>Name</td><td>Price</td></tr><tr><td>Pen</td><td>5</td></tr>"), "{html}");
}

#[test]
fn scans_are_reported() {
    let mut maker = Maker::new();
    maker.page(&[]);
    maker.page(&[]);
    assert_eq!(maker.read().unwrap_err().downcast_ref(), Some(&BookError::NoText));
}

#[test]
fn forms_calling_each_other_end() {
    let mut maker = Maker::new();
    let page = maker.page(&[(100.0, 700.0, 10.0, "Some words on the page.")]);
    let forms: Vec<ObjectId> = (0..11).map(|_| maker.document.new_object_id()).collect();
    for (index, id) in forms.iter().enumerate() {
        // Khối cuối gọi lại khối đầu.
        let next = forms[(index + 1) % forms.len()];
        let stream = Stream::new(dictionary! { "Subtype" => "Form", "Resources" => dictionary! { "XObject" => dictionary! { "N" => next } } }, b"/N Do ".repeat(20));
        maker.document.objects.insert(*id, stream.into());
    }
    let resources = maker.document.get_dictionary_mut(page).unwrap().get_mut(b"Resources").unwrap().as_dict_mut().unwrap();
    resources.set("XObject", dictionary! { "N" => forms[0] });
    let content = maker.document.get_dictionary(page).unwrap().get(b"Contents").unwrap().as_reference().unwrap();
    maker.document.get_object_mut(content).unwrap().as_stream_mut().unwrap().content.extend(b" /N Do");
    let started = std::time::Instant::now();
    assert!(html(&maker.read().unwrap()).contains("Some words"));
    assert!(started.elapsed().as_secs() < 60);
}

#[test]
fn a_palette_of_itself_is_refused() {
    let mut document = Document::with_version("1.5");
    let id = document.new_object_id();
    document.objects.insert(id, Object::Array(vec!["Indexed".into(), id.into(), 1.into(), Object::string_literal("ab")]));
    assert!(color_space(&document, document.get_object(id).unwrap()).is_none());
}
