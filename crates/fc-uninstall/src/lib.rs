//! Gỡ ứng dụng trên Windows: danh sách ứng dụng đã cài, chạy bộ gỡ của chúng, rồi tìm và dọn thứ còn sót.
//!
//! Không có gì bị xoá hẳn: thư mục vào Thùng rác, khoá registry được chép ra file .reg trước khi xoá.
#![cfg(windows)]

mod icon;
mod leftovers;
mod list;
mod registry;
mod run;
mod safety;
mod store;

pub use icon::{Icon, icon};
pub use leftovers::{Backup, Certainty, Leftover, Thing, clean, clean_from_file, hand_over, scan};
pub use list::{Kind, Program, folder_size, list, owner_of};
pub use run::{Outcome, Running, can_be_silent, start};
pub use store::remove as remove_store_app;
