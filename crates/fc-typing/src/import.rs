//! Gộp từ điển vừa tải về thành một file mở là dùng ngay. Chỉ làm một lần, rồi bỏ các file gốc cho gọn máy.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};

use crate::chinese::spellings;
use crate::config::Method;
use crate::dictionary::{Builder, Dictionary};

/// Tên file sau khi gộp, nằm cùng thư mục với các file tải về.
pub const FILE: &str = "typing.dic";

/// Điểm của một từ theo tần suất: 500 × -ln(xác suất), như Mozc.
fn cost(count: f64, total: f64) -> i32 {
    (500.0 * (total / count.max(0.5)).ln()) as i32
}

fn read(folder: &Path, name: &str) -> Result<String> {
    let path = folder.join(name);
    fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))
}

/// Chữ Hán được nhường chừng này điểm trước cách viết toàn kana.
const KANJI: i32 = 700;

/// Từ điển mở nguồn của Mozc: cách đọc, hai loại từ, điểm, chữ.
fn japanese(folder: &Path, builder: &mut Builder) -> Result<Vec<String>> {
    let kinds = read(folder, "id.def")?;
    // Trợ từ, trợ động từ và các đuôi đi liền với từ trước.
    let functional: Vec<u8> = kinds.lines().filter_map(|l| l.split_once(' ')).map(|(_, kind)| (kind.starts_with("助") || kind.contains(",接尾,") || kind.contains(",非自立,")) as u8).collect();
    let mut names = Vec::new();
    // Từ viết bằng kana để sau cùng: cần biết cách viết bằng chữ Hán hay gặp tới đâu.
    let (mut plain, mut written) = (Vec::new(), HashMap::<(String, u16), i32>::new());
    for index in 0..10 {
        let name = format!("dictionary{index:02}.txt");
        for line in read(folder, &name)?.lines() {
            let mut parts = line.split('\t');
            let (Some(reading), Some(left), Some(right), Some(cost), Some(text)) = (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
            let (left, right, cost): (u16, u16, i32) = (left.parse()?, right.parse()?, cost.parse()?);
            if text == reading && reading.chars().nth(1).is_some() && functional.get(left as usize) == Some(&0) {
                plain.push((reading.to_owned(), left, right, cost));
                continue;
            }
            if text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
                let best = written.entry((reading.to_owned(), left)).or_insert(cost);
                *best = cost.min(*best);
            }
            builder.add(reading, text, left, right, cost);
        }
        names.push(name);
    }
    for (reading, left, right, cost) in plain {
        // Hai cách viết ngang nhau thì người ta chờ chữ Hán: 橋を渡る chứ không phải 橋をわたる.
        let close = written.get(&(reading.clone(), left)).is_some_and(|kanji| *kanji < cost + KANJI);
        // Cả câu dài viết liền bằng kana thì để ghép từ các từ: よろしくお願いします.
        let whole = reading.chars().count() >= 8;
        builder.add(&reading, &reading, left, right, cost + if whole { KANJI * 3 } else if close { KANJI } else { 0 });
    }
    let table = read(folder, "connection_single_column.txt")?;
    let mut numbers = table.lines();
    ensure!(numbers.next().and_then(|n| n.trim().parse().ok()) == Some(functional.len()), "the connection table does not match its list");
    let connections = numbers.map(|n| n.trim().parse::<i16>()).collect::<Result<Vec<_>, _>>()?;
    builder.connect(functional, connections);
    names.extend(["id.def", "connection_single_column.txt"].map(String::from));
    Ok(names)
}

/// Từ điển rime-ice: chữ, bính âm, tần suất.
fn pinyin(folder: &Path, builder: &mut Builder) -> Result<Vec<String>> {
    const TOTAL: f64 = 5e9;
    let names = ["8105.dict.yaml", "base.dict.yaml"];
    for name in names {
        let text = read(folder, name)?;
        let (_, words) = text.split_once("\n...").context("the dictionary has no word list")?;
        for line in words.lines().filter(|l| !l.starts_with('#')) {
            let mut parts = line.split('\t');
            let (Some(text), Some(reading), Some(count)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let syllables: Vec<&str> = reading.split(' ').collect();
            let cost = cost(count.trim().parse()?, TOTAL);
            for spelling in spellings(&syllables) {
                // Nhiều người gõ lue, nue thay cho lve, nve.
                if spelling.contains("ve") {
                    builder.add(&spelling.replace("ve", "ue"), text, 0, 0, cost);
                }
                builder.add(&spelling, text, 0, 0, cost);
            }
        }
    }
    Ok(names.map(String::from).to_vec())
}

/// Từ điển libchewing: chữ, tần suất, chú âm.
fn zhuyin(folder: &Path, builder: &mut Builder) -> Result<Vec<String>> {
    const TOTAL: f64 = 1e7;
    let names = ["tsi.csv", "word.csv"];
    let mut counts: HashMap<(String, String), f64> = HashMap::new();
    let mut ranks: HashMap<String, usize> = HashMap::new();
    for name in names {
        for line in read(folder, name)?.lines().filter(|l| !l.starts_with('#')) {
            let mut parts = line.split(',');
            let (Some(text), Some(count), Some(reading)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let mut count: f64 = count.trim().parse()?;
            if name == "word.csv" {
                // Bảng chữ đơn không có tần suất, chỉ xếp chữ hay gặp lên trước.
                let rank = ranks.entry(reading.to_owned()).or_default();
                *rank += 1;
                count = 1.0 / *rank as f64;
            }
            let best = counts.entry((reading.to_owned(), text.to_owned())).or_default();
            *best = best.max(count);
        }
    }
    let mut words: Vec<_> = counts.into_iter().collect();
    // Cùng điểm thì từ hay gặp hơn phải được thêm trước.
    words.sort_by(|a, b| a.0.0.cmp(&b.0.0).then(b.1.total_cmp(&a.1)).then(a.0.1.cmp(&b.0.1)));
    for ((reading, text), count) in words {
        // Dưới nửa lần thì điểm vẫn phải giữ đúng thứ tự của bảng.
        builder.add(&reading, &text, 0, 0, cost(count, TOTAL) + if count < 0.5 { (100.0 / count.max(0.01)) as i32 } else { 0 });
    }
    Ok(names.map(String::from).to_vec())
}

/// Mở từ điển của một kiểu gõ; lần đầu thì gộp từ các file tải về, mất vài giây.
pub fn open(method: Method, folder: &Path) -> Result<Arc<Dictionary>> {
    let path = folder.join(FILE);
    if let Ok(dictionary) = Dictionary::open(&path) {
        return Ok(Arc::new(dictionary));
    }
    let mut builder = Builder::default();
    let names = match method {
        Method::Romaji => japanese(folder, &mut builder),
        Method::Pinyin => pinyin(folder, &mut builder),
        Method::Zhuyin => zhuyin(folder, &mut builder),
        _ => bail!("this method needs no dictionary"),
    }?;
    builder.write(&path, 200)?;
    let dictionary = Dictionary::open(&path)?;
    names.iter().for_each(|name| _ = fs::remove_file(folder.join(name)));
    Ok(Arc::new(dictionary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{Convert, Key};
    use crate::{chinese, japanese as ja};

    #[test]
    fn every_format_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| fs::write(folder.path().join(name), text).unwrap();
        (0..10).for_each(|i| write(&format!("dictionary{i:02}.txt"), if i == 3 { "はし\t1\t1\t200\t橋\nを\t2\t2\t50\tを\n" } else { "" }));
        write("id.def", "0 BOS/EOS,*,*\n1 名詞,一般,*\n2 助詞,格助詞,一般\n");
        write("connection_single_column.txt", "3\n0\n1\n2\n3\n4\n5\n6\n7\n8\n");
        let built = open(Method::Romaji, folder.path()).unwrap();
        assert_eq!((built.connection(1, 2), built.is_functional(2), built.is_functional(1)), (5, true, false));
        assert!(!folder.path().join("id.def").exists());
        // Lần sau không cần file gốc nữa.
        assert_eq!(open(Method::Romaji, folder.path()).unwrap().find("はし").next().unwrap().text, "橋");

        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| fs::write(folder.path().join(name), text).unwrap();
        write("8105.dict.yaml", "# x\n---\nname: a\n...\n\n略\tlve\t900\n");
        write("base.dict.yaml", "---\n...\n# 组\n你好\tni hao\t99\n");
        let built = open(Method::Pinyin, folder.path()).unwrap();
        for reading in ["ni hao", "n h", "ni h"] {
            assert_eq!(built.find(reading).next().unwrap().text, "你好");
        }
        assert!(built.find("lue").next().is_some() && built.find("lve").next().is_some());

        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| fs::write(folder.path().join(name), text).unwrap();
        write("tsi.csv", "# dc:title,a,\n你好,1227,ㄋㄧˇ ㄏㄠˇ\n泥,5,ㄋㄧˊ\n");
        write("word.csv", "# dc:title,a,\n尼,0,ㄋㄧˊ\n泥,0,ㄋㄧˊ\n妮,0,ㄋㄧˊ\n倪,0,ㄋㄧˊ\n");
        let built = open(Method::Zhuyin, folder.path()).unwrap();
        assert_eq!(built.find("ㄋㄧˊ").map(|e| e.text).collect::<String>(), "泥尼妮倪");
    }

    /// Kết quả của bộ gõ khi bấm các phím này rồi nhận.
    fn typed(convert: &mut dyn Convert, keys: &str, accept: &str) -> String {
        let mut text = String::new();
        for c in keys.chars().chain(accept.chars()) {
            text += &convert.key(if c == '\n' { Key::Enter } else { Key::Char(c) }, false).commit;
        }
        text
    }

    /// Chạy với từ điển thật: TYPING_DICTIONARIES trỏ tới thư mục có ja, hans, hant.
    #[test]
    #[ignore]
    fn real_dictionaries() {
        let root = std::path::PathBuf::from(std::env::var("TYPING_DICTIONARIES").unwrap());
        let load = |method, name: &str| {
            let started = std::time::Instant::now();
            let dictionary = open(method, &root.join(name)).unwrap();
            println!("{name}: {:?}, {} MB", started.elapsed(), fs::metadata(root.join(name).join(FILE)).unwrap().len() >> 20);
            dictionary
        };
        let mut wrong = Vec::new();
        let mut check = |convert: &mut dyn Convert, cases: &[(&str, &str)], accept: &str| {
            let started = std::time::Instant::now();
            for (keys, expected) in cases {
                let got = typed(convert, keys, accept);
                println!("{} {keys} → {got}", if got == *expected { "✓" } else { "✗" });
                if got != *expected {
                    wrong.push(format!("{keys}: {got}, muốn {expected}"));
                }
            }
            println!("  {:?} một câu", started.elapsed() / cases.len() as u32);
        };
        let japanese = [
            ("watashihagakuseidesu", "私は学生です"),
            ("kyouhatenkigaiidesune", "今日は天気がいいですね"),
            ("nihongowobenkyoushiteimasu", "日本語を勉強しています"),
            ("toukyouniikimasu", "東京に行きます"),
            ("ashitanokaigihananjikaradesuka", "明日の会議は何時からですか"),
            ("arigatougozaimasu", "ありがとうございます"),
            ("yoroshikuonegaishimasu", "よろしくお願いします"),
            ("konoshoruiwoinsatsushitekudasai", "この書類を印刷してください"),
            ("konpyu-ta-nodengenwoireru", "コンピューターの電源を入れる"),
            ("hashiwowataru", "橋を渡る"),
            ("atarashiikurumawokaimashita", "新しい車を買いました"),
            ("otsukaresamadesu", "お疲れ様です"),
            ("iidesune", "いいですね"), ("nihonnnisundeiru", "日本に住んでいる"), ("dekimasuka", "できますか"), ("jikanganai", "時間がない"), ("minnnaikimasu", "みんな行きます"),
            ("korehanandesuka", "これはなんですか"), ("shashindesu", "写真です"), ("kippuwokau", "切符を買う"), ("asagohanwotaberu", "朝ごはんを食べる"), ("tasuketekudasai", "助けてください"),
        ];
        check(&mut ja::Japanese::new(load(Method::Romaji, "ja")), &japanese, " \n");
        let pinyin = [
            ("nihao", "你好"), ("women", "我们"), ("zhongguo", "中国"), ("jintiantianqihenhao", "今天天气很好"), ("woxihuanxuexizhongwen", "我喜欢学习中文"), ("beijing", "北京"), ("xi'an", "西安"),
            ("mingtianxiawusandiankaihui", "明天下午三点开会"), ("qingwennijiaoshenmemingzi", "请问你叫什么名字"), ("xiexie", "谢谢"), ("wobuzhidao", "我不知道"), ("shurufa", "输入法"), ("de", "的"), ("shi", "是"),
            ("woshi", "我是"), ("celve", "策略"), ("celue", "策略"), ("womenyiqiquchifanba", "我们一起去吃饭吧"),
        ];
        check(&mut chinese::Pinyin::new(load(Method::Pinyin, "hans")), &pinyin, " ");
        // su3cl3: ㄋㄧˇ ㄏㄠˇ.
        let zhuyin = [
            ("su3cl3", "你好"), ("ji3ap7", "我們"), ("5j/ eji6", "中國"), ("rup wu0 wu0 fu4cp3cl3", "今天天氣很好"), ("vu,4vu,4", "謝謝"), ("2k7", "的"), ("g4", "是"), ("w96j0 ", "台灣"),
        ];
        check(&mut chinese::Zhuyin::new(load(Method::Zhuyin, "hant")), &zhuyin, "\n");
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
