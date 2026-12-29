//! Các câu dùng nhiều trong giao diện, bằng tiếng Anh và tiếng Việt; ngôn ngữ khác nằm ở `fc_model::lang`.

use fc_engine::JobError;
use fc_model::lang::tr;
use fc_model::{Category, PostAction};

macro_rules! texts {
    ($($name:ident: $english:literal, $vietnamese:literal;)*) => {
        #[derive(Clone, Copy, Debug)]
        #[cfg_attr(not(windows), allow(dead_code))]
        pub enum T { $($name),* }

        pub fn t(text: T) -> &'static str {
            match text { $(T::$name => tr($english, $vietnamese)),* }
        }
    };
}

texts! {
    Settings: "Settings", "Cài đặt";
    Cancel: "Cancel", "Huỷ";
    CancelAll: "Cancel all", "Huỷ tất cả";
    Close: "Close", "Đóng";
    Save: "Save", "Lưu";
    FilesToConvert: "Files to convert", "File cần chuyển đổi";
    InQueue: "In queue", "Đang chờ";
    Reading: "Reading", "Đang đọc";
    Converting: "Converting", "Đang chuyển đổi";
    Done: "Done", "Hoàn thành";
    Failed: "Failed", "Lỗi";
    ShowInFolder: "Show in folder", "Mở thư mục";
    Remaining: "left", "còn lại";
    ClosingIn: "Closing in", "Tự đóng sau";
    KeepOpen: "Keep open", "Giữ cửa sổ";
    AllDone: "All conversions are done.", "Đã chuyển đổi xong tất cả.";
    SomeFailed: "Some conversions failed.", "Một số file bị lỗi.";
    DropHere: "Drop files here", "Kéo thả file vào đây";
    ChooseFiles: "Choose files...", "Chọn file...";
    ConvertWith: "Convert with", "Chuyển đổi bằng";
    Convert: "Convert", "Chuyển đổi";
    ConvertMore: "Convert more...", "Chuyển thêm...";
    Clear: "Clear", "Xoá danh sách";
    Tools: "Tools", "Công cụ";
    NoCompatiblePreset: "No preset accepts all of these files.", "Không có preset nào nhận tất cả các file này.";
    ContextMenu: "Explorer context menu", "Menu chuột phải trong Explorer";
    ContextMenuOn: "Enabled. Right-click files in Explorer and pick Ctrl-Alt-Kit.",
        "Đang bật. Chuột phải vào file trong Explorer rồi chọn Ctrl-Alt-Kit.";
    ContextMenuHidden: "Enabled, but Windows 11 keeps it under Show more options.",
        "Đang bật, nhưng Windows 11 đang để trong Show more options.";
    MoveToTop: "Show it in the first menu", "Đưa ra menu đầu tiên";
    MoveToTopHint: "Windows asks for administrator permission once.", "Windows sẽ hỏi quyền quản trị một lần.";
    CaptureTitle: "Screen capture and recording", "Chụp và quay màn hình";
    ToolbarStart: "Turn on the hidden toolbar", "Bật thanh chụp ẩn";
    ToolbarStop: "Turn off the hidden toolbar", "Tắt thanh chụp ẩn";
    ToolbarOn: "On. Move the mouse to the top edge of the screen.",
        "Đang bật. Đưa chuột lên mép trên màn hình để hiện ra.";
    ToolbarOff: "The hidden toolbar and its shortcuts are off.", "Thanh chụp ẩn và phím tắt đang tắt.";
    ToolbarStartup: "Turn it on when Windows starts", "Tự bật cùng Windows";
    CutTitle: "Cut and merge without re-encoding", "Cắt và ghép không mã hoá lại";
    Cut: "Cut...", "Cắt...";
    Merge: "Merge...", "Ghép...";
    ImageEditor: "Image editor", "Chỉnh sửa ảnh";
    ScreenRecorder: "Screen recorder", "Quay màn hình";
    ContextMenuOff: "Not enabled.", "Chưa bật.";
    Enable: "Enable", "Bật";
    Disable: "Disable", "Tắt";
    Presets: "Presets", "Preset";
    Application: "Application", "Ứng dụng";
    New: "New", "Mới";
    Duplicate: "Duplicate", "Nhân bản";
    Delete: "Delete", "Xoá";
    Import: "Import...", "Nhập...";
    Export: "Export...", "Xuất...";
    ExportAll: "Export all...", "Xuất tất cả...";
    MoveUp: "Move up", "Đưa lên";
    MoveDown: "Move down", "Đưa xuống";
    NewPreset: "New preset", "Preset mới";
    NoPresetSelected: "No preset selected", "Chưa chọn preset";
    Name: "Name", "Tên";
    Folder: "Folder", "Thư mục";
    FolderHint: "optional, use / for subfolders", "không bắt buộc, dùng / cho thư mục con";
    OutputFormat: "Output format", "Định dạng đầu ra";
    InputFormats: "Input formats", "Định dạng đầu vào";
    Quality: "Quality", "Chất lượng";
    Scale: "Scale", "Tỉ lệ";
    Rotation: "Rotation", "Xoay";
    NoRotation: "None", "Không";
    RotateLeft: "90° left", "90° trái";
    RotateHalf: "180°", "180°";
    RotateRight: "90° right", "90° phải";
    PowerOfTwo: "Fit in the largest power of 2 square", "Thu vừa ô vuông luỹ thừa của 2";
    MaximumSize: "Maximum size (px, 0 = none)", "Kích thước tối đa (px, 0 = không giới hạn)";
    Audio: "Audio", "Âm thanh";
    EnableAudio: "Keep audio", "Giữ âm thanh";
    EncodingSpeed: "Encoding speed", "Tốc độ mã hoá";
    EncodingSpeedHint: "Slower gives a smaller file at the same quality.", "Càng chậm thì file càng nhỏ, chất lượng như nhau.";
    Bitrate: "Bitrate", "Bitrate";
    Encoding: "Encoding", "Mã hoá";
    Channels: "Channels", "Số kênh";
    SameAsInput: "Same as input", "Như file gốc";
    Mono: "Mono", "Mono";
    Stereo: "Stereo", "Stereo";
    Variable: "Variable bitrate (VBR)", "Bitrate biến đổi (VBR)";
    Constant: "Constant bitrate (CBR)", "Bitrate cố định (CBR)";
    FramesPerSecond: "Frames per second", "Khung hình mỗi giây";
    CustomCommand: "Custom ffmpeg arguments", "Tham số ffmpeg tuỳ chỉnh";
    CustomCommandHint: "Replaces all settings above.", "Thay thế mọi thiết lập phía trên.";
    FileNameTemplate: "Output file name", "Tên file đầu ra";
    Example: "Example", "Ví dụ";
    InvalidTemplate: "This template gives an invalid path.", "Mẫu này tạo ra đường dẫn không hợp lệ.";
    TemplateHelp: "(p) input folder   (f) file name   (F) FILE NAME   (i) input type   (o) output type\n(d0) parent folder, (d1) its parent...   (n:i) page number   (n:c) page count\n(d:yyyy-MM-dd) date   (p:d) Documents   (p:m) Music   (p:v) Videos   (p:p) Pictures",
        "(p) thư mục gốc   (f) tên file   (F) TÊN FILE   (i) loại đầu vào   (o) loại đầu ra\n(d0) thư mục chứa, (d1) thư mục trên đó...   (n:i) số trang   (n:c) tổng số trang\n(d:yyyy-MM-dd) ngày   (p:d) Documents   (p:m) Music   (p:v) Videos   (p:p) Pictures";
    AfterConversion: "After a successful conversion, the input file is", "Khi chuyển đổi thành công, file gốc sẽ";
    ActionKeep: "kept", "được giữ nguyên";
    ActionArchive: "moved to an archive folder", "chuyển vào thư mục lưu trữ";
    ActionDelete: "moved to the Recycle Bin", "chuyển vào Thùng rác";
    ArchiveFolder: "Conversion Archives", "Lưu trữ chuyển đổi";
    Language: "Language", "Ngôn ngữ";
    LanguageAuto: "Same as Windows", "Theo Windows";
    ExitWhenDone: "Close the window when all conversions succeed", "Tự đóng cửa sổ khi chuyển đổi thành công hết";
    ExitDelay: "Delay before closing (seconds)", "Thời gian chờ trước khi đóng (giây)";
    MaxSimultaneous: "Simultaneous video and audio conversions", "Số video/âm thanh chuyển đổi cùng lúc";
    MaxSimultaneousHint: "Images always use all CPU cores.", "Ảnh luôn dùng hết các nhân CPU.";
    Automatic: "Automatic", "Tự động";
    CopyToClipboard: "Copy converted files to the clipboard", "Chép các file đã chuyển đổi vào clipboard";
    HardwareAcceleration: "Hardware acceleration (MP4, MKV, MOV)", "Tăng tốc phần cứng (MP4, MKV, MOV)";
    HardwareHint: "Much faster, but larger files than CPU encoding at the same quality.",
        "Nhanh hơn nhiều, nhưng file lớn hơn so với mã hoá bằng CPU ở cùng chất lượng.";
    Off: "Off (CPU)", "Tắt (CPU)";
    RestoreDefaults: "Restore default presets", "Khôi phục preset mặc định";
    RestoreDefaultsHint: "Adds back missing default presets. Your presets are kept.",
        "Thêm lại các preset mặc định còn thiếu. Preset của bạn được giữ nguyên.";
    DuplicateName: "Two presets have the same name:", "Có hai preset trùng tên:";
    EmptyName: "A preset has no name.", "Có preset chưa đặt tên.";
    CannotLoadSettings: "Cannot read your settings file. The defaults are shown; saving will replace it.",
        "Không đọc được file thiết lập. Đang hiện giá trị mặc định; nếu lưu sẽ thay thế file đó.";
    CategoryAudio: "Audio", "Âm thanh";
    CategoryVideo: "Video", "Video";
    CategoryImage: "Images", "Hình ảnh";
    CategoryAnimated: "Animated images", "Ảnh động";
    CategoryDocument: "Documents", "Tài liệu";
    CategoryBook: "E-books and text", "Sách và file chữ";
    BookPageSize: "Page size for books", "Khổ trang sách";
    BookTextSize: "Text size for books", "Cỡ chữ sách";
    ReaderScreen: "E-reader", "Máy đọc sách";
    CategoryMisc: "Other", "Khác";
    ErrorCanceled: "Canceled.", "Đã huỷ.";
    ErrorFfmpeg: "ffmpeg.exe was not found. Put it next to CtrlAltKit.exe or add it to PATH.",
        "Không tìm thấy ffmpeg.exe. Hãy đặt nó cạnh CtrlAltKit.exe hoặc thêm vào PATH.";
    ErrorIncompatible: "This input type cannot be converted to the preset's output type.",
        "Không thể chuyển loại file này sang định dạng đầu ra của preset.";
    ErrorInputMissing: "The input file does not exist.", "File gốc không tồn tại.";
    ErrorOutputPath: "Invalid output path:", "Đường dẫn đầu ra không hợp lệ:";
    ErrorFolder: "Cannot create the output folder:", "Không tạo được thư mục đầu ra:";
    ErrorOffice: "This document needs Microsoft Office. Missing:", "Tài liệu này cần Microsoft Office. Còn thiếu:";
    ErrorCda: "Audio CD extraction is not supported.", "Chưa hỗ trợ trích xuất đĩa CD âm thanh.";
    ErrorNoOutput: "The output file was not created.", "Không tạo được file đầu ra.";
    ErrorInUse: "Another program is using this file. Close it there, then try again.",
        "File đang được chương trình khác dùng. Hãy đóng ở đó rồi thử lại.";
    ErrorDiskFull: "The disk is full. Free some space, then try again.", "Ổ đĩa đã đầy. Hãy dọn bớt rồi thử lại.";
    ErrorProtected: "This book is protected against copying (DRM) or by a password, so it cannot be converted.", "Sách này bị khoá bản quyền (DRM) hoặc có mật khẩu nên không chuyển đổi được.";
    ErrorNoText: "This document has no text; it is probably a scan. Use the OCR tool first.", "Tài liệu này không có chữ, có lẽ là bản quét. Hãy dùng công cụ OCR trước.";
    ErrorBookKind: "This kind of e-book is not supported yet:", "Chưa đọc được loại sách này:";
    ErrorBookDamaged: "This file is damaged or is not a book:", "File bị hỏng hoặc không phải là sách:";
    ErrorBrowser: "Microsoft Edge is needed to make a PDF from a book, but it was not found.", "Cần Microsoft Edge để làm PDF từ sách nhưng không tìm thấy.";
    ErrorNoSound: "There is no sound in this file.", "File này không có tiếng.";
    ErrorPostAction: "Converted, but the input file could not be moved:", "Đã chuyển đổi, nhưng không di chuyển được file gốc:";
}

pub fn error(error: &JobError) -> String {
    match error {
        JobError::Canceled => t(T::ErrorCanceled).into(),
        JobError::FfmpegNotFound => t(T::ErrorFfmpeg).replace(".exe", std::env::consts::EXE_SUFFIX),
        JobError::IncompatibleInput => t(T::ErrorIncompatible).into(),
        JobError::InputNotFound => t(T::ErrorInputMissing).into(),
        JobError::InvalidOutputPath(path) => format!("{} {path}", t(T::ErrorOutputPath)),
        JobError::CannotCreateFolder(path) => format!("{} {path}", t(T::ErrorFolder)),
        JobError::OfficeNotInstalled(app) => format!("{} {app}", t(T::ErrorOffice)),
        JobError::CdaNotSupported => t(T::ErrorCda).into(),
        JobError::OutputMissing => t(T::ErrorNoOutput).into(),
        JobError::NoSound => t(T::ErrorNoSound).into(),
        JobError::InputInUse => t(T::ErrorInUse).into(),
        JobError::DiskFull => t(T::ErrorDiskFull).into(),
        JobError::Protected => t(T::ErrorProtected).into(),
        JobError::NoText => t(T::ErrorNoText).into(),
        JobError::BookNotSupported(what) => format!("{} {what}", t(T::ErrorBookKind)),
        JobError::BookDamaged(why) => format!("{} {why}", t(T::ErrorBookDamaged)),
        JobError::BrowserNotFound => t(T::ErrorBrowser).replace("Microsoft Edge", if cfg!(windows) { "Microsoft Edge" } else { "Google Chrome / Microsoft Edge" }),
        JobError::PostAction(message) => format!("{} {message}", t(T::ErrorPostAction)),
        JobError::Other(message) => message.clone(),
    }
}

pub fn category(category: Category) -> &'static str {
    t(match category {
        Category::Audio => T::CategoryAudio,
        Category::Video => T::CategoryVideo,
        Category::Image => T::CategoryImage,
        Category::AnimatedImage => T::CategoryAnimated,
        Category::Document => T::CategoryDocument,
        Category::Book => T::CategoryBook,
        Category::Misc => T::CategoryMisc,
    })
}

pub fn post_action(action: PostAction) -> &'static str {
    t(match action {
        PostAction::None => T::ActionKeep,
        PostAction::MoveInArchiveFolder => T::ActionArchive,
        PostAction::Delete => T::ActionDelete,
    })
}
