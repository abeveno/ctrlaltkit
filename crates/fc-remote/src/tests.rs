//! Thử với máy chủ thật chạy ngay trong chương trình thử, chỉ nghe trên 127.0.0.1.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fc_files::{Choice, Clash, Progress};
use russh::server::{Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use russh_sftp::protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode, Version};

use crate::*;
use anyhow::Result;

/// Trả lời theo danh sách đã soạn và ghi lại mọi câu hỏi.
struct Script {
    answers: Mutex<Vec<Answer>>,
    asked: Mutex<Vec<Question>>,
    learned: Mutex<Vec<String>>,
}

impl Asker for Script {
    fn ask(&self, question: Question) -> Answer {
        self.asked.lock().unwrap().push(question);
        let mut answers = self.answers.lock().unwrap();
        if answers.is_empty() { Answer::No } else { answers.remove(0) }
    }

    fn learned(&self, _: &str, secret: Secret) {
        let (Secret::Password(text) | Secret::Passphrase(text)) = secret;
        self.learned.lock().unwrap().push(text);
    }
}

fn around(folder: &Path, answers: Vec<Answer>) -> (Around, Arc<Script>) {
    let script = Arc::new(Script { answers: Mutex::new(answers), asked: Mutex::default(), learned: Mutex::default() });
    (Around { folder: folder.to_owned(), asker: script.clone(), servers: Vec::new() }, script)
}

fn text(answer: &str, keep: bool) -> Answer {
    Answer::Text(vec![answer.into()], keep)
}

// ---- máy chủ SSH ----

fn mode(root: &Path, path: &SftpString) -> PathBuf {
    root.join(path.to_string().trim_start_matches('/'))
}

fn attributes(path: &Path) -> Result<FileAttributes, StatusCode> {
    let metadata = path.metadata().map_err(|_| StatusCode::NoSuchFile)?;
    let seconds = metadata.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
    let permissions = if metadata.is_dir() { 0o40755 } else { 0o100644 };
    Ok(FileAttributes { size: Some(metadata.len()), mtime: Some(seconds), atime: Some(seconds), permissions: Some(permissions), ..FileAttributes::empty() })
}

struct Disk {
    root: PathBuf,
    open: HashMap<String, std::fs::File>,
    read: Vec<String>,
}

fn fine(id: u32, ok: std::io::Result<()>) -> Result<Status, StatusCode> {
    ok.map_err(|_| StatusCode::Failure)?;
    Ok(Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en".into() })
}

fn handle(handle: &SftpHandle) -> String {
    String::from_utf8(handle.as_bytes().to_vec()).unwrap()
}

impl russh_sftp::server::Handler for Disk {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        Ok(Version::new())
    }

    async fn open(&mut self, id: u32, path: SftpString, flags: OpenFlags, _: FileAttributes) -> Result<Handle, StatusCode> {
        let write = flags.contains(OpenFlags::WRITE);
        let file = std::fs::OpenOptions::new().read(true).write(write).create(write).truncate(flags.contains(OpenFlags::TRUNCATE)).open(mode(&self.root, &path));
        self.open.insert(path.to_string(), file.map_err(|_| StatusCode::NoSuchFile)?);
        Ok(Handle { id, handle: path.into() })
    }

    async fn close(&mut self, id: u32, which: SftpHandle) -> Result<Status, StatusCode> {
        self.open.remove(&handle(&which));
        fine(id, Ok(()))
    }

    async fn read(&mut self, id: u32, which: SftpHandle, offset: u64, len: u32) -> Result<Data, StatusCode> {
        use std::io::{Seek, SeekFrom};
        let file = self.open.get_mut(&handle(&which)).ok_or(StatusCode::Failure)?;
        let mut data = vec![0; len as usize];
        file.seek(SeekFrom::Start(offset)).unwrap();
        let read = file.read(&mut data).unwrap();
        data.truncate(read);
        if read == 0 { Err(StatusCode::Eof) } else { Ok(Data { id, data }) }
    }

    async fn write(&mut self, id: u32, which: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, StatusCode> {
        use std::io::{Seek, SeekFrom};
        let file = self.open.get_mut(&handle(&which)).ok_or(StatusCode::Failure)?;
        file.seek(SeekFrom::Start(offset)).unwrap();
        fine(id, file.write_all(&data))
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        Ok(Attrs { id, attrs: attributes(&mode(&self.root, &path))? })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        Ok(Attrs { id, attrs: attributes(&mode(&self.root, &path))? })
    }

    async fn setstat(&mut self, id: u32, path: SftpString, attrs: FileAttributes) -> Result<Status, StatusCode> {
        let time = UNIX_EPOCH + Duration::from_secs(attrs.mtime.unwrap_or(0).into());
        fine(id, std::fs::OpenOptions::new().write(true).open(mode(&self.root, &path)).and_then(|f| f.set_modified(time)))
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        if !mode(&self.root, &path).is_dir() {
            return Err(StatusCode::NoSuchFile);
        }
        self.read.retain(|r| *r != path.to_string());
        Ok(Handle { id, handle: path.into() })
    }

    async fn readdir(&mut self, id: u32, which: SftpHandle) -> Result<Name, StatusCode> {
        let path = handle(&which);
        if self.read.contains(&path) {
            return Err(StatusCode::Eof);
        }
        self.read.push(path.clone());
        let mut files = vec![File::new(".", FileAttributes::empty()), File::new("..", FileAttributes::empty())];
        for entry in std::fs::read_dir(mode(&self.root, &path.into())).unwrap().flatten() {
            files.push(File::new(entry.file_name().to_string_lossy().into_owned(), attributes(&entry.path())?));
        }
        // Máy chủ xấu gửi tên dẫn ra ngoài thư mục.
        files.push(File::new("../../thoát", FileAttributes { permissions: Some(0o100644), size: Some(1), ..FileAttributes::empty() }));
        Ok(Name { id, files })
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        fine(id, std::fs::remove_file(mode(&self.root, &path)))
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Result<Status, StatusCode> {
        fine(id, std::fs::create_dir(mode(&self.root, &path)))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        fine(id, std::fs::remove_dir(mode(&self.root, &path)))
    }

    async fn rename(&mut self, id: u32, from: SftpString, to: SftpString) -> Result<Status, StatusCode> {
        fine(id, std::fs::rename(mode(&self.root, &from), mode(&self.root, &to)))
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let path = path.to_string();
        Ok(Name { id, files: vec![File::dummy(if path == "." { "/".to_owned() } else { path })] })
    }
}

struct Guest {
    root: PathBuf,
    channels: HashMap<ChannelId, Channel<Msg>>,
    /// Kênh đang gõ lệnh; kênh khác có người đọc riêng.
    shells: Vec<ChannelId>,
    key: Option<russh::keys::PublicKey>,
    step: usize,
}

fn refuse(methods: &[MethodKind], partial: bool) -> Auth {
    Auth::Reject { proceed_with_methods: Some(MethodSet::from(methods)), partial_success: partial }
}

impl russh::server::Handler for Guest {
    type Error = anyhow::Error;

    async fn auth_none(&mut self, user: &str) -> Result<Auth> {
        Ok(match user {
            "khoá" => refuse(&[MethodKind::PublicKey], false),
            "hai lớp" => refuse(&[MethodKind::KeyboardInteractive], false),
            _ => refuse(&[MethodKind::Password], false),
        })
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth> {
        Ok(if (user, password) == ("an", "bí mật") { Auth::Accept } else { refuse(&[MethodKind::Password], false) })
    }

    async fn auth_publickey(&mut self, user: &str, key: russh::server::VerifiedPublicKey<'_>) -> Result<Auth> {
        let same = self.key.as_ref().is_some_and(|k| k.key_data() == key.public_key.key_data());
        Ok(if user == "khoá" && same { Auth::Accept } else { refuse(&[MethodKind::PublicKey], false) })
    }

    async fn auth_keyboard_interactive<'a>(&'a mut self, _: &str, _: &str, response: Option<russh::server::Response<'a>>) -> Result<Auth> {
        let prompt = |text: &'static str, echo| Auth::Partial { name: "".into(), instructions: "Xin chào".into(), prompts: vec![(text.into(), echo)].into() };
        let answer = response.and_then(|mut r| r.next()).map(|b| String::from_utf8_lossy(&b).into_owned());
        self.step += 1;
        Ok(match (self.step, answer.as_deref()) {
            (1, _) => prompt("Password: ", false),
            (2, Some("bí mật")) => prompt("Mã 6 số: ", true),
            (3, Some("123456")) => Auth::Accept,
            _ => refuse(&[], false),
        })
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _: &mut Session) -> Result<()> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(&mut self, channel: Channel<Msg>, host: &str, port: u32, _: &str, _: u32, reply: ChannelOpenHandle, _: &mut Session) -> Result<()> {
        let mut stream = tokio::net::TcpStream::connect((host, port as u16)).await?;
        reply.accept().await;
        tokio::spawn(async move { tokio::io::copy_bidirectional(&mut stream, &mut channel.into_stream()).await });
        Ok(())
    }

    async fn subsystem_request(&mut self, id: ChannelId, name: &str, session: &mut Session) -> Result<()> {
        assert_eq!(name, "sftp");
        session.channel_success(id)?;
        let disk = Disk { root: self.root.clone(), open: HashMap::new(), read: Vec::new() };
        russh_sftp::server::run(self.channels.remove(&id).unwrap().into_stream(), disk).await;
        Ok(())
    }

    async fn pty_request(&mut self, id: ChannelId, term: &str, columns: u32, rows: u32, _: u32, _: u32, _: &[(russh::Pty, u32)], session: &mut Session) -> Result<()> {
        session.data(id, format!("{term} {columns}x{rows}\r\n").into_bytes())?;
        Ok(())
    }

    async fn window_change_request(&mut self, id: ChannelId, columns: u32, rows: u32, _: u32, _: u32, session: &mut Session) -> Result<()> {
        session.data(id, format!("[{columns}x{rows}]").into_bytes())?;
        Ok(())
    }

    async fn shell_request(&mut self, id: ChannelId, session: &mut Session) -> Result<()> {
        session.channel_success(id)?;
        self.shells.push(id);
        session.data(id, "$ ".as_bytes().to_vec())?;
        Ok(())
    }

    async fn data(&mut self, id: ChannelId, data: &[u8], session: &mut Session) -> Result<()> {
        if !self.shells.contains(&id) {
            return Ok(());
        }
        if data == b"exit\r" {
            session.exit_status_request(id, 7)?;
            session.close(id)?;
        } else if std::env::var_os("FC_TRIAL").is_some() {
            session.data(id, trial_screen(data))?;
        } else {
            session.data(id, data.to_ascii_uppercase())?;
        }
        Ok(())
    }
}

/// Màn hình mẫu để nhìn bằng mắt: màu, khung, chữ rộng.
fn trial_screen(data: &[u8]) -> Vec<u8> {
    if data != b"\r" {
        return data.to_vec();
    }
    let mut text = String::from("\r\n\x1b]0;an@may-chu: ~\x07");
    for color in 0..256 {
        text += &format!("\x1b[48;5;{color}m  {}", if color % 32 == 31 { "\x1b[0m\r\n" } else { "" });
    }
    for style in [1, 2, 3, 4, 7, 9] {
        text += &format!("\x1b[{style}mkiểu {style}\x1b[0m ");
    }
    for color in 30..38 {
        text += &format!("\x1b[{color}mmàu \x1b[1mđậm\x1b[0m ");
    }
    text += "\r\n┌──────────────┬──────────┐\r\n│ Tên file     │ 한국어 漢字│\r\n├──────────────┼──────────┤\r\n│ ░▒▓█▇▆▅▄▃▂▁  │ ▀▄▌▐     │\r\n└──────────────┴──────────┘\r\n";
    text += "drwxr-xr-x 2 an an 4096 \x1b[1;34mtài liệu\x1b[0m  https://example.com/a?b=1\r\n\x1b[1;32man@may-chu\x1b[0m:\x1b[1;34m~\x1b[0m$ ";
    text.into_bytes()
}

/// Chạy máy chủ một lúc để thử bằng tay: `FC_TRIAL=<thư mục> cargo test -p fc-remote --lib trial -- --ignored --nocapture`.
#[test]
#[ignore]
fn trial() {
    let root = PathBuf::from(std::env::var_os("FC_TRIAL").unwrap());
    let ports = format!("{} {}", ssh_server(&root, None), ftp_server(&root, true, None));
    std::fs::write(root.with_extension("ports"), &ports).unwrap();
    println!("SSH, FTP: {ports}");
    std::thread::sleep(Duration::from_secs(1500));
}

/// Máy chủ SSH với một khoá riêng; trả về cổng.
fn ssh_server(root: &Path, allowed: Option<russh::keys::PublicKey>) -> u16 {
    let key = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let mut config = russh::server::Config::default();
    (config.auth_rejection_time, config.auth_rejection_time_initial, config.keys) = (Duration::ZERO, Some(Duration::ZERO), vec![key]);
    let config = Arc::new(config);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let root = root.to_owned();
    runtime().spawn(async move {
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        while let Ok((stream, _)) = listener.accept().await {
            let guest = Guest { root: root.clone(), channels: HashMap::new(), shells: Vec::new(), key: allowed.clone(), step: 0 };
            let config = config.clone();
            tokio::spawn(async move {
                let result = match russh::server::run_stream(config, stream, guest).await {
                    Ok(session) => session.await,
                    Err(error) => Err(error),
                };
                // Hiện ra khi bài thử không đạt.
                eprintln!("máy chủ SSH: {result:?}");
            });
        }
    });
    port
}

fn account(protocol: Protocol, port: u16, user: &str, password: &str) -> Server {
    static NUMBER: AtomicUsize = AtomicUsize::new(0);
    let id = format!("t{}", NUMBER.fetch_add(1, Ordering::Relaxed));
    Server { id, protocol, host: "127.0.0.1".into(), port, user: user.into(), password: password.into(), agent: false, ..Server::default() }
}

// ---- máy chủ FTP ----

struct Stream {
    plain: std::net::TcpStream,
    secure: Option<Box<rustls::ServerConnection>>,
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match &mut self.secure {
            Some(secure) => rustls::Stream::new(&mut **secure, &mut self.plain).read(buffer),
            None => self.plain.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        match &mut self.secure {
            Some(secure) => rustls::Stream::new(&mut **secure, &mut self.plain).write(data),
            None => self.plain.write(data),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match &mut self.secure {
            Some(secure) => rustls::Stream::new(&mut **secure, &mut self.plain).flush(),
            None => self.plain.flush(),
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(secure) = &mut self.secure {
            secure.send_close_notify();
            while secure.wants_write() && secure.write_tls(&mut self.plain).is_ok_and(|n| n > 0) {}
        }
    }
}

type Tls = Option<Arc<rustls::ServerConfig>>;

/// Máy chủ FTP nhỏ; `exact`: biết MLSD.
fn ftp_server(root: &Path, exact: bool, tls: Tls) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let root = root.to_owned();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (root, tls) = (root.clone(), tls.clone());
            std::thread::spawn(move || serve(stream, &root, exact, tls));
        }
    });
    port
}

fn serve(stream: std::net::TcpStream, root: &Path, exact: bool, tls: Tls) -> std::io::Result<()> {
    // Bên kia nói trước bằng lời chào TLS là kiểu mã hoá từ đầu; kiểu thường thì chờ ta chào.
    stream.set_read_timeout(Some(Duration::from_millis(if tls.is_some() { 400 } else { 1 })))?;
    let implicit = matches!(stream.peek(&mut [0]), Ok(1));
    stream.set_read_timeout(None)?;
    let mut control = BufReader::new(Stream { plain: stream, secure: None });
    let wrap = |plain| Stream { plain, secure: tls.clone().map(|t| Box::new(rustls::ServerConnection::new(t).unwrap())) };
    let (mut here, mut from, mut waiting, mut private) = ("/".to_owned(), String::new(), None::<TcpListener>, implicit);
    if implicit {
        let plain = control.get_ref().plain.try_clone()?;
        control = BufReader::new(wrap(plain));
    }
    control.get_mut().write_all("220 Sẵn sàng\r\n".as_bytes())?;
    loop {
        let mut line = String::new();
        if control.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end_matches(['\r', '\n']);
        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        let full = if rest.starts_with('/') { rest.to_owned() } else { format!("{}/{rest}", here.trim_end_matches('/')) };
        let path = root.join(full.trim_start_matches('/'));
        let simple = |ok: bool, yes: &str| if ok { yes.to_owned() } else { "550 Không được".into() };
        let reply = match verb {
            "AUTH" => {
                control.get_mut().write_all(b"234 ok\r\n")?;
                let plain = control.get_ref().plain.try_clone()?;
                control = BufReader::new(wrap(plain));
                continue;
            }
            "PBSZ" | "TYPE" | "OPTS" | "NOOP" => "200 ok".into(),
            "PROT" => {
                private = true;
                "200 ok".into()
            }
            "USER" => "331 mật khẩu?".into(),
            "PASS" => if rest == "bí mật" { "230 vào đi" } else { "530 sai" }.into(),
            "FEAT" if exact => "211-Có\r\n MLST type*;size*;modify*;\r\n MFMT\r\n UTF8\r\n211 hết".into(),
            "FEAT" => "500 không hiểu".into(),
            "PWD" => format!("257 \"{here}\" là chỗ này"),
            "CWD" if path.is_dir() => {
                here = full;
                "250 ok".into()
            }
            "CWD" => "550 không có".into(),
            "MKD" => simple(std::fs::create_dir(&path).is_ok(), &format!("257 \"{full}\"")),
            "RMD" => simple(std::fs::remove_dir(&path).is_ok(), "250 ok"),
            "DELE" => simple(std::fs::remove_file(&path).is_ok(), "250 ok"),
            "RNFR" => {
                from = full;
                "350 rồi sao".into()
            }
            "RNTO" => simple(std::fs::rename(root.join(from.trim_start_matches('/')), &path).is_ok(), "250 ok"),
            "MFMT" => "213 ok".into(),
            "SIZE" => path.metadata().ok().filter(|m| m.is_file()).map_or("550 không có".into(), |m| format!("213 {}", m.len())),
            "MDTM" => if path.is_file() { "213 20240102030405" } else { "550 không có" }.into(),
            "PASV" => {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
                let port = listener.local_addr()?.port();
                waiting = Some(listener);
                // Khai địa chỉ nội bộ sai, như máy chủ đứng sau router.
                format!("227 Passive (10,9,8,7,{},{})", port / 256, port % 256)
            }
            "MLSD" | "LIST" | "RETR" | "STOR" => {
                let Some(listener) = waiting.take() else { continue };
                if verb == "RETR" && !path.is_file() {
                    control.get_mut().write_all(b"550 none\r\n")?;
                    continue;
                }
                control.get_mut().write_all(b"150 ok\r\n")?;
                let plain = listener.accept()?.0;
                let mut data = if private { wrap(plain) } else { Stream { plain, secure: None } };
                match verb {
                    // Bên kia bỏ dở thì máy chủ thật báo 426 rồi chờ lệnh tiếp, không ngắt cả phiên.
                    "RETR" => {
                        if data.write_all(&std::fs::read(&path)?).and_then(|_| data.flush()).is_err() {
                            control.get_mut().write_all("426 bỏ dở\r\n".as_bytes())?;
                            continue;
                        }
                    }
                    "STOR" => {
                        let mut bytes = Vec::new();
                        let _ = data.read_to_end(&mut bytes);
                        std::fs::write(&path, bytes)?;
                    }
                    _ => {
                        let mut lines = String::new();
                        for entry in std::fs::read_dir(root.join(here.trim_start_matches('/')))?.flatten() {
                            let (metadata, name) = (entry.metadata()?, entry.file_name().to_string_lossy().into_owned());
                            lines += &match (verb, metadata.is_dir()) {
                                ("MLSD", folder) => format!("type={};size={};modify=20240102030405; {name}\r\n", if folder { "dir" } else { "file" }, metadata.len()),
                                (_, folder) => format!("{}rw-r--r-- 1 u g {} Jan 02 2024 {name}\r\n", if folder { 'd' } else { '-' }, metadata.len()),
                            };
                        }
                        data.write_all(lines.as_bytes())?;
                    }
                }
                data.flush()?;
                drop(data);
                if verb == "STOR" && rest.contains("hết chỗ") {
                    std::fs::remove_file(&path)?;
                    "552 hết chỗ".into()
                } else {
                    "226 xong".into()
                }
            }
            _ => "502 chưa biết".into(),
        };
        control.get_mut().write_all(format!("{reply}\r\n").as_bytes())?;
        control.get_mut().flush()?;
    }
}

// ---- thử ----

fn put(folder: &Path, files: &[(&str, &[u8])]) {
    for (name, data) in files {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
}

fn names(files: &mut dyn Files, folder: &str) -> Vec<String> {
    let mut names: Vec<String> = files.list(folder).unwrap().into_iter().map(|i| format!("{}{}", i.name, if i.folder { "/" } else { "" })).collect();
    names.sort();
    names
}

fn never(clash: &Clash) -> (Choice, bool) {
    panic!("không được hỏi: {clash:?}")
}

/// Cả vòng đời của file trên một máy chủ, kiểu kết nối nào cũng phải như nhau.
fn round_trip(server: &Server, around: &Around, root: &Path) {
    let local = tempfile::tempdir().unwrap();
    let here = local.path();
    let big: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    put(here, &[("ảnh đẹp/a b.txt", b"xin chao"), ("ảnh đẹp/sâu/lớn.bin", &big), ("ảnh đẹp/trống.txt", b"")]);
    let old = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    std::fs::OpenOptions::new().write(true).open(here.join("ảnh đẹp/a b.txt")).unwrap().set_modified(old).unwrap();
    let lease = || connect(server, around).unwrap();
    assert_eq!(lease().home().unwrap(), "/");
    let progress = Progress::default();
    let report = transfer::upload(lease(), &[here.join("ảnh đẹp")], "/", None, false, &progress, &never);
    assert!(report.errors.is_empty() && report.done == 5, "{report:?}");
    assert_eq!(progress.share(), 1.0);
    assert_eq!(std::fs::read(root.join("ảnh đẹp/sâu/lớn.bin")).unwrap(), big);
    assert_eq!(names(&mut *lease(), "/ảnh đẹp"), ["a b.txt", "sâu/", "trống.txt"]);
    // Trùng tên: bỏ qua, rồi giữ cả hai.
    std::fs::write(here.join("ảnh đẹp/a b.txt"), "mới hơn").unwrap();
    let again = |choice| transfer::upload(lease(), &[here.join("ảnh đẹp/a b.txt")], "/ảnh đẹp", None, false, &Progress::default(), &move |_| (choice, false));
    assert_eq!(again(Choice::Skip).skipped, 1);
    assert_eq!(std::fs::read(root.join("ảnh đẹp/a b.txt")).unwrap(), b"xin chao");
    assert_eq!(again(Choice::KeepBoth).done, 1);
    assert_eq!(again(Choice::Replace).done, 1);
    assert_eq!(std::fs::read_to_string(root.join("ảnh đẹp/a b.txt")).unwrap(), "mới hơn");
    assert_eq!(names(&mut *lease(), "/ảnh đẹp"), ["a b (2).txt", "a b.txt", "sâu/", "trống.txt"]);
    // Tải về cả cây, không có gì thoát ra ngoài.
    let items = lease().list("/").unwrap();
    let back = here.join("về");
    let report = transfer::download(lease(), &items, &back, None, false, &Progress::default(), &never);
    assert!(report.errors.is_empty(), "{report:?}");
    assert_eq!(std::fs::read(back.join("ảnh đẹp/sâu/lớn.bin")).unwrap(), big);
    assert_eq!(std::fs::read_dir(&back).unwrap().count(), 1);
    assert!(!here.join("thoát").exists());
    // Đổi tên, tạo thư mục, chuyển chỗ trên máy chủ, xoá.
    assert_eq!(transfer::create_folder(&mut *lease(), "/", "kho").unwrap(), "/kho");
    assert!(transfer::create_folder(&mut *lease(), "/", "../x").is_err());
    assert_eq!(transfer::rename(&mut *lease(), "/ảnh đẹp/trống.txt", "rỗng.txt").unwrap(), "/ảnh đẹp/rỗng.txt");
    assert!(transfer::rename(&mut *lease(), "/ảnh đẹp/rỗng.txt", "a b.txt").is_err());
    let report = transfer::between(lease(), lease(), &items, "/kho", None, true, true, &Progress::default(), &never);
    assert_eq!((report.done, report.errors.len()), (1, 0), "{report:?}");
    assert_eq!(names(&mut *lease(), "/kho/ảnh đẹp"), ["a b (2).txt", "a b.txt", "rỗng.txt", "sâu/"]);
    // Chép trong cùng máy chủ đi qua máy này.
    let items = lease().list("/kho/ảnh đẹp").unwrap();
    let report = transfer::between(lease(), lease(), &items, "/", None, false, true, &Progress::default(), &never);
    assert!(report.errors.is_empty(), "{report:?}");
    assert_eq!(names(&mut *lease(), "/"), ["a b (2).txt", "a b.txt", "kho/", "rỗng.txt", "sâu/"]);
    // Huỷ giữa chừng: không để lại file dở ở cả hai phía.
    let progress = Progress::default();
    progress.cancel();
    let report = transfer::upload(lease(), &[here.join("ảnh đẹp/sâu/lớn.bin")], "/kho", None, false, &progress, &never);
    assert!(report.canceled && report.done == 0);
    let item = lease().stat("/sâu/lớn.bin").unwrap().unwrap();
    assert_eq!(item.size, Some(3_000_000));
    assert!(transfer::fetch(&mut *connect(server, around).unwrap(), &item, &here.join("dở.bin"), &progress).is_err());
    forget(&server.id);
    assert!(!here.join("dở.bin").exists() && std::fs::read_dir(here).unwrap().count() == 2);
    let items = lease().list("/").unwrap();
    let report = transfer::delete(lease(), &items, &Progress::default());
    assert!(report.errors.is_empty() && !report.canceled, "{report:?}");
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn files_over_ssh() {
    let (root, trust) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let port = ssh_server(root.path(), None);
    let server = account(Protocol::Ssh, port, "an", "bí mật");
    // Lần đầu phải hỏi; không đồng ý thì không nối và không gửi mật khẩu.
    let (stranger, script) = around(trust.path(), vec![Answer::No]);
    assert!(connect(&server, &stranger).is_err());
    assert!(matches!(&script.asked.lock().unwrap()[..], [Question::NewHost { fingerprint, .. }] if fingerprint.starts_with("SHA256:")));
    let (friend, script) = around(trust.path(), vec![Answer::Always]);
    round_trip(&server, &friend, root.path());
    assert_eq!(script.asked.lock().unwrap().len(), 1);
    // Cùng địa chỉ mà khoá khác: báo động.
    let text = std::fs::read_to_string(trust.path().join("KnownServers.txt")).unwrap();
    let other = ssh_server(root.path(), None);
    std::fs::write(trust.path().join("KnownServers.txt"), text.replace(&port.to_string(), &other.to_string())).unwrap();
    let (wary, script) = around(trust.path(), vec![]);
    assert!(connect(&account(Protocol::Ssh, other, "an", "bí mật"), &wary).is_err());
    assert!(matches!(script.asked.lock().unwrap()[..], [Question::ChangedHost { .. }]));
}

#[test]
fn ways_to_sign_in() {
    let (root, trust) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let key = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let port = ssh_server(root.path(), Some(key.public_key().clone()));
    // Sai mật khẩu đã lưu, gõ sai lần nữa, rồi đúng và nhớ.
    let (place, script) = around(trust.path(), vec![Answer::Always, text("sai", false), text("bí mật", true)]);
    assert!(connect(&account(Protocol::Ssh, port, "an", "cũ"), &place).is_ok());
    assert_eq!(*script.learned.lock().unwrap(), ["bí mật"]);
    assert!(matches!(&script.asked.lock().unwrap()[1..], [Question::Password { again: true, .. }, Question::Password { again: true, .. }]));
    // Khoá có cụm mật khẩu.
    let sealed = key.encrypt(&mut rand::rng(), "cụm").unwrap();
    let file = trust.path().join("id");
    std::fs::write(&file, sealed.to_openssh(russh::keys::ssh_key::LineEnding::LF).unwrap().as_bytes()).unwrap();
    let mut server = account(Protocol::Ssh, port, "khoá", "");
    server.key = Some(file.clone());
    let (place, script) = around(trust.path(), vec![text("nhầm", false), text("cụm", true)]);
    assert!(connect(&server, &place).is_ok());
    assert_eq!(*script.learned.lock().unwrap(), ["cụm"]);
    // Hai lớp: mật khẩu đã lưu tự điền, mã thì hỏi.
    let (place, script) = around(trust.path(), vec![text("123456", false)]);
    assert!(connect(&account(Protocol::Ssh, port, "hai lớp", "bí mật"), &place).is_ok());
    assert!(matches!(&script.asked.lock().unwrap()[..], [Question::Prompts { prompts, .. }] if prompts[0] == ("Mã 6 số: ".to_owned(), true)));
    // Thôi không gõ nữa thì dừng ngay.
    let (place, _) = around(trust.path(), vec![Answer::No]);
    assert!(connect(&account(Protocol::Ssh, port, "an", ""), &place).is_err());
}

#[test]
fn typing_commands() {
    let (root, trust) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let echo = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in echo.incoming().flatten() {
            std::thread::spawn(move || {
                let mut bytes = [0; 4];
                while stream.read_exact(&mut bytes).is_ok() {
                    stream.write_all(&bytes).unwrap();
                }
            });
        }
    });
    let free = || TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
    let (fixed, proxy) = (free(), free());
    let port = ssh_server(root.path(), None);
    let hop = account(Protocol::Ssh, port, "an", "bí mật");
    let mut server = account(Protocol::Ssh, port, "an", "bí mật");
    server.through = Some(hop.id.clone());
    server.forwards = vec![Forward { port: fixed, host: "127.0.0.1".into(), to: echo_port }, Forward { port: proxy, ..Forward::default() }];
    let (mut place, _) = around(trust.path(), vec![Answer::Always]);
    place.servers = vec![hop];
    let (events, inbox) = mpsc::channel();
    let shell = shell::open(server, place, (100, 30), move |event| drop(events.send(event)));
    let mut screen = String::new();
    let mut until = |wanted: &str| {
        while !screen.contains(wanted) {
            match inbox.recv_timeout(Duration::from_secs(20)).unwrap() {
                shell::Event::Data(data) => screen += &String::from_utf8_lossy(&data),
                shell::Event::Closed(result) => {
                    screen += &format!("<{result:?}>");
                    assert!(screen.contains(wanted), "{screen}");
                }
                shell::Event::Note(note) => panic!("{note}"),
                shell::Event::Open => screen += "<mở>",
            }
        }
    };
    until("$ ");
    until("xterm-256color 100x30");
    shell.send("ls -la");
    until("LS -LA");
    shell.resize(120, 40);
    until("[120x40]");
    // Hai kiểu chuyển cổng, cả hai đi qua hai máy chủ nối nhau.
    let mut stream = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, fixed)).unwrap();
    stream.write_all(b"ping").unwrap();
    let mut bytes = [0; 4];
    stream.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"ping");
    let mut stream = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, proxy)).unwrap();
    stream.write_all(&[5, 1, 0]).unwrap();
    stream.read_exact(&mut [0; 2]).unwrap();
    stream.write_all(&[&[5, 1, 0, 3, 9][..], b"localhost", &echo_port.to_be_bytes()].concat()).unwrap();
    let mut head = [0; 10];
    stream.read_exact(&mut head).unwrap();
    assert_eq!(head[1], 0);
    stream.write_all(b"pong").unwrap();
    stream.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"pong");
    shell.send("exit\r");
    until("<Ok(Some(7))>");
}

/// Cửa sổ vẽ không kịp thì chỉ đường nối của nó phải chờ. Nhiều hơn số luồng mạng để chắc là không luồng nào bị giữ.
#[test]
fn a_slow_screen_does_not_stop_other_connections() {
    let (root, trust) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let port = ssh_server(root.path(), None);
    let (place, _) = around(trust.path(), vec![Answer::Always]);
    let server = move || account(Protocol::Ssh, port, "an", "bí mật");
    assert!(connect(&server(), &place).is_ok());
    let stuck: Vec<_> = (0..4).map(|_| {
        let (events, inbox) = mpsc::sync_channel(1);
        let (ready, is_ready) = mpsc::channel();
        let shell = shell::open(server(), place.clone(), (80, 25), move |event| {
            if events.try_send(event).is_err() {
                let _ = ready.send(());
                let _ = events.send(shell::Event::Open);
            }
        });
        is_ready.recv_timeout(Duration::from_secs(30)).unwrap();
        (shell, inbox)
    }).collect();
    let (done, is_done) = mpsc::channel();
    std::thread::spawn(move || done.send(connect(&server(), &place).is_ok()));
    assert!(is_done.recv_timeout(Duration::from_secs(30)).unwrap());
    drop(stuck);
}

#[test]
fn files_over_ftp() {
    for exact in [true, false] {
        let (root, trust) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let port = ftp_server(root.path(), exact, None);
        let (place, script) = around(trust.path(), vec![text("bí mật", true)]);
        // Mật khẩu đã lưu sai: hỏi lại và nhớ cái đúng.
        assert!(connect(&account(Protocol::Ftp, port, "an", "cũ"), &place).is_ok());
        assert_eq!(*script.learned.lock().unwrap(), ["bí mật"]);
        round_trip(&account(Protocol::Ftp, port, "an", "bí mật"), &place, root.path());
        assert!(connect(&account(Protocol::Ftp, port, "an\r\nDELE x", "bí mật"), &place).is_err());
    }
}

#[test]
fn files_over_secure_ftp() {
    let (root, trust) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    for versions in [rustls::ALL_VERSIONS, &[&rustls::version::TLS13]] {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(provider).with_protocol_versions(versions).unwrap();
        let config = config.with_no_client_auth().with_single_cert(vec![made.cert.der().clone()], key).unwrap();
        let port = ftp_server(root.path(), true, Some(Arc::new(config)));
        let server = account(Protocol::Ftps, port, "an", "bí mật");
        // Chứng chỉ tự ký: không được tự ý tin.
        let (place, script) = around(trust.path(), vec![Answer::No]);
        assert!(connect(&server, &place).is_err());
        assert!(matches!(script.asked.lock().unwrap()[..], [Question::Certificate { .. }]));
        let (place, script) = around(trust.path(), vec![Answer::Always]);
        round_trip(&server, &place, root.path());
        assert_eq!(script.asked.lock().unwrap().len(), 1);
    }
}

/// Máy chủ giữ file trong bộ nhớ, để thử những điều ổ đĩa của máy đang chạy không làm được.
#[derive(Clone, Default)]
struct Memory {
    /// Đường dẫn và nội dung; `None` là thư mục.
    files: Arc<Mutex<Vec<(String, Option<Vec<u8>>)>>>,
    /// "A" và "a" là một.
    folds: bool,
    /// Không tìm lại được file vừa gửi.
    blind: bool,
    /// Danh sách có dòng không hiểu được: giấu những tên này.
    hides: Option<&'static str>,
}

impl Memory {
    fn with(names: &[&str]) -> Memory {
        let files = names.iter().map(|n| (format!("/{n}"), (!n.ends_with('/')).then(|| n.as_bytes().to_vec()))).map(|(n, d)| (n.trim_end_matches('/').to_owned(), d)).collect();
        Memory { files: Arc::new(Mutex::new(files)), ..Memory::default() }
    }

    fn lease(&self) -> Lease {
        files::lease_of(Box::new(self.clone()))
    }

    fn same(&self, a: &str, b: &str) -> bool {
        a == b || self.folds && a.to_lowercase() == b.to_lowercase()
    }

    fn all(&self) -> Vec<(String, String)> {
        let mut all: Vec<_> = self.files.lock().unwrap().iter().filter_map(|(n, d)| Some((n.clone(), String::from_utf8(d.clone()?).unwrap()))).collect();
        all.sort();
        all
    }

    fn found(&self, path: &str) -> Option<fc_files::Item> {
        let files = self.files.lock().unwrap();
        let (name, data) = files.iter().find(|(n, _)| self.same(n, path))?;
        let (folder, name) = files::split(name);
        files::item(folder, name, data.is_none(), false, data.as_ref().map(|d| d.len() as u64), None)
    }
}

impl Files for Memory {
    fn home(&mut self) -> Result<String> {
        Ok("/".into())
    }
    fn list(&mut self, folder: &str) -> Result<Vec<fc_files::Item>> {
        let paths: Vec<String> = self.files.lock().unwrap().iter().map(|(n, _)| n.clone()).collect();
        Ok(paths.iter().filter(|p| self.same(files::split(p).0, folder) && self.hides.is_none_or(|h| !p.contains(h))).filter_map(|p| self.found(p)).collect())
    }
    fn stat(&mut self, path: &str) -> Result<Option<fc_files::Item>> {
        Ok(self.found(path).filter(|_| !self.blind))
    }
    fn misses_some(&self) -> bool {
        self.hides.is_some()
    }
    fn read(&mut self, path: &str, out: &mut dyn Write, tick: files::Tick) -> Result<()> {
        let data = self.files.lock().unwrap().iter().find(|(n, _)| n == path).and_then(|(_, d)| d.clone()).unwrap();
        out.write_all(&data)?;
        tick(data.len() as u64)
    }
    fn write(&mut self, path: &str, from: &mut dyn Read, _: files::Tick) -> Result<()> {
        let mut data = Vec::new();
        from.read_to_end(&mut data)?;
        let mut files = self.files.lock().unwrap();
        match files.iter().position(|(n, _)| self.same(n, path)) {
            Some(at) => files[at].1 = Some(data),
            None => files.push((path.into(), Some(data))),
        }
        Ok(())
    }
    fn create_folder(&mut self, path: &str) -> Result<()> {
        self.files.lock().unwrap().push((path.into(), None));
        Ok(())
    }
    fn remove(&mut self, path: &str, _: bool) -> Result<()> {
        self.files.lock().unwrap().retain(|(n, _)| n != path);
        Ok(())
    }
    fn rename(&mut self, _: &str, _: &str) -> Result<()> {
        unreachable!()
    }
    fn set_time(&mut self, _: &str, _: SystemTime) -> Result<()> {
        Ok(())
    }
    fn check(&mut self) -> Result<()> {
        Ok(())
    }
}

#[test]
fn names_survive_the_trip_through_this_computer() {
    let names = ["a:b.txt", "a_b.txt", "A.txt", "a.txt", "con.txt", "x. ", "sâu/", "sâu/B?", "sâu/b_", "sâu/b?"];
    let (from, to) = (Memory::with(&names), Memory::default());
    let items = from.clone().list("/").unwrap();
    let report = transfer::between(from.lease(), to.lease(), &items, "/", None, false, false, &Progress::default(), &never);
    assert!(report.errors.is_empty(), "{report:?}");
    assert_eq!(to.all(), from.all());
    // Chuyển hẳn: chỉ xoá bản gốc khi đã sang đủ.
    let blind = Memory { blind: true, ..Memory::default() };
    let report = transfer::between(from.lease(), blind.lease(), &items, "/", None, true, false, &Progress::default(), &never);
    assert!(!report.errors.is_empty());
    assert_eq!(from.all().len(), 9);
    let report = transfer::between(from.lease(), Memory::default().lease(), &items, "/", None, true, false, &Progress::default(), &never);
    assert!(report.errors.is_empty() && from.all().is_empty(), "{report:?}");
}

#[test]
fn files_of_one_batch_never_replace_each_other() {
    let here = tempfile::tempdir().unwrap();
    std::fs::write(here.path().join("a_b.txt"), "cũ").unwrap();
    let server = Memory::with(&["a:b.txt", "a_b.txt", "A.txt", "a.txt"]);
    let items = server.clone().list("/").unwrap();
    let report = transfer::download(server.lease(), &items, here.path(), None, true, &Progress::default(), &|_| (Choice::Replace, true));
    assert!(report.errors.is_empty() && report.done == 4 && server.all().is_empty(), "{report:?}");
    let mut found: Vec<String> = std::fs::read_dir(here.path()).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect();
    found.retain(|t| t != "cũ");
    found.sort();
    assert_eq!(found, ["A.txt", "a.txt", "a:b.txt", "a_b.txt"]);
    // Gửi lên máy chủ coi "A" và "a" là một.
    let (from, folds) = (Memory::with(&["A.txt", "a.txt"]), Memory { folds: true, ..Memory::default() });
    let items = from.clone().list("/").unwrap();
    let report = transfer::between(from.lease(), folds.lease(), &items, "/", None, false, false, &Progress::default(), &never);
    assert!(report.errors.is_empty() && report.done == 2, "{report:?}");
    assert_eq!(folds.all().len(), 2);
}

#[test]
fn an_original_is_kept_until_the_server_has_it() {
    let here = tempfile::tempdir().unwrap();
    put(here.path(), &[("a.txt", b"a"), ("b.txt", b"b")]);
    let server = Memory { blind: true, ..Memory::default() };
    let move_up = |server: &Memory, name: &str| transfer::upload(server.lease(), &[here.path().join(name)], "/", None, true, &Progress::default(), &never);
    let report = move_up(&server, "a.txt");
    assert!(report.errors.len() == 1 && report.done == 0 && here.path().join("a.txt").exists(), "{report:?}");
    assert_eq!(move_up(&Memory::default(), "b.txt").done, 1);
    assert!(!here.path().join("b.txt").exists());
}

#[test]
fn a_file_already_there_is_noticed_under_any_listing() {
    let here = tempfile::tempdir().unwrap();
    put(here.path(), &[("ảnh.txt", b"new")]);
    let asked = |server: &Memory| {
        let count = AtomicUsize::new(0);
        let ask = |_: &Clash| {
            count.fetch_add(1, Ordering::Relaxed);
            (Choice::Skip, false)
        };
        let report = transfer::upload(server.lease(), &[here.path().join("ảnh.txt")], "/", None, false, &Progress::default(), &ask);
        assert!(report.errors.is_empty(), "{report:?}");
        count.into_inner()
    };
    let other_case = Memory::with(&["Ảnh.TXT"]);
    assert_eq!(asked(&Memory { folds: true, ..other_case.clone() }), 1);
    assert_eq!(other_case.all().len(), 1);
    // Máy chủ phân biệt hoa thường: là hai file khác nhau, không hỏi.
    assert_eq!(asked(&other_case), 0);
    assert_eq!(other_case.all().len(), 2);
    assert_eq!(asked(&Memory { hides: Some("ảnh"), ..Memory::with(&["ảnh.txt"]) }), 1);
    assert_eq!(asked(&Memory { hides: Some("khác"), ..Memory::with(&["khác"]) }), 0);
}

/// Hỏng sau vài khúc, như ổ đĩa vừa đầy.
struct Broken(usize);

impl Write for Broken {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.checked_sub(1).ok_or(std::io::ErrorKind::StorageFull)?;
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Read for Broken {
    fn read(&mut self, data: &mut [u8]) -> std::io::Result<usize> {
        self.0 = self.0.checked_sub(1).ok_or(std::io::ErrorKind::Other)?;
        Ok(data.len())
    }
}

#[test]
fn one_failed_file_does_not_break_the_next() {
    let (root, trust, here) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let big = vec![7; 8_000_000];
    put(root.path(), &[("lớn.bin", &big)]);
    put(here.path(), &[("hết chỗ.txt", b"x"), ("tốt.txt", b"tot")]);
    let port = ftp_server(root.path(), true, None);
    let server = account(Protocol::Ftp, port, "an", "bí mật");
    let (place, _) = around(trust.path(), vec![]);
    let mut lease = connect(&server, &place).unwrap();
    for _ in 0..2 {
        assert!(lease.read("/lớn.bin", &mut Broken(3), &|_| Ok(())).is_err());
        assert_eq!(names(&mut *lease, "/").len(), 1);
        assert!(lease.write("/dở.bin", &mut Broken(3), &|_| Ok(())).is_err());
        lease.remove("/dở.bin", false).unwrap();
    }
    let report = transfer::upload(lease, &[here.path().join("hết chỗ.txt"), here.path().join("tốt.txt")], "/", None, false, &Progress::default(), &never);
    assert!(report.done == 1 && report.errors.len() == 1 && report.errors[0].contains("552"), "{report:?}");
    assert_eq!(std::fs::read(root.path().join("tốt.txt")).unwrap(), b"tot");
}

#[test]
fn times_come_from_the_server_clock_only_when_exact() {
    let (root, trust, here) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    put(root.path(), &[("a.txt", b"moi")]);
    let port = ftp_server(root.path(), false, None);
    let server = account(Protocol::Ftp, port, "an", "bí mật");
    let (place, _) = around(trust.path(), vec![]);
    let target = here.path().join("a.txt");
    std::fs::write(&target, "cu").unwrap();
    // LIST chỉ nói "2 tháng 1 2024", MDTM nói 03:04:05 giờ quốc tế; bản ở đây lúc 02:00 là cũ hơn.
    let exact = UNIX_EPOCH + Duration::from_secs(1_704_164_645);
    let set = |time| std::fs::OpenOptions::new().write(true).open(&target).unwrap().set_modified(time).unwrap();
    let pull = || {
        let mut lease = connect(&server, &place).unwrap();
        let items = lease.list("/").unwrap();
        transfer::download(lease, &items, here.path(), None, false, &Progress::default(), &|_| (Choice::ReplaceOlder, false))
    };
    set(exact - Duration::from_secs(3845));
    assert_eq!(pull().done, 1);
    assert_eq!(std::fs::read(&target).unwrap(), b"moi");
    assert_eq!(target.metadata().unwrap().modified().unwrap(), exact);
    assert_eq!(pull().skipped, 1);
}

#[test]
fn a_silent_server_does_not_hang_the_app() {
    let trust = tempfile::tempdir().unwrap();
    let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = silent.local_addr().unwrap().port();
    std::thread::spawn(move || silent.incoming().flatten().collect::<Vec<_>>());
    std::thread::scope(|scope| {
        for protocol in [Protocol::Ssh, Protocol::FtpsImplicit, Protocol::Ftps] {
            let (place, _) = around(trust.path(), vec![]);
            scope.spawn(move || {
                let since = std::time::Instant::now();
                assert!(connect(&account(protocol, port, "an", "x"), &place).is_err());
                assert!(since.elapsed() < Duration::from_secs(60), "{protocol:?}");
            });
        }
    });
}

#[test]
fn a_changed_certificate_is_reported_as_changed() {
    let (root, trust) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(provider).with_protocol_versions(rustls::ALL_VERSIONS).unwrap();
    let config = config.with_no_client_auth().with_single_cert(vec![made.cert.der().clone()], key).unwrap();
    let port = ftp_server(root.path(), true, Some(Arc::new(config)));
    let server = account(Protocol::FtpsImplicit, port, "an", "bí mật");
    let asked = |answer| {
        let (place, script) = around(trust.path(), vec![answer]);
        let result = connect(&server, &place).map(drop);
        forget(&server.id);
        let asked = script.asked.lock().unwrap().clone();
        (result.is_ok(), asked)
    };
    assert!(matches!(&asked(Answer::No), (false, asked) if matches!(asked[..], [Question::Certificate { changed: false, .. }])));
    std::fs::write(trust.path().join("KnownServers.txt"), format!("127.0.0.1:{port} tls-sha256 AA:BB\n")).unwrap();
    assert!(matches!(&asked(Answer::No), (false, asked) if matches!(asked[..], [Question::Certificate { changed: true, .. }])));
    assert!(asked(Answer::Always).0);
    // Đã tin chứng chỉ mới thì không hỏi nữa.
    assert!(matches!(&asked(Answer::No), (true, asked) if asked.is_empty()));
}

#[test]
fn a_password_is_kept_for_one_service_only() {
    let place = |protocol, port| account(protocol, port, "an", "").place("an");
    let places = [place(Protocol::Ssh, 0), place(Protocol::Ssh, 2222), place(Protocol::Ftp, 0), place(Protocol::Ftps, 0), place(Protocol::Ftp, 22)];
    assert!((0..places.len()).all(|i| !places[..i].contains(&places[i])), "{places:?}");
    assert_eq!(place(Protocol::Ssh, 0), place(Protocol::Ssh, 22));
}

#[test]
fn accounts_changed_at_once_are_all_kept() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Servers.json");
    Vault::open(&path).unwrap().change(|_| {}).unwrap();
    std::thread::scope(|scope| {
        for n in 0..6 {
            let path = &path;
            scope.spawn(move || Vault::open(path).unwrap().change(|s| s.push(Server { host: n.to_string(), ..Server::default() })).unwrap());
        }
    });
    assert_eq!(Vault::open(&path).unwrap().servers().len(), 6);
    let left: Vec<_> = std::fs::read_dir(folder.path()).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "tmp")).collect();
    assert!(left.is_empty());
}

#[test]
fn accounts_are_sealed() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Servers.json");
    let mut vault = Vault::open(&path).unwrap();
    assert!(vault.servers().is_empty() && !path.exists());
    vault.change(|s| s.push(Server { name: "Cửa hàng".into(), host: "may-chu.example".into(), user: "quan-tri".into(), password: "mat-khau-that".into(), ..Server::default() })).unwrap();
    let on_disk = || std::fs::read_to_string(&path).unwrap();
    let hidden = |text: &str| ["Cửa hàng", "may-chu", "quan-tri", "mat-khau-that"].iter().all(|w| !text.contains(w));
    assert!(hidden(&on_disk()));
    // Cửa sổ khác mở cùng lúc thấy thay đổi của nhau.
    let mut other = Vault::open(&path).unwrap();
    assert_eq!(other.servers(), vault.servers());
    other.change(|s| s.push(Server { host: "b".into(), ..Server::default() })).unwrap();
    vault.change(|s| s[0].note = "x".into()).unwrap();
    assert_eq!(vault.servers().len(), 2);
    assert!(vault.servers().iter().all(|s| !s.id.is_empty()) && vault.servers()[0].id != vault.servers()[1].id);
    // Mật khẩu chính.
    vault.set_password(Some("chìa khoá dài")).unwrap();
    assert!(hidden(&on_disk()) && vault.has_password());
    assert!(other.refresh().is_err() && other.is_locked() && other.servers().is_empty());
    assert!(other.unlock("sai").is_err() && other.is_locked());
    other.unlock("chìa khoá dài").unwrap();
    assert_eq!(other.servers(), vault.servers());
    // Sửa một byte là biết ngay, và không ghi đè lên file không đọc được.
    let good = on_disk();
    let mut sealed: serde_json::Value = serde_json::from_str(&good).unwrap();
    let data = sealed["data"].as_str().unwrap().to_owned();
    let middle = data.len() / 2;
    let swapped = if &data[middle..=middle] == "A" { "B" } else { "A" };
    sealed["data"] = format!("{}{swapped}{}", &data[..middle], &data[middle + 1..]).into();
    std::fs::write(&path, sealed.to_string()).unwrap();
    assert!(vault.change(|s| s.clear()).is_err());
    assert_eq!(on_disk(), sealed.to_string());
    std::fs::write(&path, good).unwrap();
    vault.set_password(None).unwrap();
    assert!(!Vault::open(&path).unwrap().is_locked());
}

#[test]
fn addresses_are_understood() {
    let show = |text: &str| Server::parse(text).map(|s| format!("{:?} {} {} {} {}", s.protocol, s.user, s.host, s.port(), s.folder));
    assert_eq!(show("an@may.vn").unwrap(), "Ssh an may.vn 22 ");
    assert_eq!(show("sftp://an:x@may.vn:2222/var/www").unwrap(), "Ssh an may.vn 2222 /var/www");
    assert_eq!(show("ftp://may.vn/").unwrap(), "Ftp  may.vn 21 ");
    assert_eq!(show("ftps://[::1]:991").unwrap(), "FtpsImplicit  ::1 991 ");
    assert_eq!(show("fe80::1").unwrap(), "Ssh  fe80::1 22 ");
    assert!([" ", "http://a", "a b", "a:xyz", "ftp://"].iter().all(|t| Server::parse(t).is_none()));
    let server = Server::parse("ftp://an:lộ@may.vn").unwrap();
    assert_eq!((server.address().as_str(), server.password.as_str()), ("an@may.vn", "lộ"));
    assert_eq!(files::local_name("con.txt"), if cfg!(windows) { "_con.txt" } else { "con.txt" });
    if cfg!(windows) {
        assert_eq!(["a:b", "..", "x. ", "COM1", "COMPUTER"].map(files::local_name), ["a_b", "_", "x_", "_COM1", "COMPUTER"]);
    }
    assert_eq!(files::split("/a/b"), ("/a", "b"));
    assert_eq!(files::split("/a"), ("/", "a"));
    let _ = SystemTime::now();
}
