use super::*;

fn open(text: &str) -> Document {
    Document::from_bytes(text.as_bytes().to_vec(), None, None)
}

fn saved(document: &mut Document) -> Vec<u8> {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bảng.csv");
    document.save(&path).unwrap();
    assert!(!document.is_changed());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    std::fs::read(path).unwrap()
}

fn all(document: &Document) -> Vec<Vec<String>> {
    (0..document.rows()).map(|r| document.row(r).into_iter().map(Cow::into_owned).collect()).collect()
}

#[test]
fn untouched_rows_are_written_back_exactly() {
    for text in [
        "a,b\r\n\"x\",1\r\n  y ,\"2\"\r\n",
        "a;b;c\n1;2\n\"q\"\"q\";\"xuống\ndòng\";3\n",
        "\u{feff}tên,tuổi\nAn,3",
        "sep=;\r\na;b\r\n1;2\r\n",
        "\"a\",\"b\"\n\"1\",\"2\"\n",
        "một\rhai\r",
        "a\tb\n\n1\t2\n",
        "",
    ] {
        assert_eq!(String::from_utf8(saved(&mut open(text))).unwrap(), text, "{text:?}");
    }
    // Sửa một ô thì chỉ dòng đó đổi cách viết.
    let mut document = open("a,b\r\n\"x\",1\r\n  y ,\"2\"\r\nz\r\n");
    assert_eq!(document.set(vec![(1, 1, "có, phẩy".into())]), 1);
    assert_eq!(String::from_utf8(saved(&mut document)).unwrap(), "a,b\r\nx,\"có, phẩy\"\r\n  y ,\"2\"\r\nz\r\n");
}

#[test]
fn cells_are_read_like_excel() {
    let document = open("a,\"b \"\"c\"\" d\",\"x,y\",\"m\nn\",\"k\"z,e\"f\"\n");
    assert_eq!(all(&document), [["a", "b \"c\" d", "x,y", "m\nn", "kz", "e\"f\""]]);
    assert_eq!(document.cell(0, 2), "x,y");
    assert_eq!((document.cell(0, 9), document.cell(9, 0)), (String::new(), String::new()));
    assert_eq!(open("a;b\n1,5;2\n").format().separator, b';');
    assert_eq!(open("tiêu đề\n\na|b|c\n1|2|3\n").format().separator, b'|');
    assert_eq!(open("x\ny\n").format().separator, b',');
}

#[test]
fn every_change_can_be_undone() {
    let text = "tên,tuổi,ghi chú\nBình,30,\nAn,5,x\nChi,12,y\n";
    let mut document = open(text);
    assert!(document.header);
    let mut states = vec![all(&document)];
    let steps: Vec<fn(&mut Document)> = vec![
        |d| assert_eq!(d.set(vec![(1, 0, "Bảo".into()), (2, 1, "6".into()), (3, 0, "Chi".into())]), 2),
        |d| d.sort(1, false),
        |d| d.insert_columns(1, 2),
        |d| assert_eq!(d.set(vec![(2, 1, "mới".into())]), 1),
        |d| d.move_columns(&[0], 3),
        |d| d.delete_columns(&[0]),
        |d| d.insert_rows(1, 2),
        |d| d.duplicate_rows(&[3, 4]),
        |d| d.move_rows(&[0], 3),
        |d| d.delete_rows(&[1, 2]),
        |d| assert_eq!(d.paste((3, 2), &[vec!["p".into(), "q".into(), "r".into()], vec!["s".into()], vec![], vec!["t".into()], vec!["u".into()], vec!["v".into()]]), (6, 3)),
    ];
    for step in steps {
        step(&mut document);
        states.push(all(&document));
        assert!(document.is_changed());
    }
    assert_eq!(states[2], [["tên", "tuổi", "ghi chú"], ["An", "6", "x"], ["Chi", "12", "y"], ["Bảo", "30", ""]]);
    for (index, state) in states.iter().enumerate().rev().skip(1) {
        document.undo().unwrap();
        assert_eq!(&all(&document), state, "{index}");
    }
    assert!(!document.can_undo() && !document.is_changed());
    for state in states.iter().skip(1) {
        document.redo().unwrap();
        assert_eq!(&all(&document), state);
    }
    while document.undo().is_some() {}
    assert_eq!(String::from_utf8(saved(&mut document)).unwrap(), text);
}

#[test]
fn old_code_pages_survive() {
    let text = "tên,nơi\nNguyễn Thế Ước,Hà Nội\n";
    let coding = Coding::Other(encoding_rs::WINDOWS_1258);
    let mut bytes = Vec::new();
    assert_eq!(coding.encode(text, &mut bytes), None);
    let mut document = Document::from_bytes(bytes.clone(), Some(coding), None);
    assert_eq!(document.cell(1, 0), "Nguyễn Thế Ước");
    assert_eq!(saved(&mut document), bytes);
    // Chữ mà bảng mã không có: báo lỗi chứ không lặng lẽ ghi dấu hỏi, và file cũ còn nguyên.
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.csv");
    std::fs::write(&path, &bytes).unwrap();
    document.set(vec![(1, 1, "東京".into())]);
    assert!(document.save(&path).unwrap_err().to_string().contains('東'));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let mut format = document.format().clone();
    format.coding = Coding::Utf16Little;
    document.set_format(format);
    document.save(&path).unwrap();
    let again = Document::open(&path).unwrap();
    assert_eq!((again.format().coding, again.cell(1, 1)), (Coding::Utf16Little, "東京".into()));
}

#[test]
fn another_separator_rewrites_the_file() {
    let mut document = open("a,b\n\"1;5\",2\n3,4\n");
    document.set(vec![(2, 0, "x".into())]);
    document.set_format(Format { separator: b';', ..document.format().clone() });
    assert_eq!(String::from_utf8(saved(&mut document)).unwrap(), "a;b\n\"1;5\";2\nx;4\n");
    // Sau khi lưu vẫn hoàn tác được về bản cũ.
    document.undo().unwrap();
    assert_eq!(String::from_utf8(saved(&mut document)).unwrap(), "a;b\n\"1;5\";2\n3;4\n");
}

#[test]
fn filters_and_search() {
    let document = open("món;giá;ngày\nPhở;45.000;1/2/2026\nBún chả;50.000;31/1/2026\nChè;15.000;\nphở cuốn;60.000;2/2/2026\n");
    let finder = |text: &str| Finder::new(text, false, false, false).unwrap();
    let rows = |filters: &[(usize, Test)]| document.filter(&filters.iter().map(|(c, t)| Filter { column: Some(*c), test: t.clone() }).collect::<Vec<_>>());
    assert_eq!(rows(&[(0, Test::Contains(finder("PHỞ")))]), [1, 4]);
    assert_eq!(rows(&[(1, Test::More(45_000.0))]), [2, 4]);
    assert_eq!(rows(&[(1, Test::Between(15_000.0, 50_000.0)), (2, Test::Filled)]), [1, 2]);
    assert_eq!(rows(&[(2, Test::Empty)]), [3]);
    assert_eq!(rows(&[(0, Test::OneOf(["Chè".to_owned()].into()))]), [3]);
    assert_eq!(document.filter(&[Filter { column: None, test: Test::Contains(finder("2026")) }]), [1, 2, 4]);
    let every: Vec<usize> = (0..document.rows()).collect();
    let pho = finder("phở");
    assert_eq!(document.find(&pho, &every, (1, 0), false), Some((4, 0)));
    assert_eq!(document.find(&pho, &every, (4, 0), false), Some((1, 0)));
    assert_eq!(document.find(&pho, &every, (1, 0), true), Some((4, 0)));
    assert_eq!(document.find(&pho, &every, (4, 0), true), Some((1, 0)));
    assert_eq!(document.find(&finder("nem"), &every, (0, 0), false), None);
    assert_eq!(document.count(&finder("00"), &every, &[1]), 4);
    assert_eq!(finder("a.c").replace("A.C $1 abc", "$1"), Some("$1 $1 abc".into()));
    assert_eq!(Finder::new(r"(\d+)\.(\d+)", true, true, true).unwrap().replace("45.000", "$2-$1"), Some("000-45".into()));
    assert!(Finder::new("(", true, false, true).is_err());
}

#[test]
fn columns_are_cleaned_and_summed() {
    let mut document = open("họ tên,tiền\n An  Nguyễn ,1.500\nan nguyễn,2.000\nBình Lê,x\n");
    let every: Vec<usize> = (1..4).collect();
    let summary = document.summary(&every, &[1]);
    assert_eq!((summary.cells, summary.filled, summary.numbers), (3, 3, 2));
    assert_eq!(document.remove_duplicates(&[0]), 1);
    assert_eq!(document.map(&[1, 2], &[0], |t| Some(t.trim().to_owned())), 1);
    assert_eq!(document.split_column(0, " "), 2);
    assert_eq!(all(&document), [["họ tên 1", "họ tên 2", "họ tên 3", "tiền"], ["An", "", "Nguyễn", "1.500"], ["Bình", "Lê", "", "x"]]);
    document.undo().unwrap();
    assert_eq!(document.columns(), 2);
}

#[test]
fn other_programs_get_the_table() {
    let mut document = open("mã,số,mã\n007,1.5,\"a|b\"\n008,2,\n");
    document.header = true;
    let (rows, columns) = ([0, 1, 2], [0, 1, 2]);
    assert_eq!(document.copy(&[1], &columns), "007\t1.5\ta|b");
    assert_eq!(document.export(ExportKind::Json, &rows, &columns), "[\n  {\"mã\": \"007\", \"số\": 1.5, \"mã (C)\": \"a|b\"},\n  {\"mã\": \"008\", \"số\": 2, \"mã (C)\": null}\n]\n");
    assert!(document.export(ExportKind::Markdown, &rows, &columns).contains("| 007 | 1.5 | a\\|b |\n"));
    assert!(document.export(ExportKind::Html, &rows, &columns).contains("<td>a|b</td>"));
    assert_eq!(read_block("a\t\"x\ny\"\r\nb\r\n"), [vec!["a".to_owned(), "x\ny".into()], vec!["b".into()]]);
    assert_eq!([0, 25, 26, 701, 702].map(letters), ["A", "Z", "AA", "ZZ", "AAA"]);
}

#[test]
fn a_new_table_can_be_filled() {
    let mut document = Document::new();
    assert_eq!((document.rows(), document.columns(), document.is_changed()), (1, 4, false));
    document.paste((0, 0), &[vec!["x".into(), "y".into()], vec!["1".into(), "2".into()]]);
    assert_eq!(String::from_utf8(saved(&mut document)).unwrap(), "\u{feff}x,y,,\r\n1,2,,\r\n".replace(",,", ""));
}

/// Chạy riêng: `cargo test --release -p fc-csv -- --ignored --nocapture`.
#[test]
#[ignore]
fn large_files_stay_fast() {
    let mut text = String::from("id,name,city,amount,date\n");
    for index in 0..3_000_000u32 {
        text.push_str(&format!("{index},Nguyễn Văn {},\"Quận {}, TP\",{}.{},2026-{:02}-{:02}\n", index % 9973, index % 24, index.wrapping_mul(7919) % 100_000, index % 90 + 10, index % 12 + 1, index % 28 + 1));
    }
    println!("{} MB", text.len() >> 20);
    let time = |name: &str, work: &mut dyn FnMut()| {
        let start = std::time::Instant::now();
        work();
        println!("{name}: {:?}", start.elapsed());
    };
    let mut document = Document::new();
    time("open", &mut || document = Document::from_bytes(std::mem::take(&mut text).into_bytes(), None, None));
    assert_eq!(document.rows(), 3_000_001);
    time("sort number", &mut || document.sort(3, true));
    time("sort text", &mut || document.sort(1, false));
    time("edit", &mut || assert_eq!(document.set(vec![(5, 1, "x".into())]), 1));
    time("undo", &mut || assert!(document.undo().is_some()));
    time("filter", &mut || assert!(!document.filter(&[Filter { column: Some(2), test: Test::Contains(Finder::new("quận 7,", false, false, false).unwrap()) }]).is_empty()));
    let every: Vec<usize> = (0..document.rows()).collect();
    time("replace", &mut || assert!(document.map(&every, &[2], |t| t.strip_suffix(", TP").map(str::to_owned)) == 3_000_000));
    let path = std::env::temp_dir().join("fc-csv-large.csv");
    time("save", &mut || document.save(&path).unwrap());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn forgotten_steps_still_count_as_changes() {
    let mut document = open("a,b\n1,2\n");
    for number in 0..MOST_STEPS + 5 {
        document.set(vec![(1, 0, format!("x{number}"))]);
    }
    while document.undo().is_some() {}
    assert!(document.is_changed() && document.cell(1, 0) == "x4");
    // Danh sách bước đã đầy thì dán một khối vẫn chỉ là một lần hoàn tác.
    while document.redo().is_some() {}
    let before = all(&document);
    document.paste((1, 1), &[vec!["p".into(), "q".into()], vec!["r".into()]]);
    document.undo().unwrap();
    assert_eq!(all(&document), before);
}

#[test]
fn pasting_between_hidden_rows() {
    let mut document = open("a,b\n1,2\n3,4\n5,6\n");
    let before = all(&document);
    let block = [vec!["x".to_owned(), "y".into()], vec!["z".into()], vec!["t".into()]];
    assert_eq!(document.paste_into(&[1, 3], 1, &block), 1);
    assert_eq!(all(&document), [["a", "b", ""], ["1", "x", "y"], ["3", "4", ""], ["5", "z", ""]]);
    document.undo().unwrap();
    assert_eq!(all(&document), before);
}

#[test]
fn quotes_stay_after_a_second_save() {
    let mut document = open("a,b\n1,2\n");
    document.set_format(Format { quote_all: true, ..document.format().clone() });
    for _ in 0..2 {
        assert_eq!(String::from_utf8(saved(&mut document)).unwrap(), "\"a\",\"b\"\n\"1\",\"2\"\n");
    }
}

#[test]
fn a_separator_line_with_old_mac_line_ends() {
    let text = "sep=;\ra;b\r1;2\r";
    let mut document = open(text);
    assert_eq!(all(&document), [["a", "b"], ["1", "2"]]);
    assert_eq!(String::from_utf8(saved(&mut document)).unwrap(), text);
}

#[test]
fn a_snapshot_is_the_same_table() {
    let mut document = open("a,b\n1,2\n");
    document.set(vec![(1, 0, "x".into())]);
    let copy = document.snapshot();
    document.set(vec![(1, 0, "y".into())]);
    let folder = tempfile::tempdir().unwrap();
    copy.write(&folder.path().join("a")).unwrap();
    assert_eq!(std::fs::read_to_string(folder.path().join("a")).unwrap(), "a,b\nx,2\n");
    assert!(copy.is_changed() && document.is_changed());
}

#[test]
fn saving_over_a_file_keeps_what_belongs_to_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.csv");
    std::fs::write(&path, "cũ, và dài hơn bản mới").unwrap();
    #[cfg(windows)]
    std::fs::write(folder.path().join("a.csv:ghi chú"), "x").unwrap();
    #[cfg(unix)]
    let (link, other) = (folder.path().join("link.csv"), folder.path().join("b.csv"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();
        std::fs::hard_link(&path, &other).unwrap();
        open("1,2").save(&link).unwrap();
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "1,2");
    }
    open("1,2").save(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "1,2");
    #[cfg(windows)]
    assert_eq!(std::fs::read_to_string(folder.path().join("a.csv:ghi chú")).unwrap(), "x");
    // File đang bị khoá hay chỉ đọc: báo lỗi, không để lại bản tạm.
    let mut lock = path.metadata().unwrap().permissions();
    lock.set_readonly(true);
    std::fs::set_permissions(&path, lock.clone()).unwrap();
    let files = std::fs::read_dir(folder.path()).unwrap().count();
    #[cfg(windows)]
    assert!(open("3").save(&path).is_err());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), files);
    #[allow(clippy::permissions_set_readonly_false)]
    lock.set_readonly(false);
    std::fs::set_permissions(&path, lock).unwrap();
}

#[test]
fn places_that_cannot_be_read_are_noticed() {
    let damaged = |bytes: &[u8], coding| Document::from_bytes(bytes.to_vec(), coding, None).is_damaged();
    assert!(damaged(b"a,m\xf4t\n", Some(Coding::Utf8)));
    assert!(!damaged(b"a,m\xf4t\n", Some(Coding::Other(encoding_rs::WINDOWS_1258))) && !damaged("tên,giá\n".as_bytes(), None));
}

/// Byte không đọc được phải được báo, vì lưu đè là mất chúng.
#[test]
fn unreadable_bytes_are_reported() {
    let lossy = |bytes: &[u8], coding| Document::from_bytes(bytes.to_vec(), coding, None).format().lossy;
    assert!(lossy(b"a,\xff\xfe\n", Some(Coding::Utf8)));
    assert!(lossy(b"\xef\xbb\xbfa,\xff\n", None));
    assert!(lossy(b"\xff\xfea\0\x00\xd8", None));
    assert!(lossy(b"a,\x81\n", Some(Coding::Other(encoding_rs::SHIFT_JIS))));
    assert!(!lossy("Tên,Giá\n".as_bytes(), None) && !lossy(b"", None));
}
