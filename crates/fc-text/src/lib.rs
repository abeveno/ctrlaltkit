//! Lõi của trình soạn thảo: nội dung, con trỏ, hoàn tác, tìm và thay, tô màu cú pháp, xuống dòng theo bề rộng.
//!
//! Vị trí trong văn bản luôn là số thứ tự ký tự. Trong bộ nhớ chỉ dùng LF; kiểu xuống dòng của file được nhớ riêng.

mod command;
mod complete;
mod convert;
mod diff;
mod document;
mod files;
mod lines;
mod pretty;
mod rows;
mod search;
mod syntax;

pub use command::{Command, Scene, perform};
pub use complete::words;
pub use convert::{Recode, hashes, recode};
pub use diff::{Pair, Side, compare};
pub use document::{Caret, Change, Document, LARGEST};
pub use fc_csv::{Coding, Newline};
pub use files::{Hit, Hunt, hunt, replace_in_files};
pub use lines::{Case, LineJob};
pub use pretty::{pretty_json, pretty_xml, small_json};
pub use rows::{Row, Rows, cells};
pub use search::{Finder, Mode};
pub use syntax::{Class, Comments, Language, Painter, Piece, Symbol, symbols};
