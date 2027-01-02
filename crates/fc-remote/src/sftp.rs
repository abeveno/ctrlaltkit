//! File qua SSH.

use std::io::{Read, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use fc_files::Item;
use fc_model::lang::tr;
use russh_sftp::client::SftpSession;
use russh_sftp::client::fs::Metadata;
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::files::{Files, Tick, item, join};
use crate::ssh::{self, Linked};
use crate::{Around, Server, runtime};

const CHUNK: usize = 256 * 1024;

pub struct Sftp {
    session: SftpSession,
    linked: Linked,
}

fn time(metadata: &Metadata) -> Option<SystemTime> {
    metadata.mtime.map(|s| UNIX_EPOCH + Duration::from_secs(s.into()))
}

impl Sftp {
    pub fn connect(server: &Server, around: &Around) -> Result<Sftp> {
        runtime().block_on(async {
            let linked = ssh::connect(server, around).await?;
            let channel = linked.handle.channel_open_session().await?;
            channel.request_subsystem(true, "sftp").await?;
            let config = russh_sftp::client::Config { request_timeout_secs: 60, max_concurrent_reads: 32, max_concurrent_writes: 32, ..Default::default() };
            let session = SftpSession::new_with_config(channel.into_stream(), config).await;
            let session = session.with_context(|| tr("This server lets you type commands but does not share files (SFTP is off).", "Máy chủ này cho gõ lệnh nhưng không cho xem file (chưa bật SFTP)."))?;
            Ok(Sftp { session, linked })
        })
    }
}

impl Files for Sftp {
    fn home(&mut self) -> Result<String> {
        Ok(runtime().block_on(self.session.canonicalize("."))?.to_string())
    }

    fn list(&mut self, folder: &str) -> Result<Vec<Item>> {
        runtime().block_on(async {
            let mut items = Vec::new();
            for entry in self.session.read_dir(folder).await? {
                let name = entry.file_name().to_string();
                let metadata = entry.metadata();
                let link = entry.file_type() == FileType::Symlink;
                // Liên kết tới thư mục thì phải mở được như thư mục.
                let to_folder = link && self.session.metadata(join(folder, &name)).await.is_ok_and(|m| m.is_dir());
                items.extend(item(folder, &name, metadata.is_dir() || to_folder, link, metadata.size, time(&metadata)));
            }
            Ok(items)
        })
    }

    fn stat(&mut self, path: &str) -> Result<Option<Item>> {
        runtime().block_on(async {
            if !self.session.try_exists(path).await? {
                return Ok(None);
            }
            let metadata = self.session.metadata(path).await?;
            let (folder, name) = crate::files::split(path);
            Ok(item(folder, name, metadata.is_dir(), false, metadata.size, time(&metadata)))
        })
    }

    fn read(&mut self, path: &str, out: &mut dyn Write, tick: Tick) -> Result<()> {
        runtime().block_on(async {
            let mut file = self.session.open(path).await?;
            let mut buffer = vec![0; CHUNK];
            loop {
                let read = file.read(&mut buffer).await?;
                if read == 0 {
                    break;
                }
                out.write_all(&buffer[..read])?;
                tick(read as u64)?;
            }
            Ok(file.close().await?)
        })
    }

    fn write(&mut self, path: &str, from: &mut dyn Read, tick: Tick) -> Result<()> {
        runtime().block_on(async {
            let mut file = self.session.open_with_flags(path, OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE).await?;
            let mut buffer = vec![0; CHUNK];
            loop {
                let read = from.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                file.write_all(&buffer[..read]).await?;
                tick(read as u64)?;
            }
            file.flush().await?;
            Ok(file.close().await?)
        })
    }

    fn create_folder(&mut self, path: &str) -> Result<()> {
        Ok(runtime().block_on(self.session.create_dir(path))?)
    }

    fn remove(&mut self, path: &str, folder: bool) -> Result<()> {
        Ok(runtime().block_on(async { if folder { self.session.remove_dir(path).await } else { self.session.remove_file(path).await } })?)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        Ok(runtime().block_on(self.session.rename(from, to))?)
    }

    fn set_time(&mut self, path: &str, time: SystemTime) -> Result<()> {
        let seconds = u32::try_from(time.duration_since(UNIX_EPOCH)?.as_secs())?;
        let attributes = FileAttributes { atime: Some(seconds), mtime: Some(seconds), ..FileAttributes::empty() };
        Ok(runtime().block_on(self.session.set_metadata(path, attributes))?)
    }

    fn free_space(&mut self, folder: &str) -> Option<u64> {
        let info = runtime().block_on(self.session.fs_info(folder)).ok()??;
        Some(info.blocks_avail.saturating_mul(info.fragment_size))
    }

    fn mode(&mut self, path: &str) -> Option<u32> {
        runtime().block_on(self.session.metadata(path)).ok()?.permissions.map(|p| p & 0o7777)
    }

    fn set_mode(&mut self, path: &str, mode: u32) -> Result<()> {
        let attributes = FileAttributes { permissions: Some(mode & 0o7777), ..FileAttributes::empty() };
        Ok(runtime().block_on(self.session.set_metadata(path, attributes))?)
    }

    fn check(&mut self) -> Result<()> {
        if self.linked.handle.is_closed() {
            bail!("closed");
        }
        runtime().block_on(self.session.canonicalize("."))?;
        Ok(())
    }
}
