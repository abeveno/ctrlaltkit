<p align="center"><img src="assets/logo.png" width="420" alt="Ctrl-Alt-Kit"></p>

# Ctrl-Alt-Kit

[English](README.md) · **Tiếng Việt** · [Bahasa Indonesia](README.id.md) · [Português](README.pt-BR.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [简体中文](README.zh-Hans.md) · [繁體中文](README.zh-Hant.md)

Bộ công cụ trong menu chuột phải của Windows Explorer: bấm phải vào file hoặc thư mục, chọn việc cần làm. Gồm chuyển đổi và
nén file (viết lại bằng Rust từ [Tichau/FileConverter](https://github.com/Tichau/FileConverter)), công cụ theo từng loại
file, chụp và quay màn hình kiểu FastStone Capture, cắt ghép video không mã hoá lại kiểu LosslessCut, trình xem cho hầu hết mọi loại file, trình
quản lý file hai khung có FTP và SFTP, dòng lệnh SSH, trình sửa CSV, trình soạn thảo văn bản và mã, trình gỡ ứng dụng, VPN, khôi phục file đã xoá, cùng bộ gõ cho nhiều thứ tiếng, đổi phím, phím tắt, giữ máy thức và đổi tên hàng loạt kiểu PowerToys.

Trước bản 0.4.0 ứng dụng tên là File Converter (Rust). Bản mới cài đè lên bản cũ và giữ nguyên thiết lập. Vài tên bên trong
vẫn như cũ để cài đè được: `FileConverterShell.dll`, `FileConverterMenu.msix`, thư mục `%LOCALAPPDATA%\FileConverterRust`.

![Gõ điều muốn làm với các file đang chọn](docs/images/command.vi.gif)

| | |
|---|---|
| ![Trình xem](docs/images/viewer.vi.png) | ![Quản lý file](docs/images/files.vi.png) |
| Xem hầu hết mọi loại file | Quản lý file hai khung |
| ![Cửa sổ chính](docs/images/home.vi.png) | ![Thư mục tự làm việc](docs/images/watch.vi.png) |
| Mọi công cụ trong một cửa sổ | Thư mục tự làm việc |

Mọi việc chạy trên máy bạn; [trang quyền riêng tư](PRIVACY.md) (tiếng Anh) liệt kê từng kết nối mạng. Điểm mới của từng bản nằm trong
[nhật ký thay đổi](CHANGELOG.vi.md).

## Cài đặt

| File trong `release\` | Dành cho |
|---|---|
| `CtrlAltKit-<phiên bản>-setup.exe` | Cài cho người dùng hiện tại, không cần quyền quản trị. Bật sẵn menu chuột phải |
| `CtrlAltKit-<phiên bản>-portable.zip` | Giải nén rồi chạy. Thiết lập lưu ngay trong thư mục nhờ file `portable.txt` |

- Cần Windows 10 hoặc 11 bản 64 bit. ffmpeg đã có sẵn trong cả hai gói.
- Trên Windows 11, mục Ctrl-Alt-Kit hiện ngay ở menu chuột phải đầu tiên. Windows chỉ cho chương trình có định danh gói
  vào menu này, nên lúc bật có một hộp thoại UAC. Nếu từ chối, hoặc cài im lặng, mục vẫn có trong *Show more options*, và
  bật lại được bằng nút "Đưa ra menu đầu tiên" trong ứng dụng.
- Bản portable không tự bật menu chuột phải. Nếu bật (mục "Menu chuột phải trong Explorer"), hãy tắt trước khi xoá hoặc
  chuyển thư mục, vì Explorer nạp DLL từ đó.
- Chỉ một bản giữ được menu tại một thời điểm: bật ở bản này thì bản kia thôi giữ.
- Từ bản 0.16.0, nút *Cập nhật ngay* (trong *Cài đặt > Giới thiệu*, và ở cửa sổ chính khi có bản mới) tự tải, kiểm tra và cài bản mới hơn, giữ nguyên thiết lập.
- Cài im lặng: `setup.exe /S`, thêm `/D=C:\thư mục` ở cuối để đổi nơi cài. Gỡ im lặng: `Uninstall.exe /S` (giữ lại thiết lập, xoá mô hình AI đã tải).
- Các file chưa có chữ ký số nên SmartScreen có thể cảnh báo khi tải từ mạng về.

### Linux

Hai file, cùng một ứng dụng, cho máy 64 bit Intel/AMD có glibc 2.39 trở lên (Bazzite, Fedora 40, Ubuntu 24.04, Debian 13 trở lên):

| File | Dành cho |
|---|---|
| `CtrlAltKit-<phiên bản>-linux-x86_64.AppImage` | Một file duy nhất: cho quyền chạy rồi bấm đúp |
| `CtrlAltKit-<phiên bản>-linux-x86_64.tar.gz` | Giải nén, chạy `./install.sh`. Cài vào `~/.local`, không cần mật khẩu quản trị, hợp với hệ điều hành chỉ đọc như Bazzite. Gỡ bằng `./install.sh --remove` |

- Mục Ctrl-Alt-Kit có trong menu chuột phải của Dolphin (KDE), và trong mục *Tập lệnh* của Files (GNOME). Với AppImage, bật ở cuối cửa sổ chính.
- ffmpeg, phần chép lời và phần giải nén đã có sẵn trong gói. Chuyển file Office sang PDF cần LibreOffice; chuyển sách sang PDF cần Chrome,
  Chromium, Edge hoặc Brave. Bản Flatpak dùng được. Đọc chữ trong ảnh cần Tesseract: `brew install tesseract tesseract-lang`.
- Nút *Chụp mới* dùng hộp chụp màn hình của KDE hoặc GNOME. Mật khẩu máy chủ nằm trong KWallet hoặc GNOME Keyring.
- Chưa có: quay màn hình, thanh chụp, ghim ảnh, VPN, gỡ ứng dụng, khôi phục file, bộ gõ, đổi phím, giữ máy thức, thư mục tự làm việc, đặt làm
  ứng dụng mặc định, ảnh JPEG XL, Google Drive và các ứng dụng chat trừ Telegram.

### macOS

Bản cho máy Mac chip Apple (M1 trở lên, macOS 12 trở lên): `CtrlAltKit-<phiên bản>-macos-arm64.dmg`. GitHub Actions dịch và thử nó trên máy Mac
của GitHub; chưa ai báo đã dùng trên máy Mac của mình.

- Kéo ứng dụng vào *Applications* rồi mở. Ứng dụng chưa có chữ ký của Apple nên lần đầu macOS không cho mở: vào
  *Cài đặt hệ thống > Quyền riêng tư & Bảo mật*, bấm *Vẫn mở*.
- Bật *Menu chuột phải trong Finder* ở cuối cửa sổ chính để có mục *Tác vụ nhanh > Ctrl-Alt-Kit*; mục này mở ứng dụng với các file
  đang chọn.
- Chưa có: OCR, đọc bằng giọng của hệ thống, chuyển Excel, PowerPoint và Word đời cũ sang PDF, ghi JPEG XL, chụp và quay
  màn hình, và các phần chỉ dành cho Windows nêu ở mục Linux. Chuyển sách hay file Word thành PDF cần Google Chrome hoặc Microsoft Edge.

## Ngôn ngữ

Giao diện, menu chuột phải và bộ cài có 8 ngôn ngữ: Tiếng Anh, Tiếng Việt, Trung (Phồn thể), Trung (Giản thể), Indonesia, Bồ Đào Nha
(Brazil), Hàn và Nhật. Ứng dụng theo ngôn ngữ của Windows; đổi trong *Cài đặt > Ứng dụng > Ngôn ngữ*.

Ngôn ngữ còn quyết định ứng dụng đưa ra những gì: mô hình AI, giọng đọc, bộ đọc chữ, ứng dụng chat và những từ ô lệnh hiểu được. Ví dụ dùng tiếng Việt thì
có VieNeu-TTS và Zalo, dùng tiếng Indonesia thì có giọng Indonesia và WhatsApp, không thấy mô hình tiếng Việt.

Tiếng Anh và tiếng Việt nằm trong mã nguồn, các ngôn ngữ khác nằm ở `crates/fc-model/lang/*.po` (sửa được bằng Poedit) và
`installer/languages.nsh`. `cargo test -p fc-model` báo câu nào còn thiếu bản dịch.

## Ô lệnh

Chọn file trong Explorer, bấm `Ctrl + Alt + K` rồi gõ điều muốn làm: *nén*, *mp3*, *xoá nền*, *phụ đề*. Ô này chỉ liệt kê việc hợp với các file đó, việc hay
dùng đứng trước, gõ không dấu cũng hiểu. Không chọn file nào thì nó gợi ý việc làm được với ảnh hoặc chữ vừa chép.

Phím tắt dùng được khi thanh công cụ ẩn đang bật. Đổi phím trong cài đặt của thanh, hoặc dùng nút *Ô lệnh* trong cửa sổ chính.

## Xem file

Bấm phải vào file, chọn *Xem*. Phím mũi tên để qua file khác trong thư mục, `F11` xem toàn màn hình, `F1` liệt kê các phím.

| Loại | Mở được |
|---|---|
| Ảnh | JPG, PNG, WebP, AVIF, HEIC, JPEG XL, JPEG 2000, JPEG XR, TIFF, GIF, BMP, TGA, PCX, PSD, XCF, KRA, ORA, PSP, DDS, EXR, HDR, DICOM, FITS, WSQ, DjVu, biểu tượng, ảnh đời cũ của Amiga, Atari, C64, Mac và nhiều loại khác |
| Ảnh RAW | CR2, CR3, NEF, ARW, DNG, RAF, ORF, RW2 và các máy khác |
| Bản vẽ | SVG, DXF, DWG, HP-GL, WMF, EMF; EPS và PostScript khi máy có Ghostscript |
| Tài liệu | PDF, EPUB, MOBI, AZW3, FB2, CBZ, CBR, Markdown, HTML, Word, Excel, CSV, PowerPoint |
| Phim, nhạc | Mọi thứ ffmpeg đọc được, và MIDI |
| Khác | Phông chữ, danh sách trong file nén, chữ ở mọi bảng mã, byte của file bất kỳ |

Phần đọc định dạng là của dự án này hoặc mã nguồn mở; plugin của IrfanView là mã đóng nên không dùng. Chưa mở được: MrSID, ECW, CGM,
JPM, FPX. Ảnh RAW thường hiện ảnh mà máy ảnh lưu sẵn bên trong. Word và PowerPoint hiện đúng cách trình bày khi máy có Microsoft
Office, không có thì chỉ hiện chữ.

**Bấm đúp để mở.** Trong *Cài đặt > Mở mặc định*, tích những loại file muốn mở bằng trình xem rồi bấm *Áp dụng*. Loại nào đang có
chương trình mặc định khác thì Windows bắt bạn tự xác nhận: bấm *Mở Cài đặt Windows*, bấm vào đuôi file rồi chọn Ctrl-Alt-Kit. (Chỉ có
trên Windows.)

## Quản lý file

Bấm *Quản lý file* ở cửa sổ chính, hoặc bấm phải vào thư mục. Hai khung trái phải, mỗi khung có nhiều thẻ.

| Phím | Việc |
|---|---|
| F3, F4 | Xem, sửa |
| F5, F6 | Chép, chuyển sang bên kia |
| F7, F8 | Tạo thư mục, bỏ vào Thùng rác |
| Alt + F5, Alt + F9 | Nén, giải nén |
| Ctrl + M, Ctrl + Q, Alt + F7 | Đổi tên hàng loạt, xem nhanh, tìm file |

File nén mở ra như thư mục; muốn sửa file bên trong thì chép ra trước. Chưa kéo file ra Explorer được (dùng Ctrl + C,
Ctrl + V).

### FTP và SFTP

Bấm `Ctrl + F` hoặc hình quả địa cầu cạnh các ổ đĩa. Chọn máy chủ đã lưu, hoặc gõ địa chỉ như `sftp://ten@example.com/thu-muc`. Máy chủ mở ra trong một bên như thư mục: chép bằng F5, đổi tên, tạo
thư mục, xoá, đổi quyền. F4 mở file bằng trình soạn thảo của bạn, lưu xong ứng dụng hỏi có gửi trả lên không.

- Kiểu kết nối: SFTP (SSH), FTP qua TLS, và FTP thường (không mã hoá).
- Tài khoản mã hoá theo tài khoản Windows của bạn. Nút *Bảo vệ* đặt thêm mật khẩu chính; quên thì không ai lấy lại được.
- Xoá trên máy chủ là mất hẳn, vì máy chủ không có Thùng rác.
- So sánh, nén, đổi tên hàng loạt và tìm kiếm chỉ dùng được với file trên máy này.

## Dòng lệnh SSH

Nút *Dòng lệnh (SSH)* ở cửa sổ chính, hoặc `CtrlAltKit.exe --ssh ten@example.com`. Dùng chung danh sách máy chủ với trình quản lý file.

- SSH, Telnet, TCP thô và cổng COM, mỗi kết nối một thẻ. Nút *File trên máy chủ này* mở đúng máy chủ đó trong trình quản lý file.
- Đăng nhập bằng mật khẩu, khoá của PuTTY (`.ppk`) hay OpenSSH, Pageant hoặc ssh-agent. Đi qua được máy chủ trung gian, và chuyển tiếp cổng.
- Như PuTTY: bôi đen là chép, bấm phải là dán; tắt được trong *Cài đặt*. Dán nhiều dòng thì hỏi trước.
- *Lấy từ PuTTY* chép các phiên đã lưu sang. PuTTY không lưu mật khẩu nên không có mật khẩu để chép.

## Khôi phục file đã xoá

Nút *Khôi phục file đã xoá* ở cửa sổ chính (chỉ có trên Windows). **Ngừng dùng ổ đó trước**: file mới có thể ghi đè lên file bị mất, nên ứng dụng không cho lưu vào chính ổ đang cứu.

| | Quét nhanh | Quét sâu |
|---|---|---|
| Tìm được | File đã xoá trên NTFS, FAT, exFAT | File nhận ra theo nội dung, cả trên ổ đã format hoặc bị hỏng |
| Tên và thư mục | Còn | Mất |
| Thời gian | Vài giây tới vài phút | Ổ lớn mất vài giờ |
| Cần | Không cần gì | [PhotoRec](https://www.cgsecurity.org/wiki/PhotoRec) 7.2, tải 27 MB |

*Còn nguyên* nghĩa là chỗ đó hiện chưa file nào dùng; bấm vào file để xem nội dung trước khi lưu. Ổ SSD thường tự xoá sạch dữ liệu đã bỏ sau vài phút, khi đó không gì lấy lại được.
Đọc ổ đĩa cần quyền quản trị. File ảnh đĩa (`.dd`, `.img`) thì không.

## Sửa file CSV

Bấm phải vào file CSV hoặc TSV rồi chọn *Xem, sửa bảng...*. Ứng dụng tự nhận dấu ngăn cột và bảng mã, lưu lại đúng như cũ, và ô nào bạn không đụng tới thì giữ nguyên từng chữ: không mất số 0 ở đầu,
không đổi kiểu ngày.

- Lọc theo cột bằng mũi tên ở đầu cột, sắp xếp, tìm và thay bằng biểu thức chính quy. Tổng và trung bình của các ô đang chọn hiện ở dưới.
- Chèn, xoá, di chuyển, đổi tên, tách cột; bỏ dòng trùng hoặc dòng trống; đổi chữ hoa chữ thường. Việc nào cũng hoàn tác được.
- Lưu sang dấu ngăn hoặc bảng mã khác, hay xuất ra Excel, JSON, Markdown, HTML. Xem các phím tắt trong menu *Xem*.

## Soạn thảo văn bản và mã

Nút *Soạn thảo* ở cửa sổ chính, hoặc F4 trong trình quản lý file. Cách dùng như Notepad++: mở nhiều tab, đóng cửa sổ rồi mở lại vẫn còn các file đang mở và cả chữ chưa lưu.

- Tô màu nhiều ngôn ngữ lập trình, gấp mã, danh sách hàm, cây thư mục, bản đồ thu nhỏ, dò ngoặc, gợi ý từ.
- Nhiều con trỏ (Ctrl + bấm), chọn theo cột (Alt + kéo), dời và sắp xếp dòng, đánh dấu dòng, chú thích, macro đặt tên và chạy lại được.
- Tìm và thay trong file, trong mọi file đang mở hoặc trong cả thư mục, có biểu thức chính quy.
- So sánh hai file cạnh nhau, hoặc file với bản đã lưu. Chia đôi cửa sổ để xem hai file.
- Tự nhận và giữ nguyên bảng mã, kiểu xuống dòng: UTF-8, UTF-16 và các bảng mã cũ. Trình bày lại JSON, XML, đổi Base64, tính mã băm.
- File được Windows bảo vệ vẫn lưu được sau khi bạn cho phép quyền quản trị.

Không dùng được plugin của Notepad++. Muốn bấm đúp vào file chữ, file mã là mở ra ở đây thì đánh dấu trong *Cài đặt > Mở mặc định*.

## Gỡ ứng dụng

Nút *Gỡ ứng dụng* ở cửa sổ chính (chỉ có trên Windows) liệt kê ứng dụng desktop và ứng dụng Store, kèm dung lượng và ngày cài. Chọn một hay nhiều cái: bộ gỡ của chính ứng dụng chạy trước, sau đó bạn
thấy những gì còn sót và chọn thứ cần dọn. Chỗ do ứng dụng tự khai thì được đánh dấu sẵn; thứ chỉ trùng tên thì không, vì thường là cài đặt của bạn. Thư mục vào Thùng rác, khoá registry được lưu ra
một file, bấm đúp là trả lại.

## VPN

Nút *VPN* ở cửa sổ chính (chỉ có trên Windows) nối qua OpenVPN và WireGuard. Thêm file `.ovpn` hoặc `.conf` mà công ty hay nhà cung cấp đưa cho bạn, hoặc dùng gói Surfshark đang có.

**Surfshark**: dùng trang *Manual setup* của chính Surfshark, chỉ làm một lần. Với WireGuard thì chép khoá ứng dụng hiện ra vào trang đó; với OpenVPN thì chép tên và mật khẩu ở trang đó sang. Sau đó chọn nước rồi bấm *Nối*.
Không có Dausos và IKEv2, hai giao thức còn lại trong ứng dụng Surfshark, và cũng không có các phần thêm như CleanWeb.

- Lần nối đầu tiên tải OpenVPN (6 MB) hoặc WireGuard (3 MB). Mỗi lần bật VPN, Windows hỏi quyền quản trị.
- *Chặn Internet nếu VPN bị đứt* chặn mọi thứ đi ngoài VPN và giữ nguyên tới khi bạn bỏ chặn.
- Đóng cửa sổ thì VPN vẫn nối; biểu tượng cạnh đồng hồ cho biết trạng thái và ngắt được.
- Những dòng trong cấu hình chạy chương trình hoặc đổi thứ khác trong Windows bị bỏ đi, ứng dụng cho biết là dòng nào.

Đừng chạy cùng lúc với ứng dụng VPN khác. Dự án này không liên quan tới Surfshark, OpenVPN Inc. hay WireGuard.

## Đổi tên hàng loạt

Bấm phải vào file hoặc thư mục rồi chọn *Đổi tên hàng loạt...*, hoặc bấm `Ctrl + M` trong trình quản lý file. Tên mới hiện ra hết trước khi đổi, và nút
*Hoàn tác* trả lại tên cũ.

- Tìm và thay, dùng biểu thức chính quy được, trong tên, trong đuôi hoặc cả hai.
- Ghép tên từ các mã: `[N]` tên cũ, `[C]` số thứ tự, `[P]` tên thư mục, `[YMD]` ngày. Mã của PowerRename như `$YYYY` và `${start=1,padding=3}` cũng dùng được.
- Ngày lấy từ file hoặc từ lúc chụp ảnh. Đổi được chữ hoa, chữ thường, và làm cả với những gì nằm trong thư mục.

## Bộ gõ

*Cài đặt > Bộ gõ* (chỉ có trên Windows). Kiểu gõ của ngôn ngữ đang dùng hiện trước, các thứ tiếng khác gấp lại bên dưới.

| Ngôn ngữ | Kiểu gõ | Ví dụ | Cần tải |
|---|---|---|---|
| Tiếng Việt | Telex, VNI, VIQR, Telex giản lược | `tieengs Vieetj` → tiếng Việt | Không |
| Tiếng Hàn | Bàn phím 2 bộ | `dkssud` → 안녕 | Không |
| Tiếng Bồ Đào Nha | Dấu đi sau chữ | `n~ao` → não | Không |
| Tiếng Nhật | Romaji | `nihongo` → 日本語 | 92 MB |
| Trung giản thể | Bính âm | `nihao` → 你好 | 16 MB |
| Trung phồn thể | Chú âm | `su3cl3` → 你好 | 5 MB |

- Bấm `Ctrl + Shift` hoặc bấm biểu tượng cạnh đồng hồ để bật tắt. Đổi phím khác được; tiếng Hàn mặc định là Alt phải, tiếng Trung là Shift, tiếng Nhật là Ctrl + Phím cách.
- Cách gõ tiếng Việt theo UniKey và EVKey. Mã nguồn là của dự án này.
- Tiếng Nhật: phím cách để đổi sang chữ Hán, mũi tên hoặc số để chọn, Enter để nhận, F7 thành katakana.
- *Gõ tắt* nhập được file của UniKey và EVKey.
- Hãy thoát bộ gõ khác trước khi bật. Bộ gõ không có tác dụng trong chương trình chạy bằng quyền quản trị.

## Bàn phím và giữ máy thức

*Cài đặt > Bàn phím* (chỉ có trên Windows):

- **Đổi một phím**: cho phím đó thành phím hay phím tắt khác, gõ một đoạn chữ, mở một thứ gì đó, hoặc không làm gì.
- **Thêm phím tắt**: giao việc cho một tổ hợp phím, trong mọi chương trình hoặc chỉ một chương trình. Việc đó có thể là bấm phím khác, gõ một đoạn chữ, mở chương
  trình, file hoặc trang web, hay chạy một tính năng của Ctrl-Alt-Kit như chụp lấy chữ trên màn hình.
- **Chuyển từ PowerToys sang**: nút *Lấy sang đây* chép phím và phím tắt từ Keyboard Manager, cùng Awake. Sau đó hãy tắt các mục ấy trong PowerToys để chỉ
  một chương trình đổi phím.

*Cài đặt > Giữ máy thức* không để máy tự ngủ: tới khi bạn tắt, trong một khoảng thời gian, hoặc tới một giờ trong ngày. Biểu tượng cạnh đồng hồ cho biết đang
giữ thức và bật tắt được.

Cả hai cần một chương trình nền nhỏ, tự chạy cùng Windows khi bạn còn dùng chúng. Windows không cho phím đã đổi có tác dụng ở màn hình khoá và trong chương trình
chạy bằng quyền quản trị.

## Sách điện tử

| Đọc được | Chuyển thành |
|---|---|
| EPUB, AZW3, MOBI, AZW, PRC, FB2, HTML, TXT, Markdown, CBZ, CBR, Word, PDF | EPUB, AZW3, MOBI, FB2, DOCX, HTML, TXT, PDF |

- Kindle: chọn AZW3 (MOBI cho máy đời cũ). Kobo, PocketBook, Boox, điện thoại và máy tính bảng: chọn EPUB.
- Sách khoá bản quyền (DRM) và sách KFX không đọc được. PDF quét từ giấy cần chạy công cụ OCR trước.
- PDF không ghi đâu là đoạn văn, nên ứng dụng đoán từ cách trình bày. Sách chữ thường đúng gần hết; trang có nhiều cột, bảng hay công thức
  thì nên xem lại. Hình vẽ bằng nét không giữ được, chỉ giữ ảnh.
- Sách thành PDF dùng Microsoft Edge; khổ trang và cỡ chữ chỉnh trong preset *To Pdf*.

## Công cụ theo loại file

Bấm phải vào file, chọn *Ctrl-Alt-Kit*, rồi nhóm công cụ. Mỗi công cụ mở một cửa sổ nhỏ để chọn cách làm và nhớ lựa chọn cho lần
sau. Kết quả luôn là file mới cạnh file gốc, trừ các mục ghi rõ "thay file gốc", "di chuyển" hoặc "Thùng rác". USB và ổ mạng không có Thùng rác, nên file ở đó được giữ lại. Cũng mở được từ
nút "Công cụ" ở màn hình chính sau khi kéo thả file hoặc thư mục vào.

| Bấm phải vào | Có thể làm |
|---|---|
| Ảnh | Tách nền\*, phóng nét\*, xoá vật thể\*, cắt khung 1:1, 4:5, 9:16, 16:9 (cắt bớt hoặc thêm nền mờ), đóng logo, nén về đúng số KB, lấy chữ (OCR), xoá EXIF và GPS |
| Video | Tách nhạc, tiếng ra MP3, M4A, WAV, FLAC hoặc giữ nguyên tiếng gốc, tạo phụ đề SRT\*, gắn phụ đề thẳng vào hình\*, chép lời\*, dịch phụ đề\*, lồng tiếng nhiều nhân vật\*, tách lời và nhạc\*, cắt khoảng lặng, đổi ngang sang dọc, chuẩn âm lượng -14 LUFS, trích khung hình làm thumbnail, tạo proxy, nén để gửi Zalo, làm video hợp với Telegram (dưới 2 GB, 4 GB hoặc 50 MB), lọc ồn |
| Âm thanh | Chép lời\*, phụ đề\*, dịch\*, lồng tiếng\*, tách lời và nhạc\*, lọc ồn, cắt khoảng lặng, chuẩn âm lượng, cắt đoạn |
| Phụ đề (SRT, VTT) | Dịch sang tiếng khác\* |
| PDF, Word | Gộp (kèm được ảnh), tách, nén, OCR bản scan thành PDF tìm được chữ, soi chính tả, đọc thành giọng nói, tạo audiobook\* |
| Sách điện tử | Tạo audiobook có chương và bìa\*, soi chính tả, đọc thành giọng nói |
| Excel, CSV | Xem và sửa CSV, gộp nhiều file, lọc dòng trùng, tách theo cột, vẽ nhanh biểu đồ (ảnh PNG và Excel sửa được) |
| File nén | Giải nén ngay, giải nén có tuỳ chọn (chọn file, mật khẩu, nơi giải nén), kiểm tra file nén có hỏng không |
| Thư mục | Tìm file trùng, xem gì chiếm ổ, xếp file theo ngày hoặc loại, tạo cây thư mục dự án, xuất danh sách file |
| File bất kỳ | Nén thành ZIP, 7Z, TAR.GZ, đưa lên Google Drive và copy link, tạo mã QR, đặt mật khẩu, so sánh hai file, gửi vào Zalo hoặc Telegram |

Tất cả chạy trên máy, không gửi file đi đâu, trừ "Đưa lên Google Drive". Ứng dụng hỏi github.com nhiều nhất mỗi ngày một lần xem có bản mới
không, tắt được ở *Cài đặt > Giới thiệu*. Những điều nên biết:

- **OCR** tiếng Việt cần thành phần "Đọc chữ tiếng Việt" (18 MB); tải rồi thì OCR trong phần chụp màn hình cũng dùng nó. Các
  ngôn ngữ khác dùng bộ đọc chữ của Windows, hoặc thành phần riêng của tiếng đó khi Windows không có. Riêng tiếng Hàn, thành phần tải thêm hay đặt sai dấu cách.
- **Tạo audiobook** dùng giọng AI tải thêm, chạy bằng CPU: máy 8 nhân đọc nhanh khoảng bốn đến năm lần tốc độ nói. Dừng giữa chừng thì phần
  đã đọc được giữ 14 ngày, chạy lại với cùng giọng là làm tiếp. Nên bấm "đọc thử" một phút để chọn giọng.
- **Đọc thành giọng nói** dùng giọng của Windows. Ứng dụng tự nhận ra ngôn ngữ của văn bản; văn bản tiếng Việt cần giọng Việt: *Cài đặt > Thời gian và ngôn ngữ > Giọng nói*.
- **Soi chính tả** tiếng Việt bắt âm tiết viết sai quy tắc và các cụm hay nhầm ("sử lý", "chia sẽ"), không bắt từ đúng chính tả nhưng
  dùng sai nghĩa. Các tiếng khác dùng từ điển của Windows; tiếng Nhật và tiếng Trung không có từ điển.
- **Bảng tính**: file mới chỉ có giá trị; công thức thành kết quả và màu sắc không chép theo.
- **Google Drive** cần Google Drive cho máy tính đã đăng nhập. Người khác chỉ mở được link khi file hoặc thư mục được chia sẻ.
- **Zalo** không nhận file từ chương trình khác, nên file được chép sẵn: chọn người nhận rồi bấm Ctrl+V. WhatsApp, LINE, KakaoTalk, WeChat cũng vậy, mỗi cái
  chỉ hiện ở ngôn ngữ của nước hay dùng nó. Telegram cần Telegram Desktop.
- **Đặt mật khẩu**: PDF thành PDF có mật khẩu; file khác thành ZIP mã hoá AES-256, mở bằng 7-Zip hoặc WinRAR. File gốc vẫn còn.
- **PDF bị khoá** quyền chỉnh sửa hoặc có mật khẩu thì không gộp, tách, nén được.

Chưa có: tóm tắt, và dịch cả tài liệu (mới dịch được lời thoại, phụ đề).

### Dịch phụ đề và lồng tiếng

*Dịch phụ đề* và *Lồng tiếng* nghe file, dịch, rồi hiện từng câu cho bạn duyệt: lời, người nói, giọng đọc và cách xưng hô. Những điều nên biết:

- **Bản dịch AI có lỗi**, nhất là tên riêng, câu đùa và xưng hô, nên hãy đọc lại trước khi đăng. Đặt "Tự xưng" và "gọi người kia" cho từng nhân vật rồi
  bấm *Dịch lại*; câu bạn đã tự sửa được giữ nguyên.
- **Câu quá dài** so với chỗ của nó được đánh dấu. Hãy tự viết ngắn lại, nếu không câu đó sẽ bị đọc rất nhanh.
- **Nam hay nữ** do ứng dụng đoán theo độ cao của giọng nên có thể sai. Xem lại ở khung nhân vật.
- **Giọng giống người nói gốc** chỉ có cho tiếng Việt và mặc định tắt. Chỉ dùng khi người đó đã cho phép.
- File lồng tiếng có ghi chú là đọc bằng giọng AI.
- Việc làm dở nằm trong thư mục `Dubbing` cạnh file thiết lập, giữ 7 ngày.

### Quy trình và công cụ đã ghim

Quy trình chạy nhiều công cụ nối nhau trên mọi file đang chọn và chỉ giữ kết quả cuối. Có sẵn *Ảnh sản phẩm* (tách nền, cắt vuông, đóng logo, nén
dưới 200 KB) và *Video dọc* (cắt khoảng lặng, đổi sang dọc, gắn phụ đề, chuẩn âm lượng). Sửa hoặc tạo quy trình riêng trong *Cài đặt > Quy trình*.
File mà một bước cần, như logo, chỉ hỏi một lần rồi nhớ. Preset chuyển đổi chưa dùng làm bước được.

Trong menu chuột phải, quy trình đứng đầu, sau những công cụ đã bấm *Ghim* trong cửa sổ của chúng.

### Thư mục tự làm việc

Trong *Cài đặt > Thư mục tự làm việc*, chọn một thư mục và một quy trình hoặc preset. Từ đó, file nào thả vào cũng tự được xử lý, kết quả nằm ở thư mục con
`Results` hoặc nơi bạn chọn. File có sẵn từ trước thì không đụng tới. Chương trình nền phải đang chạy; trang này cho biết nó có chạy không và cho nó chạy cùng
Windows được.

### Thành phần tải thêm

Công cụ có dấu \* cần mô hình AI, không kèm sẵn trong bộ cài. Tải và xoá trong *Cài đặt > Thành phần*, hoặc bấm "Tải về" ngay khi mở
công cụ lần đầu. Mọi thứ chạy trên máy (dùng CPU), không gửi file đi đâu. Trang đó chỉ liệt kê phần hợp với ngôn ngữ của ứng dụng, và những phần đã tải.

| Thành phần | Tải về | Dùng cho | Mô hình |
|---|---|---|---|
| Tách nền ảnh | 214 MB | Tách nền | BiRefNet lite |
| Phóng nét ảnh | 5 MB | Phóng to 2x, 3x, 4x | Real-ESRGAN |
| Xoá vật thể trong ảnh | 198 MB | Xoá vật thể | LaMa |
| Chép lời, mỗi nhóm tiếng một phần | 36 đến 43 MB | Phụ đề, chép lời | [tinyasr](https://github.com/dkaraush/tinyasr): Việt; Anh, Tây Ban Nha, Ý, Bồ Đào Nha; Trung; Nhật; Hàn; Indonesia, Mã Lai; Pháp, Đức; Nga, Ukraina; Thái |
| Chép lời, mọi ngôn ngữ | 557 MB | Phụ đề, chép lời | Whisper large-v3-turbo |
| Tách lời và nhạc | 64 MB | Tách giọng hát và nhạc | UVR MDX-Net Voc FT (tác giả không ghi giấy phép) |
| Đọc chữ, mỗi tiếng một phần | 13 đến 25 MB | OCR tiếng Việt, Indonesia, Bồ Đào Nha, Nhật, Hàn, Trung | Tesseract |
| Giọng đọc AI tiếng Việt | 227 MB | Audiobook tiếng Việt, 25 giọng ba miền | [VieNeu-TTS](https://github.com/pnnbao97/VieNeu-TTS) v3 Turbo |
| Giọng đọc AI đa ngôn ngữ | 115 MB | Audiobook tiếng Anh, Tây Ban Nha, Pháp, Hindi, Ý, Bồ Đào Nha, Trung; 32 giọng | [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M) |
| Giọng đọc AI Indonesia, Bồ Đào Nha, Hàn, Nhật, Anh | 383 MB | Audiobook và lồng tiếng, 10 giọng. Giấy phép OpenRAIL-M cấm một số cách dùng, như giả giọng người khác khi chưa được phép | [Supertonic 3](https://huggingface.co/supertone-oss-archive/supertonic-3) |
| Dịch: mô hình nhỏ | 1,3 GB | Dịch phụ đề, lồng tiếng | [Hy-MT3 1.8B](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF), chạy bằng llama.cpp |
| Dịch: mô hình lớn | 4,8 GB | Như trên, tự nhiên hơn; cần card đồ hoạ 8 GB | [Hy-MT3 7B](https://huggingface.co/tencent/Hy-MT3-7B-GGUF) |
| Nhận ra ai đang nói | 79 MB | Lồng tiếng, phụ đề có tên người nói; tối đa 8 người | [Nemotron 3 Diarization](https://huggingface.co/onnx-community/Nemotron-3-Diarization-ONNX) |
| Giọng giống người nói gốc | 70 MB | Lồng tiếng Việt | VieNeu-TTS v3 Turbo |

Các thành phần về ảnh, nhạc và giọng đọc dùng chung ONNX Runtime (tải 92 MB, còn 20 MB trên ổ đĩa), tự tải và tự xoá theo. Các thành phần nằm trong
thư mục `Components` cạnh file thiết lập. Mỗi file được kiểm tra bằng mã SHA-256; rớt mạng thì tải tiếp từ chỗ dở. Nếu máy báo thiếu
Microsoft Visual C++ Redistributable, cài tại <https://aka.ms/vs/17/release/vc_redist.x64.exe>.

### File nén

| Định dạng | Giải nén | Nén |
|---|---|---|
| ZIP, 7Z, TAR.GZ | Có, cả mật khẩu và file chia phần (ZIP, 7Z) | Có |
| RAR (từ bản 2.9 trở đi) | Có, cả mật khẩu và file chia phần | |
| TAR, GZ, BZ2, XZ, ZST, LZ4, LZMA và bản nén của TAR | Có | |
| ISO, CAB, CPIO, XAR, LZH, DEB, RPM | Có, nhờ công cụ sẵn có của Windows | |

Liên kết (symlink) trong file nén được bỏ qua và báo lại. File hỏng một phần thì vẫn lấy ra những gì còn đọc được.

## Chụp và quay màn hình

Thanh công cụ ẩn nằm giữa mép trên màn hình: tự trượt lên, chỉ còn một vạch xanh mảnh, và hiện lại khi đưa chuột chạm mép
đúng chỗ đó. Bản cài bật sẵn thanh này và cho chạy cùng Windows (bỏ chọn được lúc cài; cài im lặng thì không bật). Bật tắt
bằng nút "Bật thanh chụp ẩn" ở màn hình chính, hoặc mở bằng lối tắt "Chụp màn hình", `CtrlAltKit.exe --capture`.
Tự ẩn, độ trễ, nút trên thanh và phím tắt chỉnh trong menu ☰ của thanh hoặc biểu tượng ở khay.

| Phím mặc định | Việc |
|---|---|
| PrtSc | Toàn màn hình |
| Alt + PrtSc | Cửa sổ đang dùng |
| Shift + PrtSc | Cửa sổ hoặc đối tượng |
| Ctrl + PrtSc | Vùng chữ nhật |
| Ctrl + Alt + PrtSc | Cửa sổ cuộn |
| Ctrl + Alt + Shift + PrtSc | Chụp lại vùng vừa rồi |
| Ctrl + Shift + PrtSc | Quay màn hình |
| Ctrl + Shift + F10, Ctrl + Shift + F9, F5 | Khi quay: dừng, tạm dừng, phóng to |

Nếu FastStone Capture hoặc chương trình khác đang giữ các phím này, thanh công cụ sẽ báo; hãy thoát chương trình kia hoặc
đổi phím trong cài đặt.

- **Chụp**: thêm khoanh tự do, cỡ cố định, đọc chữ trong ảnh (OCR), chụp định kỳ, chọn màu, kính lúp, thước, ghim ảnh lên màn hình.
- **Chỉnh sửa ảnh**: chú thích, làm mờ, viền, đóng dấu, đổi cỡ, chỉnh màu; lưu ảnh hoặc PDF, in, gửi email, Word, Excel, PowerPoint.
- **Quay**: vùng, cửa sổ, toàn màn hình, chạy theo chuột hoặc chỉ ghi âm; tiếng máy và micro, webcam, làm nổi chuột, hẹn giờ.
  Hiện phím bấm trên video (mặc định tắt): chỉ phím tắt, hoặc mọi phím. Chọn "Mọi phím" thì mật khẩu bạn gõ cũng hiện ra.
  Quay dở mà máy tắt thì khôi phục được trong cửa sổ quay.
- **Cắt video**: bỏ đoạn, chú thích, phóng to, trang tiêu đề, đổi tốc độ; xuất MP4, WebM, GIF, MP3, M4A.

Chưa có so với FastStone Capture: máy quét, gửi FTP và OneNote, định dạng WMV và PCX, chữ uốn cong, công cụ nhân bản, vẽ
trực tiếp trong lúc quay.

## Cắt và ghép không mã hoá lại

Chọn video hoặc file âm thanh trong Explorer rồi bấm *Ctrl-Alt-Kit > Cắt không mã hoá lại...*, hoặc chọn từ hai file để có
*Ghép thành một file...*. Cũng mở được từ màn hình chính. Hình và tiếng được chép nguyên nên nhanh và không giảm chất lượng.

| Phím | Việc |
|---|---|
| Space, ← →, , . | Phát hoặc dừng, tua, từng khung hình |
| I, O | Đầu và cuối đoạn |
| B, Backspace | Tách đoạn, bỏ đoạn |
| E | Xuất |

Danh sách phím đầy đủ nằm ở menu "Phím tắt".

- **Đoạn cắt**: nhiều đoạn, nhãn, thẻ, hoàn tác; chia đều, ngẫu nhiên, tìm chỗ hình đen, chỗ im lặng, đổi cảnh, theo chương,
  phụ đề, keyframe; nhập và xuất danh sách.
- **Xuất**: từng đoạn, ghép các đoạn, hoặc bỏ các đoạn đã chọn; mẫu tên file, chương, đổi định dạng chứa.
- **Track**: bỏ, tách riêng, thêm từ file khác, ảnh bìa, thẻ, xoay hình không mã hoá lại.
- **Khác**: lưu khung hình thành ảnh, ghép nhiều file, tải video từ địa chỉ HTTP hoặc HLS, xem lại lệnh ffmpeg đã chạy.

Cắt không mã hoá lại chỉ bắt đầu được ở keyframe, nên đầu đoạn có thể sớm hơn chỗ chọn. Kiểu "smart" (thử nghiệm) mã hoá
lại riêng phần từ chỗ cắt tới keyframe kế tiếp. Các đoạn đang làm được tự lưu cạnh video thành `<tên>-proj.llc`, cùng kiểu file
dự án của LosslessCut. File gốc không bị sửa.

Chưa có so với LosslessCut: biểu thức JavaScript, HTTP API, bản đồ GPS, nhập từ DV Analyzer.

## Đóng gói

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

Cần [NSIS](https://nsis.sourceforge.io) 3 (script cũng tìm bản mà Tauri đã tải về, hoặc chỉ định bằng `-MakeNsis`). Số phiên
bản lấy từ `Cargo.toml`. Gói `FileConverterMenu.msix` cho menu Windows 11 cần `makeappx.exe` của Windows SDK. Các file chưa nén nằm trong `dist\`.

Script lấy `ffmpeg.exe` trong PATH, hoặc file chỉ định bằng `-Ffmpeg`. Đừng dùng bản 8.0.1 kèm File Converter gốc: bộ mã
hoá Theora của nó tạo video OGV vỡ hình. Script tự kiểm tra và cảnh báo lỗi này.

GitHub cũng dựng được các gói này bằng [windows.yml](.github/workflows/windows.yml); cách nối ký số nằm trong [docs/signing.md](docs/signing.md) (tiếng Anh).

## Dòng lệnh

```powershell
CtrlAltKit.exe --conversion-preset "To Mp3" --no-window a.wav b.flac
CtrlAltKit.exe --conversion-preset "To Mp4" --output-folder D:\ra --no-window phim.mkv
CtrlAltKit.exe --list-presets
CtrlAltKit.exe --capture-now region
CtrlAltKit.exe --cut phim.mp4 --segments doan.csv --cut-mode keyframe --no-window
CtrlAltKit.exe --merge a.mp4 b.mp4 --output ghep.mp4 --no-window
CtrlAltKit.exe --list-tools
CtrlAltKit.exe --tool crop-ratio --option ratio=9:16 --option mode=blur --no-window anh.jpg
CtrlAltKit.exe --list-components
CtrlAltKit.exe --install-component tinyasr-vi
CtrlAltKit.exe --remove-component tinyasr-vi
CtrlAltKit.exe --view anh.psd
CtrlAltKit.exe --command anh.jpg
CtrlAltKit.exe --default-apps
CtrlAltKit.exe --watch-folders
CtrlAltKit.exe --files C:\trai D:\phai
CtrlAltKit.exe --files C:\web sftp://ten@example.com/www
CtrlAltKit.exe --ssh ten@example.com:22
CtrlAltKit.exe --table ban-hang.csv
CtrlAltKit.exe --recover E:
CtrlAltKit.exe --text main.rs --line 120
CtrlAltKit.exe --uninstall
CtrlAltKit.exe --vpn cong-ty.ovpn
CtrlAltKit.exe --tool telegram-video --option account=free --no-window phim.mkv
CtrlAltKit.exe --rename C:\anh
CtrlAltKit.exe --keep-awake 90
CtrlAltKit.exe --help
```

## Cấu trúc

| Crate | Vai trò |
|---|---|
| `fc-model` | Preset, thiết lập (XML tương thích bản .NET), mẫu tên file, cây menu, bản dịch |
| `fc-engine` | Chuyển đổi và hàng đợi |
| `fc-capture` | Chụp, quay màn hình, chú thích ảnh, thanh công cụ (Win32) |
| `fc-book` | Đọc và ghi sách điện tử, lấy chữ từ PDF |
| `sea-g2p` | Đổi chữ tiếng Việt thành âm vị cho VieNeu-TTS (Apache-2.0, bản rút gọn) |
| `tinyasr` | Bộ chép lời nhẹ (Apache-2.0, bản chép bỏ phần AVX-512) |
| `fc-cut` | Cắt, ghép, sửa track không mã hoá lại; đọc file bằng ffmpeg |
| `fc-view` | Mở mọi loại file cho trình xem: ảnh, trang, chữ, bảng |
| `fc-files` | Chép, chuyển, so sánh, đổi tên và tìm file cho trình quản lý file |
| `fc-remote` | Kết nối SFTP, FTP, SSH, Telnet, cổng COM, và kho máy chủ có mã hoá |
| `fc-recover` | Tìm file đã xoá trên NTFS, FAT, exFAT; chạy PhotoRec |
| `fc-csv` | Đọc, sửa, ghi CSV mà không đổi chỗ chưa đụng tới |
| `fc-text` | Phần lõi của trình soạn thảo: văn bản, con trỏ, tô màu, tìm kiếm, so sánh |
| `fc-uninstall` | Liệt kê ứng dụng đã cài, chạy bộ gỡ và tìm thứ còn sót |
| `fc-vpn` | Đọc cấu hình OpenVPN và WireGuard, chạy hai động cơ đó và đặt luật tường lửa |
| `fc-keys` | Bắt phím: bộ gõ, đổi phím, phím tắt; giữ máy thức (Win32) |
| `fc-typing` | Phần lõi của bộ gõ: Telex, VNI, Hangul, romaji, bính âm, chú âm, đọc từ điển |
| `fc-tools` | Công cụ theo loại file: ảnh, video, tài liệu, bảng tính, thư mục, file nén, gửi và khoá; thành phần AI tải thêm |
| `fc-app` | `CtrlAltKit.exe`: giao diện egui và dòng lệnh |
| `fc-shell` | `FileConverterShell.dll`: menu chuột phải (`IExplorerCommand`) |

| Loại file | Cách xử lý |
|---|---|
| Ảnh | Rust; HEIC và RAW qua Windows (WIC); PSD và loại lạ qua ffmpeg |
| SVG | resvg |
| Video, âm thanh, ghi AVIF, HEIC và JPEG XL | ffmpeg (cạnh file exe hoặc trong PATH) |
| Đọc PDF | Windows.Data.Pdf, không cần Ghostscript |
| Word, Excel, PowerPoint | Microsoft Office đã cài trên máy; DOCX thành sách thì không cần |
| Sách điện tử | Rust; dàn trang PDF bằng Microsoft Edge |

Trừ bản portable, thiết lập nằm ở `%LOCALAPPDATA%\FileConverterRust\Settings.user.xml` (phần chụp và quay ở `Capture.json`, phần công cụ ở `Tools.json`, trình xem ở `View.json`, quản lý file ở `Files.json`, bàn phím và giữ máy thức ở `Keys.json`, đổi tên ở `Rename.json`, máy chủ ở `Servers.json` và `KnownServers.txt`, dòng lệnh ở `Terminal.json`, trình soạn thảo ở `Notepad.json` và thư mục `Notepad`, VPN ở `Vpn.json` cùng thư mục). Lần đầu chạy, thiết lập của bản .NET được đọc
sang nếu có; file của bản .NET không bao giờ bị sửa.

Ứng dụng từng tên là File Converter (Rust) rồi RightKit. Vài mã bên trong (`FileConverterShell.dll`, thư mục `FileConverterRust`) giữ tên
cũ để bản mới cài đè lên được và không mất thiết lập.

## Khác với bản gốc

- Chưa có: trích xuất đĩa CD âm thanh (`.cda`), đọc `.xcf`.
- Có thêm đầu ra M4A, Opus, MOV, HEIC, JPEG XL, TIFF, BMP và các loại sách điện tử.
- HEIC lưu 8 bit mỗi màu và không giữ nền trong suốt (thành nền trắng).
- "Xoá file gốc" đưa file vào Thùng rác thay vì xoá hẳn.
- Ảnh trong suốt chuyển sang JPG có nền trắng.
- Ảnh có thẻ hướng EXIF được xoay thật.
- File ICO chứa nhiều cỡ, từ 16 đến 256.
- WAV 8 bit dùng `pcm_u8`, vì định dạng WAV không chứa được `pcm_s8le`.
- Giới hạn số lượt chạy song song chỉ áp dụng cho ffmpeg; ảnh luôn dùng tối đa 8 luồng.

## Kiểm thử

```powershell
cargo test --workspace
cargo build; cargo test --workspace -- --ignored   # mở cửa sổ thật và dùng Thùng rác
cargo build --features fc-app/screenshots          # cửa sổ tự lưu khung hình, để thử giao diện trên desktop ẩn
```

## Giấy phép

GPL v3, theo dự án gốc của Adrien Allard. Preset mặc định lấy từ dự án gốc. `crates/sea-g2p` và `crates/tinyasr` theo Apache-2.0 và giữ giấy phép riêng. Các
thành phần AI tải từ tác giả của chúng, giấy phép ghi trong *Cài đặt > Thành phần*.

Phần SSH dùng [russh](https://github.com/Eugeny/russh), màn hình dòng lệnh dùng [alacritty_terminal](https://github.com/alacritty/alacritty) (đều Apache-2.0). `vendor/pageant` là thư viện Pageant của russh (Apache-2.0), chỉ sửa một dòng.
OpenVPN (GPL-2.0) và WireGuard cho Windows (MIT) tải từ trang của tác giả và chạy như chương trình riêng.
PhotoRec của Christophe Grenier theo GPL-2.0 trở lên, tải từ trang của tác giả và chạy như một chương trình riêng. Hai ảnh đĩa nhỏ trong `crates/fc-recover/images` là của Brian Carrier,
[Digital Forensics Tool Testing](https://dftt.sourceforge.net) (GPL).

Từ điển của bộ gõ tải từ nơi phát hành gốc: tiếng Nhật từ [Mozc](https://github.com/google/mozc) (BSD-3-Clause; có dữ liệu của IPAdic và ICOT, xem
[thông báo của Mozc](https://github.com/google/mozc/blob/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/README.txt)), Trung giản thể từ [rime-ice](https://github.com/iDvel/rime-ice) (GPL-3.0), Trung phồn thể từ
[libchewing-data](https://codeberg.org/chewing/libchewing-data) (LGPL-2.1 trở lên).
