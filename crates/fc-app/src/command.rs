//! Tìm việc cần làm từ câu người dùng gõ: "nén 8mb", "xoa nen", "sang mp3", "dịch tiếng Nhật".
//!
//! Không dùng AI: bỏ dấu, tách từ rồi chấm điểm theo tên, từ đồng nghĩa và thói quen dùng.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use fc_model::tools::{self, Selection, Tool};
use fc_model::Settings;
use fc_model::lang::{self, Language, tr};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// Việc sẽ làm khi chọn một dòng.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Tool(&'static Tool),
    /// Tên lưu trong thiết lập.
    Recipe(String),
    /// Tên đầy đủ của preset.
    Preset(String),
    App(&'static App),
}

/// Việc của chính ứng dụng: mở cửa sổ, chụp, quay.
#[derive(Debug, PartialEq)]
pub struct App {
    pub arguments: &'static [&'static str],
    words: &'static str,
    takes: Takes,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Takes {
    /// Không cần file.
    Nothing,
    /// Đưa các file đang chọn vào nếu có.
    Anything,
    Pictures,
    Media,
    /// Chỉ hiện khi không chọn file; có file thì đã có công cụ cùng việc.
    Blank,
}

impl App {
    pub fn takes_files(&self) -> bool {
        self.takes != Takes::Nothing
    }

    fn title(&self) -> &'static str {
        match self.arguments {
            ["--capture-now", "region"] => tr("Capture a region", "Chụp một vùng màn hình"),
            ["--capture-now", "full-screen"] => tr("Capture the full screen", "Chụp toàn màn hình"),
            ["--capture-now", "scrolling"] => tr("Capture a scrolling window", "Chụp cửa sổ cuộn"),
            ["--capture-now", "text"] => tr("Capture text (OCR)", "Chụp lấy chữ (OCR)"),
            ["--capture-now", "color-picker"] => tr("Color picker", "Lấy màu"),
            ["--capture-now", "ruler"] => tr("Ruler", "Thước đo"),
            ["--recorder"] => tr("Screen recorder", "Quay màn hình"),
            ["--view"] => tr("Viewer", "Trình xem"),
            ["--table"] => tr("Edit a CSV table", "Sửa bảng CSV"),
            ["--text"] => tr("Text editor", "Soạn thảo"),
            #[cfg(windows)]
            ["--uninstall"] => tr("Uninstall apps", "Gỡ ứng dụng"),
            ["--vpn"] => "VPN",
            ["--files"] => tr("File manager", "Quản lý file"),
            ["--recover"] => tr("Recover deleted files", "Khôi phục file đã xoá"),
            ["--ssh"] => tr("Terminal (SSH)", "Dòng lệnh (SSH)"),
            ["--edit"] => tr("Edit the picture", "Chỉnh sửa ảnh"),
            ["--cut"] => tr("Cut without re-encoding", "Cắt không nén lại"),
            ["--merge"] => tr("Merge without re-encoding", "Ghép không nén lại"),
            ["--open"] => tr("Open in the main window", "Mở trong cửa sổ chính"),
            ["--recipes"] => tr("Make or edit recipes", "Tạo, sửa quy trình"),
            ["--watch-folders"] => tr("Watched folders", "Thư mục tự làm việc"),
            ["--components"] => tr("AI models to download or remove", "Tải, xoá mô hình AI"),
            ["--default-apps"] => tr("Default apps", "Mở mặc định"),
            ["--rename"] => tr("Rename many files", "Đổi tên hàng loạt"),
            ["--typing"] => tr("Typing tool", "Bộ gõ"),
            ["--keyboard"] => tr("Change keys and shortcuts", "Đổi phím, phím tắt riêng"),
            ["--awake"] => tr("Keep the computer awake", "Giữ máy không ngủ"),
            ["--keep-awake", "toggle"] => tr("Keep awake: on / off", "Giữ máy thức: bật / tắt"),
            ["--about"] => tr("About, updates", "Giới thiệu, cập nhật"),
            ["--capture-settings"] => tr("Capture settings", "Cài đặt chụp màn hình"),
            _ => tr("Settings", "Cài đặt"),
        }
    }
}

const fn app(arguments: &'static [&'static str], takes: Takes, words: &'static str) -> App {
    App { arguments, words, takes }
}

const APPS: &[App] = &[
    app(&["--capture-now", "region"], Takes::Nothing, "chup man hinh anh vung screenshot region capture"),
    app(&["--recorder"], Takes::Nothing, "quay phim man hinh record video"),
    app(&["--capture-now", "text"], Takes::Nothing, "ocr chu copy lay chup text"),
    app(&["--capture-now", "full-screen"], Takes::Nothing, "chup toan man hinh screenshot"),
    app(&["--capture-now", "scrolling"], Takes::Nothing, "chup cuon trang web dai screenshot scroll"),
    app(&["--capture-now", "color-picker"], Takes::Nothing, "ma mau hut mau color hex rgb"),
    app(&["--capture-now", "ruler"], Takes::Nothing, "thuoc do kich thuoc measure"),
    app(&["--view"], Takes::Anything, "xem mo anh view open picture"),
    app(&["--edit"], Takes::Pictures, "sua anh ve chu mui ten edit annotate"),
    app(&["--cut"], Takes::Media, "cat video doan trim lossless"),
    app(&["--merge"], Takes::Media, "ghep noi video join lossless"),
    app(&["--open"], Takes::Anything, "chuyen doi convert"),
    app(&["--files"], Takes::Nothing, "hai cua so thu muc total commander explorer ftp sftp may chu server"),
    #[cfg(windows)]
    app(&["--recover"], Takes::Nothing, "cuu file lay lai phuc hoi mat du lieu xoa nham thung rac undelete recovery photorec recuva the nho usb format"),
    app(&["--ssh"], Takes::Nothing, "ssh putty telnet serial com may chu server terminal dong lenh console"),
    app(&["--table"], Takes::Blank, "csv tsv bang tinh du lieu excel table edit sua xem loc sap xep"),
    app(&["--text"], Takes::Anything, "soan thao van ban sua chu ma nguon code notepad notepad++ edit text editor ghi chu"),
    #[cfg(windows)]
    app(&["--uninstall"], Takes::Nothing, "go cai dat xoa ung dung phan mem uninstall remove app program revo"),
    #[cfg(windows)]
    app(&["--vpn"], Takes::Nothing, "vpn openvpn wireguard surfshark doi ip an danh rieng tu mang nuoc ngoai bao mat"),
    app(&["--recipes"], Takes::Nothing, "quy trinh tu dong workflow"),
    app(&["--watch-folders"], Takes::Nothing, "tu dong thu muc theo doi hot folder automation"),
    app(&["--components"], Takes::Nothing, "thanh phan mo hinh tai ai download"),
    app(&["--default-apps"], Takes::Nothing, "bam dup mac dinh"),
    app(&["--capture-settings"], Takes::Nothing, "phim tat thanh cong cu chup hotkey"),
    app(&["--rename"], Takes::Anything, "doi ten hang loat batch rename powerrename regex"),
    app(&["--typing"], Takes::Nothing, "bo go tieng viet telex vni unikey evkey ime input method typing"),
    app(&["--keyboard"], Takes::Nothing, "doi phim ban phim map remap keyboard phim tat keyboard manager"),
    app(&["--keep-awake", "toggle"], Takes::Nothing, "khong ngu sleep caffeine thuc awake"),
    app(&["--awake"], Takes::Nothing, "khong ngu sleep caffeine thuc awake hen gio"),
    app(&["--about"], Takes::Nothing, "phien ban cap nhat version update gioi thieu"),
    app(&["--settings"], Takes::Nothing, "cai dat thiet lap preset options"),
];

/// Những việc giao được cho một phím tắt: (tham số dòng lệnh, tên).
#[cfg(windows)]
pub fn features() -> Vec<(String, String)> {
    use fc_capture::config::Mode;
    let modes = Mode::ALL.into_iter().map(|m| (format!("--capture-now {}", m.key()), m.name().to_owned()));
    let apps = APPS.iter().filter(|a| a.arguments[0] != "--capture-now" && a.arguments[0] != "--recorder").map(|a| (a.arguments.join(" "), a.title().to_owned()));
    modes.chain(apps).collect()
}

#[cfg(windows)]
pub fn feature_name(action: &str) -> String {
    features().into_iter().find(|(a, _)| a == action).map_or_else(|| action.to_owned(), |(_, name)| name)
}

/// Từ người ta hay gõ mà tên công cụ không có. Viết không dấu, chữ thường.
const WORDS: &[(&str, &str)] = &[
    ("crop-ratio", "cat anh vuong crop square khung ti le ty le"),
    ("add-logo", "dong dau watermark chen logo ban quyen"),
    ("compress-image", "nen giam dung luong anh hinh nhe shrink reduce smaller"),
    ("remove-background", "xoa nen xoa phong tach nen anh trong suot transparent cutout"),
    ("upscale", "phong to lam net nang cap anh mo enlarge sharpen"),
    ("erase-object", "xoa nguoi xoa chu xoa logo tay remove object"),
    ("ocr", "chu copy text nhan dien scan doc chu"),
    ("strip-metadata", "metadata vi tri rieng tu privacy location"),
    ("extract-audio", "tach nhac lay nhac lay tieng audio am thanh sound"),
    ("subtitles", "phu de caption srt vtt sub"),
    ("burn-subtitles", "chen phu de dinh phu de hardsub caption sub"),
    ("translate", "dich phu de translate sub srt"),
    ("dub", "long tieng thuyet minh voice over"),
    ("transcribe", "go bang chep loi ghi am thanh chu speech text stt"),
    ("vocals", "karaoke beat tach giong loi nhac"),
    ("cut-silence", "cat im lang bo khoang trong silence"),
    ("vertical", "video doc tiktok reels shorts 9:16 portrait"),
    ("loudness", "am luong to nho chuan volume normalize"),
    ("thumbnails", "khung hinh anh tu video frame screenshot"),
    ("compress-video", "nen giam dung luong video nhe shrink reduce smaller"),
    ("telegram-video", "telegram 2gb 4gb premium bot chia phan video tele"),
    ("denoise", "loc on tap am noise"),
    ("pdf-merge", "gop ghep noi pdf join combine"),
    ("pdf-split", "tach chia trang pdf extract pages"),
    ("pdf-compress", "nen giam dung luong pdf nhe shrink reduce smaller"),
    ("spelling", "chinh ta loi spell"),
    ("read-aloud", "doc giong noi tts speech"),
    ("audiobook", "sach noi doc giong ai tts m4b"),
    ("table-merge", "gop ghep excel bang csv combine"),
    ("table-dedupe", "trung lap excel bang csv duplicate"),
    ("table-split", "tach chia excel bang csv"),
    ("table-edit", "sua xem csv tsv bang du lieu loc sap xep edit view sort filter"),
    ("text-edit", "sua soan thao chu van ban ma nguon code notepad edit text"),
    ("table-chart", "bieu do do thi excel bang chart graph"),
    ("unpack", "giai nen bung unzip extract"),
    ("extract", "giai nen bung unzip mat khau password"),
    ("archive-test", "kiem tra hong loi check"),
    ("duplicates", "trung lap duplicate"),
    ("disk-usage", "o dia day dung luong nang space"),
    ("organize", "sap xep don dep sort clean"),
    ("drive-link", "google drive link chia se share upload"),
    ("compress", "nen zip 7z rar archive"),
    ("lock", "khoa mat khau ma hoa encrypt password"),
    ("compare", "so sanh khac nhau diff"),
    ("qr", "ma qr code"),
];

/// Từ hay gõ ở các nước khác: tiếng Indonesia, Bồ Đào Nha, Nhật, Hàn, Trung (giản thể rồi phồn thể).
/// Chỉ dùng cột của ngôn ngữ giao diện. Công cụ theo mã, việc của ứng dụng theo tham số.
const LOCAL: &[(&str, [&str; 5])] = &[
    ("crop-ratio", ["potong gambar foto kotak rasio", "cortar recortar imagem foto quadrado proporcao", "切り抜き トリミング 正方形 比率 写真 画像", "자르기 정사각형 비율 사진 이미지", "裁剪 剪裁 正方形 比例 图片 照片 裁切 圖片"]),
    ("add-logo", ["tambah logo tanda air watermark cap", "logotipo marca dagua carimbo inserir", "ロゴ 透かし ウォーターマーク 追加", "로고 워터마크 넣기 추가", "加 水印 标志 logo 浮水印 標誌"]),
    ("compress-image", ["kompres kecilkan ukuran gambar foto perkecil", "comprimir reduzir diminuir tamanho imagem foto", "圧縮 軽く 小さく 容量 サイズ 画像 写真", "압축 줄이기 용량 크기 사진 이미지", "压缩 缩小 减小 大小 图片 照片 壓縮 縮小 圖片"]),
    ("remove-background", ["hapus latar belakang background transparan", "remover tirar apagar fundo transparente recorte", "背景 削除 透過 切り抜き 消す 透明", "배경 제거 지우기 누끼 투명", "去背景 抠图 删除 背景 透明 去背 摳圖 刪除"]),
    ("upscale", ["perbesar perjelas foto buram hd", "ampliar aumentar melhorar nitidez foto borrada", "拡大 高画質 鮮明 ぼやけ 写真", "확대 선명하게 화질 개선 흐린 사진", "放大 清晰 模糊 高清 照片 變清晰"]),
    ("erase-object", ["hapus objek orang benda", "apagar remover objeto pessoa", "消しゴム 消す 人 物 削除", "지우개 사람 물체 지우기 제거", "消除 去除 路人 物体 橡皮 物體"]),
    ("ocr", ["salin teks ambil tulisan pindai scan", "copiar texto ler digitalizar scan", "文字 認識 読み取り 抽出 テキスト コピー", "글자 텍스트 추출 인식 복사", "文字 识别 提取 复制 辨識 擷取 複製"]),
    ("strip-metadata", ["hapus lokasi privasi metadata", "remover localizacao privacidade metadados", "位置情報 削除 プライバシー", "위치 정보 삭제 개인정보", "位置 信息 隐私 删除 資訊 隱私 刪除"]),
    ("extract-audio", ["ambil suara musik lagu audio", "extrair som musica audio tirar", "音声 抽出 音楽 取り出し", "소리 음악 추출 오디오 음원", "提取 音频 音乐 声音 擷取 音訊 音樂 聲音"]),
    ("subtitles", ["subtitle takarir teks terjemahan", "legenda legendas criar gerar", "字幕 作成 自動", "자막 만들기 생성 자동", "字幕 生成 制作 製作"]),
    ("burn-subtitles", ["tempel subtitle takarir", "legenda embutir fixar legendas", "字幕 焼き付け 埋め込み", "자막 입히기 넣기 합치기", "字幕 烧录 嵌入 压制 燒錄"]),
    ("translate", ["terjemah terjemahkan subtitle takarir", "traduzir traducao legenda legendas", "翻訳 字幕 訳す", "번역 자막", "翻译 字幕 翻譯"]),
    ("dub", ["sulih suara alih", "dublar dublagem locucao voz", "吹き替え ナレーション 音声", "더빙 음성 내레이션", "配音 旁白 语音 語音"]),
    ("transcribe", ["transkrip transkripsi rekaman suara ke teks", "transcrever transcricao gravacao voz texto audio", "文字起こし 録音 議事録 テキスト 音声", "받아쓰기 녹음 음성 텍스트 회의록", "转文字 录音 听写 语音 逐字稿 錄音 轉文字 語音"]),
    ("vocals", ["karaoke pisah vokal musik", "karaoke separar voz instrumental playback", "カラオケ ボーカル 伴奏 分離", "노래방 보컬 반주 분리", "伴奏 人声 分离 卡拉ok 人聲 分離"]),
    ("cut-silence", ["hapus potong jeda diam hening", "cortar silencio pausas remover", "無音 カット 削除", "무음 제거 자르기", "静音 去除 剪掉 空白 靜音"]),
    ("vertical", ["tegak vertikal potret tiktok reels shorts", "vertical retrato tiktok reels shorts", "縦 縦型 ショート tiktok", "세로 쇼츠 릴스 tiktok", "竖屏 竖版 抖音 直式 直向 tiktok"]),
    ("loudness", ["volume suara keras pelan", "volume som alto baixo normalizar", "音量 大きく 調整", "음량 볼륨 크게 조절", "音量 调整 响度 調整"]),
    ("thumbnails", ["gambar dari video cuplikan bingkai", "imagem quadro miniatura capa", "サムネイル 静止画 画像", "썸네일 장면 캡처 이미지", "缩略图 封面 截图 縮圖 截圖"]),
    ("compress-video", ["kompres kecilkan ukuran video perkecil whatsapp", "comprimir reduzir diminuir tamanho video whatsapp", "圧縮 軽く 小さく 容量 サイズ 動画 line", "압축 줄이기 용량 크기 동영상 카카오톡 카톡", "压缩 缩小 减小 大小 视频 微信 壓縮 縮小 影片 line"]),
    ("telegram-video", ["video telegram bagi pecah", "video telegram dividir partes", "テレグラム 動画 分割", "텔레그램 동영상 나누기", "电报 视频 分割 電報 影片"]),
    ("denoise", ["hilangkan bising derau", "remover ruido chiado", "ノイズ 除去 雑音", "잡음 제거 소음", "降噪 去噪 噪音 雜音"]),
    ("pdf-merge", ["gabung gabungkan satukan pdf", "juntar unir mesclar combinar pdf", "結合 まとめる 合体", "합치기 병합 묶기", "合并 拼接 合併"]),
    ("pdf-split", ["pisah pisahkan halaman pdf", "dividir separar paginas pdf", "分割 ページ 抽出", "나누기 분할 페이지 추출", "拆分 分割 页面 提取 頁面"]),
    ("pdf-compress", ["kompres kecilkan ukuran pdf dokumen", "comprimir reduzir diminuir tamanho pdf documento", "圧縮 軽く 小さく 容量 文書", "압축 줄이기 용량 문서", "压缩 缩小 大小 文档 壓縮 縮小 文件"]),
    ("spelling", ["ejaan salah ketik periksa", "ortografia erros corrigir revisar", "スペル 誤字", "맞춤법 오타 검사", "拼写 拼寫"]),
    ("read-aloud", ["baca bacakan suara", "ler voz alta leitura", "読み上げ 音読", "읽어주기 읽기 음성", "朗读 读出 朗讀"]),
    ("audiobook", ["buku audio suara baca", "audiolivro livro falado narrar", "オーディオブック 朗読 本", "오디오북 책 낭독", "有声书 听书 有聲書 聽書"]),
    ("table-merge", ["gabung tabel excel", "juntar unir planilhas excel", "結合 表 エクセル", "합치기 표 엑셀", "合并 表格 excel 合併"]),
    ("table-dedupe", ["hapus baris ganda duplikat excel", "remover linhas duplicadas repetidas excel", "重複 行 削除 エクセル", "중복 행 제거 엑셀", "重复 行 删除 表格 重複 列 刪除"]),
    ("table-split", ["pisah tabel excel kolom", "dividir separar planilha coluna", "分割 表 エクセル", "나누기 표 엑셀 분할", "拆分 表格"]),
    ("text-edit", ["sunting teks kode editor catatan", "editar texto codigo editor bloco de notas", "テキスト コード 編集 メモ帳 エディタ", "텍스트 코드 편집 메모장", "文本 代码 编辑 记事本 文字 程式碼 編輯 記事本"]),
    ("table-edit", ["sunting lihat tabel csv saring urutkan", "editar ver tabela csv filtrar ordenar", "表 編集 csv 並べ替え 絞り込み", "표 편집 csv 정렬 필터", "表格 编辑 排序 筛选 編輯 篩選"]),
    ("table-chart", ["grafik diagram excel", "grafico planilha excel", "グラフ 表 エクセル", "차트 그래프 엑셀", "图表 表格 圖表"]),
    ("unpack", ["ekstrak buka zip rar", "extrair descompactar zip rar", "解凍 展開", "압축 풀기 해제", "解压 解压缩 解壓縮"]),
    ("extract", ["ekstrak kata sandi zip rar", "extrair descompactar senha zip rar", "解凍 展開 パスワード", "압축 풀기 해제 암호 비밀번호", "解压 解压缩 密码 解壓縮 密碼"]),
    ("archive-test", ["uji periksa rusak", "testar verificar corrompido", "検査 破損 確認", "검사 손상 확인", "检查 损坏 測試 損壞"]),
    ("duplicates", ["file ganda duplikat sama", "arquivos duplicados repetidos iguais", "重複 同じ ファイル", "중복 같은 파일", "重复 相同 文件 重複 檔案"]),
    ("disk-usage", ["ruang penyimpanan penuh besar", "espaco disco cheio armazenamento", "容量 空き ディスク 大きい", "용량 디스크 공간 부족", "空间 磁盘 占用 满 空間 磁碟"]),
    ("organize", ["rapikan urutkan file", "organizar arrumar ordenar arquivos", "整理 並べ替え 片付け", "정리 분류", "整理 分类 归类 分類"]),
    ("drive-link", ["google drive tautan bagikan unggah", "google drive compartilhar enviar", "共有 リンク アップロード", "공유 링크 업로드", "分享 链接 上传 連結 上傳"]),
    ("compress", ["kompres zip rar 7z arsip", "compactar comprimir zip rar 7z", "圧縮 zip", "압축 zip", "压缩 打包 zip 壓縮"]),
    ("lock", ["kunci kata sandi enkripsi", "senha proteger bloquear criptografar", "パスワード 暗号化 ロック 保護", "비밀번호 암호 잠금 보호", "密码 加密 锁 密碼 鎖"]),
    ("compare", ["bandingkan beda dua", "comparar diferenca", "比較 違い 差分", "비교 차이", "比较 对比 区别 比較 差異"]),
    ("qr", ["kode qr", "codigo qr", "qrコード 二次元", "qr코드 큐알", "二维码 条码 二維碼"]),
    ("--capture-now region", ["tangkap layar tangkapan cuplikan ss", "capturar tela print captura recorte", "スクリーンショット スクショ 画面 キャプチャ", "화면 캡처 스크린샷 영역", "截图 截屏 区域 截圖 擷取 螢幕"]),
    ("--recorder", ["rekam layar video", "gravar tela gravacao video", "画面 録画 レコーダー", "화면 녹화", "录屏 录制 屏幕 錄影 螢幕 錄製"]),
    ("--capture-now text", ["salin teks dari layar", "copiar texto da tela", "画面 文字 認識 コピー", "화면 글자 텍스트 추출", "屏幕 文字 识别 螢幕 辨識"]),
    ("--capture-now full-screen", ["tangkap layar penuh", "capturar tela inteira print", "全画面 スクリーンショット スクショ", "전체 화면 캡처 스크린샷", "全屏 截图 全螢幕 截圖"]),
    ("--capture-now scrolling", ["tangkap layar panjang gulir", "capturar pagina rolagem longa", "スクロール 長い ページ スクショ", "스크롤 긴 화면 캡처", "长截图 滚动 長截圖 捲動"]),
    ("--capture-now color-picker", ["ambil kode warna", "cor codigo conta gotas", "色 カラー スポイト", "색상 색 스포이드", "取色 颜色 吸管 顏色"]),
    ("--capture-now ruler", ["penggaris ukur", "regua medir", "定規 測る 長さ", "자 측정 길이", "尺子 测量 尺 測量"]),
    ("--view", ["lihat buka gambar", "ver abrir imagem visualizar", "見る 開く 画像 ビューア", "보기 열기 이미지 뷰어", "查看 打开 图片 檢視 開啟 圖片"]),
    ("--edit", ["edit sunting gambar tulis panah", "editar imagem escrever seta", "編集 画像 矢印 書き込み", "편집 이미지 화살표", "编辑 图片 箭头 編輯 圖片"]),
    ("--cut", ["potong video tanpa", "cortar video aparar trecho", "カット 切り取り 動画 トリミング", "자르기 동영상 편집", "剪切 剪辑 视频 剪輯 影片"]),
    ("--merge", ["gabung gabungkan video", "juntar unir videos", "結合 つなげる 動画", "합치기 이어붙이기 동영상", "合并 拼接 视频 合併 影片"]),
    ("--open", ["ubah konversi", "converter conversao", "変換", "변환", "转换 轉換"]),
    ("--files", ["pengelola berkas folder dua jendela", "gerenciador arquivos pastas duas janelas", "ファイル 管理 フォルダ 二画面", "파일 관리 탐색기 폴더", "文件管理 双窗口 檔案管理 雙窗格"]),
    #[cfg(windows)]
    ("--recover", ["pulihkan kembalikan file terhapus hilang", "recuperar restaurar arquivos apagados excluidos perdidos", "復元 削除 ファイル 復旧 消えた", "복구 삭제한 파일 되살리기 지워진", "恢复 删除 文件 找回 误删 復原 救援 刪除 檔案"]),
    ("--ssh", ["terminal server jarak jauh ssh putty", "terminal servidor remoto ssh putty", "ターミナル サーバー 接続 ssh putty", "터미널 서버 원격 접속 ssh putty", "终端 服务器 远程 ssh putty 終端機 伺服器 遠端"]),
    ("--text", ["editor teks kode catatan sunting", "editor de texto codigo bloco de notas", "テキスト エディタ メモ帳 コード 編集", "텍스트 편집기 메모장 코드", "文本编辑器 记事本 代码 文字編輯器 記事本 程式碼"]),
    ("--vpn", ["vpn ganti ip privasi aman", "vpn trocar ip privacidade seguro", "VPN IPアドレス 匿名 接続", "VPN 아이피 변경 보안 접속", "VPN 翻墙 换IP 隐私 換IP 隱私"]),
    ("--uninstall", ["copot pasang hapus aplikasi program", "desinstalar remover aplicativo programa", "アンインストール 削除 アプリ", "제거 삭제 앱 프로그램", "卸载 删除 软件 程序 解除安裝 移除 應用程式"]),
    ("--table", ["tabel csv sunting data", "tabela csv editar dados", "csv 表 編集 データ", "csv 표 편집 데이터", "csv 表格 编辑 数据 編輯 資料"]),
    ("--recipes", ["resep otomatis alur kerja", "receita automatizar fluxo", "レシピ 自動 手順", "레시피 자동 작업", "流程 自动 自動"]),
    ("--watch-folders", ["pantau folder otomatis", "monitorar pasta automatico", "フォルダ 監視 自動", "폴더 감시 자동", "监视 文件夹 自动 監看 資料夾 自動"]),
    ("--components", ["unduh model ai komponen", "baixar modelo ia componentes", "ai モデル ダウンロード", "ai 모델 다운로드", "ai 模型 下载 下載"]),
    ("--default-apps", ["aplikasi bawaan klik ganda", "aplicativo padrao duplo clique", "既定 アプリ ダブルクリック", "기본 앱 더블클릭", "默认 双击 預設 雙擊"]),
    ("--rename", ["ganti nama banyak berkas", "renomear varios arquivos lote", "名前 変更 一括 リネーム", "이름 바꾸기 일괄", "重命名 批量 改名 重新命名 批次"]),
    ("--typing", ["metode ketik aksen", "digitar acentos metodo de entrada", "入力 ローマ字 日本語 変換 ime", "입력기 한글 두벌식 한영", "输入法 拼音 打字 輸入法 注音"]),
    ("--keyboard", ["ubah tombol papan ketik pintasan", "mudar teclas teclado atalho remapear", "キー 変更 割り当て キーボード", "키 변경 키보드 단축키", "键盘 改键 映射 快捷键 鍵盤 按鍵 對應"]),
    ("--awake", ["jangan tidur tetap menyala", "nao dormir manter ligado acordado", "スリープ 防止 起動", "절전 방지 켜짐", "防止 休眠 睡眠 唤醒 喚醒"]),
    ("--keep-awake toggle", ["jangan tidur tetap menyala", "nao dormir manter ligado acordado", "スリープ 防止 起動", "절전 방지 켜짐", "防止 休眠 睡眠 唤醒 喚醒"]),
    ("--about", ["tentang versi pembaruan", "sobre versao atualizar", "バージョン 更新 情報", "버전 업데이트 정보", "关于 版本 更新 關於"]),
    ("--capture-settings", ["pintasan tombol tangkap layar", "atalho teclas captura", "ショートカット キー 撮影 設定", "단축키 캡처 설정", "快捷键 截图 设置 快速鍵 截圖 設定"]),
    ("--settings", ["pengaturan setelan", "configuracoes ajustes opcoes", "設定 オプション", "설정 옵션", "设置 选项 設定 選項"]),
];

/// Cột của `LOCAL` cho một ngôn ngữ giao diện.
fn local_words(key: &str, language: Language) -> &'static str {
    let column = match language {
        Language::Indonesian => 0,
        Language::Portuguese => 1,
        Language::Japanese => 2,
        Language::Korean => 3,
        Language::SimplifiedChinese | Language::TraditionalChinese => 4,
        Language::English | Language::Vietnamese => return "",
    };
    LOCAL.iter().find(|(id, _)| *id == key).map_or("", |(_, words)| words[column])
}

/// Từ nối, bỏ qua được khi không khớp với gì.
const FILLER: &[&str] = &[
    "sang", "thanh", "ra", "qua", "file", "cho", "vao", "to", "into", "the", "a", "in", "va", "and", "bang", "voi", "cua", "giup", "hay", "toi", "duoi", "under", "con", "ve",
    // Indonesia, Bồ Đào Nha.
    "ke", "jadi", "menjadi", "dan", "untuk", "dari", "dengan", "bahasa", "yang", "para", "em", "de", "do", "da", "com", "um", "uma", "o", "e",
];

const LANGUAGES: &[(&str, &str)] = &[
    ("tieng viet", "vi"), ("vietnamese", "vi"), ("tieng anh", "en"), ("english", "en"), ("tieng nhat", "ja"), ("japanese", "ja"), ("tieng han", "ko"), ("korean", "ko"),
    ("tieng trung", "zh"), ("tieng hoa", "zh"), ("chinese", "zh"), ("tieng phap", "fr"), ("french", "fr"), ("tieng duc", "de"), ("german", "de"),
    ("tieng tay ban nha", "es"), ("spanish", "es"), ("tieng indonesia", "id"), ("indonesian", "id"), ("tieng thai", "th"), ("thai", "th"), ("tieng nga", "ru"), ("russian", "ru"),
    ("tieng bo dao nha", "pt"), ("portuguese", "pt"), ("tieng y", "it"), ("italian", "it"), ("tieng an do", "hi"), ("hindi", "hi"),
    ("inggris", "en"), ("jepang", "ja"), ("korea", "ko"), ("mandarin", "zh"), ("prancis", "fr"), ("jerman", "de"), ("spanyol", "es"), ("thailand", "th"), ("rusia", "ru"), ("portugis", "pt"), ("italia", "it"), ("vietnam", "vi"), ("indonesia", "id"),
    ("ingles", "en"), ("japones", "ja"), ("coreano", "ko"), ("chines", "zh"), ("frances", "fr"), ("alemao", "de"), ("espanhol", "es"), ("tailandes", "th"), ("russo", "ru"), ("portugues", "pt"), ("italiano", "it"), ("vietnamita", "vi"), ("indonesio", "id"),
    ("日本語", "ja"), ("英語", "en"), ("韓国語", "ko"), ("中国語", "zh"), ("フランス語", "fr"), ("ドイツ語", "de"), ("スペイン語", "es"), ("ポルトガル語", "pt"), ("ベトナム語", "vi"), ("インドネシア語", "id"), ("タイ語", "th"), ("ロシア語", "ru"), ("イタリア語", "it"),
    ("한국어", "ko"), ("영어", "en"), ("일본어", "ja"), ("중국어", "zh"), ("프랑스어", "fr"), ("독일어", "de"), ("스페인어", "es"), ("포르투갈어", "pt"), ("베트남어", "vi"), ("인도네시아어", "id"), ("태국어", "th"), ("러시아어", "ru"), ("이탈리아어", "it"),
    ("中文", "zh"), ("英文", "en"), ("英语", "en"), ("日文", "ja"), ("日语", "ja"), ("日語", "ja"), ("韩语", "ko"), ("韩文", "ko"), ("韓文", "ko"), ("韓語", "ko"), ("法语", "fr"), ("法文", "fr"), ("德语", "de"), ("德文", "de"),
    ("西班牙语", "es"), ("西班牙文", "es"), ("葡萄牙语", "pt"), ("葡萄牙文", "pt"), ("越南语", "vi"), ("越南文", "vi"), ("印尼语", "id"), ("印尼文", "id"), ("泰语", "th"), ("泰文", "th"), ("俄语", "ru"), ("俄文", "ru"), ("意大利语", "it"), ("義大利文", "it"),
];

/// Chữ thường, không dấu: "Xoá Nền" thành "xoa nen".
pub fn fold(text: &str) -> String {
    let plain = text.to_lowercase().nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect::<String>();
    // Chữ Hàn bị tách rời từng nét thì ghép lại.
    plain.replace('đ', "d").nfc().collect()
}

fn is_hangul(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{ac00}'..='\u{d7af}')
}

/// Chữ Nhật, Trung, Hàn: các từ dính liền nhau hoặc dính với trợ từ.
fn is_asian(c: char) -> bool {
    is_hangul(c) || matches!(c, '\u{3005}'..='\u{3007}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

/// "8mbに圧縮" thành "8mb に圧縮".
fn spaced(text: &str) -> String {
    let mut out = String::new();
    let mut last = ' ';
    for c in text.chars() {
        if !last.is_whitespace() && !c.is_whitespace() && is_asian(last) != is_asian(c) {
            out.push(' ');
        }
        out.push(c);
        last = c;
    }
    out
}

/// Tách một cụm chữ Á thành những đoạn dài nhất có trong các tên; chữ lẻ và trợ từ bị bỏ.
fn pieces(word: &str, known: &[&str]) -> Vec<String> {
    let letters: Vec<char> = word.chars().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < letters.len() {
        let longest = (at + 2..=letters.len()).rev().map(|end| letters[at..end].iter().collect::<String>()).find(|piece| known.iter().any(|k| k.contains(piece.as_str())));
        at += longest.as_ref().map_or(1, |piece| piece.chars().count());
        found.extend(longest);
    }
    if found.is_empty() { vec![word.to_owned()] } else { found }
}

fn words(text: &str) -> Vec<String> {
    spaced(&fold(text)).split(|c: char| !(c.is_alphanumeric() || c == ':')).map(|w| w.trim_matches(':')).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// Con số, tỉ lệ và ngôn ngữ nhận ra trong câu.
#[derive(Debug, Default, PartialEq)]
struct Hints {
    kilobytes: Option<f64>,
    ratio: Option<String>,
    height: Option<&'static str>,
    scale: Option<&'static str>,
    language: Option<&'static str>,
}

/// Câu đã phân tích.
#[derive(Debug, Default)]
pub struct Query {
    words: Vec<String>,
    whole: String,
    hints: Hints,
}

impl Query {
    pub fn new(text: &str) -> Query {
        let mut folded = format!(" {} ", spaced(&fold(text)).split_whitespace().collect::<Vec<_>>().join(" "));
        let mut hints = Hints::default();
        for (name, code) in LANGUAGES {
            let name = fold(name);
            let name = if name.starts_with(is_asian) { name } else { format!(" {name} ") };
            if hints.language.is_none() && folded.contains(&name) {
                hints.language = Some(code);
                folded = folded.replacen(&name, " ", 1);
            }
        }
        // "8 mb" viết rời thì nối lại.
        for unit in ["kb", "mb", "gb"] {
            folded = folded.replace(&format!(" {unit} "), &format!("{unit} "));
        }
        let mut rest = Vec::new();
        for word in folded.split_whitespace() {
            if !hints.take(word) {
                rest.extend(words(word));
            }
        }
        Query { whole: rest.join(" "), words: rest, hints }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.hints == Hints::default()
    }
}

impl Hints {
    fn take(&mut self, word: &str) -> bool {
        for (unit, times) in [("kb", 1.0), ("mb", 1000.0), ("gb", 1e6), ("k", 1.0), ("m", 1000.0), ("g", 1e6)] {
            if let Some(number) = word.strip_suffix(unit).and_then(|n| n.replace(',', ".").parse::<f64>().ok()).filter(|n| *n > 0.0 && n.is_finite()) {
                self.kilobytes = Some(number * times);
                return true;
            }
        }
        if let Some((a, b)) = word.split_once(':') {
            if a.parse::<u32>().is_ok_and(|n| n > 0) && b.parse::<u32>().is_ok_and(|n| n > 0) {
                self.ratio = Some(word.to_owned());
                return true;
            }
        }
        self.height = self.height.or(match word {
            "480p" => Some("480"),
            "720p" => Some("720"),
            "1080p" => Some("1080"),
            _ => None,
        });
        self.scale = self.scale.or(match word {
            "2x" | "x2" => Some("2"),
            "3x" | "x3" => Some("3"),
            "4x" | "x4" => Some("4"),
            _ => None,
        });
        word.ends_with('p') && self.height.is_some_and(|h| word.starts_with(h)) || word.contains('x') && self.scale.is_some_and(|s| word.trim_matches('x') == s)
    }

    /// Lựa chọn điền sẵn cho một công cụ. Rỗng khi công cụ không dùng tới điều nào.
    fn options(&self, tool: &str, words: &[String]) -> Vec<(&'static str, String)> {
        let mut options = Vec::new();
        let size = |from: f64, to: f64, value: f64| (from..=to).contains(&value).then(|| (value * 100.0).round() / 100.0).map(|v| v.to_string());
        match tool {
            "compress-image" => options.extend(self.kilobytes.and_then(|k| size(5.0, 100_000.0, k)).map(|v| ("size", v))),
            "compress-video" => {
                options.extend(self.kilobytes.and_then(|k| size(1.0, 4000.0, k / 1000.0)).map(|v| ("size", v)));
                options.extend(self.height.map(|h| ("height", h.to_owned())));
            }
            "crop-ratio" => {
                if let Some(ratio) = &self.ratio {
                    if ["1:1", "4:5", "9:16", "16:9", "3:4", "4:3", "2:3", "3:2"].contains(&ratio.as_str()) {
                        options.push(("ratio", ratio.clone()));
                    } else {
                        options.extend([("ratio", "custom".to_owned()), ("custom", ratio.clone())]);
                    }
                }
            }
            "vertical" => options.extend(self.ratio.clone().filter(|r| ["9:16", "4:5", "1:1"].contains(&r.as_str())).map(|r| ("ratio", r))),
            "proxy" => options.extend(self.height.filter(|h| *h != "480").map(|h| ("height", h.to_owned()))),
            "upscale" => options.extend(self.scale.map(|s| ("scale", s.to_owned()))),
            "translate" => options.extend(self.language.map(|l| ("to", l.to_owned()))),
            "dub" => options.extend(self.language.and_then(fc_tools::narrate::voices::Language::of_book).map(|l| ("to", l.id.to_owned()))),
            "subtitles" | "transcribe" => options.extend(self.language.filter(|l| *l != "hi").map(|l| ("language", l.to_owned()))),
            "extract-audio" => options.extend(words.iter().find(|w| ["mp3", "m4a", "wav", "flac"].contains(&w.as_str())).map(|w| ("format", w.clone()))),
            _ => {}
        }
        options
    }
}

/// Một dòng trong danh sách.
#[derive(Clone, Debug)]
pub struct Entry {
    pub target: Target,
    pub title: String,
    /// Điền sẵn vào cửa sổ công cụ.
    pub options: Vec<(&'static str, String)>,
    name: Vec<String>,
    words: Vec<String>,
}

impl Entry {
    fn new(target: Target, title: String, names: &[&str], more: &str) -> Entry {
        let mut name = words(&title);
        names.iter().for_each(|n| name.extend(words(n)));
        Entry { target, title, options: Vec::new(), name, words: words(more) }
    }

    /// Mã để nhớ thói quen dùng.
    pub fn key(&self) -> String {
        match &self.target {
            Target::Tool(tool) => format!("tool:{}", tool.id),
            Target::Recipe(name) => format!("recipe:{name}"),
            Target::Preset(name) => format!("preset:{name}"),
            Target::App(app) => format!("app:{}", app.arguments.join(" ")),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self.target {
            Target::Tool(_) => tr("Tool", "Công cụ"),
            Target::Recipe(_) => tr("Recipe", "Quy trình"),
            Target::Preset(_) => tr("Convert", "Chuyển đổi"),
            Target::App(_) => "Ctrl-Alt-Kit",
        }
    }

    /// Phần đã hiểu từ câu gõ, như "8 MB" hay "9:16", để người dùng thấy trước khi bấm.
    pub fn detail(&self) -> String {
        let show = |(key, value): &(&str, String)| match (&self.target, *key) {
            (Target::Tool(tool), "size") => Some(format!("{value} {}", if tool.id == "compress-video" { "MB" } else { "KB" })),
            (_, "ratio") if value == "custom" => None,
            (_, "height") => Some(format!("{value}p")),
            (_, "scale") => Some(format!("{value}x")),
            (_, "to" | "language") => Some(fc_tools::language_name(value)),
            (_, "format") => Some(value.to_uppercase()),
            _ => Some(value.clone()),
        };
        self.options.iter().filter_map(show).collect::<Vec<_>>().join(" · ")
    }
}

/// Mọi việc làm được với vùng chọn. Không chọn gì thì chỉ có việc của ứng dụng.
pub fn entries(selection: &Selection, settings: &Settings) -> Vec<Entry> {
    entries_in(selection, settings, lang::current())
}

fn entries_in(selection: &Selection, settings: &Settings, language: Language) -> Vec<Entry> {
    let mut list = Vec::new();
    if selection.files + selection.folders > 0 {
        let (special, general) = tools::matching(selection);
        let pinned: Vec<_> = settings.pinned_tools().filter(|t| t.accepts(selection)).collect();
        let rest = special.into_iter().chain(general).filter(|t| !pinned.contains(t)).collect::<Vec<_>>();
        let tool = |t: &'static Tool| {
            let more = WORDS.iter().find(|(id, _)| *id == t.id).map_or("", |(_, words)| words);
            let more = format!("{more} {}", local_words(t.id, language));
            Entry::new(Target::Tool(t), t.title().to_owned(), &[t.english, t.vietnamese, language.translate(t.english, t.vietnamese).unwrap_or_default()], &more)
        };
        list.extend(pinned.iter().copied().map(tool));
        list.extend(settings.recipes.iter().filter(|r| r.accepts(selection)).map(|r| Entry::new(Target::Recipe(r.name.clone()), r.title().to_owned(), &[&r.name], "quy trinh recipe")));
        list.extend(rest.into_iter().map(tool));
        if selection.folders == 0 {
            let presets = settings.presets.iter().filter(|p| selection.extensions.iter().all(|e| p.input_types.contains(e)));
            list.extend(presets.map(|p| Entry::new(Target::Preset(p.full_name()), p.full_name(), &[], &format!("chuyen doi convert {} {}", local_words("--open", language), p.output().name()))));
        }
    }
    let fits = |takes: Takes| match takes {
        Takes::Nothing | Takes::Anything => true,
        // Không chọn gì thì cửa sổ đó tự hỏi file.
        _ if selection.files + selection.folders == 0 => true,
        Takes::Pictures => selection.folders == 0 && tools::find("crop-ratio").is_some_and(|t| t.accepts(selection)),
        Takes::Blank => false,
        Takes::Media => selection.folders == 0 && fc_model::menu::can_cut(&selection.extensions),
    };
    let here = |a: &App| cfg!(windows) || !matches!(a.arguments[0], "--capture-now" | "--recorder" | "--capture-settings" | "--default-apps" | "--watch-folders" | "--typing" | "--keyboard" | "--awake" | "--keep-awake");
    list.extend(APPS.iter().filter(|a| here(a) && fits(a.takes)).map(|a| Entry::new(Target::App(a), a.title().to_owned(), &[], &format!("{} {}", a.words, local_words(&a.arguments.join(" "), language)))));
    list
}

/// Sai khác nhiều nhất một chữ: thừa, thiếu, hoặc gõ nhầm.
fn nearly(a: &[char], b: &[char]) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if long.len() - short.len() > 1 {
        return false;
    }
    let same = short.iter().zip(long).take_while(|(x, y)| x == y).count();
    if short.len() == long.len() { short.get(same + 1..).unwrap_or_default() == long.get(same + 1..).unwrap_or_default() } else { short[same..] == long[same + 1..] }
}

/// Điểm của một từ gõ vào với một từ của tên.
/// `exact`: từ gõ vào có thật trong danh sách nên không đoán là gõ sai ("webp" không phải "web").
fn closeness(typed: &str, word: &str, exact: bool) -> f32 {
    if typed == word {
        return 10.0;
    }
    // Hai chữ Á đã là một từ trọn nghĩa.
    let length = typed.chars().count() * if typed.starts_with(is_asian) { 2 } else { 1 };
    if word.starts_with(typed) {
        // Mới gõ một chữ thì chỉ là gợi ý mờ nhạt.
        return if length == 1 { 3.0 } else { 7.0 };
    }
    if length >= 3 && word.contains(typed) {
        return 4.0;
    }
    if !exact && length >= 4 && !typed.starts_with(is_asian) && nearly(&typed.chars().collect::<Vec<_>>(), &word.chars().collect::<Vec<_>>()) {
        return 3.0;
    }
    0.0
}

/// Điểm của cả câu, và số từ không khớp với gì.
fn score(entry: &Entry, query: &Query, known: &[bool]) -> (f32, usize) {
    let (mut total, mut counted, mut missed) = (0.0, 0, 0);
    for (word, &exact) in query.words.iter().zip(known) {
        let name = entry.name.iter().map(|w| closeness(word, w, exact)).fold(0.0, f32::max);
        let other = entry.words.iter().map(|w| closeness(word, w, exact)).fold(0.0, f32::max) * 0.85;
        let best = name.max(other);
        if best == 0.0 && FILLER.contains(&word.as_str()) {
            continue;
        }
        counted += 1;
        missed += (best == 0.0) as usize;
        total += best;
    }
    let mut score = if counted == 0 { 0.0 } else { total / counted as f32 };
    if query.words.len() > 1 && missed == 0 {
        // Gõ đúng cả cụm thì hơn hẳn việc trùng vài từ rời.
        let near = |list: &[String]| list.join(" ").contains(&query.whole);
        score += if near(&entry.name) { 5.0 } else if near(&entry.words) { 4.0 } else { 0.0 };
    }
    // Chỉ gõ tên một định dạng ("pdf", "sang mp3") là muốn chuyển sang nó.
    if counted == 1 && matches!(entry.target, Target::Preset(_)) && entry.words.last().is_some_and(|format| query.words.contains(format)) {
        score += 3.0;
    }
    (score, missed)
}

/// Lọc và xếp các việc theo câu gõ. Chưa gõ gì thì việc hay dùng đứng đầu.
/// `chosen`: người dùng đang chọn file, chứ không phải tình cờ có gì đó trong clipboard.
pub fn search(entries: &[Entry], text: &str, habits: &Habits, kind: &str, chosen: bool) -> Vec<Entry> {
    let mut query = Query::new(text);
    let asian: Vec<&str> = entries.iter().flat_map(|e| e.name.iter().chain(&e.words)).filter(|w| w.starts_with(is_asian)).map(String::as_str).collect();
    query.words = query.words.iter().flat_map(|w| if w.starts_with(is_asian) { pieces(w, &asian) } else { vec![w.clone()] }).collect();
    let known: Vec<bool> = query.words.iter().map(|word| entries.iter().any(|e| e.name.contains(word) || e.words.contains(word))).collect();
    let mut found: Vec<(f32, usize, Entry)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let habit = habits.weight(kind, &entry.key());
        let app = matches!(entry.target, Target::App(_));
        if query.is_empty() {
            // Việc đã dùng với loại file này lên trước, còn lại giữ thứ tự của menu chuột phải.
            if !(chosen && app && habit == 0.0) {
                found.push((if app && !chosen { habit + 0.1 } else { habit }, 0, entry.clone()));
            }
            continue;
        }
        let options = if let Target::Tool(tool) = entry.target { query.hints.options(tool.id, &query.words) } else { Vec::new() };
        let (mut points, missed) = score(entry, &query, &known);
        let hinted = options.iter().any(|(key, _)| *key != "format");
        if points == 0.0 && !hinted {
            continue;
        }
        if hinted {
            points += 6.0;
            // "phụ đề tiếng Anh" thường là muốn dịch, không phải báo rằng video nói tiếng Anh.
            if options.iter().any(|(key, _)| *key == "to") {
                points += 1.0;
            }
        }
        // "sang mp3" với video: lấy tiếng ra, ngang hàng với việc chuyển đổi.
        if options.iter().any(|(key, _)| *key == "format") {
            points += 3.0;
        }
        points += (1.0 + habit).ln().min(3.0);
        if chosen && app {
            points -= 2.0;
        }
        // Thứ tự trong danh sách chỉ dùng để phân định khi bằng điểm.
        points -= index as f32 * 0.001;
        found.push((points, missed, Entry { options, ..entry.clone() }));
    }
    // Có việc khớp trọn câu thì bỏ những việc chỉ khớp một phần.
    let fewest = found.iter().map(|(_, missed, _)| *missed).min().unwrap_or(0);
    found.retain(|(_, missed, _)| *missed == fewest);
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().map(|(_, _, entry)| entry).collect()
}

/// Nhóm dùng để nhớ thói quen: việc hay làm với ảnh khác việc hay làm với video.
pub fn kind_of(selection: &Selection) -> String {
    match selection.extensions.first() {
        Some(first) if selection.files > 0 => first.clone(),
        _ if selection.folders > 0 => "folder".into(),
        _ => String::new(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Use {
    times: u32,
    /// Giây tính từ 1970.
    last: u64,
}

/// Số lần dùng từng việc với từng loại file, lưu ở `Commands.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Habits(BTreeMap<String, BTreeMap<String, Use>>);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Habits {
    fn path() -> Option<PathBuf> {
        Some(fc_model::settings::user_settings_path()?.with_file_name("Commands.json"))
    }

    pub fn load() -> Habits {
        Habits::path().and_then(|p| std::fs::read(p).ok()).and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
    }

    fn weight(&self, kind: &str, key: &str) -> f32 {
        let Some(used) = self.0.get(kind).and_then(|k| k.get(key)) else { return 0.0 };
        let days = now().saturating_sub(used.last) / 86400;
        used.times as f32 * if days < 4 { 4.0 } else if days < 15 { 2.0 } else if days < 61 { 1.0 } else { 0.5 }
    }

    pub fn add(&mut self, kind: &str, key: &str) {
        let used = self.0.entry(kind.to_owned()).or_default().entry(key.to_owned()).or_default();
        *used = Use { times: used.times.saturating_add(1), last: now() };
    }

    /// Ghi thêm một lần dùng. Không ghi được thì thôi.
    pub fn remember(kind: &str, key: &str) {
        let mut habits = Habits::load();
        habits.add(kind, key);
        let Some(path) = Habits::path() else { return };
        if let Ok(text) = serde_json::to_vec(&habits) {
            let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(&temporary, text).and_then(|_| std::fs::rename(&temporary, &path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(file: &str, text: &str) -> String {
        names(file, text).into_iter().next().unwrap_or_default()
    }

    fn names(file: &str, text: &str) -> Vec<String> {
        let selection = if file.is_empty() { Selection::default() } else { Selection::of(&[file]) };
        let list = entries(&selection, &Settings::defaults());
        shown(&list, text, &selection)
    }

    fn shown(list: &[Entry], text: &str, selection: &Selection) -> Vec<String> {
        let found = search(list, text, &Habits::default(), &kind_of(selection), selection.files > 0);
        let show = |e: &Entry| e.options.iter().fold(e.key(), |all, (k, v)| format!("{all} {k}={v}"));
        found.iter().map(show).collect()
    }

    #[test]
    fn plain_words() {
        assert_eq!(fold("Xoá NỀN Đẹp"), "xoa nen dep");
        assert_eq!(fold("한국어"), "한국어");
        assert_eq!(words("To Mp3 (9:16)"), ["to", "mp3", "9:16"]);
        for (file, text, expected) in [
            ("a.jpg", "xoá nền", "tool:remove-background"),
            ("a.jpg", "xoa nen", "tool:remove-background"),
            ("a.jpg", "xóa phông", "tool:remove-background"),
            ("a.jpg", "remove bg", "tool:remove-background"),
            ("a.jpg", "chèn logo", "tool:add-logo"),
            ("a.jpg", "lấy chữ", "tool:ocr"),
            ("a.jpg", "phóng to", "tool:upscale"),
            ("a.mp4", "phụ đề", "tool:subtitles"),
            ("a.mp4", "lồng tiếng", "tool:dub"),
            ("a.mp4", "karaoke", "tool:vocals"),
            ("a.pdf", "tách trang", "tool:pdf-split"),
            ("a.zip", "giải nén", "tool:unpack"),
            ("a.docx", "nén zip", "tool:compress"),
            ("a.mp4", "cắt video", "app:--cut"),
            ("", "chụp màn hình", "app:--capture-now region"),
            ("", "quay màn hình", "app:--recorder"),
        ] {
            if cfg!(windows) || !(expected.contains("capture") || expected.contains("recorder") || expected.contains("ocr")) {
                assert_eq!(first(file, text), expected, "{text}");
            }
        }
    }

    #[test]
    fn local_words_are_understood() {
        use Language::*;
        for (language, file, text, expected) in [
            (Indonesian, "a.jpg", "hapus latar belakang", "tool:remove-background"),
            (Indonesian, "a.mp4", "kompres video 8mb", "tool:compress-video size=8"),
            (Indonesian, "a.mp4", "subtitle bahasa inggris", "tool:translate to=en"),
            (Portuguese, "a.jpg", "remover fundo", "tool:remove-background"),
            (Portuguese, "a.pdf", "dividir páginas", "tool:pdf-split"),
            (Portuguese, "a.srt", "traduzir para japonês", "tool:translate to=ja"),
            (Japanese, "a.jpg", "背景を透過", "tool:remove-background"),
            (Japanese, "a.mp4", "動画を8MBに圧縮", "tool:compress-video size=8"),
            (Japanese, "a.mp3", "文字起こし", "tool:transcribe"),
            (Japanese, "a.srt", "英語に翻訳", "tool:translate to=en"),
            (Korean, "a.jpg", "배경을 제거", "tool:remove-background"),
            (Korean, "a.zip", "압축 풀기", "tool:unpack"),
            (Korean, "a.srt", "일본어로 번역", "tool:translate to=ja"),
            (SimplifiedChinese, "a.jpg", "压缩图片200kb", "tool:compress-image size=200"),
            (SimplifiedChinese, "a.jpg", "抠图", "tool:remove-background"),
            (TraditionalChinese, "a.jpg", "去背", "tool:remove-background"),
            (TraditionalChinese, "a.mp4", "翻譯成日文", "tool:translate to=ja"),
        ] {
            let selection = Selection::of(&[file]);
            let found = shown(&entries_in(&selection, &Settings::defaults(), language), text, &selection);
            assert_eq!(found.first().map_or("", String::as_str), expected, "{text}: {found:?}");
        }
    }

    #[test]
    fn numbers_fill_in_the_options() {
        for (file, text, expected) in [
            ("a.jpg", "nén 200kb", "tool:compress-image size=200"),
            ("a.jpg", "nén 1,5 MB", "tool:compress-image size=1500"),
            ("a.mp4", "nén 8MB", "tool:compress-video size=8"),
            ("a.mp4", "nén còn 25 mb 720p", "tool:compress-video size=25 height=720"),
            ("a.jpg", "1:1", "tool:crop-ratio ratio=1:1"),
            ("a.jpg", "cắt 21:9", "tool:crop-ratio ratio=custom custom=21:9"),
            ("a.mp4", "9:16", "tool:vertical ratio=9:16"),
            ("a.jpg", "phóng to 4x", "tool:upscale scale=4"),
            ("a.mp4", "phụ đề tiếng Anh", "tool:translate to=en"),
            ("a.mp4", "lồng tiếng Pháp", "tool:dub to=fr"),
            ("a.srt", "dịch tiếng Nhật", "tool:translate to=ja"),
        ] {
            assert_eq!(first(file, text), expected, "{text}");
        }
        assert!(names("a.mp4", "sang mp3").iter().take(3).any(|n| n == "tool:extract-audio format=mp3"), "{:?}", names("a.mp4", "sang mp3"));
        // Số không hợp thì không điền.
        assert_eq!(Hints { kilobytes: Some(1.0), ..Default::default() }.options("compress-image", &[]), []);
    }

    #[test]
    fn conversions_are_found_by_format() {
        for (file, text) in [("a.png", "jpg"), ("a.wav", "sang mp3"), ("a.docx", "pdf"), ("a.epub", "mobi")] {
            let found = names(file, text);
            assert!(found[0].starts_with("preset:"), "{text}: {found:?}");
        }
    }

    #[test]
    fn mistakes_and_nonsense() {
        assert_eq!(first("a.jpg", "watermrak"), "");
        assert_eq!(first("a.jpg", "watermak"), "tool:add-logo");
        assert!(names("a.jpg", "zzzzqq").is_empty());
        assert!(names("a.jpg", "webp").iter().all(|n| n.starts_with("preset:")));
        assert!(nearly(&['a', 'b'], &['a', 'b', 'c']) && nearly(&['a', 'x'], &['a', 'b']) && !nearly(&['a'], &['b', 'c', 'd']));
    }

    #[test]
    fn habits_come_first() {
        let selection = Selection::of(&["a.jpg"]);
        let list = entries(&selection, &Settings::defaults());
        let mut habits = Habits::default();
        assert_eq!(search(&list, "", &habits, "jpg", true)[0].key(), list[0].key());
        habits.add("jpg", "tool:qr");
        assert_eq!(search(&list, "", &habits, "jpg", true)[0].key(), "tool:qr");
        assert_ne!(search(&list, "", &habits, "mp4", true)[0].key(), "tool:qr");
        // Chưa gõ gì mà đang chọn file thì không kể việc của ứng dụng.
        assert!(search(&list, "", &habits, "jpg", true).iter().all(|e| !matches!(e.target, Target::App(_))));
        assert!(!search(&entries(&Selection::default(), &Settings::defaults()), "", &habits, "", false).is_empty());
    }

    #[test]
    fn every_tool_named_in_the_word_list_exists() {
        WORDS.iter().for_each(|(id, words)| {
            assert!(tools::TOOLS.iter().any(|t| t.id == *id), "{id}");
            assert_eq!(fold(words), *words);
        });
        for (key, words) in LOCAL {
            assert!(tools::TOOLS.iter().any(|t| t.id == *key) || APPS.iter().any(|a| a.arguments.join(" ") == *key), "{key}");
            // Cột Indonesia và Bồ Đào Nha phải viết không dấu.
            assert!(words[..2].iter().all(|w| fold(w) == **w), "{key}");
        }
        let defaults = Settings::defaults();
        for file in ["a.jpg", "a.mp4", "a.srt", "a.mp3"] {
            let selection = Selection::of(&[file]);
            // Mọi lựa chọn điền sẵn đều phải là lựa chọn thật của công cụ.
            for text in ["nen 200kb 720p", "nen 8mb", "1:1 4x", "21:9", "phu de tieng anh", "tieng viet mp3", "tieng nhat"] {
                for entry in search(&entries(&selection, &defaults), text, &Habits::default(), "", true) {
                    let Target::Tool(tool) = entry.target else { continue };
                    let fields = fc_tools::fields(tool.id, &[]).unwrap();
                    let mut values = fc_tools::Values::defaults(&fields);
                    entry.options.iter().for_each(|(key, value)| values.set(&fields, key, value).unwrap());
                }
            }
        }
    }
}
