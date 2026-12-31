//! Dịch bằng Hy-MT3 qua llama-server chạy ngay trên máy này.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use fc_engine::platform::{self, KillOnClose};
use serde_json::{Value, json};

use super::languages::Target;
use super::{Line, Person};
use crate::{Control, components};

/// Mỗi lượt dịch chừng này chữ: đủ dài để hiểu mạch chuyện, đủ ngắn để mô hình không lạc.
const LETTERS: usize = 900;
const LINES: usize = 14;
/// Vài câu trước đó đưa kèm để giữ cách xưng hô.
const BEFORE: usize = 3;
const MEMORY: &str = "4096";

pub struct Translator {
    server: Server,
    large: bool,
}

struct Server {
    child: Child,
    _job: Option<KillOnClose>,
    address: SocketAddr,
    key: String,
    log: Arc<Mutex<String>>,
    /// Đang dùng card đồ hoạ (nếu máy có).
    graphics: bool,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Chuỗi khó đoán, để chương trình khác trên máy không dùng ké máy chủ.
fn secret() -> String {
    use std::hash::{BuildHasher, RandomState};
    (0..2).map(|i| format!("{:016x}", RandomState::new().hash_one((i, std::process::id())))).collect()
}

impl Server {
    fn start(component: &str, graphics: bool, control: &Control) -> Result<Server> {
        let model = components::require(component)?;
        let folder = components::require(components::LLAMA)?;
        let root = model.parent().context("no components folder")?;
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port();
        let key = secret();
        let mut command = Command::new(folder.join(if cfg!(windows) { "llama-server.exe" } else { "llama-server" }));
        // Đường dẫn ngắn, không dấu, tính từ thư mục thành phần: tên người dùng có dấu cũng không sao.
        command.current_dir(root).args(["-m", &format!("{component}/model.gguf"), "--host", "127.0.0.1", "--port", &port.to_string()]);
        command.args(["-c", MEMORY, "-np", "1", "-t", &crate::neural::cores().to_string(), "--offline"]).env("LLAMA_API_KEY", &key);
        if !graphics {
            command.args(["-dev", "none"]);
        }
        let mut child = platform::run_quietly(&mut command).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().context("llama-server")?;
        let job = KillOnClose::attach(&child);
        let mut errors = child.stderr.take().context("no error pipe")?;
        let log: Arc<Mutex<String>> = Arc::default();
        let shared = Arc::clone(&log);
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            while let Ok(count @ 1..) = errors.read(&mut buffer) {
                let mut log = shared.lock().unwrap_or_else(PoisonError::into_inner);
                log.push_str(&String::from_utf8_lossy(&buffer[..count]));
                // Chỉ cần đoạn cuối để biết vì sao hỏng.
                if log.len() > 40_000 {
                    let from = (log.len() - 20_000..log.len()).find(|i| log.is_char_boundary(*i)).unwrap_or(0);
                    log.drain(..from);
                }
            }
        });
        let mut server = Server { child, _job: job, address: (Ipv4Addr::LOCALHOST, port).into(), key, log, graphics };
        server.wait(control)?;
        Ok(server)
    }

    /// Mô hình lớn trên ổ đĩa chậm nạp mất vài phút.
    fn wait(&mut self, control: &Control) -> Result<()> {
        let start = Instant::now();
        loop {
            control.check()?;
            if let Some(status) = self.child.try_wait()? {
                bail!("llama-server: {} ({status})", self.reason());
            }
            if matches!(request(self.address, &self.key, "GET", "/health", "", Duration::from_secs(5), control), Ok((200, _))) {
                return Ok(());
            }
            control.check()?;
            ensure!(start.elapsed() < Duration::from_secs(600), "llama-server: {}", self.reason());
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// Kết nối đứt trước khi chương trình tắt hẳn một chút, nên phải chờ.
    fn has_stopped(&mut self) -> bool {
        (0..30).any(|_| {
            let stopped = self.child.try_wait().is_ok_and(|s| s.is_some());
            if !stopped {
                std::thread::sleep(Duration::from_millis(100));
            }
            stopped
        })
    }

    fn reason(&self) -> String {
        let log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        let lines: Vec<&str> = log.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        lines.iter().rev().find(|l| l.contains("error") || l.contains("failed")).or(lines.last()).map_or_else(String::new, |l| (*l).to_owned())
    }

    fn ask(&self, prompt: &str, grammar: &str, longest: usize, control: &Control) -> Result<String> {
        let body = json!({
            "messages": [{ "role": "user", "content": prompt }],
            // Chọn chữ chắc nhất, để dịch lại cùng một câu thì ra cùng một kết quả.
            "temperature": 0,
            "repeat_penalty": 1.05,
            "max_tokens": longest,
            "grammar": grammar,
        });
        let (status, answer) = request(self.address, &self.key, "POST", "/v1/chat/completions", &body.to_string(), Duration::from_secs(1800), control)?;
        ensure!(status == 200, "llama-server: HTTP {status} {}", answer.chars().take(300).collect::<String>());
        let answer: Value = serde_json::from_str(&answer)?;
        Ok(answer["choices"][0]["message"]["content"].as_str().context("no answer")?.to_owned())
    }
}

/// Gọi HTTP tới chính máy này. Đọc từng chút để huỷ được ngay.
fn request(address: SocketAddr, key: &str, method: &str, path: &str, body: &str, limit: Duration, control: &Control) -> Result<(u16, String)> {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    let head = format!("{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    let start = Instant::now();
    let mut answer = Vec::new();
    let mut buffer = [0u8; 16 << 10];
    loop {
        control.check()?;
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => answer.extend_from_slice(&buffer[..count]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.into()),
        }
        if is_whole(&answer) {
            break;
        }
        ensure!(start.elapsed() < limit, "llama-server does not answer");
    }
    let split = find(&answer, b"\r\n\r\n").context("llama-server closed the connection")?;
    let head = String::from_utf8_lossy(&answer[..split]).into_owned();
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).context("bad answer")?;
    let content = &answer[split + 4..];
    let content = if head.to_lowercase().contains("transfer-encoding: chunked") { unchunk(content) } else { content.to_vec() };
    Ok((status, String::from_utf8_lossy(&content).into_owned()))
}

fn find(text: &[u8], wanted: &[u8]) -> Option<usize> {
    text.windows(wanted.len()).position(|w| w == wanted)
}

/// Máy chủ có thể giữ kết nối dù đã trả lời xong, nên phải tự đếm.
fn is_whole(answer: &[u8]) -> bool {
    let Some(split) = find(answer, b"\r\n\r\n") else { return false };
    let head = String::from_utf8_lossy(&answer[..split]).to_lowercase();
    let length = head.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok());
    length.map_or_else(|| head.contains("chunked") && answer.ends_with(b"0\r\n\r\n"), |length| answer.len() >= split + 4 + length)
}

fn unchunk(mut content: &[u8]) -> Vec<u8> {
    let mut whole = Vec::new();
    while let Some(end) = find(content, b"\r\n") {
        let size = usize::from_str_radix(String::from_utf8_lossy(&content[..end]).split(';').next().unwrap_or_default().trim(), 16).unwrap_or(0);
        if size == 0 || content.len() < end + 2 + size {
            break;
        }
        whole.extend_from_slice(&content[end + 2..end + 2 + size]);
        content = content.get(end + 4 + size..).unwrap_or_default();
    }
    whole
}

pub fn component(large: bool) -> &'static str {
    if large { "translate-large" } else { "translate" }
}

impl Translator {
    pub fn open(large: bool, control: &Control) -> Result<Translator> {
        let server = match Server::start(component(large), true, control) {
            Ok(server) => server,
            // Card thiếu bộ nhớ hoặc trình điều khiển cũ: vẫn dịch được bằng bộ xử lý.
            Err(_) if !control.is_canceled() => Server::start(component(large), false, control)?,
            Err(error) => return Err(error),
        };
        Ok(Translator { server, large })
    }

    /// Dịch các dòng mang số trong `wanted` (tăng dần). `write` nhận số dòng và bản dịch ngay khi có.
    pub fn translate(&mut self, lines: &[Line], people: &[Person], notes: &str, target: &Target, wanted: &[usize], write: &mut dyn FnMut(usize, String), progress: &dyn Fn(f64), control: &Control) -> Result<()> {
        let mut known: Vec<String> = lines.iter().map(|l| l.translated.clone()).collect();
        let mut done = 0;
        for batch in batches(lines, wanted) {
            control.check()?;
            let answers = self.batch(lines, people, notes, target, &batch, &known, control)?;
            for (index, answer) in batch.iter().zip(answers) {
                known[*index].clone_from(&answer);
                write(*index, answer);
            }
            done += batch.len();
            progress(done as f64 / wanted.len() as f64);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn batch(&mut self, lines: &[Line], people: &[Person], notes: &str, target: &Target, batch: &[usize], known: &[String], control: &Control) -> Result<Vec<String>> {
        let named = people.len() > 1;
        let heads: Vec<String> = batch.iter().enumerate().map(|(n, i)| if named { format!("{}. {}: ", n + 1, name(people, lines[*i].person)) } else { format!("{}. ", n + 1) }).collect();
        let source: Vec<String> = heads.iter().zip(batch).map(|(head, i)| format!("{head}{}", flat(&lines[*i].text))).collect();
        let first = batch.first().copied().unwrap_or(0);
        // Mô hình không giữ nổi xưng hô được dặn, nhưng "tôi" và "bạn" thì giữ rất đều: cho nó dịch như thế rồi tự thay.
        let neutral = target.code == "vi" && batch.iter().filter_map(|i| people.get(lines[*i].person)).any(|p| !p.me.trim().is_empty() || !p.you.trim().is_empty());
        let before: Vec<usize> = (first.saturating_sub(BEFORE)..first).filter(|i| !known[*i].is_empty() && lines[first].start - lines[*i].end < 20.0).collect();
        let prompt = format!(
            "[Background Information]\n{}\n\nPlease translate the following text into {}, taking the provided background information into consideration. Keep the line numbers{}, one line each.\n\n[Source Text]\n{}",
            background(people, notes, target, neutral, &before.iter().map(|i| (name(people, lines[*i].person), flat(if neutral { &lines[*i].text } else { &known[*i] }))).collect::<Vec<_>>()),
            target.english,
            if named { " and speaker names" } else { "" },
            source.join("\n"),
        );
        // Khuôn bắt mô hình trả đủ từng dòng, đúng số và đúng tên, nên không bao giờ lệch dòng.
        let grammar = format!("root ::= {}\nline ::= [^\\n]+", heads.iter().map(|h| format!("{} line", json!(h))).collect::<Vec<_>>().join(" \"\\n\" "));
        let longest = 200 + source.iter().map(|s| s.chars().count()).sum::<usize>() * 3 / 2;
        let answer = match self.server.ask(&prompt, &grammar, longest, control) {
            Ok(answer) => answer,
            Err(error) => {
                control.check()?;
                // Card đồ hoạ hết bộ nhớ giữa chừng thì cả chương trình tắt: làm lại bằng bộ xử lý.
                let died = self.server.graphics && self.server.has_stopped();
                if !died {
                    return Err(error);
                }
                self.server = Server::start(component(self.large), false, control)?;
                self.server.ask(&prompt, &grammar, longest, control)?
            }
        };
        let answers = read(&answer, &heads);
        let addressed = |answer: String, index: usize| match people.get(lines[index].person).filter(|_| neutral) {
            Some(person) => address(&answer, person.me.trim(), person.you.trim()),
            None => answer,
        };
        if answers.len() == batch.len() {
            return Ok(answers.into_iter().zip(batch).map(|(answer, index)| addressed(answer, *index)).collect());
        }
        // Câu trả lời bị cắt vì quá dài: dịch từng nửa. Còn một câu mà vẫn thế thì giữ phần đã có.
        if batch.len() == 1 {
            return Ok(vec![addressed(answer.trim().strip_prefix(heads[0].trim()).unwrap_or(&answer).trim().to_owned(), first)]);
        }
        let (left, right) = batch.split_at(batch.len() / 2);
        let mut all = self.batch(lines, people, notes, target, left, known, control)?;
        all.extend(self.batch(lines, people, notes, target, right, known, control)?);
        Ok(all)
    }
}

fn name(people: &[Person], person: usize) -> &str {
    people.get(person).map_or("?", |p| p.name.trim())
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Thay "tôi" và "bạn" bằng cách xưng hô của người đang nói. Bỏ qua "chúng tôi", "bạn bè" và những chỗ "bạn" là danh từ.
fn address(text: &str, me: &str, you: &str) -> String {
    let words: Vec<&str> = text.split_inclusive(|c: char| !c.is_alphanumeric()).collect();
    let bare = |word: &str| word.trim_end_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    // Chỉ tính là đứng liền khi giữa hai từ là dấu cách, không phải dấu câu.
    let next = |i: usize| if words[i].ends_with(' ') { words.get(i + 1).map_or_else(String::new, |w| bare(w)) } else { String::new() };
    let previous = |i: usize| if i > 0 && words[i - 1].ends_with(' ') { bare(words[i - 1]) } else { String::new() };
    let mut result = String::with_capacity(text.len());
    for (i, word) in words.iter().enumerate() {
        let (before, after) = (previous(i), next(i));
        let new = match bare(word).as_str() {
            "tôi" if !["chúng", "bọn", "bề", "bầy"].contains(&before.as_str()) && after != "tớ" => me,
            "bạn"
                if !["các", "người", "những", "kết", "tình", "cô", "một", "hai", "đám", "nhóm", "nhiều", "thằng", "mấy"].contains(&before.as_str())
                    && !["bè", "trai", "gái", "thân", "học", "đời", "cũ", "đồng", "diễn", "nhảy", "tù", "hữu"].contains(&after.as_str())
                    && !(before == "làm" && after == "với") =>
            {
                you
            }
            _ => "",
        };
        if new.is_empty() {
            result += word;
            continue;
        }
        let capital = word.starts_with(char::is_uppercase);
        let mut letters = new.chars();
        result.extend(letters.next().into_iter().flat_map(|c| if capital { c.to_uppercase().collect::<Vec<_>>() } else { vec![c] }));
        result.extend(letters);
        result += word.trim_start_matches(char::is_alphanumeric);
    }
    result
}

/// Mô hình được dặn bằng tiếng Anh vì tài liệu của nó viết thế.
fn background(people: &[Person], notes: &str, target: &Target, neutral: bool, before: &[(&str, String)]) -> String {
    let mut text = String::from("Lines of a video, in order, written down by speech recognition, so a word may be misheard. Use natural spoken language.");
    // Biết ai là nam, ai là nữ thì mô hình lại tự gọi "anh", "chị".
    if people.len() > 1 && !neutral {
        text += "\nPeople:";
        for person in people {
            text += &format!(" {} is a {}.", person.name.trim(), if person.woman { "woman" } else { "man" });
        }
    }
    let notes = flat(notes);
    if !notes.is_empty() {
        text += &format!("\nNotes: {notes}");
    }
    if neutral {
        text += "\nIn Vietnamese always say \"tôi\" for \"I\" and \"bạn\" for \"you\", whoever is speaking. Never use \"anh\", \"chị\", \"em\", \"mày\" or \"tao\" for them.";
    } else if target.code == "vi" && !notes.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w == "mày" || w == "tao") {
        // Không dặn thì mô hình cho các nhân vật gọi nhau "mày", "tao".
        text += "\nAddress people politely: in Vietnamese use \"tôi\" and \"bạn\" (or \"anh\", \"chị\", \"em\"), never \"mày\" or \"tao\".";
    }
    if !before.is_empty() {
        text += if neutral { "\nThe lines just before, only for context:" } else { "\nThe lines just before were translated as:" };
        for (name, line) in before {
            text += &if people.len() > 1 { format!(" \"{name}: {line}\"") } else { format!(" \"{line}\"") };
        }
    }
    text
}

/// Chia thành từng lượt, ưu tiên ngắt ở chỗ im lặng dài.
fn batches(lines: &[Line], wanted: &[usize]) -> Vec<Vec<usize>> {
    let mut result: Vec<Vec<usize>> = Vec::new();
    let mut letters = 0;
    for index in wanted.iter().copied().filter(|i| !lines[*i].text.trim().is_empty()) {
        let size = lines[index].text.chars().count();
        let open = result.last().and_then(|b| b.last()).copied().is_some_and(|last| {
            let batch = result.last().map_or(0, Vec::len);
            let pause = lines[index].start - lines[last].end;
            let full = batch >= LINES || letters + size > LETTERS;
            // Quá nửa lượt mà có chỗ nghỉ thì ngắt luôn ở đó.
            index == last + 1 && !full && !(pause > 4.0 && (batch > LINES / 2 || letters > LETTERS / 2))
        });
        match result.last_mut().filter(|_| open) {
            Some(batch) => {
                batch.push(index);
                letters += size;
            }
            None => {
                result.push(vec![index]);
                letters = size;
            }
        }
    }
    result
}

/// Bỏ số và tên ở đầu từng dòng. Thiếu dòng nào thì dừng ở đó.
fn read(answer: &str, heads: &[String]) -> Vec<String> {
    let mut lines = answer.lines();
    heads.iter().map_while(|head| Some(lines.next()?.strip_prefix(head.as_str())?.trim().to_owned()).filter(|l| !l.is_empty())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dub::languages;

    fn line(start: f64, text: &str) -> Line {
        Line { start, end: start + 1.0, text: text.into(), ..Line::default() }
    }

    #[test]
    fn answers_keep_their_places() {
        let heads: Vec<String> = ["1. An: ", "2. Bình: "].map(String::from).to_vec();
        assert_eq!(read("1. An: Chào: bạn.\n2. Bình: Ừ.\n", &heads), ["Chào: bạn.", "Ừ."]);
        assert_eq!(read("1. An: Chào.\n2. Bì", &heads), ["Chào."]);
        assert_eq!(unchunk(b"4\r\nabcd\r\n2\r\nef\r\n0\r\n\r\n"), b"abcdef");
        assert!(is_whole(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok") && !is_whole(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok"));
        assert!(is_whole(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n"));
    }

    #[test]
    fn long_talks_are_cut_into_batches() {
        let mut lines: Vec<Line> = (0..40).map(|i| line(f64::from(i), "một hai ba")).collect();
        let all: Vec<usize> = (0..40).collect();
        assert_eq!(batches(&lines, &all).iter().map(Vec::len).collect::<Vec<_>>(), [14, 14, 12]);
        lines.iter_mut().skip(10).for_each(|l| (l.start, l.end) = (l.start + 9.0, l.end + 9.0));
        assert_eq!(batches(&lines, &all)[0].len(), 10);
        // Câu chọn rời nhau thì không gộp; câu trống bỏ qua.
        lines[3].text.clear();
        assert_eq!(batches(&lines, &[1, 2, 3, 7]), [vec![1, 2], vec![7]]);
        assert_eq!(batches(&[line(0.0, &"a".repeat(2000)), line(1.0, "b")], &[0, 1]).len(), 2);
    }

    #[test]
    fn the_model_is_told_who_is_who() {
        let vi = languages::find("vi").unwrap();
        let person = |name: &str, me: &str, you: &str| Person { name: name.into(), me: me.into(), you: you.into(), ..Person::default() };
        let people = [person("Thom", "anh", "em"), person("Celia", "", "")];
        let told = background(&people, "", vi, false, &[("Thom", "Ừ.".into())]);
        assert!(told.contains("Thom is a man.") && told.contains("never \"mày\"") && told.contains("\"Thom: Ừ.\""), "{told}");
        let neutral = background(&people, "Barley", vi, true, &[("Thom", "Yes.".into())]);
        assert!(neutral.contains("always say") && !neutral.contains("man.") && neutral.contains("Barley") && neutral.contains("context: \"Thom: Yes.\""), "{neutral}");
        assert!(background(&[], "Giữ tên Barley", vi, false, &[]).contains("never") && !background(&[], "Hai đứa gọi nhau mày tao", vi, false, &[]).contains("never"));
        assert!(!background(&[], "", languages::find("ja").unwrap(), false, &[]).contains("Vietnamese"));
    }

    #[test]
    fn everyone_is_addressed_properly() {
        for (text, expected) in [
            ("Bạn đã đi đâu vậy? Tôi rất lo cho bạn.", "Con đã đi đâu vậy? Mẹ rất lo cho con."),
            ("Tôi tin bạn, nhưng bạn bè tôi thì không.", "Mẹ tin con, nhưng bạn bè mẹ thì không."),
            ("Bạn là người bạn thân nhất của tôi!", "Con là người bạn thân nhất của mẹ!"),
            ("Chúng tôi làm bạn với các bạn.", "Chúng tôi làm bạn với các bạn."),
            ("Tôi không có ý làm bạn sợ. Các bạn, tôi đây", "Mẹ không có ý làm con sợ. Các bạn, mẹ đây"),
            ("Vì chúng, tôi mất bạn. Bè tôi trôi rồi...", "Vì chúng, mẹ mất con. Bè mẹ trôi rồi..."),
        ] {
            assert_eq!(address(text, "mẹ", "con"), expected);
        }
        assert_eq!(address("Tôi nhớ bạn.", "", "ông nội"), "Tôi nhớ ông nội.");
        assert_eq!(address("Bạn ơi", "em", "ông nội"), "Ông nội ơi");
    }
}
