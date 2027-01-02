//! Công cụ bảng tính: Excel, OpenDocument và CSV.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use calamine::{Data, Reader, SheetType, Sheets};
use fc_capture::tr;
use fc_model::lang::{self, Language};
use fc_engine::platform::{TemporaryFile, temporary_file};
use fc_model::paths::extension_of;
use rust_xlsxwriter::{Chart, ChartType, Format, Workbook, Worksheet};

use crate::output::{self, Draft, beside, clean_name};
use crate::{Control, Field, Input, Report, Values, text};

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Empty,
    Text(String),
    Number(f64),
    Bool(bool),
    /// Số ngày tính từ 30/12/1899, như Excel.
    Date(f64),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<Cell>>,
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days - era * 146_097;
    let of_year_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * of_year_era + of_year_era / 4 - of_year_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let (day, month) = (of_year - (153 * shifted + 2) / 5 + 1, if shifted < 10 { shifted + 3 } else { shifted - 9 });
    (of_year_era + era * 400 + i64::from(month <= 2), month, day)
}

/// Số ngày từ 30/12/1899 tới 1/1/1970.
const EPOCH: i64 = 25_569;

fn trim_number(value: f64) -> String {
    let rounded = (value * 1e9).round() / 1e9;
    if rounded == rounded.trunc() && rounded.abs() < 1e15 { format!("{rounded:.0}") } else { format!("{rounded}") }
}

impl Cell {
    fn from_data(data: &Data) -> Cell {
        match data {
            Data::Empty => Cell::Empty,
            Data::Int(value) => Cell::Number(*value as f64),
            Data::Float(value) => Cell::Number(*value),
            Data::String(value) if value.is_empty() => Cell::Empty,
            Data::String(value) => Cell::Text(value.clone()),
            Data::Bool(value) => Cell::Bool(*value),
            Data::DateTime(value) if value.is_duration() => Cell::Text({
                let seconds = (value.as_f64() * 86_400.0).round() as i64;
                format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
            }),
            Data::DateTime(value) => {
                let (year, month, day, hour, minute, second, ms) = value.to_ymd_hms_milli();
                let time = (hour as f64 * 3600.0 + minute as f64 * 60.0 + second as f64 + ms as f64 / 1000.0) / 86_400.0;
                Cell::Date((days_from_civil(year as i64, month as i64, day as i64) + EPOCH) as f64 + time)
            }
            Data::DateTimeIso(value) | Data::DurationIso(value) => Cell::Text(value.clone()),
            Data::Error(error) => Cell::Text(error.to_string()),
        }
    }

    pub fn text(&self) -> String {
        match self {
            Cell::Empty => String::new(),
            Cell::Text(text) => text.clone(),
            Cell::Number(value) => trim_number(*value),
            Cell::Bool(value) => if *value { "TRUE" } else { "FALSE" }.into(),
            Cell::Date(serial) => {
                let seconds = (serial * 86_400.0).round() as i64;
                let (year, month, day) = civil_from_days(seconds.div_euclid(86_400) - EPOCH);
                let time = seconds.rem_euclid(86_400);
                let date = format!("{year:04}-{month:02}-{day:02}");
                if time == 0 { date } else { format!("{date} {:02}:{:02}:{:02}", time / 3600, time / 60 % 60, time % 60) }
            }
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Cell::Empty) || matches!(self, Cell::Text(t) if t.trim().is_empty())
    }

    /// Chữ trong CSV thành số khi đổi qua đổi lại không mất gì; mã "007" và số điện thoại vẫn là chữ.
    fn typed(&self) -> Cell {
        match self {
            Cell::Text(text) if text.len() <= 15 => match text.parse::<f64>() {
                Ok(value) if value.is_finite() && trim_number(value) == *text => Cell::Number(value),
                _ => self.clone(),
            },
            _ => self.clone(),
        }
    }

    /// "12.50" thành số mà vẫn hiện đủ hai số lẻ. Ba số lẻ có thể là dấu chấm phần nghìn nên giữ là chữ.
    fn padded(&self) -> Option<(f64, usize)> {
        let Cell::Text(text) = self else { return None };
        let (whole, part) = text.strip_prefix('-').unwrap_or(text).split_once('.')?;
        let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
        let plain = digits(whole) && digits(part) && whole.len() <= 12 && part.len() <= 2 && part.ends_with('0') && (whole == "0" || !whole.starts_with('0'));
        plain.then(|| text.parse().ok()).flatten().map(|value| (value, part.len()))
    }
}

/// Dấu ngăn cột cho kết quả "cùng loại với file gốc": Excel ở nhiều nước mở file dấu chấm phẩy, không mở được dấu phẩy.
fn separator(values: &Values, source: &Path) -> u8 {
    if !values.is("format", "same") || !is_csv(source) {
        return b',';
    }
    std::fs::read(source).map_or(b',', |bytes| {
        let content = text::decode(&bytes);
        content.strip_prefix("sep=").and_then(|rest| rest.bytes().next()).unwrap_or_else(|| delimiter(&content))
    })
}

/// Trang đầu tiên, các trang còn lại, và câu nhắc rằng chúng không được dùng tới.
fn first_sheet(file: &Path) -> Result<(Sheet, Vec<Sheet>, Option<String>)> {
    let mut sheets = read(file)?;
    let first = sheets.remove(0);
    let note = (!sheets.is_empty()).then(|| unused_sheets(file, &first.name, sheets.len()));
    Ok((first, sheets, note))
}

fn unused_sheets(file: &Path, used: &str, others: usize) -> String {
    format!("{}: {} \"{used}\", {others} {}", output::name(file), tr("only read the sheet", "chỉ đọc trang"), tr("other sheets left out", "trang khác không dùng tới"))
}

/// Nhiều ô hơn thế này (tính cả ô trống xen giữa) thì không đủ bộ nhớ để làm.
const MOST_CELLS: usize = 50_000_000;

fn too_large() -> anyhow::Error {
    anyhow::anyhow!(tr("This table is too large.", "Bảng này quá lớn."))
}

fn read_sheet(book: &mut Sheets<std::io::BufReader<std::fs::File>>, name: &str, room: &mut usize) -> Result<Vec<Vec<Cell>>> {
    let mut cells = Sparse::default();
    match book {
        Sheets::Xlsx(book) => {
            let mut reader = book.worksheet_cells_reader(name)?;
            while let Some(cell) = reader.next_cell()? {
                cells.add(cell.get_position(), Cell::from_data(&cell.get_value().clone().into()))?;
            }
            cells.rows(room)
        }
        Sheets::Xlsb(book) => {
            let mut reader = book.worksheet_cells_reader(name)?;
            while let Some(cell) = reader.next_cell()? {
                cells.add(cell.get_position(), Cell::from_data(&cell.get_value().clone().into()))?;
            }
            cells.rows(room)
        }
        _ => Ok(book.worksheet_range(name)?.rows().map(|row| row.iter().map(Cell::from_data).collect()).collect()),
    }
}

/// Các ô có nội dung của một trang Excel. Một ô ở góc xa không được kéo theo hàng tỷ ô trống.
#[derive(Default)]
struct Sparse {
    cells: Vec<(u32, u32, Cell)>,
    letters: usize,
}

impl Sparse {
    fn add(&mut self, (row, column): (u32, u32), cell: Cell) -> Result<()> {
        if let Cell::Text(text) = &cell {
            // Nhiều ô có thể cùng trỏ tới một câu rất dài.
            self.letters += text.len();
        }
        if self.cells.len() >= MOST_CELLS || self.letters > 1 << 30 {
            return Err(too_large());
        }
        if cell != Cell::Empty {
            self.cells.push((row, column, cell));
        }
        Ok(())
    }

    /// Các hàng có nội dung, kể từ cột đầu tiên có nội dung. Hàng ngắn được bù cho bằng nhau khi còn đủ chỗ.
    fn rows(self, room: &mut usize) -> Result<Vec<Vec<Cell>>> {
        let first = self.cells.iter().map(|c| c.1).min().unwrap_or(0);
        let mut widths: BTreeMap<u32, usize> = BTreeMap::new();
        for (row, column, _) in &self.cells {
            let width = widths.entry(*row).or_default();
            *width = (*width).max((column - first) as usize + 1);
        }
        let widest = widths.values().copied().max().unwrap_or(0);
        if widths.len().saturating_mul(widest) <= *room {
            widths.values_mut().for_each(|w| *w = widest);
        }
        *room = room.checked_sub(widths.values().sum()).ok_or_else(too_large)?;
        let mut rows: BTreeMap<u32, Vec<Cell>> = widths.into_iter().map(|(row, width)| (row, vec![Cell::Empty; width])).collect();
        for (row, column, cell) in self.cells {
            rows.get_mut(&row).expect("hàng đã có")[(column - first) as usize] = cell;
        }
        Ok(rows.into_values().collect())
    }
}

fn is_csv(path: &Path) -> bool {
    matches!(extension_of(path).as_str(), "csv" | "tsv")
}

/// Dấu ngăn cột: ký tự có mặt đều nhất ở các dòng đầu, không tính trong ngoặc kép.
fn delimiter(text: &str) -> u8 {
    let mut best = (0, b',');
    for candidate in [b',', b';', b'\t', b'|'] {
        let mut quoted = false;
        let mut counts = vec![0usize];
        for byte in text.bytes().take(64 * 1024) {
            match byte {
                b'"' => quoted = !quoted,
                b'\n' if !quoted => counts.push(0),
                _ if byte == candidate && !quoted => *counts.last_mut().expect("có dòng đầu") += 1,
                _ => {}
            }
        }
        counts.pop().filter(|_| counts.len() > 1);
        let first = counts.first().copied().unwrap_or(0);
        let same = counts.iter().filter(|c| **c == first).count();
        let score = if first == 0 { 0 } else { same * 1000 / counts.len() * 100 + first.min(99) };
        if score > best.0 {
            best = (score, candidate);
        }
    }
    best.1
}

pub fn read(path: &Path) -> Result<Vec<Sheet>> {
    let mut sheets = if is_csv(path) {
        let content = text::decode(&std::fs::read(path)?);
        let mut lines = content.as_str();
        // Excel ghi dòng "sep=;" để báo dấu ngăn.
        let mut separator = None;
        if let Some(rest) = lines.strip_prefix("sep=") {
            separator = rest.bytes().next();
            lines = rest.split_once('\n').map_or("", |(_, rest)| rest);
        }
        let separator = separator.unwrap_or_else(|| delimiter(lines));
        let mut reader = csv::ReaderBuilder::new().has_headers(false).flexible(true).delimiter(separator).from_reader(lines.as_bytes());
        let mut rows = Vec::new();
        for record in reader.records() {
            rows.push(record?.iter().map(|c| if c.is_empty() { Cell::Empty } else { Cell::Text(c.to_owned()) }).collect());
        }
        vec![Sheet { name: output::stem(path), rows }]
    } else {
        let mut book = calamine::open_workbook_auto(path).with_context(|| format!("{} {}", tr("Cannot read", "Không đọc được"), path.display()))?;
        let mut sheets = Vec::new();
        let mut room = MOST_CELLS;
        for about in book.sheets_metadata().to_vec() {
            let name = about.name;
            let rows = read_sheet(&mut book, &name, &mut room).with_context(|| format!("{} {} ({name})", tr("Cannot read", "Không đọc được"), path.display()));
            // Trang biểu đồ không có ô nào. Trang bảng mà hỏng thì phải báo, không lặng lẽ bỏ qua.
            let rows = match rows {
                Err(_) if about.typ != SheetType::WorkSheet => continue,
                rows => rows?,
            };
            sheets.push(Sheet { name, rows });
        }
        sheets
    };
    for sheet in &mut sheets {
        sheet.rows.retain(|row| row.iter().any(|c| !c.is_empty()));
    }
    sheets.retain(|s| !s.rows.is_empty());
    if sheets.is_empty() {
        bail!("{}: {}", output::name(path), tr("the table is empty", "bảng trống"));
    }
    Ok(sheets)
}

/// Tên cột, luôn khác nhau; cột không tên gọi theo chữ cái như Excel.
fn headers(rows: &[Vec<Cell>]) -> Vec<String> {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut names: Vec<String> = Vec::new();
    for index in 0..width {
        let mut name = rows[0].get(index).map(|c| c.text().split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
        if name.is_empty() {
            name = format!("{} {}", tr("Column", "Cột"), rust_xlsxwriter::column_number_to_name(index as u16));
        }
        let base = name.clone();
        let mut number = 2;
        while names.contains(&name) {
            name = format!("{base} ({number})");
            number += 1;
        }
        names.push(name);
    }
    names
}

/// Mẫu so sánh: bỏ khoảng trắng thừa và khác biệt hoa thường khi được yêu cầu.
fn normalized(cell: &Cell, loose: bool) -> String {
    let text = cell.text();
    if loose { text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase() } else { text }
}

const MAXIMUM_ROWS: usize = 1_048_576;

fn fill_sheet(sheet: &mut Worksheet, rows: &[Vec<Cell>], convert: bool) -> Result<()> {
    if rows.len() > MAXIMUM_ROWS {
        bail!("{} ({})", tr("Excel cannot hold this many rows; choose CSV.", "Excel không chứa được ngần này dòng; hãy chọn CSV."), rows.len());
    }
    let (header, date, time) = (Format::new().set_bold(), Format::new().set_num_format("dd/mm/yyyy"), Format::new().set_num_format("dd/mm/yyyy hh:mm:ss"));
    let decimals = ["0.0", "0.00"].map(|f| Format::new().set_num_format(f));
    for (y, row) in rows.iter().enumerate() {
        for (x, cell) in row.iter().enumerate() {
            let (y, x) = (y as u32, x as u16);
            if let Some((value, places)) = cell.padded().filter(|_| convert) {
                sheet.write_number_with_format(y, x, value, &decimals[places - 1])?;
                continue;
            }
            match if convert { cell.typed() } else { cell.clone() } {
                Cell::Empty => {}
                Cell::Text(text) if y == 0 => drop(sheet.write_string_with_format(y, x, text, &header)?),
                // Excel giới hạn 32767 ký tự mỗi ô.
                Cell::Text(text) => drop(sheet.write_string(y, x, text.chars().take(32_767).collect::<String>())?),
                Cell::Number(value) => drop(sheet.write_number(y, x, value)?),
                Cell::Bool(value) => drop(sheet.write_boolean(y, x, value)?),
                Cell::Date(serial) => drop(sheet.write_number_with_format(y, x, serial, if serial.fract() == 0.0 { &date } else { &time })?),
            }
        }
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    sheet.set_freeze_panes(1, 0)?;
    sheet.autofilter(0, 0, (rows.len().max(1) - 1) as u32, width as u16 - 1)?;
    sheet.autofit();
    Ok(())
}

fn write_csv(rows: &[Vec<Cell>], separator: u8, path: &Path) -> Result<()> {
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    // Có dấu đầu file thì Excel mới hiện đúng tiếng Việt.
    std::io::Write::write_all(&mut file, "\u{feff}".as_bytes())?;
    let mut writer = csv::WriterBuilder::new().flexible(true).delimiter(separator).from_writer(file);
    for row in rows {
        writer.write_record(row.iter().map(Cell::text))?;
    }
    writer.flush()?;
    Ok(())
}

/// Tên trang tính Excel nhận: tối đa 31 ký tự, không trùng nhau.
fn sheet_name(name: &str, used: &mut HashSet<String>) -> String {
    let clean: String = name.chars().map(|c| if r"[]:*?/\".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim_matches('\'').trim();
    let base: String = if clean.is_empty() { "Sheet".into() } else { clean.chars().take(27).collect() };
    let full: String = if clean.is_empty() { base.clone() } else { clean.chars().take(31).collect() };
    let mut candidate = full;
    let mut number = 2;
    while !used.insert(candidate.to_lowercase()) {
        candidate = format!("{base} {number}");
        number += 1;
    }
    candidate
}

fn write(sheets: &[Sheet], target: PathBuf, convert: bool, separator: u8) -> Result<PathBuf> {
    let draft = Draft::new(target);
    if is_csv(&draft.temporary) {
        write_csv(&sheets[0].rows, separator, &draft.temporary)?;
    } else {
        let mut book = Workbook::new();
        let mut used = HashSet::new();
        for sheet in sheets {
            let page = book.add_worksheet();
            page.set_name(sheet_name(&sheet.name, &mut used))?;
            fill_sheet(page, &sheet.rows, convert)?;
        }
        book.save(&draft.temporary)?;
    }
    draft.keep()
}

/// Ghi một bảng chữ thành file Excel, thay file cũ nếu có; số được nhận ra khi không mất gì.
pub fn save_workbook(name: &str, rows: Vec<Vec<String>>, path: &Path) -> Result<()> {
    if rows.len() > MAXIMUM_ROWS {
        bail!(tr("Excel holds at most 1,048,576 rows.", "Excel chỉ chứa được 1.048.576 dòng."));
    }
    let rows: Vec<Vec<Cell>> = rows.into_iter().map(|r| r.into_iter().map(|c| if c.is_empty() { Cell::Empty } else { Cell::Text(c) }).collect()).collect();
    let draft = Draft::new(path.to_owned());
    let mut book = Workbook::new();
    let page = book.add_worksheet();
    page.set_name(sheet_name(name, &mut HashSet::new()))?;
    fill_sheet(page, &rows, true)?;
    book.save(&draft.temporary)?;
    std::fs::rename(&draft.temporary, path).with_context(|| format!("cannot write {}", path.display()))
}

fn format_field() -> Field {
    Field::choice("format", tr("Result", "Kết quả"), &[("same", tr("Same kind as the original", "Cùng loại với file gốc")), ("xlsx", "Excel (.xlsx)"), ("csv", "CSV")], "same")
}

fn target_extension(values: &Values, source: &Path) -> &'static str {
    match values.text("format") {
        "csv" => "csv",
        "same" if extension_of(source) == "tsv" => "tsv",
        "same" if is_csv(source) => "csv",
        _ => "xlsx",
    }
}

pub fn fields(id: &str, files: &[PathBuf]) -> Result<Vec<Field>> {
    if id == "table-merge" {
        return Ok(vec![
            Field::choice(
                "mode",
                tr("How", "Cách gộp"),
                &[
                    ("rows", tr("One table, columns matched by name", "Một bảng, ghép cột theo tên")),
                    ("sheets", tr("One Excel file, each table on its own sheet", "Một file Excel, mỗi bảng một trang")),
                ],
                "rows",
            ),
            Field::switch("all", tr("Take every sheet, not only the first", "Lấy mọi trang tính, không chỉ trang đầu"), false),
            Field::switch("source", tr("Add a column with the file name", "Thêm cột ghi tên file nguồn"), true).when("mode", &["rows"]),
            format_field().when("mode", &["rows"]),
        ]);
    }
    let first = files.first().context(tr("Choose a table first.", "Hãy chọn bảng trước."))?;
    let columns = headers(&read(first)?[0].rows);
    let single = |default: &str| Field::new("column", tr("Column", "Cột"), Input::Choice(columns.iter().map(|c| (c.clone(), c.clone())).collect()), default).transient();
    Ok(match id {
        "table-dedupe" => vec![
            Field::new("columns", tr("Compare these columns (none = whole row)", "So theo các cột (bỏ trống = cả dòng)"), Input::Many(columns.clone()), "").transient(),
            Field::choice("keep", tr("Keep", "Giữ lại"), &[("first", tr("The first row", "Dòng đầu tiên")), ("last", tr("The last row", "Dòng cuối cùng"))], "first"),
            Field::switch("loose", tr("Ignore upper case and extra spaces", "Không phân biệt hoa thường và khoảng trắng thừa"), true),
            Field::switch("removed", tr("Also save the removed rows", "Lưu riêng các dòng bị lọc"), true),
            format_field(),
        ],
        "table-split" => vec![
            single(&columns[0]),
            Field::choice("mode", tr("Into", "Tách thành"), &[("files", tr("Separate files", "Nhiều file")), ("sheets", tr("Sheets of one Excel file", "Nhiều trang trong một file Excel"))], "files"),
            format_field().when("mode", &["files"]),
        ],
        _ => {
            let rows = &read(first)?[0].rows;
            let numeric: Vec<&String> = columns.iter().enumerate().filter(|(i, _)| numbers(rows, *i).is_some()).map(|(_, c)| c).collect();
            let label = columns.iter().find(|c| !numeric.contains(c)).unwrap_or(&columns[0]);
            let value = numeric.iter().find(|c| **c != label).map_or("", |c| c.as_str());
            vec![
                Field { label: tr("Names from column", "Nhãn lấy từ cột"), ..single(label) },
                Field::new("values", tr("Numbers from columns (none = count rows)", "Số lấy từ cột (bỏ trống = đếm số dòng)"), Input::Many(numeric.into_iter().cloned().collect()), value).transient(),
                Field::choice("kind", tr("Kind", "Kiểu"), &[("auto", tr("Automatic", "Tự chọn")), ("bar", tr("Horizontal bars", "Thanh ngang")), ("column", tr("Columns", "Cột đứng")), ("line", tr("Line", "Đường"))], "auto"),
                Field::choice("order", tr("Order", "Thứ tự"), &[("auto", tr("Automatic", "Tự chọn")), ("size", tr("Largest first", "Lớn trước")), ("table", tr("As in the table", "Như trong bảng"))], "auto"),
                Field::new("title", tr("Title", "Tiêu đề"), Input::Text(""), "").transient(),
            ]
        }
    })
}

pub fn run(id: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    if id == "table-merge" {
        return merge(files, values, control);
    }
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        results.push(match id {
            "table-dedupe" => dedupe(file, values),
            "table-split" => split(file, values, control),
            _ => chart(file, values),
        });
        control.set_progress((index + 1) as f64 / files.len() as f64);
    }
    let mut report = Report::collect(files, results);
    if !report.files.is_empty() && files.iter().any(|f| !is_csv(f)) && id != "table-chart" {
        report.notes.push(plain_note());
    }
    Ok(report)
}

fn plain_note() -> String {
    tr("The new file holds values only: formulas became results and colours were not copied. The original is unchanged.", "File mới chỉ chứa giá trị: công thức đã thành kết quả, màu sắc không chép theo. File gốc giữ nguyên.").into()
}

fn merge(files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let mut tables: Vec<(String, String, Sheet)> = Vec::new();
    let mut notes = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        let sheets = read(file)?;
        let take = if values.on("all") { sheets.len() } else { 1 };
        let many = take > 1;
        if take < sheets.len() {
            notes.push(unused_sheets(file, &sheets[0].name, sheets.len() - take));
        }
        for sheet in sheets.into_iter().take(take) {
            let label = if many { format!("{} - {}", output::name(file), sheet.name) } else { output::name(file) };
            // Nhiều file thì tên trang phải nói được nó từ file nào.
            let page = if !many { output::stem(file) } else if files.len() == 1 { sheet.name.clone() } else { format!("{} - {}", output::stem(file), sheet.name) };
            tables.push((label, page, sheet));
        }
        control.set_progress((index + 1) as f64 / files.len() as f64 * 0.7);
    }
    let convert = files.iter().any(|f| is_csv(f));
    let (sheets, extension) = if values.is("mode", "sheets") {
        let sheets: Vec<Sheet> = tables.into_iter().map(|(_, name, sheet)| Sheet { name, rows: sheet.rows }).collect();
        notes.push(format!("{} {}", sheets.len(), tr("sheets", "trang tính")));
        (sheets, "xlsx")
    } else {
        let mut columns: Vec<String> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        for (label, _, sheet) in &tables {
            let map: Vec<usize> = headers(&sheet.rows)
                .into_iter()
                .map(|name| {
                    *places.entry(name.to_lowercase()).or_insert_with(|| {
                        columns.push(name);
                        columns.len() - 1
                    })
                })
                .collect();
            for row in &sheet.rows[1..] {
                let mut merged = vec![Cell::Empty; columns.len() + 1];
                merged[0] = Cell::Text(label.clone());
                row.iter().zip(&map).for_each(|(cell, place)| merged[place + 1] = cell.clone());
                rows.push(merged);
            }
        }
        let mut header = vec![Cell::Text(tr("File", "File nguồn").into())];
        header.extend(columns.iter().cloned().map(Cell::Text));
        rows.insert(0, header);
        rows.iter_mut().for_each(|row| row.resize(columns.len() + 1, Cell::Empty));
        if !values.on("source") {
            rows.iter_mut().for_each(|row| drop(row.remove(0)));
        }
        notes.push(format!("{} {}, {} {}, {} {}", tables.len(), tr("tables", "bảng"), rows.len() - 1, tr("rows", "dòng"), columns.len(), tr("columns", "cột")));
        (vec![Sheet { name: tr("Merged", "Gộp").into(), rows }], target_extension(values, &files[0]))
    };
    let target = output::unused(output::parent(&files[0]).join(format!("{}.{extension}", tr("merged", "gộp"))));
    let path = write(&sheets, target, convert, separator(values, &files[0]))?;
    if files.iter().any(|f| !is_csv(f)) {
        notes.push(plain_note());
    }
    Ok(Report { files: vec![path], notes, ..Report::default() })
}

fn column_index(headers: &[String], name: &str) -> Result<usize> {
    headers.iter().position(|h| h == name).with_context(|| format!("{} \"{name}\"", tr("There is no column", "Không có cột")))
}

fn dedupe(file: &Path, values: &Values) -> Result<Report> {
    let (sheet, others, unused) = first_sheet(file)?;
    let headers = headers(&sheet.rows);
    let columns = values.list("columns").into_iter().map(|c| column_index(&headers, c)).collect::<Result<Vec<_>>>()?;
    let loose = values.on("loose");
    let key = |row: &Vec<Cell>| -> String {
        let chosen: Vec<usize> = if columns.is_empty() { (0..headers.len()).collect() } else { columns.clone() };
        chosen.iter().map(|i| row.get(*i).map(|c| normalized(c, loose)).unwrap_or_default()).collect::<Vec<_>>().join("\u{1f}")
    };
    let body = &sheet.rows[1..];
    let mut seen = HashSet::new();
    let mut keep = vec![false; body.len()];
    let order: Vec<usize> = if values.is("keep", "last") { (0..body.len()).rev().collect() } else { (0..body.len()).collect() };
    for index in order {
        let key = key(&body[index]);
        // Dòng trống ở các cột so sánh thì không coi là trùng nhau.
        keep[index] = key.chars().all(|c| c == '\u{1f}') || seen.insert(key);
    }
    let pick = |wanted: bool| -> Vec<Vec<Cell>> { std::iter::once(&sheet.rows[0]).chain(body.iter().zip(&keep).filter(|(_, k)| **k == wanted).map(|(row, _)| row)).cloned().collect() };
    let (kept, removed) = (pick(true), pick(false));
    if removed.len() == 1 {
        return Ok(Report { notes: vec![format!("{}: {}", output::name(file), tr("no duplicate rows", "không có dòng trùng"))], ..Report::default() });
    }
    let note = format!("{}: {} {}, {} {}", output::name(file), removed.len() - 1, tr("duplicate rows removed", "dòng trùng đã lọc"), kept.len() - 1, tr("rows kept", "dòng còn lại"));
    let (extension, separator) = (target_extension(values, file), separator(values, file));
    let mut notes = vec![note];
    let suffix = tr("_unique", "_lọc trùng");
    let mut files = Vec::new();
    if extension != "xlsx" {
        notes.extend(unused);
        files.push(write(&[Sheet { name: String::new(), rows: kept }], beside(file, suffix, extension), false, separator)?);
        if values.on("removed") {
            files.push(write(&[Sheet { name: String::new(), rows: removed }], beside(file, tr("_removed", "_bị lọc"), extension), false, separator)?);
        }
    } else {
        let mut sheets = vec![Sheet { name: sheet.name, rows: kept }];
        // Các trang khác đi theo nguyên vẹn.
        sheets.extend(others);
        if values.on("removed") {
            sheets.push(Sheet { name: tr("Removed", "Bị lọc").into(), rows: removed });
        }
        files.push(write(&sheets, beside(file, suffix, "xlsx"), is_csv(file), separator)?);
    }
    Ok(Report { files, notes, ..Report::default() })
}

fn split(file: &Path, values: &Values, control: &Control) -> Result<Report> {
    let (sheet, _, unused) = first_sheet(file)?;
    let separator = separator(values, file);
    let column = column_index(&headers(&sheet.rows), values.text("column"))?;
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, (String, Vec<Vec<Cell>>)> = HashMap::new();
    for row in &sheet.rows[1..] {
        let cell = row.get(column).cloned().unwrap_or(Cell::Empty);
        let key = normalized(&cell, true);
        let group = groups.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            let name = cell.text().trim().to_owned();
            (if name.is_empty() { tr("(empty)", "(trống)").into() } else { name }, vec![sheet.rows[0].clone()])
        });
        group.1.push(row.clone());
    }
    let limit = if values.is("mode", "sheets") { 250 } else { 2000 };
    if groups.len() > limit {
        bail!("{} ({}, {} {limit})", tr("This column has too many different values.", "Cột này có quá nhiều giá trị khác nhau."), groups.len(), tr("at most", "tối đa"));
    }
    let count = order.len();
    let sheets = order.iter().filter_map(|key| groups.remove(key)).map(|(name, rows)| Sheet { name, rows });
    let note = format!("{}: {count} {}", output::name(file), tr("parts", "phần"));
    let path = if values.is("mode", "sheets") {
        write(&sheets.collect::<Vec<_>>(), beside(file, tr("_split", "_tách"), "xlsx"), is_csv(file), separator)?
    } else {
        let folder = output::unused(output::parent(file).join(format!("{}{}", output::stem(file), tr("_split", "_tách"))));
        std::fs::create_dir_all(&folder)?;
        let extension = target_extension(values, file);
        for (index, sheet) in sheets.enumerate() {
            control.check()?;
            let target = output::unused(folder.join(format!("{}.{extension}", clean_name(&sheet.name))));
            write(&[sheet], target, is_csv(file), separator)?;
            control.set_progress((index + 1) as f64 / count as f64);
        }
        folder
    };
    Ok(Report { files: vec![path], notes: std::iter::once(note).chain(unused).collect(), ..Report::default() })
}

/// Giá trị số của một cột, hoặc `None` nếu cột chủ yếu là chữ. Hiểu cả "1.234.567" và "1,234.5".
fn numbers(rows: &[Vec<Cell>], column: usize) -> Option<Vec<Option<f64>>> {
    let cells: Vec<&Cell> = rows.get(1..)?.iter().map(|r| r.get(column).unwrap_or(&Cell::Empty)).collect();
    let texts: Vec<String> = cells
        .iter()
        .filter_map(|c| if let Cell::Text(t) = c { Some(t.trim().trim_end_matches(['đ', '₫', '%', '$', ' ']).trim_start_matches(['$', '₫']).trim_end_matches("VND").trim().to_owned()) } else { None })
        .collect();
    let grouped = |text: &str, separator: char| {
        let whole = text.trim_start_matches('-').split(if separator == '.' { ',' } else { '.' }).next().unwrap_or("");
        let mut parts = whole.split(separator);
        parts.next().is_some_and(|p| (1..=3).contains(&p.len())) && whole.contains(separator) && parts.all(|p| p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()))
    };
    // Dấu chấm là dấu nghìn khi mọi số có dấu chấm đều chia nhóm ba, và có số chia hơn một nhóm hoặc có phần lẻ sau dấu phẩy.
    let thousands = |separator: char| {
        let with: Vec<&String> = texts.iter().filter(|t| t.contains(separator)).collect();
        !with.is_empty() && with.iter().all(|t| grouped(t, separator)) && (separator == ',' || with.iter().any(|t| t.matches('.').count() > 1 || t.contains(',')) || with.len() > 1 && with.iter().all(|t| t.ends_with('0')))
    };
    let (dot, comma) = (thousands('.'), thousands(','));
    let parse = |cell: &Cell| match cell {
        Cell::Number(value) => Some(*value),
        Cell::Text(text) => {
            let text = text.trim().trim_end_matches(['đ', '₫', '%', '$', ' ']).trim_start_matches(['$', '₫']).trim_end_matches("VND").trim();
            let text = if dot { text.replace('.', "").replace(',', ".") } else if comma { text.replace(',', "") } else { text.replace(',', ".") };
            text.parse::<f64>().ok().filter(|v| v.is_finite())
        }
        _ => None,
    };
    let parsed: Vec<Option<f64>> = cells.iter().map(|c| parse(c)).collect();
    let filled = cells.iter().filter(|c| !c.is_empty()).count();
    (filled > 0 && parsed.iter().flatten().count() * 10 >= filled * 8).then_some(parsed)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    pub values: Vec<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Bar,
    Column,
    Line,
}

/// Số mục vẽ được mà chữ vẫn đọc rõ.
const MAXIMUM_BARS: usize = 20;

fn chart(file: &Path, values: &Values) -> Result<Report> {
    let (sheet, _, unused) = first_sheet(file)?;
    let headers = headers(&sheet.rows);
    let label = column_index(&headers, values.text("column"))?;
    let chosen = values.list("values");
    if chosen.len() > 4 {
        bail!(tr("Choose at most 4 columns of numbers.", "Hãy chọn tối đa 4 cột số."));
    }
    let mut series: Vec<(String, Option<Vec<Option<f64>>>)> = Vec::new();
    for name in &chosen {
        series.push(((*name).to_owned(), Some(numbers(&sheet.rows, column_index(&headers, name)?).with_context(|| format!("\"{name}\": {}", tr("not numbers", "không phải số")))?)));
    }
    if series.is_empty() {
        series.push((tr("Number of rows", "Số dòng").into(), None));
    }
    // Cộng các dòng cùng nhãn.
    let mut labels: Vec<String> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut data: Vec<Series> = series.iter().map(|(name, _)| Series { name: name.clone(), values: Vec::new() }).collect();
    let mut dates = true;
    for (index, row) in sheet.rows[1..].iter().enumerate() {
        let cell = row.get(label).unwrap_or(&Cell::Empty);
        dates &= matches!(cell, Cell::Date(_)) || is_date(&cell.text());
        let text = if cell.is_empty() { tr("(empty)", "(trống)").to_owned() } else { cell.text().trim().to_owned() };
        let place = *places.entry(text.to_lowercase()).or_insert_with(|| {
            labels.push(text);
            data.iter_mut().for_each(|s| s.values.push(0.0));
            labels.len() - 1
        });
        for (series, (_, numbers)) in data.iter_mut().zip(&series) {
            series.values[place] += numbers.as_ref().map_or(1.0, |n| n[index].unwrap_or(0.0));
        }
    }
    if labels.is_empty() {
        bail!(tr("The table has no rows under the header.", "Bảng không có dòng nào dưới tiêu đề."));
    }
    let longest = labels.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let kind = match values.text("kind") {
        "bar" => Kind::Bar,
        "column" => Kind::Column,
        "line" => Kind::Line,
        _ if dates && labels.len() > 2 => Kind::Line,
        _ if labels.len() > 8 || longest > 12 => Kind::Bar,
        _ => Kind::Column,
    };
    let order = values.text("order");
    if order == "size" || (order == "auto" && kind != Kind::Line && !dates) {
        let mut indexes: Vec<usize> = (0..labels.len()).collect();
        indexes.sort_by(|a, b| data[0].values[*b].total_cmp(&data[0].values[*a]));
        labels = indexes.iter().map(|i| labels[*i].clone()).collect();
        data.iter_mut().for_each(|s| s.values = indexes.iter().map(|i| s.values[*i]).collect());
    } else if dates && order == "auto" {
        let mut indexes: Vec<usize> = (0..labels.len()).collect();
        indexes.sort_by_key(|i| date_key(&labels[*i]));
        labels = indexes.iter().map(|i| labels[*i].clone()).collect();
        data.iter_mut().for_each(|s| s.values = indexes.iter().map(|i| s.values[*i]).collect());
    }
    let title = match values.text("title").trim() {
        "" => format!("{} {} {}", data.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "), tr("by", "theo"), headers[label]),
        given => given.to_owned(),
    };

    // File Excel giữ đủ mọi mục và một biểu đồ sửa được.
    let mut rows = vec![std::iter::once(Cell::Text(headers[label].clone())).chain(data.iter().map(|s| Cell::Text(s.name.clone()))).collect::<Vec<_>>()];
    rows.extend(labels.iter().enumerate().map(|(i, l)| std::iter::once(Cell::Text(l.clone())).chain(data.iter().map(|s| Cell::Number(s.values[i]))).collect()));
    let excel = Draft::new(beside(file, tr("_chart", "_biểu đồ"), "xlsx"));
    let mut book = Workbook::new();
    let page = book.add_worksheet();
    page.set_name("Data")?;
    fill_sheet(page, &rows, false)?;
    let shown = if kind == Kind::Line { labels.len() } else { labels.len().min(MAXIMUM_BARS) } as u32;
    let mut native = Chart::new(match kind {
        Kind::Bar => ChartType::Bar,
        Kind::Column => ChartType::Column,
        Kind::Line => ChartType::Line,
    });
    native.title().set_name(&title);
    for (index, _) in data.iter().enumerate() {
        let column = index as u16 + 1;
        let color = u32::from_str_radix(&COLORS[index][1..], 16)?;
        native
            .add_series()
            .set_categories(("Data", 1, 0, shown, 0))
            .set_values(("Data", 1, column, shown, column))
            .set_name(("Data", 0, column))
            .set_format(rust_xlsxwriter::ChartFormat::new().set_solid_fill(rust_xlsxwriter::ChartSolidFill::new().set_color(color)).set_line(rust_xlsxwriter::ChartLine::new().set_color(color).set_width(2)));
    }
    if data.len() == 1 {
        native.legend().set_hidden();
    }
    if kind == Kind::Bar {
        native.x_axis().set_reverse();
    }
    native.set_width(900).set_height(if kind == Kind::Bar { 200 + shown * 24 } else { 480 });
    page.insert_chart(1, data.len() as u16 + 2, &native)?;
    book.save(&excel.temporary)?;

    let mut notes = Vec::new();
    if kind != Kind::Line && labels.len() > MAXIMUM_BARS {
        // Gộp phần đuôi để tổng vẫn đúng.
        let rest = labels.len() - (MAXIMUM_BARS - 1);
        labels.truncate(MAXIMUM_BARS - 1);
        labels.push(format!("{} ({rest})", tr("Others", "Còn lại")));
        for series in &mut data {
            let others = series.values.split_off(MAXIMUM_BARS - 1).iter().sum();
            series.values.push(others);
        }
        notes.push(format!("{} {}", tr("The picture groups the small items under \"Others\":", "Ảnh gộp các mục nhỏ vào \"Còn lại\":"), rest));
    }
    let svg = TemporaryFile(temporary_file("chart.svg"));
    std::fs::write(&svg.0, draw(&title, &labels, &data, kind))?;
    let (picture, _) = fc_engine::image_io::decode(&svg.0, 1.5, None)?;
    let image = Draft::new(beside(file, tr("_chart", "_biểu đồ"), "png"));
    crate::picture::save(&picture, &image.temporary, 100)?;
    Ok(Report { files: vec![image.keep()?, excel.keep()?], notes: notes.into_iter().chain(unused).collect(), ..Report::default() })
}

/// Khoá xếp thứ tự ngày dạng năm-tháng-ngày hoặc ngày/tháng/năm.
fn date_key(text: &str) -> Vec<u32> {
    let mut parts: Vec<u32> = text.split(['-', '/', '.', ' ', ':']).filter_map(|p| p.trim_start_matches(['T', 't']).parse().ok()).collect();
    let date = parts.len().min(3);
    if date >= 2 && parts[0] <= 31 && parts[date - 1] > 31 {
        parts[..date].reverse();
    }
    parts
}

fn is_date(text: &str) -> bool {
    let first = text.trim().split(' ').next().unwrap_or("");
    let parts: Vec<&str> = first.split(['-', '/']).map(|p| p.trim_start_matches('T')).collect();
    matches!(parts.len(), 2 | 3) && parts.iter().all(|p| (1..=4).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit())) && parts.iter().any(|p| p.len() == 4)
}

/// Bốn màu đầu của bảng màu đã kiểm tra cho người mù màu, theo thứ tự cố định.
const COLORS: [&str; 4] = ["#257de0", "#f47230", "#00b894", "#f2a600"];
const INK: &str = "#191919";
const MUTED: &str = "#666666";

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn shorten(text: &str, length: usize) -> String {
    if text.chars().count() <= length { text.to_owned() } else { text.chars().take(length.saturating_sub(1)).collect::<String>() + "…" }
}

/// "12.345,6" theo cách viết của ngôn ngữ đang dùng, rút gọn số rất lớn.
fn short_number(value: f64) -> String {
    // Chữ Hán và Hàn đếm theo vạn (10^4) và ức (10^8).
    let myriad = match lang::current() {
        Language::Japanese => Some(("億", "万")),
        Language::SimplifiedChinese => Some(("亿", "万")),
        Language::TraditionalChinese => Some(("億", "萬")),
        Language::Korean => Some(("억", "만")),
        _ => None,
    };
    let (value, unit) = match (value.abs(), myriad) {
        (v, Some((unit, _))) if v >= 1e8 => (value / 1e8, unit),
        (v, Some((_, unit))) if v >= 1e6 => (value / 1e4, unit),
        (_, Some(_)) => (value, ""),
        (v, None) if v >= 1e9 => (value / 1e9, tr("B", " tỷ")),
        (v, None) if v >= 1e6 => (value / 1e6, tr("M", " tr")),
        _ => (value, ""),
    };
    let decimals = if value.abs() >= 100.0 || value.fract().abs() < 0.005 { 0 } else if unit.is_empty() && value.abs() >= 10.0 { 1 } else { 2 };
    let text = format!("{:.decimals$}", value.abs());
    let (whole, fraction) = text.split_once('.').map_or((text.as_str(), ""), |(w, f)| (w, f.trim_end_matches('0')));
    let digits: Vec<char> = whole.chars().collect();
    let mut grouped = String::new();
    for (index, digit) in digits.iter().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push_str(tr(",", "."));
        }
        grouped.push(*digit);
    }
    if !fraction.is_empty() {
        grouped += tr(".", ",");
        grouped += fraction;
    }
    format!("{}{grouped}{unit}", if value < 0.0 && grouped != "0" { "-" } else { "" })
}

/// Các vạch tròn số bao trọn dữ liệu và số 0.
fn ticks(low: f64, high: f64) -> Vec<f64> {
    let (low, high) = (low.min(0.0), high.max(0.0));
    let span = if high > low { high - low } else { 1.0 };
    let raw = span / 5.0;
    let power = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().map(|m| m * power).find(|s| *s >= raw * 0.999).unwrap_or(power * 10.0);
    let first = (low / step).floor() as i64;
    let last = (high / step).ceil() as i64;
    (first..=last.max(first + 1)).map(|i| i as f64 * step).collect()
}

fn draw(title: &str, labels: &[String], data: &[Series], kind: Kind) -> String {
    let width = 1200.0;
    let many = data.len();
    let all = || data.iter().flat_map(|s| s.values.iter().copied());
    let ticks = ticks(all().fold(0.0, f64::min), all().fold(0.0, f64::max));
    let (low, high) = (ticks[0], ticks[ticks.len() - 1]);
    let top = if many > 1 { 112.0 } else { 84.0 };
    let bar = if many == 1 { 20.0 } else { 14.0 };
    let row = bar * many as f64 + 2.0 * (many as f64 - 1.0) + 16.0;
    let height = if kind == Kind::Bar { top + row * labels.len() as f64 + 48.0 } else { 675.0 };
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" font-family="Segoe UI, Arial" font-size="15"><rect width="100%" height="100%" fill="#ffffff"/><text x="32" y="46" font-size="24" font-weight="600" fill="{INK}">{}</text>"##,
        escape(&shorten(title, 85))
    );
    if many > 1 {
        let mut x = 32.0;
        for (series, color) in data.iter().zip(COLORS) {
            let name = shorten(&series.name, 28);
            svg += &format!(r#"<rect x="{x}" y="70" width="12" height="12" rx="3" fill="{color}"/><text x="{}" y="81" fill="{INK}">{}</text>"#, x + 18.0, escape(&name));
            x += 44.0 + name.chars().count() as f64 * 8.2;
        }
    }
    if kind == Kind::Bar {
        let longest = labels.iter().map(|l| l.chars().count()).max().unwrap_or(0).min(34) as f64;
        let left = 44.0 + longest * 8.2;
        let right = width - 110.0;
        let at = |value: f64| left + (value - low) / (high - low) * (right - left);
        let bottom = height - 40.0;
        for tick in &ticks {
            svg += &format!(r##"<line x1="{0:.1}" x2="{0:.1}" y1="{1}" y2="{bottom}" stroke="#ececec"/><text x="{0:.1}" y="{2}" text-anchor="middle" font-size="13" fill="{MUTED}">{3}</text>"##, at(*tick), top - 8.0, bottom + 20.0, short_number(*tick));
        }
        for (index, label) in labels.iter().enumerate() {
            let y = top + row * index as f64;
            svg += &format!(r#"<text x="{}" y="{:.1}" text-anchor="end" fill="{INK}">{}</text>"#, left - 12.0, y + (row - 16.0) / 2.0 + 5.0, escape(&shorten(label, 34)));
            for (number, series) in data.iter().enumerate() {
                let value = series.values[index];
                let y = y + number as f64 * (bar + 2.0);
                svg += &rounded(at(0.0), y, at(value), y + bar, false, COLORS[number]);
                let (x, anchor) = if value < 0.0 { (at(value) - 6.0, "end") } else { (at(value) + 6.0, "start") };
                svg += &format!(r#"<text x="{x:.1}" y="{:.1}" text-anchor="{anchor}" font-size="13" fill="{INK}">{}</text>"#, y + bar / 2.0 + 4.5, short_number(value));
            }
        }
        svg += &format!(r##"<line x1="{0:.1}" x2="{0:.1}" y1="{1}" y2="{bottom}" stroke="#b5b5b5"/>"##, at(0.0), top - 8.0);
        return svg + "</svg>";
    }

    let (left, right, bottom) = (96.0, width - 40.0, height - 64.0);
    let at = |value: f64| bottom - (value - low) / (high - low) * (bottom - top);
    for tick in &ticks {
        svg += &format!(r##"<line x1="{left}" x2="{right}" y1="{0:.1}" y2="{0:.1}" stroke="#ececec"/><text x="{1}" y="{2:.1}" text-anchor="end" font-size="13" fill="{MUTED}">{3}</text>"##, at(*tick), left - 10.0, at(*tick) + 4.5, short_number(*tick));
    }
    let slot = (right - left) / labels.len() as f64;
    let middle = |index: usize| left + slot * (index as f64 + 0.5);
    // Chữ dưới trục được bỏ bớt cho khỏi chồng nhau.
    let longest = labels.iter().map(|l| l.chars().count()).max().unwrap_or(1).min(18) as f64 * 8.2 + 14.0;
    let every = (longest / slot).ceil().max(1.0) as usize;
    for (index, label) in labels.iter().enumerate().step_by(every) {
        svg += &format!(r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="14" fill="{INK}">{}</text>"#, middle(index), bottom + 24.0, escape(&shorten(label, 18)));
    }
    if kind == Kind::Column {
        let thick = ((slot * 0.7 - 2.0 * (many as f64 - 1.0)) / many as f64).clamp(2.0, 56.0);
        let group = thick * many as f64 + 2.0 * (many as f64 - 1.0);
        for index in 0..labels.len() {
            for (number, series) in data.iter().enumerate() {
                let value = series.values[index];
                let x = middle(index) - group / 2.0 + number as f64 * (thick + 2.0);
                svg += &rounded(x, at(0.0), x + thick, at(value), true, COLORS[number]);
                let label = short_number(value);
                if many == 1 && label.chars().count() as f64 * 8.0 < slot {
                    svg += &format!(r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="13" fill="{INK}">{label}</text>"#, middle(index), at(value) + if value < 0.0 { 18.0 } else { -8.0 });
                }
            }
        }
    } else {
        for (series, color) in data.iter().zip(COLORS) {
            let points: Vec<String> = series.values.iter().enumerate().map(|(i, v)| format!("{:.1},{:.1}", middle(i), at(*v))).collect();
            svg += &format!(r#"<polyline points="{}" fill="none" stroke="{color}" stroke-width="2.5" stroke-linejoin="round" stroke-linecap="round"/>"#, points.join(" "));
            let last = series.values.len() - 1;
            let marked: Vec<usize> = if series.values.len() <= 24 { (0..=last).collect() } else { vec![last] };
            for index in marked {
                svg += &format!(r##"<circle cx="{:.1}" cy="{:.1}" r="4.5" fill="{color}" stroke="#ffffff" stroke-width="2"/>"##, middle(index), at(series.values[index]));
            }
            if many == 1 {
                // Chỉ ghi số ở đỉnh và ở cuối; trục cho biết phần còn lại.
                let top = (0..=last).max_by(|a, b| series.values[*a].total_cmp(&series.values[*b])).unwrap_or(last);
                for index in if top == last { vec![last] } else { vec![top, last] } {
                    svg += &format!(r#"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="13" fill="{INK}">{}</text>"#, middle(index), at(series.values[index]) - 12.0, short_number(series.values[index]));
                }
            }
        }
    }
    svg += &format!(r##"<line x1="{left}" x2="{right}" y1="{0:.1}" y2="{0:.1}" stroke="#b5b5b5"/>"##, at(0.0));
    svg + "</svg>"
}

/// Thanh có hai góc tròn ở đầu dữ liệu, vuông ở gốc trục. `x1`,`y1` nằm trên trục.
fn rounded(x1: f64, y1: f64, x2: f64, y2: f64, vertical: bool, color: &str) -> String {
    let (length, thick) = if vertical { ((y2 - y1).abs(), (x2 - x1).abs()) } else { ((x2 - x1).abs(), (y2 - y1).abs()) };
    if length < 0.5 {
        return String::new();
    }
    let r = 4f64.min(length).min(thick / 2.0);
    let path = if vertical {
        let s = if y2 < y1 { r } else { -r };
        format!("M{x1:.1},{y1:.1}V{:.1}Q{x1:.1},{y2:.1} {:.1},{y2:.1}H{:.1}Q{x2:.1},{y2:.1} {x2:.1},{:.1}V{y1:.1}Z", y2 + s, x1 + r, x2 - r, y2 + s)
    } else {
        let s = if x2 > x1 { r } else { -r };
        format!("M{x1:.1},{y1:.1}H{:.1}Q{x2:.1},{y1:.1} {x2:.1},{:.1}V{:.1}Q{x2:.1},{y2:.1} {:.1},{y2:.1}H{x1:.1}Z", x2 - s, y1 + r, y2 - r, x2 - s)
    };
    format!(r#"<path d="{path}" fill="{color}"/>"#)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run_with(id: &str, files: &[PathBuf], pairs: &[(&str, &str)]) -> Report {
        let fields = fields(id, files).unwrap();
        let mut values = Values::defaults(&fields);
        pairs.iter().for_each(|(k, v)| values.set(&fields, k, v).unwrap());
        run(id, files, &values, &Control::default()).unwrap()
    }

    #[test]
    fn reading_csv() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.csv");
        fs::write(&file, "\u{feff}Mã;Tên;Giá\r\n007;\"A; b\";1,5\r\n;;\r\n12;C;2\r\n").unwrap();
        let sheet = &read(&file).unwrap()[0];
        assert_eq!(sheet.rows.len(), 3);
        assert_eq!(sheet.rows[1][1], Cell::Text("A; b".into()));
        assert_eq!(sheet.rows[1][0].typed(), Cell::Text("007".into()));
        assert_eq!(sheet.rows[2][0].typed(), Cell::Number(12.0));
        assert_eq!(delimiter("a,b\tc\n1\t2\n3\t4\n"), b'\t');
    }

    /// Một ô ở góc xa nhất từng làm cả trang bị bỏ qua, hoặc đòi hàng chục GB bộ nhớ.
    #[test]
    fn a_far_cell_costs_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("xa.xlsx");
        let mut book = Workbook::new();
        let sheet = book.add_worksheet();
        sheet.write(0, 0, "đầu").unwrap();
        sheet.write(1_048_575, 16_383, "cuối").unwrap();
        book.save(&file).unwrap();
        let rows = &read(&file).unwrap()[0].rows;
        assert_eq!((rows.len(), rows[0][0].text(), rows[1][16_383].text()), (2, "đầu".into(), "cuối".into()));
        // Hàng nào cũng có một ô ở cột cuối thì không thể bù hết.
        let mut cells = Sparse::default();
        (0..10_000).for_each(|row| cells.add((row, row % 2 * 16_383), Cell::Bool(true)).unwrap());
        assert!(cells.rows(&mut 1_000_000).is_err());
    }

    #[test]
    fn merging_matches_columns() {
        let folder = tempfile::tempdir().unwrap();
        let (a, b) = (folder.path().join("một.csv"), folder.path().join("hai.csv"));
        fs::write(&a, "Tên,SL\nÁo,1\nQuần,2\n").unwrap();
        fs::write(&b, "sl,Màu,tên\n3,Đỏ,Mũ\n").unwrap();
        let report = run_with("table-merge", &[a.clone(), b.clone()], &[]);
        let merged = fs::read_to_string(&report.files[0]).unwrap();
        assert!(merged.contains("một.csv,Áo,1,\n") && merged.contains("hai.csv,Mũ,3,Đỏ\n"), "{merged}");
        let report = run_with("table-merge", &[a, b], &[("mode", "sheets")]);
        let sheets = read(&report.files[0]).unwrap();
        assert_eq!(sheets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["một", "hai"]);
        assert_eq!(sheets[0].rows[1][1], Cell::Number(1.0));
    }

    #[test]
    fn duplicates_and_groups() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("khách.csv");
        fs::write(&file, "Tên,SĐT,Tỉnh\nAn,0901,Hà Nội\n an ,0901,hà nội\nBình,0902,Huế/TT\nAn,0903,Hà Nội\n").unwrap();
        let report = run_with("table-dedupe", &[file.clone()], &[]);
        assert_eq!(read(&report.files[0]).unwrap()[0].rows.len(), 4);
        let report = run_with("table-dedupe", &[file.clone()], &[("columns", "Tên"), ("keep", "last"), ("format", "xlsx")]);
        let sheets = read(&report.files[0]).unwrap();
        assert_eq!((sheets[0].rows.len(), sheets[1].rows.len()), (3, 3));
        assert_eq!(sheets[0].rows[2][1], Cell::Text("0903".into()));
        let report = run_with("table-split", &[file], &[("column", "Tỉnh")]);
        let mut names: Vec<_> = fs::read_dir(&report.files[0]).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["Huế_TT.csv", "Hà Nội.csv"]);
    }

    #[test]
    fn nothing_is_lost_on_the_way() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        // Giữ dấu ngăn cột của file gốc.
        fs::write(path("a.csv"), "Tên;Giá\nÁo;12.50\nÁo;12.50\nMũ;9.00\nMã;1.500\n").unwrap();
        let report = run_with("table-dedupe", &[path("a.csv")], &[]);
        assert!(fs::read_to_string(&report.files[0]).unwrap().contains("Áo;12.50\n"));
        fs::write(path("b.tsv"), "Tên\tGiá\nÁo\t1\nÁo\t1\n").unwrap();
        let report = run_with("table-dedupe", &[path("b.tsv")], &[]);
        assert!(extension_of(&report.files[0]) == "tsv" && fs::read_to_string(&report.files[0]).unwrap().contains("Áo\t1\n"));
        // Số có đuôi 0 vẫn là số; "1.500" có thể là một nghìn rưỡi nên giữ nguyên chữ.
        let report = run_with("table-dedupe", &[path("a.csv")], &[("format", "xlsx"), ("removed", "false")]);
        let column: Vec<Cell> = read(&report.files[0]).unwrap()[0].rows[1..].iter().map(|r| r[1].clone()).collect();
        assert_eq!(column, [Cell::Number(12.5), Cell::Number(9.0), Cell::Text("1.500".into())]);
        // Các trang khác không biến mất, và tên trang nói được file gốc.
        let book = |name: &str| {
            let rows = |t: &str| [t, "x", "x"].iter().map(|c| vec![Cell::Text((*c).into())]).collect::<Vec<_>>();
            write(&[Sheet { name: "Một".into(), rows: rows("A") }, Sheet { name: "Hai".into(), rows: rows("B") }], path(name), false, b',').unwrap()
        };
        let (first, second) = (book("Q1 - bán.xlsx"), book("Q2 - bán.xlsx"));
        let names = |report: &Report| read(&report.files[0]).unwrap().into_iter().map(|s| s.name).collect::<Vec<_>>();
        let report = run_with("table-dedupe", &[first.clone()], &[("removed", "false")]);
        assert_eq!(names(&report), ["Một", "Hai"]);
        let report = run_with("table-split", &[first.clone()], &[("column", "A")]);
        assert!(report.notes.iter().any(|n| n.contains("\"Một\", 1")), "{:?}", report.notes);
        let report = run_with("table-merge", &[first.clone(), second.clone()], &[("mode", "sheets")]);
        assert_eq!(names(&report), ["Q1 - bán", "Q2 - bán"]);
        assert_eq!(report.notes.iter().filter(|n| n.contains("\"Một\", 1")).count(), 2);
        let report = run_with("table-merge", &[first, second], &[("mode", "sheets"), ("all", "true")]);
        assert_eq!(names(&report), ["Q1 - bán - Một", "Q1 - bán - Hai", "Q2 - bán - Một", "Q2 - bán - Hai"]);
    }

    #[test]
    fn number_styles() {
        let rows = |list: &[&str]| std::iter::once("x").chain(list.iter().copied()).map(|t| vec![Cell::Text(t.into())]).collect::<Vec<_>>();
        assert_eq!(numbers(&rows(&["1.234.567 đ", "2.000"]), 0).unwrap(), [Some(1_234_567.0), Some(2000.0)]);
        assert_eq!(numbers(&rows(&["1,234.5", "2"]), 0).unwrap(), [Some(1234.5), Some(2.0)]);
        assert_eq!(numbers(&rows(&["1,5", "2.25"]), 0).unwrap(), [Some(1.5), Some(2.25)]);
        assert!(numbers(&rows(&["abc", "2"]), 0).is_none());
        assert_eq!(Cell::Date(45_000.5).text(), "2023-03-15 12:00:00");
        assert_eq!(ticks(0.0, 97.0), [0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
        assert_eq!(date_key("05/12/2025"), [2025, 12, 5]);
    }

    #[test]
    fn charts() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("doanh thu.csv");
        fs::write(&file, "Cửa hàng,Doanh thu,Đơn\nHà Nội,120,5\nĐà Nẵng,80,3\nHà Nội,30,1\n").unwrap();
        let report = run_with("table-chart", &[file], &[("values", "Doanh thu\nĐơn")]);
        assert_eq!(report.files.len(), 2);
        assert_eq!(read(&report.files[1]).unwrap()[0].rows[1], [Cell::Text("Hà Nội".into()), Cell::Number(150.0), Cell::Number(6.0)]);
        assert!(image::open(&report.files[0]).unwrap().width() == 1800);
    }
}
