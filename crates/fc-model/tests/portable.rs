//! Thư mục chương trình là biến toàn cục của tiến trình, nên bài này đứng riêng một file.

use fc_model::Settings;
use fc_model::settings::{self, PORTABLE_MARKER};

#[test]
fn settings_stay_in_the_portable_folder() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join(PORTABLE_MARKER), "").unwrap();
    settings::set_program_folder(folder.path());

    assert!(settings::is_portable());
    // Không nhập thiết lập của bản .NET có thể đang có trên máy.
    assert_eq!(Settings::load().unwrap(), Settings::defaults());

    let mut changed = Settings::defaults();
    changed.max_simultaneous = 7;
    changed.save().unwrap();
    assert!(folder.path().join("Settings.user.xml").is_file());
    assert_eq!(Settings::load().unwrap(), changed);
}
