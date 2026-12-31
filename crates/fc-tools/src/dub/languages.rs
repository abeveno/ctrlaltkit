//! Các thứ tiếng mà mô hình dịch được: mã, tên tiếng Anh dùng trong lời dặn mô hình, và tên trong chính tiếng đó.

pub struct Target {
    pub code: &'static str,
    /// Đúng như tên trong tài liệu của Hy-MT3.
    pub english: &'static str,
    native: &'static str,
}

const fn target(code: &'static str, english: &'static str, native: &'static str) -> Target {
    Target { code, english, native }
}

/// Các tiếng của giao diện đứng đầu, sau đó xếp theo tên tiếng Anh.
pub const TARGETS: &[Target] = &[
    target("vi", "Vietnamese", "Tiếng Việt"),
    target("en", "English", ""),
    target("zh", "Chinese", "简体中文"),
    target("zh-Hant", "Traditional Chinese", "繁體中文"),
    target("ja", "Japanese", "日本語"),
    target("ko", "Korean", "한국어"),
    target("id", "Indonesian", "Bahasa Indonesia"),
    target("pt", "Portuguese", "Português"),
    target("af", "Afrikaans", ""),
    target("sq", "Albanian", "Shqip"),
    target("am", "Amharic", "አማርኛ"),
    target("ar", "Arabic", "العربية"),
    target("hy", "Armenian", "Հայերեն"),
    target("as", "Assamese", "অসমীয়া"),
    target("az", "Azerbaijani", "Azərbaycanca"),
    target("ba", "Bashkir", "Башҡортса"),
    target("eu", "Basque", "Euskara"),
    target("be", "Belarusian", "Беларуская"),
    target("bn", "Bengali", "বাংলা"),
    target("bg", "Bulgarian", "Български"),
    target("my", "Burmese", "မြန်မာ"),
    target("yue", "Cantonese", "粵語"),
    target("ca", "Catalan", "Català"),
    target("ceb", "Cebuano", "Binisaya"),
    target("ckb", "Central Kurdish", "کوردیی ناوەندی"),
    target("hr", "Croatian", "Hrvatski"),
    target("cs", "Czech", "Čeština"),
    target("da", "Danish", "Dansk"),
    target("nl", "Dutch", "Nederlands"),
    target("eo", "Esperanto", ""),
    target("et", "Estonian", "Eesti"),
    target("tl", "Filipino", ""),
    target("fi", "Finnish", "Suomi"),
    target("fr", "French", "Français"),
    target("gl", "Galician", "Galego"),
    target("ka", "Georgian", "ქართული"),
    target("de", "German", "Deutsch"),
    target("el", "Greek", "Ελληνικά"),
    target("gu", "Gujarati", "ગુજરાતી"),
    target("ht", "Haitian Creole", "Kreyòl ayisyen"),
    target("he", "Hebrew", "עברית"),
    target("hi", "Hindi", "हिन्दी"),
    target("hu", "Hungarian", "Magyar"),
    target("is", "Icelandic", "Íslenska"),
    target("ga", "Irish", "Gaeilge"),
    target("it", "Italian", "Italiano"),
    target("jv", "Javanese", "Basa Jawa"),
    target("kn", "Kannada", "ಕನ್ನಡ"),
    target("kk", "Cyrillic Kazakh", "Қазақша"),
    target("km", "Khmer", "ខ្មែរ"),
    target("ku", "Kurdish", "Kurdî"),
    target("ky", "Kyrgyz", "Кыргызча"),
    target("lo", "Lao", "ລາວ"),
    target("lv", "Latvian", "Latviešu"),
    target("lt", "Lithuanian", "Lietuvių"),
    target("lb", "Luxembourgish", "Lëtzebuergesch"),
    target("mk", "Macedonian", "Македонски"),
    target("mg", "Malagasy", ""),
    target("ms", "Malay", "Bahasa Melayu"),
    target("ml", "Malayalam", "മലയാളം"),
    target("mt", "Maltese", "Malti"),
    target("mr", "Marathi", "मराठी"),
    target("mn", "Cyrillic Mongolian", "Монгол"),
    target("ne", "Nepali", "नेपाली"),
    target("nb", "Norwegian", "Norsk"),
    target("nn", "Norwegian Nynorsk", "Nynorsk"),
    target("or", "Odia", "ଓଡ଼ିଆ"),
    target("ps", "Pashto", "پښتو"),
    target("fa", "Persian", "فارسی"),
    target("pl", "Polish", "Polski"),
    target("pa", "Punjabi", "ਪੰਜਾਬੀ"),
    target("ro", "Romanian", "Română"),
    target("ru", "Russian", "Русский"),
    target("sa", "Sanskrit", "संस्कृतम्"),
    target("gd", "Scottish Gaelic", "Gàidhlig"),
    target("sr", "Serbian", "Српски"),
    target("sd", "Sindhi", "سنڌي"),
    target("si", "Sinhala", "සිංහල"),
    target("sk", "Slovak", "Slovenčina"),
    target("sl", "Slovenian", "Slovenščina"),
    target("so", "Somali", "Soomaali"),
    target("es", "Spanish", "Español"),
    target("su", "Sundanese", "Basa Sunda"),
    target("sw", "Swahili", "Kiswahili"),
    target("sv", "Swedish", "Svenska"),
    target("tg", "Tajik", "Тоҷикӣ"),
    target("ta", "Tamil", "தமிழ்"),
    target("tt", "Tatar", "Татарча"),
    target("te", "Telugu", "తెలుగు"),
    target("th", "Thai", "ไทย"),
    target("bo", "Tibetan", "བོད་སྐད།"),
    target("tr", "Turkish", "Türkçe"),
    target("tk", "Turkmen", "Türkmençe"),
    target("uk", "Ukrainian", "Українська"),
    target("ur", "Urdu", "اردو"),
    target("ug", "Uyghur", "ئۇيغۇرچە"),
    target("uz", "Uzbek", "Oʻzbekcha"),
    target("war", "Waray", ""),
    target("cy", "Welsh", "Cymraeg"),
    target("yi", "Yiddish", "ייִדיש"),
];

impl Target {
    /// Tên tiếng Anh đi trước để tìm được cả khi không đọc được chữ của tiếng đó.
    pub fn label(&self) -> String {
        // Chữ của vài thứ tiếng cần font riêng; chỉ các tiếng của giao diện là đáng nạp thêm font để hiện tên.
        let plain = self.native.chars().all(|c| (c as u32) < 0x0900 || matches!(c as u32, 0x10a0..=0x10ff | 0x1e00..=0x1fff));
        let known = TARGETS.iter().take(8).any(|t| t.code == self.code);
        if self.native.is_empty() || !plain && !known { self.english.to_owned() } else { format!("{} ({})", self.english, self.native) }
    }
}

/// Nhận cả mã của giọng đọc như `en-us`.
pub fn find(code: &str) -> Option<&'static Target> {
    TARGETS.iter().find(|t| t.code == code).or_else(|| TARGETS.iter().find(|t| code.split('-').next() == Some(t.code)))
}

/// Tiếng của giao diện, để chọn sẵn.
pub fn usual() -> &'static str {
    use fc_model::lang::Language;
    match fc_model::lang::current() {
        Language::English => "en",
        Language::Vietnamese => "vi",
        Language::TraditionalChinese => "zh-Hant",
        Language::SimplifiedChinese => "zh",
        Language::Indonesian => "id",
        Language::Portuguese => "pt",
        Language::Korean => "ko",
        Language::Japanese => "ja",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_found() {
        for (index, one) in TARGETS.iter().enumerate() {
            assert!(!TARGETS[..index].iter().any(|t| t.code == one.code || t.english == one.english), "{}", one.code);
        }
        assert_eq!((find("en-gb").unwrap().code, find("zh-Hant").unwrap().english, find("vi").unwrap().label().as_str()), ("en", "Traditional Chinese", "Vietnamese (Tiếng Việt)"));
        assert_eq!((find("ja").unwrap().label().as_str(), find("km").unwrap().label().as_str()), ("Japanese (日本語)", "Khmer"));
        assert!(find("xx").is_none() && find(usual()).is_some());
    }
}
