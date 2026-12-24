//! Đọc và viết thời điểm.

/// `00:01:02.345`
pub fn clock(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// Dạng dùng được trong tên file: `00.01.02.345`
pub fn file_clock(seconds: f64) -> String {
    clock(seconds).replace(':', ".")
}

/// Ngắn nhất mà vẫn đủ, để đọc: `1:02.3`
pub fn short(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let (hours, minutes, rest) = (tenths / 36_000, tenths / 600 % 60, tenths % 600);
    let hours = if hours > 0 { format!("{hours}:{minutes:02}") } else { minutes.to_string() };
    format!("{hours}:{:02}.{}", rest / 10, rest % 10)
}

/// Nhận `giây`, `phút:giây` hoặc `giờ:phút:giây`, phần lẻ dùng dấu chấm hoặc phẩy.
pub fn parse(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    let parts: Vec<&str> = text.split(':').collect();
    if text.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut total = 0.0;
    for (index, part) in parts.iter().enumerate() {
        let last = index + 1 == parts.len();
        // Chỉ phần giây được có số lẻ; `f64` còn nhận cả "inf" và "nan" nên phải tự kiểm tra.
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit() || (last && c == '.')) {
            return None;
        }
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(total)
}

/// `giờ:phút:giây:khung hình`, dấu `;` cho drop-frame.
pub fn parse_timecode(text: &str, fps: f64) -> Option<f64> {
    let drop = text.contains(';');
    let parts: Vec<u64> = text.trim().split([':', ';', '.']).map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let [h, m, s, f] = parts[..] else { return None };
    let base = fps.round().max(1.0) as u64;
    let mut frames = (h * 3600 + m * 60 + s) * base + f;
    if drop {
        let skipped = base / 15;
        let minutes = h * 60 + m;
        frames = frames.checked_sub(skipped * (minutes - minutes / 10))?;
    }
    Some(frames as f64 / fps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads() {
        assert_eq!(clock(3723.4567), "01:02:03.457");
        assert_eq!(clock(59.9996), "00:01:00.000");
        assert_eq!(file_clock(4.5), "00.00.04.500");
        assert_eq!((short(65.25), short(3725.0)), ("1:05.3".into(), "1:02:05.0".into()));
        for (text, value) in [("90.5", 90.5), ("1:30", 90.0), ("01:02:03,5", 3723.5), (" 0 ", 0.0)] {
            assert_eq!(parse(text), Some(value), "{text}");
        }
        for text in ["", "a", "1:2:3:4", "-1", "inf", "1::2", "1.5:20"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn timecodes() {
        assert_eq!(parse_timecode("00:00:10:12", 25.0), Some(10.48));
        // Drop-frame: 10 phút đúng bằng 17982 khung hình.
        let fps = 30000.0 / 1001.0;
        assert!((parse_timecode("00:10:00;00", fps).unwrap() - 17982.0 / fps).abs() < 1e-9);
        assert_eq!(parse_timecode("10:12", 25.0), None);
    }
}
