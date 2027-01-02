//! Các thành phần tải thêm: mô hình AI và chương trình chạy chúng. Không có gì được tải nếu người dùng không bấm tải.
//!
//! Mỗi thành phần nằm trong một thư mục riêng cạnh file thiết lập, nên xoá là hết sạch.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use fc_capture::tr;
use fc_model::lang::{self, Language};
use sha2::{Digest, Sha256};

use crate::Control;
use crate::download::download;
use crate::output::readable_size;
use crate::system::{free_space, lock_file};

pub struct Component {
    pub id: &'static str,
    english: &'static str,
    vietnamese: &'static str,
    use_english: &'static str,
    use_vietnamese: &'static str,
    /// Chỉ hiện với những ngôn ngữ giao diện này; rỗng là ai cũng cần.
    languages: &'static [Language],
    /// Trang của tác giả.
    pub page: &'static str,
    pub licence: &'static str,
    /// Bộ chạy dùng chung: tự tải theo thành phần đầu tiên cần tới, tự xoá theo thành phần cuối cùng.
    pub shared: bool,
    needs: &'static [&'static str],
    files: &'static [Download],
}

pub struct Download {
    url: &'static str,
    size: u64,
    sha256: &'static str,
    /// Tên lưu lại; để trống nếu là file ZIP hoặc TAR.GZ cần giải nén. File chỉ nén GZ thì tự giải nén.
    name: &'static str,
    /// Những file lấy ra từ đó: phần đầu và phần cuối của tên. Phần cuối mở đầu bằng "/" thì giữ nguyên thư mục con.
    unpack: &'static [(&'static str, &'static str)],
}

pub const RUNTIME: &str = "onnxruntime";

/// Phần dùng chung của các mô hình tinyasr: nhận ra tiếng nói, nhận ra ngôn ngữ, chia đoạn văn.
pub const HEARING: &str = "tinyasr";

/// Bộ chạy mô hình ngôn ngữ.
pub const LLAMA: &str = "llama";

/// Một file của tinyasr.
macro_rules! tinyasr {
    ($file:literal, $size:literal, $sha256:literal, $name:literal) => {
        Download { url: concat!("https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models/", $file, ".gz"), size: $size, sha256: $sha256, name: $name, unpack: &[] }
    };
}

/// Mô hình chép lời của một nhóm tiếng.
macro_rules! hearing {
    ($id:literal, english: $english:literal, vietnamese: $vietnamese:literal, languages: $languages:expr, $file:literal, $size:literal, $sha256:literal) => {
        Component {
            id: $id,
            english: $english,
            vietnamese: $vietnamese,
            use_english: "Small and fast (tinyasr). Makes transcripts and subtitles.",
            use_vietnamese: "Nhẹ và nhanh (tinyasr). Chép lời và làm phụ đề.",
            languages: $languages,
            page: "https://github.com/dkaraush/tinyasr",
            licence: "Apache-2.0",
            shared: false,
            needs: &[HEARING],
            files: &[tinyasr!($file, $size, $sha256, "model.tzf")],
        }
    };
}

/// Một giọng của Kokoro.
macro_rules! voice {
    ($name:literal, $sha256:literal) => {
        Download { url: concat!("https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/voices/", $name), size: 522_240, sha256: $sha256, name: $name, unpack: &[] }
    };
}

/// Thư viện eSpeak NG và dữ liệu của những tiếng cần dùng.
const ESPEAK_FILES: &[(&str, &str)] = &[
    ("espeakng_loader/", if cfg!(windows) { "espeak-ng.dll" } else if cfg!(target_os = "macos") { "libespeak-ng.dylib" } else { "libespeak-ng.so" }),
    ("espeakng_loader/", "/espeak-ng-data/phondata"),
    ("espeakng_loader/", "/espeak-ng-data/phonindex"),
    ("espeakng_loader/", "/espeak-ng-data/phontab"),
    ("espeakng_loader/", "/espeak-ng-data/intonations"),
    ("espeakng_loader/", "/espeak-ng-data/en_dict"),
    ("espeakng_loader/", "/espeak-ng-data/es_dict"),
    ("espeakng_loader/", "/espeak-ng-data/fr_dict"),
    ("espeakng_loader/", "/espeak-ng-data/hi_dict"),
    ("espeakng_loader/", "/espeak-ng-data/it_dict"),
    ("espeakng_loader/", "/espeak-ng-data/pt_dict"),
    ("espeakng_loader/", "/espeak-ng-data/lang/gmw/en"),
    ("espeakng_loader/", "/espeak-ng-data/lang/gmw/en-US"),
    ("espeakng_loader/", "/espeak-ng-data/lang/roa/es"),
    ("espeakng_loader/", "/espeak-ng-data/lang/roa/fr"),
    ("espeakng_loader/", "/espeak-ng-data/lang/roa/it"),
    ("espeakng_loader/", "/espeak-ng-data/lang/roa/pt-BR"),
    ("espeakng_loader/", "/espeak-ng-data/lang/inc/hi"),
];

use Language::*;

const EVERYONE: &[Language] = &[];
const CHINESE: &[Language] = &[SimplifiedChinese, TraditionalChinese];

/// Một file từ điển của bộ gõ; lần dùng đầu tiên fc-typing gộp cả nhóm thành một file nhỏ hơn.
#[cfg(windows)]
macro_rules! typing {
    ($base:literal, $name:literal, $size:literal, $sha256:literal) => {
        Download { url: concat!($base, $name), size: $size, sha256: $sha256, name: $name, unpack: &[] }
    };
}

/// Một file của Supertonic 3, lấy từ kho lưu trữ của hãng vì dự án đã dừng.
macro_rules! supertonic {
    ($folder:literal, $name:literal, $size:literal, $sha256:literal) => {
        Download { url: concat!("https://huggingface.co/supertone-oss-archive/supertonic-3/resolve/aafc6e32416a594460b32413efc49d7fe4ce6d46/", $folder, "/", $name), size: $size, sha256: $sha256, name: $name, unpack: &[] }
    };
}

/// Bộ đọc chữ Tesseract với dữ liệu của một thứ tiếng.
#[cfg(windows)]
macro_rules! reading {
    ($id:literal, english: $english:literal, vietnamese: $vietnamese:literal, languages: $languages:expr, $($file:literal, $size:literal, $sha256:literal);+) => {
        Component {
            id: $id,
            english: $english,
            vietnamese: $vietnamese,
            use_english: "Reads text in pictures, scans and screenshots (Tesseract).",
            use_vietnamese: "Lấy chữ từ ảnh, bản scan và ảnh chụp màn hình (Tesseract).",
            languages: $languages,
            page: "https://github.com/tesseract-ocr/tesseract",
            licence: "Apache-2.0",
            shared: false,
            needs: &[],
            files: &[
                TESSERACT,
                $(Download {
                    url: concat!("https://raw.githubusercontent.com/tesseract-ocr/tessdata_best/e12c65a915945e4c28e237a9b52bc4a8f39a0cec/", $file),
                    size: $size,
                    sha256: $sha256,
                    name: $file,
                    unpack: &[],
                },)+
            ],
        }
    };
}

#[cfg(windows)]
const TESSERACT: Download = Download {
    url: "https://api.nuget.org/v3-flatcontainer/tesseract/5.2.0/tesseract.5.2.0.nupkg",
    size: 5_697_774,
    sha256: "202d82fc7c7d8384df7da57206d5e1f456ccdabd648c46e67cdfaa3a911d4795",
    name: "",
    unpack: &[("x64/", "tesseract50.dll"), ("x64/", "leptonica-1.82.0.dll")],
};

pub static COMPONENTS: &[Component] = &[
    Component {
        id: "background",
        english: "Background removal",
        vietnamese: "Tách nền ảnh",
        use_english: "Cuts people and objects out of pictures.",
        use_vietnamese: "Tách người và đồ vật khỏi nền ảnh.",
        languages: EVERYONE,
        page: "https://huggingface.co/onnx-community/BiRefNet_lite-ONNX",
        licence: "MIT",
        shared: false,
        needs: &[RUNTIME],
        files: &[Download {
            url: "https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/de15b22ba131738a16dff04aab8bdf8dc32e3ac1/onnx/model.onnx",
            size: 224_005_088,
            sha256: "5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333",
            name: "model.onnx",
            unpack: &[],
        }],
    },
    Component {
        id: "upscale",
        english: "Picture upscaling",
        vietnamese: "Phóng nét ảnh",
        use_english: "Enlarges small or blurry pictures 2 to 4 times.",
        use_vietnamese: "Phóng to ảnh nhỏ hoặc mờ lên 2 đến 4 lần.",
        languages: EVERYONE,
        page: "https://huggingface.co/TheGuy444/Real-ESRGAN-ONNX",
        licence: "BSD-3-Clause",
        shared: false,
        needs: &[RUNTIME],
        files: &[
            Download {
                url: "https://huggingface.co/TheGuy444/Real-ESRGAN-ONNX/resolve/4c80f3da1a8a85f0757a9e7f79e08d0307220eb5/onnx/model.onnx",
                size: 42_443,
                sha256: "2d1810f8b75c6a899487decf933697241eafbe6327d7b723674ba6df73a08fda",
                name: "model.onnx",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/TheGuy444/Real-ESRGAN-ONNX/resolve/4c80f3da1a8a85f0757a9e7f79e08d0307220eb5/onnx/model.data",
                size: 4_836_096,
                sha256: "512d0ec9940c2e9d85d27f2952f12a0b77b7841dc22df4ce9f3ea458bc98f37f",
                name: "model.data",
                unpack: &[],
            },
        ],
    },
    Component {
        id: "erase",
        english: "Object eraser",
        vietnamese: "Xoá vật thể trong ảnh",
        use_english: "Fills in the place of things you paint over.",
        use_vietnamese: "Xoá thứ bạn tô lên và vẽ bù phần nền phía sau.",
        languages: EVERYONE,
        page: "https://huggingface.co/Carve/LaMa-ONNX",
        licence: "Apache-2.0",
        shared: false,
        needs: &[RUNTIME],
        files: &[Download {
            url: "https://huggingface.co/Carve/LaMa-ONNX/resolve/c3c0c9e468934d62e79c329e35d82dd09ff8c444/lama_fp32.onnx",
            size: 208_044_816,
            sha256: "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6",
            name: "model.onnx",
            unpack: &[],
        }],
    },
    hearing! { "tinyasr-vi", english: "Speech to text: Vietnamese", vietnamese: "Chép lời: tiếng Việt", languages: &[Vietnamese], "vi.tzf", 36_794_068, "57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe" },
    hearing! { "tinyasr-en", english: "Speech to text: English, Spanish, Italian, Portuguese", vietnamese: "Chép lời: tiếng Anh, Tây Ban Nha, Ý, Bồ Đào Nha", languages: EVERYONE, "en-es-it-pt.tzf", 32_201_841, "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20" },
    hearing! { "tinyasr-zh", english: "Speech to text: Chinese", vietnamese: "Chép lời: tiếng Trung", languages: CHINESE, "zh.tzf", 37_248_428, "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59" },
    hearing! { "tinyasr-ja", english: "Speech to text: Japanese", vietnamese: "Chép lời: tiếng Nhật", languages: &[Japanese], "ja.tzf", 38_764_152, "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7" },
    hearing! { "tinyasr-ko", english: "Speech to text: Korean", vietnamese: "Chép lời: tiếng Hàn", languages: &[Korean], "ko.tzf", 37_771_646, "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0" },
    hearing! { "tinyasr-id", english: "Speech to text: Indonesian, Malay", vietnamese: "Chép lời: tiếng Indonesia, Mã Lai", languages: &[Indonesian], "id-ms.tzf", 31_307_736, "5f4dc3a9a59b4ffbac3dfcef3cbd487c1859cb3967f38c1400e7a85230ae7eac" },
    hearing! { "tinyasr-fr", english: "Speech to text: French, German", vietnamese: "Chép lời: tiếng Pháp, Đức", languages: &[English], "fr-de.tzf", 32_274_593, "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226" },
    hearing! { "tinyasr-ru", english: "Speech to text: Russian, Ukrainian", vietnamese: "Chép lời: tiếng Nga, Ukraina", languages: &[English], "en-ru-uk.tzf", 33_400_935, "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53" },
    hearing! { "tinyasr-th", english: "Speech to text: Thai", vietnamese: "Chép lời: tiếng Thái", languages: &[English], "th-lo.tzf", 36_804_870, "0293cfe94a3a344c308365e348570427d6436f7bcc737da961d69eedc4c2b7d8" },
    Component {
        id: "speech",
        english: "Speech to text: every language",
        vietnamese: "Chép lời: mọi ngôn ngữ",
        use_english: "One large model (Whisper). Makes transcripts and subtitles.",
        use_vietnamese: "Một mô hình lớn (Whisper). Chép lời và làm phụ đề.",
        languages: EVERYONE,
        page: "https://github.com/ggml-org/whisper.cpp",
        licence: "MIT",
        shared: false,
        needs: &[],
        files: &[
            // Trên macOS chương trình này đi kèm ứng dụng.
            #[cfg(windows)]
            Download {
                url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip",
                size: 9_168_428,
                sha256: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
                name: "",
                unpack: &[("", "whisper-cli.exe"), ("", "whisper.dll"), ("", "ggml.dll"), ("", "ggml-base.dll"), ("", "ggml-cpu.dll"), ("Release/ggml-cpu-", ".dll")],
            },
            Download {
                url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
                size: 574_041_195,
                sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
                name: "model.bin",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v5.1.2.bin",
                size: 885_098,
                sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
                name: "voice.bin",
                unpack: &[],
            },
        ],
    },
    Component {
        id: "vocals",
        english: "Vocal separation",
        vietnamese: "Tách lời và nhạc",
        use_english: "Splits a song into the singing and the music.",
        use_vietnamese: "Tách bài hát thành giọng hát và nhạc nền (karaoke).",
        languages: EVERYONE,
        page: "https://github.com/TRvlvr/model_repo",
        // Tác giả không ghi giấy phép cho mô hình này.
        licence: "",
        shared: false,
        needs: &[RUNTIME],
        files: &[Download {
            url: "https://github.com/TRvlvr/model_repo/releases/download/all_public_uvr_models/UVR-MDX-NET-Voc_FT.onnx",
            size: 66_762_490,
            sha256: "534b2070fcc7df514b13ef660dc8cbb328679c2374d04354a5c42bb14ecce111",
            name: "model.onnx",
            unpack: &[],
        }],
    },
    Component {
        id: "translate",
        english: "Translation: small model",
        vietnamese: "Dịch: mô hình nhỏ",
        use_english: "Translates subtitles into 102 languages (Hy-MT3 1.8B). Fast on most computers.",
        use_vietnamese: "Dịch lời thoại sang 102 thứ tiếng (Hy-MT3 1.8B). Chạy nhanh trên hầu hết các máy.",
        languages: EVERYONE,
        page: "https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF",
        licence: "Apache-2.0",
        shared: false,
        needs: &[LLAMA],
        files: &[Download {
            url: "https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF/resolve/02969629feae5b30a9c084179517a5de188f8862/Hy-MT3-1.8B-Q4_K_M.gguf",
            size: 1_348_432_160,
            sha256: "bae6e591103654ff43ef0de7d1492f6e6df1f955505f6bb2cc52e86fc399a942",
            name: "model.gguf",
            unpack: &[],
        }],
    },
    Component {
        id: "translate-large",
        english: "Translation: large model",
        vietnamese: "Dịch: mô hình lớn",
        use_english: "More natural translations (Hy-MT3 7B). Needs a graphics card with 8 GB, otherwise it is very slow.",
        use_vietnamese: "Dịch tự nhiên hơn (Hy-MT3 7B). Cần card đồ hoạ 8 GB, nếu không sẽ rất chậm.",
        languages: EVERYONE,
        page: "https://huggingface.co/tencent/Hy-MT3-7B-GGUF",
        licence: "Apache-2.0",
        shared: false,
        needs: &[LLAMA],
        files: &[Download {
            url: "https://huggingface.co/tencent/Hy-MT3-7B-GGUF/resolve/4447cb3fa166b0a9b7219fe942a7fa979ac46423/Hy-MT3-7B-Q4_K_M.gguf",
            size: 5_145_531_232,
            sha256: "e08a5098918c6615e1a84fbe714637237bfdc832e17761bdde4bb65878eb17c9",
            name: "model.gguf",
            unpack: &[],
        }],
    },
    Component {
        id: "speakers",
        english: "Speaker recognition",
        vietnamese: "Nhận ra ai đang nói",
        use_english: "Tells up to 8 speakers apart in a video (Nemotron 3 Diarization).",
        use_vietnamese: "Phân biệt tối đa 8 người nói trong video (Nemotron 3 Diarization).",
        languages: EVERYONE,
        page: "https://huggingface.co/onnx-community/Nemotron-3-Diarization-ONNX",
        licence: "OpenMDW-1.1",
        shared: false,
        needs: &[RUNTIME],
        files: &[
            Download {
                url: "https://huggingface.co/onnx-community/Nemotron-3-Diarization-ONNX/resolve/353b6f8ad2cac3580e982d7fbdf0a010786b0406/onnx/model_q4.onnx",
                size: 359_731,
                sha256: "3e5e93dfd8289770343c402079d36034faa4a2eac260f66115f85ba9a2de41b2",
                name: "model_q4.onnx",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/onnx-community/Nemotron-3-Diarization-ONNX/resolve/353b6f8ad2cac3580e982d7fbdf0a010786b0406/onnx/model_q4.onnx_data",
                size: 82_768_000,
                sha256: "4513ed877d7cb83944bcb27c747221a7180e03f790d1c703e50af01792b7b8f4",
                name: "model_q4.onnx_data",
                unpack: &[],
            },
        ],
    },
    Component {
        id: "timbre",
        english: "Voice likeness",
        vietnamese: "Giọng giống người nói gốc",
        use_english: "Lets the Vietnamese AI voices sound like the original speaker when dubbing.",
        use_vietnamese: "Để giọng AI tiếng Việt nghe giống người nói gốc khi lồng tiếng.",
        languages: &[Vietnamese],
        page: "https://github.com/pnnbao97/VieNeu-TTS",
        licence: "Apache-2.0",
        shared: false,
        needs: &[RUNTIME],
        files: &[
            Download {
                url: "https://huggingface.co/pnnbao-ump/VieNeu-TTS-v3-Turbo/resolve/b5daee790bf7f94da74232259b4d8388dd2b80a7/speaker_encoder.onnx",
                size: 28_303_423,
                sha256: "a6ac6a63997761ae2997373e2ee1c47040854b4b759ea41ec48e4e42df0f4d73",
                name: "speaker_encoder.onnx",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/OpenMOSS-Team/MOSS-Audio-Tokenizer-Nano-ONNX/resolve/ceff0d0749bfb3fa2d61149794ec6feef0d1e1ae/moss_audio_tokenizer_encode.onnx",
                size: 815_775,
                sha256: "eadea4a645abdcf98714c7aead122ee2ce7da6e080f9f80b977cd1ca8e19473a",
                name: "moss_audio_tokenizer_encode.onnx",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/OpenMOSS-Team/MOSS-Audio-Tokenizer-Nano-ONNX/resolve/ceff0d0749bfb3fa2d61149794ec6feef0d1e1ae/moss_audio_tokenizer_encode.data",
                size: 44_507_136,
                sha256: "aa751265b2bab2887eac224484546b194875aa7494b607115439b3dc6b228a2c",
                name: "moss_audio_tokenizer_encode.data",
                unpack: &[],
            },
        ],
    },
    #[cfg(windows)]
    Component {
        id: "reading",
        english: "Vietnamese text recognition",
        vietnamese: "Đọc chữ tiếng Việt (OCR)",
        use_english: "Reads Vietnamese text in pictures, scans and screenshots.",
        use_vietnamese: "Lấy chữ tiếng Việt có dấu từ ảnh, bản scan và ảnh chụp màn hình.",
        languages: &[Vietnamese],
        page: "https://github.com/tesseract-ocr/tesseract",
        licence: "Apache-2.0",
        shared: false,
        needs: &[],
        files: &[
            TESSERACT,
            Download {
                url: "https://raw.githubusercontent.com/tesseract-ocr/tessdata_best/e12c65a915945e4c28e237a9b52bc4a8f39a0cec/vie.traineddata",
                size: 12_435_550,
                sha256: "b6b49293d95d0b6dbd8780174627e82c75be957b6f4ed9862155540d6b00bb45",
                name: "vie.traineddata",
                unpack: &[],
            },
        ],
    },
    #[cfg(windows)]
    reading! { "reading-id", english: "Indonesian text recognition", vietnamese: "Đọc chữ tiếng Indonesia (OCR)", languages: &[Indonesian], "ind.traineddata", 8_253_606, "1f6596041ffb4cd5094e5f98764db43cfde04edb8f02b988f90ebc1353ac73b8"; "por.traineddata", 8_159_939, "711de9dbb8052067bd42f16b9119967f30bada80d57e2ef24f65d09f531adb04" },
    #[cfg(windows)]
    reading! { "reading-pt", english: "Portuguese text recognition", vietnamese: "Đọc chữ tiếng Bồ Đào Nha (OCR)", languages: &[Portuguese], "por.traineddata", 8_159_939, "711de9dbb8052067bd42f16b9119967f30bada80d57e2ef24f65d09f531adb04" },
    #[cfg(windows)]
    reading! { "reading-ja", english: "Japanese text recognition", vietnamese: "Đọc chữ tiếng Nhật (OCR)", languages: &[Japanese], "jpn.traineddata", 14_330_109, "36bdf9ac823f5911e624c30d0553e890b8abc7c31a65b3ef14da943658c40b79" },
    #[cfg(windows)]
    reading! { "reading-ko", english: "Korean text recognition", vietnamese: "Đọc chữ tiếng Hàn (OCR)", languages: &[Korean], "kor.traineddata", 12_528_128, "f888d4038348a0c3d25151e7f452bda0d74ca275b18cab146798bcbb94084fff"; "por.traineddata", 8_159_939, "711de9dbb8052067bd42f16b9119967f30bada80d57e2ef24f65d09f531adb04" },
    #[cfg(windows)]
    reading! { "reading-zh-hans", english: "Simplified Chinese text recognition", vietnamese: "Đọc chữ tiếng Trung giản thể (OCR)", languages: &[SimplifiedChinese], "chi_sim.traineddata", 13_077_423, "4fef2d1306c8e87616d4d3e4c6c67faf5d44be3342290cf8f2f0f6e3aa7e735b" },
    #[cfg(windows)]
    reading! { "reading-zh-hant", english: "Traditional Chinese text recognition", vietnamese: "Đọc chữ tiếng Trung phồn thể (OCR)", languages: &[TraditionalChinese], "chi_tra.traineddata", 12_985_735, "1aa60488574cafa69486d919284f079ca9b68fcc7f6ad8dc1ff1b318dfd97028" },
    #[cfg(windows)]
    Component {
        id: "typing-japanese",
        english: "Japanese typing",
        vietnamese: "Gõ tiếng Nhật",
        use_english: "Words for the typing tool: type the sound, pick the characters.",
        use_vietnamese: "Từ điển cho bộ gõ: gõ cách đọc rồi chọn chữ.",
        languages: &[Japanese],
        page: "https://github.com/google/mozc",
        licence: "BSD-3-Clause, IPAdic",
        shared: false,
        needs: &[],
        files: &[
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary00.txt", 7_116_989, "5b81c3daccdb4cd61606d61f136ed1f553df64ffde3f3ebcb586e389fb298f83"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary01.txt", 6_379_446, "1cc98c17fb138adacfa380074519923b3509fa6b153eb2bb71ca0889e090c80a"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary02.txt", 6_494_587, "5541d559213a80dfd63c81b1e6976f20d5321342103cdb1e3b8aeb727fb4f99f"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary03.txt", 7_372_198, "2f40116c3fc09edea0989f2856f556a34d25f1cc239b56e7243e175c30290a8f"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary04.txt", 5_353_550, "1b08889c527afc3dad403f89452d1fc60187fed8131eb1101ffadb0ecb82bc9a"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary05.txt", 5_285_824, "614b4b8246173e68d80bfaae897dfb4990eac3ee9c8bb2eedc3c1f2a3d681d00"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary06.txt", 5_342_760, "f22dd6184e46e49ec302b42746626af3d4e0ecd269b3b96316e57343af777c34"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary07.txt", 5_296_651, "d05ecfb3d4e4ae721637dba56ff63057255ebb8e350b0e2996796df9323a5755"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary08.txt", 4_859_395, "b5446c22b68efed2f8b070abd8b127d352a74c21398e59ab40dbf5b4f8ae8906"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "dictionary09.txt", 6_656_826, "1258bf824c44186917a6501884f336b7c04aad1983e7d7e60573800ef39aa886"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "id.def", 151_747, "07a05a268c3783b7e02b36e4aa591555a2dd19a1f3c93891576740761c154f2d"),
            typing!("https://raw.githubusercontent.com/google/mozc/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/", "connection_single_column.txt", 36_432_016, "07aa59453223ecbff74739b5219da7bfdc6a3691a6f8a13a56fc2d4d509432c5"),
        ],
    },
    #[cfg(windows)]
    Component {
        id: "typing-pinyin",
        english: "Simplified Chinese typing",
        vietnamese: "Gõ tiếng Trung giản thể",
        use_english: "Words for the typing tool: type the sound, pick the characters.",
        use_vietnamese: "Từ điển cho bộ gõ: gõ cách đọc rồi chọn chữ.",
        languages: &[SimplifiedChinese],
        page: "https://github.com/iDvel/rime-ice",
        licence: "GPL-3.0",
        shared: false,
        needs: &[],
        files: &[
            typing!("https://raw.githubusercontent.com/iDvel/rime-ice/1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9/cn_dicts/", "8105.dict.yaml", 115_728, "1f9a42b91dea6982baee2551981780271aeffd78876662b9c9f324e56b37b120"),
            typing!("https://raw.githubusercontent.com/iDvel/rime-ice/1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9/cn_dicts/", "base.dict.yaml", 16_614_269, "1de30492140ebe050d221f29af612f8ec3c1e8045487c8777c89c131c8e715cb"),
        ],
    },
    #[cfg(windows)]
    Component {
        id: "typing-zhuyin",
        english: "Traditional Chinese typing",
        vietnamese: "Gõ tiếng Trung phồn thể",
        use_english: "Words for the typing tool: type the sound, pick the characters.",
        use_vietnamese: "Từ điển cho bộ gõ: gõ cách đọc rồi chọn chữ.",
        languages: &[TraditionalChinese],
        page: "https://codeberg.org/chewing/libchewing-data",
        licence: "LGPL-2.1-or-later",
        shared: false,
        needs: &[],
        files: &[
            typing!("https://codeberg.org/chewing/libchewing-data/raw/commit/280c6f1964d7548d7e0d24f1535f091ced636fcd/dict/chewing/", "tsi.csv", 5_244_487, "c889a1ac3ae1901b3f8f62748bc41b958f010bf995f7f88dbaf9e3494f341428"),
            typing!("https://codeberg.org/chewing/libchewing-data/raw/commit/280c6f1964d7548d7e0d24f1535f091ced636fcd/dict/chewing/", "word.csv", 399_905, "da55b8e599c1389bc486453554f3410cf9c621d0ffff0ce38855698d26b3892a"),
        ],
    },
    Component {
        id: "supertonic",
        english: "AI voices: Indonesian, Portuguese, Korean, Japanese, English",
        vietnamese: "Giọng đọc AI: Indonesia, Bồ Đào Nha, Hàn, Nhật, Anh",
        use_english: "Reads books aloud and dubs videos with 10 voices (Supertonic 3).",
        use_vietnamese: "Đọc sách thành audiobook và lồng tiếng video, có 10 giọng (Supertonic 3).",
        languages: &[Indonesian, Portuguese, Korean, Japanese],
        page: "https://huggingface.co/supertone-oss-archive/supertonic-3",
        licence: "OpenRAIL-M",
        shared: false,
        needs: &[RUNTIME],
        files: &[
            supertonic!("onnx", "duration_predictor.onnx", 3_700_147, "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db"),
            supertonic!("onnx", "text_encoder.onnx", 36_416_150, "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff"),
            supertonic!("onnx", "vector_estimator.onnx", 256_534_781, "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c"),
            supertonic!("onnx", "vocoder.onnx", 101_424_195, "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba"),
            supertonic!("onnx", "unicode_indexer.json", 277_676, "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f"),
            supertonic!("voice_styles", "F1.json", 292_046, "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2"),
            supertonic!("voice_styles", "F2.json", 292_423, "7c722c6a72707b1a77f035d67f0d1351ba187738e06f7683e8c72b1df3477fc6"),
            supertonic!("voice_styles", "F3.json", 290_794, "12f6ef2573baa2defa1128069cb59f203e3ab67c92af77b42df8a0e3a2f7c6ab"),
            supertonic!("voice_styles", "F4.json", 291_808, "c2fa764c1225a76dfc3e2c73e8aa4f70d9ee48793860eb34c295fff01c2e032b"),
            supertonic!("voice_styles", "F5.json", 291_479, "45966e73316415626cf41a7d1c6f3b4c70dbc1ba2bee5c1978ef0ce33244fc8d"),
            supertonic!("voice_styles", "M1.json", 291_748, "e35604687f5d23694b8e91593a93eec0e4eca6c0b02bb8ed69139ab2ea6b0a5b"),
            supertonic!("voice_styles", "M2.json", 292_055, "b76cbf62bac707c710cf0ae5aba5e31eea1a6339a9734bfae33ab98499534a50"),
            supertonic!("voice_styles", "M3.json", 290_198, "ea1ac35ccb91b0d7ecad533a2fbd0eec10c91513d8951e3b25fbba99954e159b"),
            supertonic!("voice_styles", "M4.json", 291_522, "ca8eefad4fcd989c9379032ff3e50738adc547eeb5e221b82593a6d7b3bac303"),
            supertonic!("voice_styles", "M5.json", 291_469, "dd22b92740314321f8ae11c5e87f8dd60d060f15dd3a632b5adf77f471f77af2"),
        ],
    },
    Component {
        id: "vieneu",
        english: "Vietnamese AI voices",
        vietnamese: "Giọng đọc AI tiếng Việt",
        use_english: "Reads Vietnamese books aloud with 25 voices (VieNeu-TTS).",
        use_vietnamese: "Đọc sách tiếng Việt thành audiobook, có 25 giọng ba miền (VieNeu-TTS).",
        languages: &[Vietnamese],
        page: "https://github.com/pnnbao97/VieNeu-TTS",
        licence: "Apache-2.0",
        shared: false,
        needs: &[RUNTIME],
        files: &[
            Download {
                url: "https://huggingface.co/pnnbao-ump/VieNeu-TTS-v3-Turbo/resolve/b5daee790bf7f94da74232259b4d8388dd2b80a7/onnx_int8/tokenizer.json",
                size: 22_320,
                sha256: "6cc6bcbe380b8c37bd9f2514e37c5dfa3e00e122c6e3125dae5c4afe48e39158",
                name: "tokenizer.json",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/pnnbao-ump/VieNeu-TTS-v3-Turbo/resolve/b5daee790bf7f94da74232259b4d8388dd2b80a7/onnx_int8/vieneu_acoustic_cached.onnx",
                size: 7_207_223,
                sha256: "f631e3387c788c3d8b9a5ac5df94952af5bc4c4d1049ff8a751e76a246fff2d4",
                name: "vieneu_acoustic_cached.onnx",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/pnnbao-ump/VieNeu-TTS-v3-Turbo/resolve/b5daee790bf7f94da74232259b4d8388dd2b80a7/onnx_int8/vieneu_backbone_shared.data",
                size: 103_891_968,
                sha256: "bb683925f7c8d826fadca4f8a0252ae4d5fc5b7837c14f6857e18f4c6666588d",
                name: "vieneu_backbone_shared.data",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/pnnbao-ump/VieNeu-TTS-v3-Turbo/resolve/b5daee790bf7f94da74232259b4d8388dd2b80a7/onnx_int8/vieneu_decode_step.onnx",
                size: 1_062_040,
                sha256: "2c5b30bd8ccb751c58d651f44c074df10c4113efd08719adaa8e3dec6a6ce2ca",
                name: "vieneu_decode_step.onnx",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/pnnbao-ump/VieNeu-TTS-v3-Turbo/resolve/b5daee790bf7f94da74232259b4d8388dd2b80a7/onnx_int8/vieneu_prefill.onnx",
                size: 1_090_823,
                sha256: "c6a80dabf67c820de798f8deb7d4e0f37d81b5d76e33fbe20ab5a67f2d371f4e",
                name: "vieneu_prefill.onnx",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/pnnbao-ump/VieNeu-TTS-v3-Turbo/resolve/b5daee790bf7f94da74232259b4d8388dd2b80a7/onnx_int8/vieneu_v3_heads.npz",
                size: 52_219_622,
                sha256: "fb22484baa424bbb775133a6e5f0d00d6299b2b256fbe3312a864b85b9aed01e",
                name: "vieneu_v3_heads.npz",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/OpenMOSS-Team/MOSS-Audio-Tokenizer-Nano-ONNX/resolve/ceff0d0749bfb3fa2d61149794ec6feef0d1e1ae/moss_audio_tokenizer_decode_shared.data",
                size: 44_198_912,
                sha256: "e69d52e0f4e84ca27850557ee54face46632d3a5a16c89bd246c7c408466dcad",
                name: "moss_audio_tokenizer_decode_shared.data",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/OpenMOSS-Team/MOSS-Audio-Tokenizer-Nano-ONNX/resolve/ceff0d0749bfb3fa2d61149794ec6feef0d1e1ae/moss_audio_tokenizer_decode_step.onnx",
                size: 351_400,
                sha256: "9527c86a29e1837edec1f74db57d5eeaadb3a715af3382703566460afed25855",
                name: "moss_audio_tokenizer_decode_step.onnx",
                unpack: &[],
            },
            Download {
                url: "https://raw.githubusercontent.com/pnnbao97/VieNeu-TTS/63aead5deb7b21c1301c6e4dcd6be1edf19a1bbb/src/vieneu/assets/voices_v3_turbo.json",
                size: 180_331,
                sha256: "16c4fb501f6ce07a3a39f6a85cc745c76879c163f1470b7ef579ffac2cef8832",
                name: "voices.json",
                unpack: &[],
            },
            #[cfg(not(any(windows, target_os = "macos")))]
            Download {
                url: "https://files.pythonhosted.org/packages/14/16/9704104d50759c9ce8d572c3c97ed3374701a210312e17f7c9b917f934b4/sea_g2p-0.13.1-cp310-abi3-manylinux2014_x86_64.manylinux_2_17_x86_64.whl",
                size: 27_931_991,
                sha256: "7ea451bfd9de25a6c440edbf11c8f8dfafad782b3ecd1782cccdc44662fb2ed9",
                name: "",
                unpack: &[("sea_g2p/", "sea_g2p.bin")],
            },
            #[cfg(target_os = "macos")]
            Download {
                url: "https://files.pythonhosted.org/packages/22/34/cd41ba4898d1fc90d0277d1c77b0dc98ea8a28695818f69214d337cd6f70/sea_g2p-0.13.1-cp310-abi3-macosx_11_0_arm64.whl",
                size: 27_792_169,
                sha256: "e4c71c711eb7e154217e09ee5e2e4ba76788cc16c82af064cce82ef44380276e",
                name: "",
                unpack: &[("sea_g2p/", "sea_g2p.bin")],
            },
            #[cfg(windows)]
            Download {
                url: "https://files.pythonhosted.org/packages/59/4c/42f7a66cb419874c4bd0db0585fab3d1300e93cf8d1e44f97354ea82104e/sea_g2p-0.13.1-cp310-abi3-win_amd64.whl",
                size: 27_597_198,
                sha256: "323edcaf68ab60e15bebddd7b96fa2e36139f1d3c2a230e45f2009e9a0e40fa6",
                name: "",
                unpack: &[("sea_g2p/", "sea_g2p.bin")],
            },
        ],
    },
    Component {
        id: "kokoro",
        english: "Multilingual AI voices",
        vietnamese: "Giọng đọc AI đa ngôn ngữ",
        use_english: "Reads books aloud in English, Spanish, French, Hindi, Italian, Portuguese and Chinese (Kokoro).",
        use_vietnamese: "Đọc sách tiếng Anh, Tây Ban Nha, Pháp, Hindi, Ý, Bồ Đào Nha và Trung thành audiobook (Kokoro).",
        languages: &[English, Vietnamese, SimplifiedChinese, TraditionalChinese, Portuguese],
        page: "https://huggingface.co/hexgrad/Kokoro-82M",
        licence: "Apache-2.0, GPL-3.0 (eSpeak NG), MIT (pinyin-data)",
        shared: false,
        needs: &[RUNTIME],
        files: &[
            Download {
                url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/onnx/model_quantized.onnx",
                size: 92_361_116,
                sha256: "fbae9257e1e05ffc727e951ef9b9c98418e6d79f1c9b6b13bd59f5c9028a1478",
                name: "model.onnx",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/tokenizer.json",
                size: 3_497,
                sha256: "77a02c8e164413299b4b4c403b14f8e0e1c1b727db4d46a09d6327b861060a34",
                name: "tokenizer.json",
                unpack: &[],
            },
            Download {
                url: "https://raw.githubusercontent.com/mozillazg/pinyin-data/5294a278fbb187bd8fe966b7e83151e0416f22b3/pinyin.txt",
                size: 985_564,
                sha256: "5242bb4fb1efe352a9eeda8276c00cb6a503560f2c4a579382e9e2691e9846dc",
                name: "pinyin.txt",
                unpack: &[],
            },
            Download {
                url: "https://raw.githubusercontent.com/mozillazg/phrase-pinyin-data/99b9fa87503f6598c94dd7c083c170b71675410b/pinyin.txt",
                size: 1_257_452,
                sha256: "8dc18f4d07772759d8a96ca3a0882d5aa8b5db012fe654c71ed5e48a6a457aa8",
                name: "phrases.txt",
                unpack: &[],
            },
            #[cfg(not(any(windows, target_os = "macos")))]
            Download {
                url: "https://files.pythonhosted.org/packages/de/1e/25ec5ab07528c0fbb215a61800a38eca05c8a99445515a02d7fa5debcb32/espeakng_loader-0.2.4-py3-none-manylinux_2_17_x86_64.manylinux2014_x86_64.whl",
                size: 10_078_484,
                sha256: "08721baf27d13d461f6be6eed9a65277e70d68234ff484fd8b9897b222cdcb6d",
                name: "",
                unpack: ESPEAK_FILES,
            },
            #[cfg(target_os = "macos")]
            Download {
                url: "https://files.pythonhosted.org/packages/a8/26/258c0cd43b9bc1043301c5f61767d6a6c3b679df82790c9cb43a3277b865/espeakng_loader-0.2.4-py3-none-macosx_11_0_arm64.whl",
                size: 9_892_565,
                sha256: "d27cdca31112226e7299d8562e889d3e38a1e48055c9ee381b45d669072ee59f",
                name: "",
                unpack: ESPEAK_FILES,
            },
            #[cfg(windows)]
            Download {
                url: "https://files.pythonhosted.org/packages/9d/ed/a3d872fbad4f3a3f3db0e8c31768ab14e77cd77306de16b8b20b1e1df7ea/espeakng_loader-0.2.4-py3-none-win_amd64.whl",
                size: 9_437_292,
                sha256: "41f1e08ac9deda2efd1ea9de0b81dab9f5ae3c4b24284f76533d0a7b1dd7abd7",
                name: "",
                unpack: ESPEAK_FILES,
            },
            voice!("af_heart.bin", "d583ccff3cdca2f7fae535cb998ac07e9fcb90f09737b9a41fa2734ec44a8f0b"),
            voice!("af_bella.bin", "f69d836209b78eb8c66e75e3cda491e26ea838a3674257e9d4e5703cbaf55c8b"),
            voice!("af_nicole.bin", "cd2191ab31b914ed7b318416b0e4440fdf392ddad9106a060819aa600a64f59a"),
            voice!("af_sarah.bin", "4409fbc125afabacc615d94db5398d847006a737b0247d6892b7a9a0007a2f0a"),
            voice!("af_kore.bin", "9be5221b6a941c04b561959b8ff0b06e809444dcc4ab7e75a7b23606f691819e"),
            voice!("af_aoede.bin", "4a004c33430762e2461eedb2013fad808ef4ab3121f5300f554476caf58d8361"),
            voice!("am_michael.bin", "1d1f21dd8da39c30705cd4c75d039d265e9bc4a2a93ed09bc9e1b1225eb95ba1"),
            voice!("am_fenrir.bin", "c27989f741f7ee34d273a39d8a595cc0837d35f5ced9a29b7cc162614616df43"),
            voice!("am_puck.bin", "fcf73c989033e9233e0b98713eca600c8c74dcc1614b37009d5450ff4a2274a0"),
            voice!("bf_emma.bin", "669fe0647f9dd04fcab92f1439a40eeb4c8b4ab1f82e4996fe3d918ce4a63b73"),
            voice!("bf_isabella.bin", "3754352c4aaa46d17f27654ab7518d65b62ad6163a0f55a5f4330c2da2c4e94f"),
            voice!("bm_george.bin", "c4b235a4c1f2cd3b939fed08b899ce9385638b763f7b73a59616c4fc9bd6c9bc"),
            voice!("bm_fable.bin", "f889083196807b4adb15e9204252165f503b8d33d3982e681c52443c49d798f1"),
            voice!("ef_dora.bin", "f66ec66bd295acb18372e37008533a9a3228483ccd294e7538d5d9294ac9a532"),
            voice!("em_alex.bin", "27809e9eafdcbcfff90a3016c697568676531de2a2c39cee29c96c7bd6b83e95"),
            voice!("ff_siwis.bin", "a35f5675ad08948e326ae75fd0ea16ba5d0042e4f76b5f3d1df77d0a48c54861"),
            voice!("hf_alpha.bin", "040be6a4425411cc01fda5fd06693c76bfa78572632852bc8cda9c99232ffb56"),
            voice!("hf_beta.bin", "cd83ae0bb9b2e4e4fb92b4973bd8d1822ca0036d3c498bf4fc89aa8e33917cc7"),
            voice!("hm_omega.bin", "b02d9222d9ed00ce26b302173a862c2c93f96cc40b5c422b8d14910b9ff34137"),
            voice!("hm_psi.bin", "644daf88ba8aeb7bd08950bbdcd4453bb280864e49dc4df93fabc6be32e03f37"),
            voice!("if_sara.bin", "409b69248798fcdc2542330c76953d230710f19b057e59cb82fdc3c4cf71265c"),
            voice!("im_nicola.bin", "bc578e510d52a96d6940d46f12e96d7b3df00905dbea075113226d100e6e1ab0"),
            voice!("pf_dora.bin", "3da7b5b2d91847ebf5646f57631af6ececae3c29a89cd300f06edf9aa6cfe9ee"),
            voice!("pm_alex.bin", "0175c753f59c54e7fd5a995bedef0c5ff2fb67e0043dd3dcb2ae74ec2acbeb2a"),
            voice!("zf_xiaobei.bin", "5dde6e1c9c4f12c8b327bc29c0cee361a23b52b952c04636858ba637ec66e640"),
            voice!("zf_xiaoni.bin", "08892b62a39af0a615cd0581238db7e19e44c578e8fa0bfd0e586e93327d9cba"),
            voice!("zf_xiaoxiao.bin", "03adb5d5e3ddd88b047954e974e651cb0a4b524c985057e5d872e962c7be1169"),
            voice!("zf_xiaoyi.bin", "bc1555c5c486099196ac254bae5e0bb543c121952a3092f50b7d8724f1bc36b3"),
            voice!("zm_yunjian.bin", "de48a00bdbf3649f07162269a2b6e0513604389bfac8a2e6c75cb34b323ad6fa"),
            voice!("zm_yunxi.bin", "7243892fb4e560d47014090ddf010f8b8b790f3c6b029ff82b2ac06aa4e27c8b"),
            voice!("zm_yunxia.bin", "6b2b8fc15b3df19a368daebe5c581c7fabf433ee5b8a17ffd6b3d723cff8936d"),
            voice!("zm_yunyang.bin", "261e2c89470534dbbcb8fd98b8fdc495ec94063d9bb6c8277f7be43cccba3f42"),
        ],
    },
    Component {
        id: HEARING,
        english: "tinyasr",
        vietnamese: "tinyasr",
        use_english: "Finds the voice and the language for the small speech models.",
        use_vietnamese: "Tìm tiếng nói và nhận ra ngôn ngữ cho các mô hình chép lời nhẹ.",
        languages: EVERYONE,
        page: "https://github.com/dkaraush/tinyasr",
        licence: "Apache-2.0, MIT (Silero VAD)",
        shared: true,
        needs: &[],
        files: &[
            tinyasr!("silero_vad.onnx", 1_936_861, "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13", "voice.onnx"),
            tinyasr!("tinylid.bin", 3_877_996, "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876", "language.bin"),
            tinyasr!("tinypar.tpar", 714_826, "cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50", "paragraphs.tpar"),
        ],
    },
    #[cfg(windows)]
    Component {
        id: "photorec",
        english: "PhotoRec",
        vietnamese: "PhotoRec",
        use_english: "Deep scan for deleted files: recognizes them by their content.",
        use_vietnamese: "Quét sâu tìm file đã xoá: nhận ra file theo nội dung.",
        languages: EVERYONE,
        page: "https://www.cgsecurity.org/wiki/PhotoRec",
        licence: "GPL-2.0-or-later",
        shared: false,
        needs: &[],
        files: &[Download {
            url: "https://www.cgsecurity.org/testdisk-7.2.win64.zip",
            size: 27_354_549,
            sha256: "e97e203ce77b6b1a3a37d01beccf069dc6c4632b579ffbb82ae739cdda229f38",
            name: "",
            unpack: &[
                ("testdisk-7.2/", "photorec_win.exe"),
                ("testdisk-7.2/", "COPYING.txt"),
                ("testdisk-7.2/", "AUTHORS.txt"),
                ("testdisk-7.2/", "cygewf-2.dll"),
                ("testdisk-7.2/", "cyggcc_s-seh-1.dll"),
                ("testdisk-7.2/", "cygiconv-2.dll"),
                ("testdisk-7.2/", "cygjpeg-8.dll"),
                ("testdisk-7.2/", "cygncursesw-10.dll"),
                ("testdisk-7.2/", "cygwin1.dll"),
                ("testdisk-7.2/", "cygz.dll"),
                ("testdisk-7.2/", "/63/cygwin"),
            ],
        }],
    },
    #[cfg(windows)]
    Component {
        id: "openvpn",
        english: "OpenVPN",
        vietnamese: "OpenVPN",
        use_english: "Connects to OpenVPN servers, such as those of an office or of Surfshark.",
        use_vietnamese: "Nối tới máy chủ OpenVPN, như của công ty hay của Surfshark.",
        languages: EVERYONE,
        page: "https://openvpn.net/community/",
        licence: "GPL-2.0",
        shared: false,
        needs: &[],
        files: &[
            Download { url: "https://swupdate.openvpn.org/community/releases/OpenVPN-2.7.10-I001-amd64.msi", size: 5_906_432, sha256: "77b20c83628280422ca04d8979ff61e5871592283231b258eec63afd1e8f3bc3", name: "openvpn.msi", unpack: &[] },
            Download { url: "https://github.com/OpenVPN/ovpn-dco-win/releases/download/2.8.15/ovpn-dco-win-2.8.15-amd64.zip", size: 168_927, sha256: "a12f690000b6d9232fa929f2e8a9a3a1f07aa99f29b821aac9d36e08528d5701", name: "dco.zip", unpack: &[] },
            Download { url: "https://github.com/OpenVPN/tap-windows6/releases/download/9.27.0/dist.win10.zip", size: 189_720, sha256: "36e2609b7ceefedcb978ce5c48caf9e0e5af83423717c4e2e3c1d7ebca8f62a5", name: "tap.zip", unpack: &[] },
        ],
    },
    #[cfg(windows)]
    Component {
        id: "wireguard",
        english: "WireGuard",
        vietnamese: "WireGuard",
        use_english: "Connects to WireGuard servers: the fastest way to use Surfshark.",
        use_vietnamese: "Nối tới máy chủ WireGuard: cách nhanh nhất để dùng Surfshark.",
        languages: EVERYONE,
        page: "https://www.wireguard.com/",
        licence: "MIT",
        shared: false,
        needs: &[],
        files: &[Download { url: "https://download.wireguard.com/windows-client/wireguard-amd64-1.1.1.msi", size: 3_293_184, sha256: "7bfed60ad61b785c914b38b61555a975488e1d3ec472dbfb2fcdf498fca75242", name: "wireguard.msi", unpack: &[] }],
    },
    Component {
        id: LLAMA,
        english: "llama.cpp",
        vietnamese: "llama.cpp",
        use_english: "Runs the translation models on the graphics card or the processor.",
        use_vietnamese: "Chạy mô hình dịch bằng card đồ hoạ hoặc bộ xử lý.",
        languages: EVERYONE,
        page: "https://github.com/ggml-org/llama.cpp",
        licence: "MIT",
        shared: true,
        needs: &[],
        #[cfg(not(any(windows, target_os = "macos")))]
        files: &[Download {
            url: "https://github.com/ggml-org/llama.cpp/releases/download/b13816/llama-b13816-bin-ubuntu-vulkan-x64.tar.gz",
            size: 33_068_487,
            sha256: "3d1a20ec12b860b8db685042a1d64dae826c8495a35bf0b4f9cd0f820c2c8f80",
            name: "",
            unpack: &[("", "llama-server"), ("", "LICENSE"), ("llama-b13816/lib", ".so")],
        }],
        #[cfg(target_os = "macos")]
        files: &[Download {
            url: "https://github.com/ggml-org/llama.cpp/releases/download/b13816/llama-b13816-bin-macos-arm64.tar.gz",
            size: 17_971_729,
            sha256: "74b8d79a1d99bb9bb8bfa15ac78321560cfbefb8950cc486b410907f0c4382ed",
            name: "",
            unpack: &[("", "llama-server"), ("", "LICENSE"), ("llama-b13816/lib", ".dylib")],
        }],
        #[cfg(windows)]
        files: &[Download {
            url: "https://github.com/ggml-org/llama.cpp/releases/download/b13816/llama-b13816-bin-win-vulkan-x64.zip",
            size: 31_228_562,
            sha256: "67f728bc4dd33dbf12750da5f0c46bc35da8f2274230e580a650d723154722da",
            name: "",
            unpack: &[
                ("", "llama-server.exe"),
                ("", "llama-server-impl.dll"),
                ("", "llama-common.dll"),
                ("", "llama.dll"),
                ("", "mtmd.dll"),
                ("", "ggml.dll"),
                ("", "ggml-base.dll"),
                ("", "ggml-vulkan.dll"),
                ("ggml-cpu-", ".dll"),
                ("", "libomp.dll"),
                ("", "LICENSE-LLVM-OpenMP"),
            ],
        }],
    },
    Component {
        id: RUNTIME,
        english: "ONNX Runtime",
        vietnamese: "ONNX Runtime",
        use_english: "Runs the models above.",
        use_vietnamese: "Bộ chạy cho các mô hình ở trên.",
        languages: EVERYONE,
        page: "https://github.com/microsoft/onnxruntime",
        licence: "MIT",
        shared: true,
        needs: &[],
        #[cfg(not(any(windows, target_os = "macos")))]
        files: &[Download {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-linux-x64-1.32.0.tgz",
            size: 13_425_244,
            sha256: "bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503",
            name: "",
            unpack: &[("onnxruntime-linux-x64-1.32.0/lib/", "libonnxruntime.so.1.32.0"), ("onnxruntime-linux-x64-1.32.0/", "LICENSE")],
        }],
        #[cfg(target_os = "macos")]
        files: &[Download {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-osx-arm64-1.32.0.tgz",
            size: 38_721_388,
            sha256: "8ddca23f532b9d4fbb279ba9b08dab6c0ac94fdc9aec2eb44a1db7049216c043",
            name: "",
            unpack: &[("onnxruntime-osx-arm64-1.32.0/lib/", "libonnxruntime.1.32.0.dylib"), ("onnxruntime-osx-arm64-1.32.0/", "LICENSE")],
        }],
        #[cfg(windows)]
        files: &[Download {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-win-x64-1.32.0.zip",
            size: 96_945_131,
            sha256: "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127",
            name: "",
            unpack: &[("onnxruntime-win-x64-1.32.0/lib/", "onnxruntime.dll"), ("onnxruntime-win-x64-1.32.0/", "LICENSE")],
        }],
    },
];

/// Ghi trong thư mục khi đã tải đủ; nội dung là phiên bản.
const MARKER: &str = "installed.txt";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Missing,
    /// Bản cũ, phải tải lại mới dùng được.
    Outdated,
    Ready,
}

/// Những thành phần đáng hiện với ngôn ngữ giao diện đang dùng; phần của tiếng đó đứng trước.
/// Phần đã tải thì luôn hiện để còn xoá được.
pub fn offered() -> Vec<&'static Component> {
    let mut list: Vec<_> = COMPONENTS.iter().filter(|c| c.fits() || state(c) != State::Missing).collect();
    list.sort_by_key(|c| c.languages.is_empty() || !c.fits());
    list
}

pub fn find(id: &str) -> Option<&'static Component> {
    COMPONENTS.iter().find(|c| c.id == id)
}

/// Thành phần mà một công cụ không thể thiếu.
pub fn needed_by(tool: &str) -> Option<&'static Component> {
    find(match tool {
        "remove-background" => "background",
        "upscale" => "upscale",
        "erase-object" => "erase",
        "vocals" => "vocals",
        _ => return None,
    })
}

/// Những thành phần cần cho cách làm đã chọn.
pub fn needed_for(tool: &str, values: &crate::Values) -> Vec<&'static Component> {
    let ids = match tool {
        "ocr" => crate::reading::Script::find(values.text("language")).map(|s| s.component).into_iter().collect(),
        "subtitles" | "transcribe" => vec![crate::listen::component(values)],
        "burn-subtitles" if values.is("source", "speech") => vec![crate::listen::component(values)],
        "audiobook" => crate::audiobook::component(values).into_iter().collect(),
        "translate" | "dub" => crate::dub::components(tool, values),
        _ => return needed_by(tool).into_iter().collect(),
    };
    ids.into_iter().filter_map(find).collect()
}

/// Trong số đó, những thành phần chưa tải.
pub fn missing_for(tool: &str, values: &crate::Values) -> Vec<&'static Component> {
    needed_for(tool, values).into_iter().filter(|c| state(c) != State::Ready).collect()
}

/// Dung lượng phải tải để có đủ các thành phần này; bộ chạy dùng chung chỉ tính một lần.
pub fn total_missing_size(components: &[&'static Component]) -> u64 {
    let Ok(root) = folder() else { return 0 };
    let store = Store { root, all: COMPONENTS };
    let mut parts: Vec<&Component> = Vec::new();
    for part in components.iter().flat_map(|c| store.missing(c)) {
        if !parts.iter().any(|p| p.id == part.id) {
            parts.push(part);
        }
    }
    parts.iter().map(|c| c.download_size()).sum()
}

/// Thư mục chứa mọi thành phần.
pub fn folder() -> Result<PathBuf> {
    Ok(fc_model::settings::user_settings_path().context("the settings folder is unknown")?.with_file_name("Components"))
}

/// Thư mục của một thành phần đã tải.
pub fn require(id: &str) -> Result<PathBuf> {
    let component = find(id).context("unknown component")?;
    let store = Store { root: folder()?, all: COMPONENTS };
    if store.missing(component).is_empty() {
        return Ok(store.root.join(id));
    }
    bail!(tr("Download \"{}\" in Settings > Components first.", "Hãy tải \"{}\" trong Cài đặt > Thành phần trước.").replace("{}", component.name()))
}

pub fn state(component: &Component) -> State {
    folder().map_or(State::Missing, |root| Store { root, all: COMPONENTS }.state(component))
}

/// Số byte phải tải để dùng được thành phần này, kể cả bộ chạy đi kèm.
pub fn missing_size(component: &Component) -> u64 {
    folder().map_or(0, |root| Store { root, all: COMPONENTS }.missing(component).iter().map(|c| c.download_size()).sum())
}

/// Chỗ đang chiếm trên ổ đĩa.
pub fn disk_size(component: &Component) -> u64 {
    folder().map_or(0, |root| folder_size(&root.join(component.id)))
}

pub fn total_disk_size() -> u64 {
    folder().map_or(0, |root| folder_size(&root))
}

/// Phần tải dở còn giữ lại để tải tiếp.
pub fn leftover_size() -> u64 {
    folder().map_or(0, |root| folder_size(&root.join(".download")))
}

pub fn remove_leftovers() {
    if let Ok(root) = folder() {
        let store = Store { root, all: COMPONENTS };
        // Có khoá nghĩa là không cửa sổ nào đang tải.
        if let Ok(_lock) = store.lock() {
            let _ = fs::remove_dir_all(store.root.join(".download"));
        }
    }
}

pub fn install(component: &Component, control: &Control) -> Result<()> {
    Store { root: folder()?, all: COMPONENTS }.install(component, control)
}

pub fn remove(component: &Component) -> Result<()> {
    Store { root: folder()?, all: COMPONENTS }.remove(component)
}

impl Component {
    pub fn name(&self) -> &'static str {
        tr(self.english, self.vietnamese)
    }

    pub fn purpose(&self) -> &'static str {
        tr(self.use_english, self.use_vietnamese)
    }

    /// Có ích với người dùng giao diện đang chọn.
    pub fn fits(&self) -> bool {
        self.languages.is_empty() || self.languages.contains(&lang::current())
    }

    #[cfg(test)]
    pub fn file_names(&self) -> Vec<&'static str> {
        self.files.iter().map(|f| f.name).collect()
    }

    /// Tên và mã SHA-256 của từng file.
    pub fn checksums(&self) -> impl Iterator<Item = (&'static str, &'static str)> + use<> {
        self.files.iter().map(|f| (f.name, f.sha256))
    }

    pub fn download_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Đổi khi bất kỳ file nào đổi.
    fn version(&self) -> String {
        self.files.iter().map(|f| &f.sha256[..12]).collect::<Vec<_>>().join("-")
    }
}

fn folder_size(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|e| if e.file_type().is_ok_and(|t| t.is_dir()) { folder_size(&e.path()) } else { e.metadata().map_or(0, |m| m.len()) }).sum()
}

struct Store<'a> {
    root: PathBuf,
    all: &'a [Component],
}

impl<'a> Store<'a> {
    fn state(&self, component: &Component) -> State {
        match fs::read_to_string(self.root.join(component.id).join(MARKER)) {
            Ok(version) if version.trim() == component.version() => State::Ready,
            Ok(_) => State::Outdated,
            Err(_) => State::Missing,
        }
    }

    /// Những thứ còn phải tải: chính nó và bộ chạy nó cần.
    fn missing<'b>(&self, component: &'b Component) -> Vec<&'b Component>
    where
        'a: 'b,
    {
        let needed = self.all.iter().filter(|c| component.needs.contains(&c.id));
        needed.chain([component]).filter(|c| self.state(c) != State::Ready).collect()
    }

    /// Chỉ một cửa sổ được tải hoặc xoá trong một lúc. File tự mở khoá khi chương trình tắt.
    fn lock(&self) -> Result<File> {
        fs::create_dir_all(&self.root).with_context(|| format!("{} {}", tr("Cannot write to", "Không ghi được vào"), self.root.display()))?;
        let file = lock_file(&self.root.join(".lock"), true);
        let file = file.map_err(|_| anyhow!(tr("Another window is downloading or removing components.", "Một cửa sổ khác đang tải hoặc xoá thành phần.")))?;
        // Dọn những gì còn sót khi lần trước bị tắt ngang; phần tải dở thì giữ để tải tiếp.
        for entry in fs::read_dir(&self.root)?.flatten() {
            if entry.file_name().to_string_lossy().starts_with(".old-") {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        Ok(file)
    }

    fn install(&self, component: &Component, control: &Control) -> Result<()> {
        let _lock = self.lock()?;
        let missing = self.missing(component);
        let total: u64 = missing.iter().map(|c| c.download_size()).sum();
        let parts = self.root.join(".download");
        fs::create_dir_all(&parts)?;
        // File ZIP và nội dung của nó cùng có mặt một lúc.
        let wanted = (total + total / 2).saturating_sub(folder_size(&parts));
        if let Some(free) = free_space(&self.root).filter(|free| wanted > *free) {
            bail!("{} ({} / {})", tr("Not enough free space.", "Ổ đĩa không đủ chỗ."), readable_size(wanted), readable_size(free));
        }
        let done = AtomicU64::new(0);
        let result = missing.iter().try_for_each(|c| self.install_one(c, &parts, control, &done, total.max(1)));
        // Huỷ thì không để lại gì; rớt mạng thì giữ phần đã tải cho lần sau.
        if result.is_ok() || control.is_canceled() {
            let _ = fs::remove_dir_all(&parts);
        }
        if control.is_canceled() {
            self.remove_unused();
        }
        result
    }

    fn install_one(&self, component: &Component, parts: &Path, control: &Control, done: &AtomicU64, total: u64) -> Result<()> {
        let staging = parts.join(component.id);
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging)?;
        for file in component.files {
            let part = parts.join(format!("{}.part", &file.sha256[..16]));
            let result = download(file.url, &part, file.size, control, |count| {
                let count = done.fetch_add(count, Ordering::Relaxed) + count;
                control.set_progress(count as f64 / total as f64);
            });
            result?;
            if !is_intact(&part, file.sha256, control)? {
                fs::remove_file(&part)?;
                bail!("{}: {}", tr("The downloaded file is damaged; try again", "File tải về bị hỏng, hãy thử lại"), file.url);
            }
            if !file.unpack.is_empty() {
                unpack(&part, file.unpack, &staging)?;
                fs::remove_file(&part)?;
            } else if file.url.ends_with(".gz") {
                io::copy(&mut flate2::read::GzDecoder::new(File::open(&part)?), &mut File::create(staging.join(file.name))?)?;
                fs::remove_file(&part)?;
            } else {
                fs::rename(&part, staging.join(file.name))?;
            }
        }
        fs::write(staging.join(MARKER), component.version())?;
        let place = self.root.join(component.id);
        self.discard(&place)?;
        // Chương trình diệt virus có thể còn giữ file vừa ghi.
        let mut tries = 0;
        while let Err(error) = fs::rename(&staging, &place) {
            tries += 1;
            if tries > 50 {
                return Err(error).with_context(|| format!("{} {}", tr("Cannot write", "Không ghi được"), place.display()));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Ok(())
    }

    fn remove(&self, component: &Component) -> Result<()> {
        let _lock = self.lock()?;
        self.discard(&self.root.join(component.id))?;
        self.remove_unused();
        Ok(())
    }

    /// Bỏ bộ chạy không còn ai cần. Đang được dùng thì thôi, lần sau bỏ.
    fn remove_unused(&self) {
        for shared in self.all.iter().filter(|c| c.shared) {
            if !self.all.iter().any(|c| c.needs.contains(&shared.id) && self.state(c) != State::Missing) {
                let _ = self.discard(&self.root.join(shared.id));
            }
        }
    }

    /// Đổi tên trước rồi mới xoá: đang được dùng thì báo ngay và không mất gì, thay vì xoá được một nửa.
    fn discard(&self, folder: &Path) -> Result<()> {
        if !folder.exists() {
            return Ok(());
        }
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        let old = self.root.join(format!(".old-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&old);
        fs::rename(folder, &old).map_err(|_| anyhow!(tr("It is in use. Close the Ctrl-Alt-Kit windows that are using it, then try again.", "Thành phần đang được dùng. Hãy đóng cửa sổ Ctrl-Alt-Kit đang dùng nó rồi thử lại.")))?;
        fs::remove_dir_all(&old).with_context(|| format!("{} {}", tr("Cannot delete", "Không xoá được"), old.display()))
    }
}

pub(crate) fn is_intact(path: &Path, sha256: &str, control: &Control) -> Result<bool> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        control.check()?;
        let count = io::Read::read(&mut file, &mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>() == sha256)
}

/// Chỉ lấy những file cần, đặt phẳng trong thư mục trừ khi có yêu cầu giữ thư mục con.
fn unpack(archive: &Path, wanted: &[(&str, &str)], folder: &Path) -> Result<()> {
    let mut count = 0;
    let mut take = |name: &str, content: &mut dyn io::Read| -> Result<()> {
        let name = name.replace('\\', "/");
        let name = name.trim_start_matches("./");
        // Phần gỡ lỗi của macOS có một file trùng tên với thư viện.
        if name.contains(".dSYM/") {
            return Ok(());
        }
        if let Some((_, inner)) = wanted.iter().find(|(start, end)| end.starts_with('/') && name.strip_prefix(start).is_some_and(|n| n == &end[1..])) {
            let place = folder.join(&inner[1..]);
            fs::create_dir_all(place.parent().unwrap_or(folder))?;
            io::copy(content, &mut File::create(place)?)?;
            count += 1;
            return Ok(());
        }
        let base = name.rsplit('/').next().unwrap_or_default();
        if wanted.iter().any(|(start, end)| name.starts_with(start) && if start.is_empty() || !end.starts_with('.') { base == *end } else { base.ends_with(end) || *end == ".so" && base.contains(".so.") }) {
            io::copy(content, &mut File::create(folder.join(crate::output::clean_name(base)))?)?;
            count += 1;
        }
        Ok(())
    };
    let mut start = [0u8; 2];
    io::Read::read_exact(&mut File::open(archive)?, &mut start)?;
    if start == [0x1f, 0x8b] {
        let mut links = Vec::new();
        for entry in tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?)).entries()? {
            let mut entry = entry?;
            let name = entry.path()?.to_string_lossy().into_owned();
            let base = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned());
            if entry.header().entry_type().is_file() {
                take(&name, &mut entry)?;
                #[cfg(unix)]
                if entry.header().mode().is_ok_and(|m| m & 0o100 != 0) {
                    use std::os::unix::fs::PermissionsExt;
                    if let Some(place) = base(Path::new(&name)).map(|n| folder.join(n)).filter(|p| p.is_file()) {
                        fs::set_permissions(place, fs::Permissions::from_mode(0o755))?;
                    }
                }
            } else if let (true, Some(target)) = (entry.header().entry_type().is_symlink(), entry.link_name()?.and_then(|t| base(&t))) {
                links.extend(base(Path::new(&name)).map(|name| (name, target)));
            }
        }
        // Thư viện macOS gọi nhau bằng tên tắt, và tên tắt có khi lại trỏ tới một tên tắt khác.
        for _ in 0..links.len().min(4) {
            for (name, target) in &links {
                let (place, target) = (folder.join(crate::output::clean_name(name)), folder.join(crate::output::clean_name(target)));
                if target.is_file() && !place.exists() {
                    fs::hard_link(&target, &place).or_else(|_| fs::copy(&target, &place).map(drop))?;
                }
            }
        }
    } else {
        let mut archive = zip::ZipArchive::new(File::open(archive)?)?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            let name = entry.name()?.into_owned();
            if !entry.is_dir() {
                take(&name, &mut entry)?;
            }
        }
    }
    if count == 0 {
        bail!("nothing to unpack");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    fn leak(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    fn sha(bytes: &[u8]) -> &'static str {
        leak(Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Máy chủ thử: cứ gửi `chunk` byte là ngắt kết nối, để buộc phải tải tiếp.
    fn serve(files: Vec<(&'static str, Vec<u8>)>, chunk: usize) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                counter.fetch_add(1, Ordering::SeqCst);
                let (mut path, mut start) = (String::new(), None);
                for line in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()) {
                    if let Some(rest) = line.strip_prefix("GET ") {
                        path = rest.split(' ').next().unwrap().to_owned();
                    } else if let Some(range) = line.to_lowercase().strip_prefix("range: bytes=") {
                        start = range.trim_end_matches('-').parse::<usize>().ok();
                    }
                }
                let Some((_, body)) = files.iter().find(|(p, _)| *p == path) else {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                let rest = &body[start.unwrap_or(0)..];
                let status = if start.is_some() { "206 Partial Content" } else { "200 OK" };
                let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rest.len()).as_bytes());
                let _ = stream.write_all(&rest[..chunk.min(rest.len())]);
            }
        });
        (address, requests)
    }

    fn component(id: &'static str, shared: bool, needs: &'static [&'static str], files: Vec<Download>) -> Component {
        Component { id, english: id, vietnamese: id, use_english: "", use_vietnamese: "", languages: EVERYONE, page: "", licence: "", shared, needs, files: Box::leak(files.into_boxed_slice()) }
    }

    #[test]
    fn download_use_remove() {
        let model: Vec<u8> = (0..700_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 20) as u8).collect();
        let mut archive = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for name in ["pack/lib/run.dll", "pack/lib/other.dll", "pack/readme.txt", "pack/data/lang/en", "pack/data/lang/en-US"] {
            archive.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            archive.write_all(name.as_bytes()).unwrap();
        }
        let archive = archive.finish().unwrap().into_inner();
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(b"abc").unwrap();
        let packed = packed.finish().unwrap();
        let (address, requests) = serve(vec![("/model", model.clone()), ("/engine.zip", archive.clone()), ("/small.gz", packed.clone())], 300_000);
        let url = |path: &str| leak(format!("{address}{path}"));
        let engine = Download { url: url("/engine.zip"), size: archive.len() as u64, sha256: sha(&archive), name: "", unpack: &[("pack/lib/", "run.dll"), ("pack/", "/data/lang/en")] };
        let file = |url, sha256| Download { url, size: model.len() as u64, sha256, name: "model.bin", unpack: &[] };
        let all = [
            component("engine", true, &[], vec![engine]),
            component("a", false, &["engine"], vec![file(url("/model"), sha(&model))]),
            component("b", false, &["engine"], vec![file(url("/model"), sha(&model))]),
            component("damaged", false, &[], vec![file(url("/model"), sha(b"x"))]),
            component("gone", false, &[], vec![file(url("/nothing"), sha(b"y"))]),
            component("packed", false, &[], vec![Download { url: url("/small.gz"), size: packed.len() as u64, sha256: sha(&packed), name: "small.bin", unpack: &[] }]),
        ];
        let folder = tempfile::tempdir().unwrap();
        let store = Store { root: folder.path().join("Thành phần"), all: &all };
        let control = Control::default();

        assert_eq!(store.missing(&all[1]).len(), 2);
        store.install(&all[1], &control).unwrap();
        assert!(requests.load(Ordering::SeqCst) >= 4, "phải tải tiếp nhiều lần");
        assert_eq!(control.progress(), 1.0);
        assert_eq!(fs::read(store.root.join("a/model.bin")).unwrap(), model);
        assert_eq!(fs::read(store.root.join("engine/run.dll")).unwrap(), b"pack/lib/run.dll");
        assert_eq!(fs::read(store.root.join("engine/data/lang/en")).unwrap(), b"pack/data/lang/en");
        assert!(!store.root.join("engine/data/lang/en-US").exists());
        assert!(!store.root.join("engine/other.dll").exists() && !store.root.join(".download").exists());
        assert_eq!((store.state(&all[1]), store.state(&all[2])), (State::Ready, State::Missing));
        assert_eq!(store.missing(&all[2]).len(), 1);
        store.install(&all[2], &control).unwrap();

        // File đang mở thì không xoá được và không mất gì. macOS thì cho xoá, ai đang mở vẫn đọc tiếp được.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let open = fs::OpenOptions::new().read(true).share_mode(1).open(store.root.join("a/model.bin")).unwrap();
            assert!(store.remove(&all[1]).is_err());
            assert_eq!(store.state(&all[1]), State::Ready);
            drop(open);
        }
        store.remove(&all[1]).unwrap();
        assert_eq!((store.state(&all[1]), store.state(&all[0])), (State::Missing, State::Ready));
        store.remove(&all[2]).unwrap();
        assert_eq!(store.state(&all[0]), State::Missing);

        assert!(store.install(&all[3], &control).is_err());
        assert_eq!(store.state(&all[3]), State::Missing);
        store.install(&all[5], &control).unwrap();
        assert_eq!(fs::read(store.root.join("packed/small.bin")).unwrap(), b"abc");
        store.remove(&all[5]).unwrap();
        let error = format!("{:#}", store.install(&all[4], &control).unwrap_err());
        assert!(error.contains("404"), "{error}");
        let lock = store.lock().unwrap();
        assert!(store.install(&all[1], &control).is_err());
        drop(lock);
        control.cancel();
        assert!(store.install(&all[1], &control).is_err());
        let left: Vec<_> = fs::read_dir(&store.root).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [".lock"]);
    }

    #[test]
    fn tar_archives_are_unpacked_too() {
        let folder = tempfile::tempdir().unwrap();
        let packed = folder.path().join("a.tgz");
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(File::create(&packed).unwrap(), flate2::Compression::fast()));
        for name in ["./pack/lib/run.1.dylib", "./pack/lib/run.1.dylib.dSYM/Contents/run.1.dylib", "./pack/lib/other.txt", "./pack/LICENSE"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(name.len() as u64);
            builder.append_data(&mut header, name, name.as_bytes()).unwrap();
        }
        for (name, target) in [("pack/lib/run.dylib", "run.0.dylib"), ("pack/lib/run.0.dylib", "run.1.dylib"), ("pack/lib/gone.dylib", "other.txt")] {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            builder.append_link(&mut header, name, target).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
        let place = folder.path().join("ra");
        fs::create_dir(&place).unwrap();
        unpack(&packed, &[("pack/lib/", "run.1.dylib"), ("pack/", "LICENSE")], &place).unwrap();
        assert_eq!(fs::read_dir(&place).unwrap().count(), 4);
        for name in ["run.1.dylib", "run.0.dylib", "run.dylib"] {
            assert_eq!(fs::read_to_string(place.join(name)).unwrap(), "./pack/lib/run.1.dylib");
        }
    }

    #[test]
    fn the_list_is_consistent() {
        for component in COMPONENTS {
            assert!(component.needs.iter().all(|n| find(n).is_some_and(|c| c.shared)), "{}", component.id);
            assert!(!component.files.is_empty() && component.page.starts_with("https://"));
            for file in component.files {
                assert!(file.url.starts_with("https://") && file.sha256.len() == 64 && file.size > 0, "{}", component.id);
                assert_ne!(file.name.is_empty(), file.unpack.is_empty(), "{}", component.id);
            }
        }
    }
}
