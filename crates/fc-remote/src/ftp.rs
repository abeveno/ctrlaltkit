//! File qua FTP, có hoặc không mã hoá.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use fc_files::Item;
use fc_model::lang::tr;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, ring};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned, SupportedProtocolVersion};
use sha2::Digest;
use suppaftp::types::FileType;
use suppaftp::{DataStream, FtpError, Mode, RustlsConnector, RustlsFtpStream, Status, TlsStream};

use crate::files::{Files, Tick, item, join, remote, split};
use crate::{Answer, Around, Protocol, Question, Secret, Server, trust};

const WAIT: Duration = Duration::from_secs(20);
/// Máy chủ chậm có thể im khá lâu sau khi nhận xong một file lớn.
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 10 } else { 90 });
const CHUNK: usize = 128 * 1024;
const CERTIFICATE: &str = "tls-sha256";

pub struct Ftp {
    stream: RustlsFtpStream,
    /// Máy chủ liệt kê theo chuẩn có giờ chính xác (MLSD).
    exact: bool,
    can_set_time: bool,
    /// Máy chủ trả lời được giờ quốc tế của từng file (MDTM).
    can_tell_time: bool,
    /// Danh sách vừa rồi có dòng không hiểu được.
    unclear: bool,
}

/// Tin chứng chỉ mà hệ điều hành tin, hoặc đúng chứng chỉ người dùng đã chấp nhận.
#[derive(Debug)]
struct Verifier {
    system: rustls_platform_verifier::Verifier,
    accepted: Vec<String>,
    /// Chứng chỉ vừa bị từ chối và lý do, để hỏi người dùng.
    refused: Arc<Mutex<Option<(String, String)>>>,
}

fn fingerprint(certificate: &CertificateDer) -> String {
    sha2::Sha256::digest(certificate).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(&self, certificate: &CertificateDer, chain: &[CertificateDer], name: &ServerName, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let print = fingerprint(certificate);
        if self.accepted.contains(&print) {
            return Ok(ServerCertVerified::assertion());
        }
        self.system.verify_server_cert(certificate, chain, name, ocsp, now).inspect_err(|error| {
            *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = Some((print, error.to_string()));
        })
    }

    fn verify_tls12_signature(&self, message: &[u8], certificate: &CertificateDer, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls12_signature(message, certificate, signature)
    }

    fn verify_tls13_signature(&self, message: &[u8], certificate: &CertificateDer, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls13_signature(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.system.supported_verify_schemes()
    }
}

/// Lời của máy chủ dễ hiểu hơn tên lỗi của thư viện.
fn explain(error: FtpError) -> anyhow::Error {
    match error {
        FtpError::UnexpectedResponse(response) => {
            let text = String::from_utf8_lossy(&response.body).trim().to_owned();
            anyhow::anyhow!("{}", if text.is_empty() { response.to_string() } else { text })
        }
        FtpError::ConnectionError(error) => error.into(),
        error => error.into(),
    }
}

fn dial(server: &Server) -> Result<TcpStream> {
    let (host, port) = (server.host.trim(), server.port());
    let refused = || format!("{} {host}:{port}", tr("Could not connect to", "Không nối được tới"));
    let mut last = None;
    for address in (host, port).to_socket_addrs().with_context(refused)? {
        match TcpStream::connect_timeout(&address, WAIT) {
            Ok(stream) => {
                stream.set_read_timeout(Some(SILENCE))?;
                stream.set_write_timeout(Some(SILENCE))?;
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(error) => last = Some(error),
        }
    }
    Err(last.map_or_else(|| anyhow::anyhow!("DNS"), Into::into)).with_context(refused)
}

fn prepare(stream: &mut RustlsFtpStream) {
    // Đi theo đúng máy đã nối tới, không theo địa chỉ máy chủ tự khai: nó hay khai địa chỉ nội bộ, mà cũng không đáng tin.
    stream.set_passive_nat_workaround(true);
    if stream.get_ref().peer_addr().is_ok_and(|a| a.is_ipv6()) {
        stream.set_mode(Mode::ExtendedPassive);
    }
}

fn data_dial(address: std::net::SocketAddr) -> Result<TcpStream, FtpError> {
    let stream = TcpStream::connect_timeout(&address, WAIT).map_err(FtpError::ConnectionError)?;
    stream.set_read_timeout(Some(SILENCE)).and_then(|()| stream.set_write_timeout(Some(SILENCE))).map_err(FtpError::ConnectionError)?;
    Ok(stream)
}

static OLDER: &[&SupportedProtocolVersion] = &[&rustls::version::TLS12];
static NEWER: &[&SupportedProtocolVersion] = &[&rustls::version::TLS13];

type Refused = Arc<Mutex<Option<(String, String)>>>;

fn secure(server: &Server, accepted: &[String], versions: &[&'static SupportedProtocolVersion]) -> Result<(RustlsFtpStream, Refused), (anyhow::Error, Refused)> {
    let refused = Refused::default();
    let run = || -> Result<RustlsFtpStream> {
        #[allow(deprecated)] // Thuật toán hậu lượng tử chưa cần cho FTP; `ring` nhẹ hơn nhiều.
        let provider: Arc<CryptoProvider> = ring::default_provider().into();
        let verifier = Verifier { system: rustls_platform_verifier::Verifier::new(provider.clone())?, accepted: accepted.to_vec(), refused: refused.clone() };
        let config = ClientConfig::builder_with_provider(provider).with_protocol_versions(versions)?.dangerous().with_custom_certificate_verifier(Arc::new(verifier)).with_no_client_auth();
        let connector = RustlsConnector::from(Arc::new(config));
        let host = server.host.trim();
        let stream = if server.protocol == Protocol::FtpsImplicit {
            RustlsFtpStream::connect_secure_implicit_with_stream(dial(server)?, connector, host).map_err(explain)?
        } else {
            RustlsFtpStream::connect_with_stream(dial(server)?).map_err(explain)?.into_secure(connector, host).map_err(explain)?
        };
        Ok(stream.passive_stream_builder(data_dial))
    };
    match run() {
        Ok(stream) => Ok((stream, refused)),
        Err(error) => Err((error, refused)),
    }
}

fn open(server: &Server, around: &Around) -> Result<RustlsFtpStream> {
    if server.protocol == Protocol::Ftp {
        return Ok(RustlsFtpStream::connect_with_stream(dial(server)?).map_err(explain)?.passive_stream_builder(data_dial));
    }
    let (host, port) = (server.host.trim(), server.port());
    let mut accepted: Vec<String> = trust::known(&around.folder, host, port)?.into_iter().filter(|(k, _)| k == CERTIFICATE).map(|(_, f)| f).collect();
    let changed = !accepted.is_empty();
    // Nhiều máy chủ đòi đường dữ liệu dùng lại đúng phiên mã hoá của đường lệnh, điều mà TLS 1.2 làm được chắc chắn hơn 1.3.
    let mut versions = OLDER;
    for _ in 0..3 {
        let (error, refused) = match secure(server, &accepted, versions) {
            Ok((stream, _)) => return Ok(stream),
            Err(failed) => failed,
        };
        let refused = { refused.lock().unwrap_or_else(|e| e.into_inner()).take() };
        if let Some((print, reason)) = refused {
            let question = Question::Certificate { host: format!("{host}:{port}"), fingerprint: print.clone(), reason, changed };
            trust::decide(around, question, host, port, CERTIFICATE, &print)?;
            accepted.push(print);
        } else if std::ptr::eq(versions, OLDER) && format!("{error:#}").contains("ProtocolVersion") {
            versions = NEWER;
        } else {
            return Err(error);
        }
    }
    bail!("{}", tr("The secure connection could not be set up.", "Không lập được kết nối mã hoá."))
}

impl Ftp {
    pub fn connect(server: &Server, around: &Around) -> Result<Ftp> {
        let mut stream = open(server, around)?;
        prepare(&mut stream);
        sign_in(&mut stream, server, around)?;
        let features = stream.feat().unwrap_or_default();
        let has = |name: &str| features.keys().any(|k| k.trim().eq_ignore_ascii_case(name));
        let (exact, can_set_time) = (has("MLST") || has("MLSD"), has("MFMT"));
        if has("UTF8") {
            let _ = stream.opts("UTF8", Some("ON"));
        }
        stream.transfer_type(FileType::Binary).map_err(explain)?;
        Ok(Ftp { stream, exact, can_set_time, can_tell_time: true, unclear: false })
    }
}

fn sign_in(stream: &mut RustlsFtpStream, server: &Server, around: &Around) -> Result<()> {
    let user = if server.user.trim().is_empty() { "anonymous" } else { server.user.trim() };
    clean(user)?;
    clean(&server.password)?;
    let mut password = server.password.clone();
    let mut keep = false;
    if password.is_empty() && user == "anonymous" {
        password = "anonymous@".into();
    }
    for attempt in 0..3 {
        if password.is_empty() || attempt > 0 {
            let question = Question::Password { who: format!("{user}@{}", server.host), place: server.place(user), again: attempt > 0 };
            match around.asker.ask(question) {
                Answer::Text(answers, remember) if !answers.is_empty() => (password, keep) = (answers[0].clone(), remember),
                _ => bail!("{}", tr("Signing in was canceled.", "Đã thôi đăng nhập.")),
            }
            clean(&password)?;
        }
        match stream.login(user, password.as_str()) {
            Ok(()) => {
                if keep {
                    around.asker.learned(&server.id, Secret::Password(password));
                }
                return Ok(());
            }
            Err(FtpError::UnexpectedResponse(r)) if r.status == Status::NotLoggedIn && attempt < 2 => {}
            Err(error) => return Err(explain(error)).context(tr("The server did not accept the sign-in.", "Máy chủ không chấp nhận đăng nhập.")),
        }
    }
    bail!("{}", tr("The server did not accept the sign-in.", "Máy chủ không chấp nhận đăng nhập."))
}

/// Xuống dòng trong tên sẽ thành một lệnh FTP khác.
fn clean(text: &str) -> Result<&str> {
    if text.contains(['\r', '\n', '\0']) {
        bail!("{}", tr("This name cannot be used on the server.", "Tên này không dùng được trên máy chủ."));
    }
    Ok(text)
}

/// Báo hết dữ liệu rồi chờ máy chủ nhận xong. Với TLS 1.3 máy chủ gửi kèm vé phiên mà ta chưa đọc;
/// đóng ngay lúc đó thì Windows cắt ngang kết nối và máy chủ mất phần cuối của file.
fn settle<T: TlsStream<InnerStream = StreamOwned<ClientConnection, TcpStream>>>(data: &mut DataStream<T>) -> Result<()> {
    let DataStream::Ssl(stream) = data else { return Ok(()) };
    let StreamOwned { conn, sock } = stream.mut_ref();
    while conn.is_handshaking() {
        conn.complete_io(sock)?;
    }
    conn.send_close_notify();
    while conn.wants_write() {
        conn.write_tls(sock)?;
    }
    sock.shutdown(std::net::Shutdown::Write)?;
    let mut rest = [0; 4096];
    while matches!(sock.read(&mut rest), Ok(1..)) {}
    Ok(())
}

/// Số ngày từ 1970 tới ngày này.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

fn moment(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> Option<SystemTime> {
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let seconds = days(year, month, day) * 86400 + hour * 3600 + minute * 60 + second;
    Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(seconds).ok()?))
}

fn year_of(time: SystemTime) -> i64 {
    let days_now = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86400) as i64;
    let mut year = 1970 + days_now / 366;
    while days(year + 1, 1, 1) <= days_now {
        year += 1;
    }
    year
}

/// "20240131235959" hoặc có phần lẻ của giây; luôn là giờ quốc tế.
fn exact_time(text: &str) -> Option<SystemTime> {
    let digits = text.get(..14).filter(|d| d.bytes().all(|b| b.is_ascii_digit()))?;
    let number = |from: usize, to: usize| digits[from..to].parse::<i64>().ok();
    moment(number(0, 4)?, number(4, 6)?, number(6, 8)?, number(8, 10)?, number(10, 12)?, number(12, 14)?)
}

/// "type=dir;modify=20240101000000; tên".
fn parse_exact(folder: &str, line: &str) -> Option<Item> {
    let (facts, name) = line.split_once(' ')?;
    let (mut kind, mut size, mut modified) = (String::new(), None, None);
    for fact in facts.split(';') {
        let Some((key, value)) = fact.split_once('=') else { continue };
        match key.to_ascii_lowercase().as_str() {
            "type" => kind = value.to_ascii_lowercase(),
            "size" => size = value.parse().ok(),
            "modify" => modified = exact_time(value),
            _ => {}
        }
    }
    if kind == "cdir" || kind == "pdir" {
        return None;
    }
    let link = kind.starts_with("os.unix=slink") || kind.starts_with("os.unix=symlink");
    item(folder, name, kind == "dir", link, size, modified)
}

/// Những dòng vốn không phải là một mục: dòng tổng, chính thư mục này và thư mục cha.
fn is_filler(line: &str) -> bool {
    let line = line.trim().to_ascii_lowercase();
    line.is_empty() || line.starts_with("total") || line == "." || line == ".." || line.ends_with(" .") || line.ends_with(" ..") || line.contains("type=cdir;") || line.contains("type=pdir;")
}

/// Cắt `count` cột đầu, trả phần còn lại nguyên vẹn vì tên có thể chứa nhiều dấu cách.
fn columns(line: &str, count: usize) -> Option<(Vec<&str>, &str)> {
    let (mut rest, mut found) = (line, Vec::with_capacity(count));
    for _ in 0..count {
        rest = rest.trim_start();
        let (word, after) = rest.split_at(rest.find(char::is_whitespace)?);
        found.push(word);
        rest = after;
    }
    Some((found, rest.get(1..)?))
}

/// Danh sách kiểu `ls -l` hay kiểu Windows (IIS). Giờ trong đó là giờ của máy chủ, chỉ để xem.
fn parse_list(folder: &str, line: &str, now: SystemTime) -> Option<Item> {
    let line = line.trim_end_matches(['\r', '\n']);
    let first = line.chars().next()?;
    if first.is_ascii_digit() {
        let (words, name) = columns(line, 3)?;
        let date: Vec<i64> = words[0].split(['-', '/']).filter_map(|p| p.parse().ok()).collect();
        let [a, b, c] = date[..] else { return None };
        // "01-31-24" hoặc "2024-01-31".
        let (year, month, day) = if a > 31 { (a, b, c) } else { (if c < 70 { c + 2000 } else if c < 100 { c + 1900 } else { c }, a, b) };
        let clock = words[1].to_ascii_uppercase();
        let (hour, minute) = clock.trim_end_matches(['A', 'P', 'M']).split_once(':')?;
        let (hour, minute) = (hour.parse::<i64>().ok()?, minute.get(..2)?.parse::<i64>().ok()?);
        let hour = match clock.as_bytes().get(clock.len().wrapping_sub(2)) {
            Some(b'P') => hour % 12 + 12,
            Some(b'A') => hour % 12,
            _ => hour,
        };
        let is_folder = words[2].eq_ignore_ascii_case("<DIR>");
        let size = words[2].replace(',', "").parse().ok();
        return item(folder, name.trim_start(), is_folder, false, size, moment(year, month, day, hour, minute, 0));
    }
    if !matches!(first, 'd' | '-' | 'l' | 'b' | 'c' | 'p' | 's') {
        return None;
    }
    // Có máy chủ bỏ cột nhóm, nên tìm tháng rồi lùi lại một cột để lấy dung lượng.
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    for count in [8, 7] {
        let Some((words, name)) = columns(line, count) else { continue };
        let (size, month, day, last) = (words[count - 4], words[count - 3], words[count - 2], words[count - 1]);
        let Some(month) = MONTHS.iter().position(|m| month.to_ascii_lowercase() == *m) else { continue };
        let (month, day) = (month as i64 + 1, day.parse::<i64>().ok()?);
        let modified = match last.split_once(':') {
            Some((hour, minute)) => {
                let (hour, minute) = (hour.parse().ok()?, minute.parse().ok()?);
                // Không ghi năm nghĩa là trong vòng nửa năm nay.
                let year = year_of(now);
                let this = moment(year, month, day, hour, minute, 0)?;
                if this > now + Duration::from_secs(2 * 86400) { moment(year - 1, month, day, hour, minute, 0) } else { Some(this) }
            }
            None => moment(last.parse().ok()?, month, day, 0, 0, 0),
        };
        let link = first == 'l';
        let name = if link { name.split_once(" -> ").map_or(name, |(n, _)| n) } else { name };
        return item(folder, name, first == 'd', link, size.parse().ok(), modified);
    }
    None
}

impl Ftp {
    fn go(&mut self, folder: &str) -> Result<()> {
        self.stream.cwd(clean(folder)?).map_err(explain)
    }

    fn understand(&mut self, lines: &[String], parse: impl Fn(&str) -> Option<Item>) -> Vec<Item> {
        let items: Vec<Item> = lines.iter().filter_map(|l| parse(l)).collect();
        self.unclear = items.len() < lines.iter().filter(|l| !is_filler(l)).count();
        items
    }
}

impl Files for Ftp {
    fn home(&mut self) -> Result<String> {
        self.stream.pwd().map_err(explain)
    }

    fn list(&mut self, folder: &str) -> Result<Vec<Item>> {
        // Vào hẳn thư mục rồi mới liệt kê: nhiều máy chủ hiểu sai đường dẫn có dấu cách trong lệnh LIST.
        self.go(folder)?;
        if self.exact {
            match self.stream.mlsd(None) {
                Ok(lines) => return Ok(self.understand(&lines, |l| parse_exact(folder, l))),
                Err(FtpError::UnexpectedResponse(_)) => self.exact = false,
                Err(error) => return Err(explain(error)),
            }
        }
        let now = SystemTime::now();
        // "-a" để thấy file ẩn; máy chủ không hiểu thì hỏi lại kiểu thường.
        let lines = match self.stream.list(Some("-a")) {
            Ok(lines) if !lines.is_empty() => lines,
            Ok(_) | Err(FtpError::UnexpectedResponse(_)) => self.stream.list(None).map_err(explain)?,
            Err(error) => return Err(explain(error)),
        };
        let mut items = self.understand(&lines, |l| parse_list(folder, l, now));
        for item in items.iter_mut().filter(|i| i.link).take(50) {
            item.folder = self.stream.cwd(join(folder, &item.name)).is_ok();
        }
        Ok(items)
    }

    fn stat(&mut self, path: &str) -> Result<Option<Item>> {
        let (folder, name) = split(path);
        match self.list(folder) {
            Ok(items) => Ok(items.into_iter().find(|i| i.name == name)),
            Err(error) => Err(error),
        }
    }

    fn look(&mut self, path: &str) -> Option<Item> {
        let (folder, name) = split(path);
        if let Ok(size) = self.stream.size(clean(path).ok()?) {
            return item(folder, name, false, false, Some(size as u64), None);
        }
        self.stream.cwd(path).is_ok().then(|| item(folder, name, true, false, None, None))?
    }

    fn misses_some(&self) -> bool {
        self.unclear
    }

    /// Giờ trong LIST là giờ của máy chủ, lệch bao nhiêu thì không biết; khi đó hỏi riêng từng file.
    fn exact_time(&mut self, item: &Item) -> Option<SystemTime> {
        if self.exact || !self.can_tell_time {
            return item.modified.filter(|_| self.exact);
        }
        let path = remote(&item.path);
        match self.stream.mdtm(clean(&path).ok()?) {
            Ok(t) => moment(t.year().into(), t.month().into(), t.day().into(), t.hour().into(), t.minute().into(), t.second().into()),
            Err(FtpError::UnexpectedResponse(r)) => {
                // 550 chỉ nói về file này; lời đáp khác nghĩa là máy chủ không biết lệnh.
                self.can_tell_time = r.status == Status::FileUnavailable;
                None
            }
            Err(_) => None,
        }
    }

    fn read(&mut self, path: &str, out: &mut dyn Write, tick: Tick) -> Result<()> {
        let mut data = self.stream.retr_as_stream(clean(path)?).map_err(explain)?;
        let mut buffer = vec![0; CHUNK];
        let result = (|| -> Result<()> {
            loop {
                let read = match data.read(&mut buffer) {
                    Ok(0) => return Ok(()),
                    Ok(read) => read,
                    // Máy chủ đóng mà không chào theo đúng phép TLS; lời đáp sau đó mới cho biết có đủ không.
                    Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
                    Err(error) => return Err(error.into()),
                };
                out.write_all(&buffer[..read])?;
                tick(read as u64)?;
            }
        })();
        // Khi lỗi, `data` tự đóng và đọc lời đáp, nên lệnh sau không bị lệch.
        result.and_then(|()| data.finish().map_err(explain))
    }

    fn write(&mut self, path: &str, from: &mut dyn Read, tick: Tick) -> Result<()> {
        let mut data = self.stream.put_with_stream(clean(path)?).map_err(explain)?;
        let mut buffer = vec![0; CHUNK];
        let result = (|| -> Result<()> {
            loop {
                let read = from.read(&mut buffer)?;
                if read == 0 {
                    data.flush()?;
                    return settle(data.get_mut());
                }
                data.write_all(&buffer[..read])?;
                tick(read as u64)?;
            }
        })();
        result.and_then(|()| data.finish().map_err(explain))
    }

    fn create_folder(&mut self, path: &str) -> Result<()> {
        self.stream.mkdir(clean(path)?).map_err(explain)
    }

    fn remove(&mut self, path: &str, folder: bool) -> Result<()> {
        let path = clean(path)?;
        if folder {
            // Không xoá được thư mục mình đang đứng trong đó.
            let _ = self.stream.cwd(split(path).0);
            self.stream.rmdir(path).map_err(explain)
        } else {
            self.stream.rm(path).map_err(explain)
        }
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        self.stream.rename(clean(from)?, clean(to)?).map_err(explain)
    }

    fn set_time(&mut self, path: &str, time: SystemTime) -> Result<()> {
        if !self.can_set_time {
            return Ok(());
        }
        let text = compact(time);
        self.stream.custom_command(format!("MFMT {text} {}", clean(path)?), &[Status::File]).map_err(explain)?;
        Ok(())
    }

    fn set_mode(&mut self, path: &str, mode: u32) -> Result<()> {
        self.stream.site(format!("CHMOD {mode:o} {}", clean(path)?)).map_err(explain)?;
        Ok(())
    }

    fn check(&mut self) -> Result<()> {
        self.stream.noop().map_err(explain)
    }
}

/// "20240131235959", giờ quốc tế.
fn compact(time: SystemTime) -> String {
    let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (day, rest) = (seconds / 86400, seconds % 86400);
    let year = year_of(time);
    let month = (1..=12).rev().find(|m| days(year, *m, 1) <= day).unwrap_or(1);
    let of_month = day - days(year, month, 1) + 1;
    format!("{year:04}{month:02}{of_month:02}{:02}{:02}{:02}", rest / 3600, rest / 60 % 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(item: Option<Item>) -> String {
        let Some(item) = item else { return "-".into() };
        let time = item.modified.map(compact).unwrap_or_default();
        format!("{}|{}{}|{:?}|{time}", item.path.display(), if item.folder { "d" } else { "f" }, if item.link { "l" } else { "" }, item.size)
    }

    #[test]
    fn listings_are_understood() {
        let now = moment(2026, 3, 10, 12, 0, 0).unwrap();
        let list = |line: &str| show(parse_list("/a", line, now));
        assert_eq!(list("-rw-r--r--   1 user group      1234 Nov  5 13:46 tên  có dấu cách.txt"), "/a/tên  có dấu cách.txt|f|Some(1234)|20251105134600");
        assert_eq!(list("drwxr-xr-x   2 0 0 4096 Mar 10  2024 ảnh"), "/a/ảnh|d|None|20240310000000");
        assert_eq!(list("lrwxrwxrwx 1 u g 7 Feb 29 2024 www -> /srv/www"), "/a/www|fl|Some(7)|20240229000000");
        // Không có cột nhóm.
        assert_eq!(list("-rw-r--r-- 1 user 99 Jan 02 2020 x"), "/a/x|f|Some(99)|20200102000000");
        assert_eq!(list("10-19-20  03:19PM       <DIR>          pub"), "/a/pub|d|None|20201019151900");
        assert_eq!(list("2024-01-31  00:05       1,403 read me.txt"), "/a/read me.txt|f|Some(1403)|20240131000500");
        assert_eq!(list("04-08-14  12:09AM 403 a.txt"), "/a/a.txt|f|Some(403)|20140408000900");
        assert_eq!(list("total 12"), "-");
        assert_eq!(list("drwxr-xr-x 2 0 0 4096 Mar 10 2024 .."), "-");
        let exact = |line: &str| show(parse_exact("/", line));
        assert_eq!(exact("type=file;size=5;modify=20240229235959.123; a;b=c.txt"), "/a;b=c.txt|f|Some(5)|20240229235959");
        assert_eq!(exact("Type=dir;Modify=20201019151930;UNIX.mode=0755; pub"), "/pub|d|None|20201019151930");
        assert_eq!(exact("type=cdir; ."), "-");
        assert_eq!(exact("type=file; ../../x"), "-");
    }

    #[test]
    fn dates_go_both_ways() {
        for text in ["19700101000000", "20000229120000", "20231231235959", "20240101000000", "21000301000001"] {
            assert_eq!(compact(exact_time(text).unwrap()), text);
        }
        assert_eq!(exact_time("20241301000000"), None);
    }
}
