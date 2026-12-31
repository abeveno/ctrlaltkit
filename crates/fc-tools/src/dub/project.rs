//! Việc đang làm của một file: lời thoại, nhân vật và các tiếng đã tách, cất cạnh cài đặt để mở lại làm tiếp.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow};
use fc_capture::tr;
use sha2::{Digest, Sha256};

use super::Project;
use crate::system::lock_file;

/// Tiếng đã tách của một bộ phim chiếm chừng 1 GB nên không giữ lâu.
const KEPT_DAYS: u64 = 7;
const LOCK: &str = ".lock";
const PROJECT: &str = "project.json";

pub struct Work {
    pub folder: PathBuf,
    /// Giữ khoá để hai cửa sổ không cùng làm một file.
    _lock: File,
}

fn store() -> Result<PathBuf> {
    Ok(fc_model::settings::user_settings_path().context("the settings folder is unknown")?.with_file_name("Dubbing"))
}

/// File gốc sửa đi thì thành việc khác.
fn place(store: &Path, tool: &str, file: &Path) -> Result<PathBuf> {
    let about = fs::metadata(file)?;
    let changed = about.modified()?.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let mut hash = Sha256::new();
    hash.update(format!("1\n{tool}\n{}\n{}\n{}", file.display(), about.len(), changed.as_millis()));
    Ok(store.join(hash.finalize().iter().take(10).map(|b| format!("{b:02x}")).collect::<String>()))
}

impl Work {
    pub fn open(tool: &str, file: &Path) -> Result<Work> {
        let store = store()?;
        clean_up(&store);
        Work::open_in(&store, tool, file)
    }

    fn open_in(store: &Path, tool: &str, file: &Path) -> Result<Work> {
        let folder = place(store, tool, file)?;
        fs::create_dir_all(&folder).with_context(|| format!("{} {}", tr("Cannot write to", "Không ghi được vào"), folder.display()))?;
        let mut lock = lock_file(&folder.join(LOCK), true).map_err(|_| anyhow!(tr("Another window is already working on this file.", "Một cửa sổ khác đang làm file này.")))?;
        lock.write_all(b"1")?;
        Ok(Work { folder, _lock: lock })
    }

    /// Lời nói đã tách khỏi nhạc, hoặc cả tiếng gốc khi không tách.
    pub fn voices(&self) -> PathBuf {
        self.folder.join("voices.flac")
    }

    pub fn music(&self) -> PathBuf {
        self.folder.join("music.flac")
    }

    /// Ghi ra file khác rồi mới đổi tên, để mất điện giữa chừng cũng không hỏng bản cũ.
    pub fn save(&self, project: &Project) -> Result<()> {
        let draft = self.folder.join("project.part");
        fs::write(&draft, serde_json::to_vec(project)?)?;
        Ok(fs::rename(&draft, self.folder.join(PROJECT))?)
    }

    pub fn load(&self) -> Option<Project> {
        load(&self.folder)
    }
}

fn load(folder: &Path) -> Option<Project> {
    serde_json::from_slice(&fs::read(folder.join(PROJECT)).ok()?).ok()
}

/// Việc làm dở lần trước với file này.
pub fn unfinished(tool: &str, file: &Path) -> Option<Project> {
    load(&place(&store().ok()?, tool, file).ok()?).filter(|p| !p.lines.is_empty())
}

fn clean_up(store: &Path) {
    let old = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > Duration::from_secs(KEPT_DAYS * 86_400)));
    for folder in fs::read_dir(store).into_iter().flatten().flatten().map(|e| e.path()) {
        let forgotten = old(&folder.join(LOCK)) && (old(&folder.join(PROJECT)) || !folder.join(PROJECT).exists());
        // Mở được khoá nghĩa là không ai đang dùng.
        if forgotten && lock_file(&folder.join(LOCK), false).is_ok() {
            let _ = fs::remove_dir_all(&folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dub::Line;

    #[test]
    fn work_can_be_continued() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("phim.mp4");
        fs::write(&file, "1").unwrap();
        let store = folder.path().join("store");
        let project = Project { file: file.clone(), lines: vec![Line { text: "Chào".into(), ..Line::default() }], ..Project::default() };
        let work = Work::open_in(&store, "dub", &file).unwrap();
        assert!(Work::open_in(&store, "dub", &file).is_err() && Work::open_in(&store, "translate", &file).is_ok());
        work.save(&project).unwrap();
        drop(work);
        assert_eq!(Work::open_in(&store, "dub", &file).unwrap().load(), Some(project));
        clean_up(&store);
        assert_eq!(fs::read_dir(&store).unwrap().count(), 2);
        fs::write(&file, "22").unwrap();
        assert_eq!(Work::open_in(&store, "dub", &file).unwrap().load(), None);
    }
}
