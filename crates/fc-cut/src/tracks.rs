//! Các track sẽ ghi ra file, và mỗi loại file chứa được những gì.

use std::collections::BTreeMap;
use std::path::Path;

use fc_model::paths::extension_of;

use crate::media::{Kind, Media, Stream};

/// Một file nguồn. File đầu tiên là file chính; các file sau góp thêm track.
#[derive(Clone, Debug)]
pub struct Source {
    pub media: Media,
    /// Dời track của file này đi bao nhiêu giây so với file chính.
    pub shift: f64,
}

impl Source {
    pub fn new(media: Media) -> Source {
        Source { media, shift: 0.0 }
    }

    /// Ảnh tĩnh, dùng làm ảnh bìa.
    pub fn is_picture(&self) -> bool {
        self.media.formats.iter().any(|f| f == "image2" || f.ends_with("_pipe"))
    }
}

#[derive(Clone, Debug)]
pub struct Track {
    pub source: usize,
    pub stream: Stream,
    pub enabled: bool,
    /// Thẻ cần đổi; giá trị rỗng là xoá thẻ.
    pub tags: BTreeMap<String, String>,
    pub dispositions: Vec<String>,
    /// Góc xoay mới, theo chiều kim đồng hồ.
    pub rotation: Option<i32>,
    pub codec_tag: String,
}

impl Track {
    pub fn new(source: usize, stream: Stream) -> Track {
        Track {
            source,
            enabled: match stream.kind {
                // Dữ liệu cảm biến (GoPro, drone) đáng giữ; track mã giờ và chương được ghi lại từ đầu.
                Kind::Data => ["gpmd", "klv", "djmd", "timed_id3"].iter().any(|d| stream.details.contains(d)),
                _ => true,
            },
            tags: BTreeMap::new(),
            dispositions: stream.dispositions.clone(),
            rotation: None,
            codec_tag: String::new(),
            stream,
        }
    }

    pub fn of(source: usize, media: &Media) -> Vec<Track> {
        media.streams.iter().map(|s| Track::new(source, s.clone())).collect()
    }

    pub fn is_cover(&self) -> bool {
        self.stream.kind == Kind::Video && self.dispositions.iter().any(|d| d == "attached pic" || d == "still image")
    }

    /// Giá trị thẻ sau khi sửa.
    pub fn tag(&self, key: &str) -> &str {
        if let Some((_, value)) = self.tags.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            return value;
        }
        if key == "language" { &self.stream.language } else { self.stream.tag(key).unwrap_or_default() }
    }

    pub fn set_tag(&mut self, key: &str, value: String) {
        self.tags.retain(|k, _| !k.eq_ignore_ascii_case(key));
        if self.tag(key) != value {
            self.tags.insert(key.to_owned(), value);
        }
    }

    pub fn is_changed(&self) -> bool {
        !self.tags.is_empty() || self.dispositions != self.stream.dispositions || self.rotation.is_some() || !self.codec_tag.is_empty()
    }

    /// Góc sẽ ghi vào file, ngược chiều kim đồng hồ.
    pub fn output_rotation(&self) -> f64 {
        self.rotation.map_or(self.stream.rotation, |r| -r as f64)
    }
}

/// Đuôi file mà ffmpeg ghi được khi chép nguyên luồng.
pub const CONTAINERS: [&str; 19] = [
    "mp4", "mov", "mkv", "webm", "ts", "m4v", "avi", "flv", "mpg", "wmv", "m4a", "mka", "mp3", "aac", "flac", "wav", "ogg", "opus", "ac3",
];

const MOVING: [&str; 10] = ["mp4", "mov", "mkv", "webm", "ts", "m4v", "avi", "flv", "mpg", "wmv"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    Copy,
    /// Phụ đề dạng chữ được đổi sang dạng mà file đích hiểu; hình và tiếng không bao giờ bị đổi.
    Convert(&'static str),
    No,
}

pub fn fit(container: &str, stream: &Stream, cover: bool) -> Fit {
    let codec = stream.codec.as_str();
    let text = ["subrip", "ass", "ssa", "webvtt", "mov_text", "text"].contains(&codec);
    let allow = |yes: bool| if yes { Fit::Copy } else { Fit::No };
    let subtitle = |wanted: &'static str, same: bool| if same { Fit::Copy } else if text { Fit::Convert(wanted) } else { Fit::No };
    match container {
        "mp4" | "mov" | "m4v" | "m4a" => match stream.kind {
            Kind::Video if cover => allow(["mjpeg", "png", "bmp"].contains(&codec)),
            Kind::Video => allow(container != "m4a" && !["vp8", "theora", "wmv3", "vc1", "wmv2", "wmv1"].contains(&codec)),
            Kind::Audio => allow(!["vorbis", "wmav2", "wmav1", "wmapro", "cook"].contains(&codec) && (container == "mov" || !codec.starts_with("adpcm"))),
            Kind::Subtitle => subtitle("mov_text", codec == "mov_text" || codec == "dvd_subtitle"),
            Kind::Data => allow(container != "m4a"),
            Kind::Attachment => Fit::No,
        },
        "mkv" | "mka" => match stream.kind {
            Kind::Video => allow(container == "mkv" || cover),
            Kind::Subtitle => subtitle("srt", codec != "mov_text"),
            Kind::Data => Fit::No,
            _ => Fit::Copy,
        },
        "webm" => match stream.kind {
            Kind::Video => allow(!cover && ["vp8", "vp9", "av1"].contains(&codec)),
            Kind::Audio => allow(["vorbis", "opus"].contains(&codec)),
            Kind::Subtitle => subtitle("webvtt", codec == "webvtt"),
            _ => Fit::No,
        },
        "ts" => match stream.kind {
            Kind::Video => allow(!cover && ["h264", "hevc", "mpeg2video", "mpeg1video", "mpeg4", "vvc"].contains(&codec)),
            Kind::Audio => allow(["aac", "ac3", "eac3", "mp2", "mp3", "dts", "opus", "truehd"].contains(&codec)),
            Kind::Subtitle => allow(["dvb_subtitle", "dvb_teletext", "hdmv_pgs_subtitle"].contains(&codec)),
            Kind::Data => allow(["klv", "timed_id3"].contains(&codec)),
            Kind::Attachment => Fit::No,
        },
        "mp3" | "flac" if cover => allow(["mjpeg", "png"].contains(&codec)),
        _ if MOVING.contains(&container) => allow(matches!(stream.kind, Kind::Video | Kind::Audio) && !cover),
        _ if stream.kind != Kind::Audio => Fit::No,
        "mp3" | "aac" | "flac" | "opus" | "ac3" => allow(codec == container),
        "wav" => allow(codec.starts_with("pcm_") || codec.starts_with("adpcm")),
        "ogg" => allow(["vorbis", "opus", "flac", "speex"].contains(&codec)),
        _ => Fit::No,
    }
}

/// Kiểu file nên dùng: giữ như file gốc nếu ghi được, không thì MKV vì nó chứa được gần như mọi thứ.
pub fn same_container(path: &Path, tracks: &[Track]) -> String {
    let extension = match extension_of(path).as_str() {
        "m2ts" | "mts" | "m2t" => "ts".to_owned(),
        "mpeg" | "vob" => "mpg".to_owned(),
        "oga" => "ogg".to_owned(),
        "m4b" => "m4a".to_owned(),
        "3gp" | "3gpp" => "mp4".to_owned(),
        other => other.to_owned(),
    };
    let main = |t: &&Track| t.enabled && !t.is_cover() && matches!(t.stream.kind, Kind::Video | Kind::Audio);
    let fits = CONTAINERS.contains(&extension.as_str()) && tracks.iter().filter(main).all(|t| fit(&extension, &t.stream, false) != Fit::No);
    let moving = tracks.iter().any(|t| main(&t) && t.stream.kind == Kind::Video);
    if fits { extension } else if moving { "mkv".into() } else { "mka".into() }
}

/// Đuôi file khi tách riêng một track.
pub fn single_extension(stream: &Stream, cover: bool) -> &'static str {
    let codec = stream.codec.as_str();
    match stream.kind {
        Kind::Video if cover => if codec == "png" { "png" } else { "jpg" },
        Kind::Video => match codec {
            "h264" | "hevc" | "av1" | "mpeg4" => "mp4",
            "vp8" | "vp9" => "webm",
            "prores" | "dnxhd" => "mov",
            _ => "mkv",
        },
        Kind::Audio => match codec {
            "aac" | "alac" => "m4a",
            "mp3" => "mp3",
            "opus" => "opus",
            "vorbis" => "ogg",
            "flac" => "flac",
            "ac3" => "ac3",
            // WAV không chứa được các kiểu PCM khác, như pcm_s16be trong file MOV.
            _ if codec.starts_with("pcm_") && (codec.ends_with("le") || ["pcm_u8", "pcm_alaw", "pcm_mulaw"].contains(&codec)) => "wav",
            _ => "mka",
        },
        Kind::Subtitle => match codec {
            "subrip" | "mov_text" | "text" => "srt",
            "ass" | "ssa" => "ass",
            "webvtt" => "vtt",
            "hdmv_pgs_subtitle" => "sup",
            _ => "mkv",
        },
        Kind::Data | Kind::Attachment => "bin",
    }
}

/// Tên các cờ mà người dùng bật tắt được.
pub const DISPOSITIONS: [&str; 10] =
    ["default", "original", "dub", "comment", "forced", "hearing impaired", "visual impaired", "captions", "descriptions", "attached pic"];

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(kind: Kind, codec: &str) -> Stream {
        let line = format!("Input #0, x, from 'a':\n  Stream #0:0: {kind:?}: {codec}, yuv420p, 640x360, 25 fps\n");
        crate::media::parse(&line).streams.remove(0)
    }

    #[test]
    fn containers() {
        let (h264, srt, opus, pgs) = (stream(Kind::Video, "h264"), stream(Kind::Subtitle, "subrip"), stream(Kind::Audio, "opus"), stream(Kind::Subtitle, "hdmv_pgs_subtitle"));
        assert_eq!(fit("mp4", &srt, false), Fit::Convert("mov_text"));
        assert_eq!(fit("mkv", &srt, false), Fit::Copy);
        assert_eq!(fit("mp4", &pgs, false), Fit::No);
        assert_eq!((fit("webm", &h264, false), fit("webm", &opus, false)), (Fit::No, Fit::Copy));
        assert_eq!((fit("mp3", &opus, false), fit("opus", &opus, false), fit("mp3", &h264, false)), (Fit::No, Fit::Copy, Fit::No));

        let track = |s: &Stream| Track::new(0, s.clone());
        assert_eq!(same_container(Path::new("a.MP4"), &[track(&h264), track(&pgs)]), "mp4");
        assert_eq!(same_container(Path::new("a.webm"), &[track(&h264)]), "mkv");
        assert_eq!(same_container(Path::new("a.m2ts"), &[track(&h264)]), "ts");
        assert_eq!(same_container(Path::new("a.xyz"), &[track(&opus)]), "mka");
    }

    #[test]
    fn single_tracks() {
        let extension = |codec: &str| single_extension(&stream(Kind::Audio, codec), false);
        assert_eq!(["aac", "mp3", "dts", "pcm_s24le", "pcm_s16be"].map(extension), ["m4a", "mp3", "mka", "wav", "mka"]);
    }

    #[test]
    fn editing_tags() {
        let mut track = Track::new(0, Stream { language: "vie".into(), tags: vec![("Title".into(), "Gốc".into())], ..stream(Kind::Audio, "aac") });
        assert_eq!((track.tag("language"), track.tag("title"), track.is_changed()), ("vie", "Gốc", false));
        track.set_tag("title", "Mới".into());
        assert_eq!((track.tag("TITLE"), track.is_changed()), ("Mới", true));
        track.set_tag("title", "Gốc".into());
        assert!(!track.is_changed());
        track.set_tag("language", String::new());
        assert_eq!(track.tag("language"), "");
    }
}
