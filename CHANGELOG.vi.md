# Nhật ký thay đổi

[English](CHANGELOG.md) · **Tiếng Việt**

## 0.22.0

Bản cho Linux, một đợt rà soát toàn bộ ứng dụng tìm lỗ hổng bảo mật và lỗi mất dữ liệu, và Windows, Linux, macOS nay cùng một số phiên bản.

- **Linux**: file AppImage và `.tar.gz` cho máy Intel/AMD 64-bit, làm với Bazzite trong đầu: cài không cần mật khẩu quản trị, tự thêm vào menu chuột phải của Dolphin và GNOME Files. Có chuyển đổi, các công cụ, trình xem, trình quản lý file kèm máy chủ, dòng lệnh SSH, trình sửa CSV, văn bản và cắt video. Quay màn hình, thanh công cụ chụp, VPN, gỡ ứng dụng, khôi phục file, bộ gõ và bàn phím chưa có trên Linux.
- **File từ người lạ**
  - Ảnh SVG, sách điện tử và trang web không còn kéo được file trên máy hay trong mạng của bạn, việc có thể làm lộ đăng nhập Windows.
  - Danh sách phát đội lốt video bị từ chối, cũng vì lý do đó.
  - Word, Excel và PowerPoint không bao giờ chạy macro của tài liệu đang chuyển đổi. Tài liệu có mật khẩu thì báo lỗi thay vì treo.
  - File PDF, MOBI, EPUB, Excel, biểu tượng, DICOM và file nén bị hỏng hoặc cố ý phá không còn làm đầy bộ nhớ, đầy ổ đĩa hay làm ứng dụng thoát đột ngột.
  - File giải nén giữ dấu "tải từ mạng về" ở mọi loại file nén.
- **VPN**: file `.ovpn` cố ý soạn sẵn có thể giấu lệnh khỏi bước kiểm tra, nay đã chặn. Ứng dụng từ chối dịch vụ VPN không phải của nó, và chỉ nhận khoá nằm trong thư mục của chính hồ sơ đó.
- **Quyền quản trị**: PhotoRec được kiểm tra và chép vào thư mục được bảo vệ trước khi chạy bằng quyền quản trị, và ứng dụng chỉ nạp thư viện Windows từ thư mục Windows.
- **Máy chủ**: chứng chỉ FTPS bị đổi nay có cảnh báo đỏ. Mật khẩu gõ cho máy chủ này không bao giờ gửi sang máy chủ khác. Dán nhiều dòng vào dòng lệnh thì hỏi trước. Máy chủ im lặng hoặc gửi dồn dập không còn làm ứng dụng kẹt.
- **Không mất dữ liệu**
  - Chuyển file lên máy chủ chỉ xoá bản của bạn sau khi máy chủ xác nhận đủ dung lượng.
  - Khi đóng có nhắc về file trên máy chủ đã sửa mà chưa gửi trả, và các đoạn cắt video chưa lưu.
  - Trình sửa CSV giữ hộ bảng chưa lưu phòng khi ứng dụng tắt đột ngột, và cũng như trình soạn thảo, cảnh báo trước khi lưu đè lên file mà nó không đọc được trọn vẹn.
  - Đổi tên hàng loạt bị ngắt giữa chừng thì lần sau tên cũ được trả lại.
  - File cài đặt bị hỏng được giữ lại bên cạnh file mới, và hai cửa sổ không còn ghi đè cài đặt của nhau.
- **Quay màn hình** dừng được ngay lúc đang đếm ngược, và quay tiếp khi độ phân giải màn hình thay đổi.
- Bộ gõ không can thiệp vào ô mật khẩu, trừ trong trình duyệt và ứng dụng làm theo kiểu trình duyệt, nơi nó không nhìn thấy các ô đó.

## 0.21.0

Trình gỡ ứng dụng, VPN cho OpenVPN, WireGuard và Surfshark, và trình soạn thảo văn bản, mã kiểu Notepad++.

- **Gỡ ứng dụng**: ứng dụng desktop và ứng dụng Store chung một danh sách, kèm dung lượng và ngày cài. Gỡ liền nhiều cái; gỡ xong ứng dụng cho thấy những gì còn sót để bạn chọn dọn. Thư mục vào Thùng rác, khoá registry được lưu lại trước, nên trả lại được cả hai.
- **VPN**: thêm file `.ovpn` và file `.conf` của WireGuard, hoặc dùng gói Surfshark qua WireGuard hay OpenVPN (UDP, TCP), có danh sách nước, độ đông của từng máy chủ và mục ghim. Có thể chặn Internet khi VPN bị đứt. OpenVPN (6 MB) và WireGuard (3 MB) tải về ở lần đầu cần tới.
- **Soạn thảo văn bản và mã**: nhiều tab, tô màu nhiều ngôn ngữ, gấp mã, nhiều con trỏ, chọn theo cột, macro, đánh dấu dòng, tìm và thay trong nhiều file bằng biểu thức chính quy, so sánh hai file, chia đôi, danh sách hàm, bảng mã và kiểu xuống dòng. Lần sau mở lại vẫn còn file đang mở và chữ chưa lưu.
- File chữ và file mã có thể mở thẳng trong trình soạn thảo khi bấm đúp (*Cài đặt > Mở mặc định*).
- F4 trong trình quản lý file và nút *Sửa* trong trình xem nay mở trình soạn thảo mới.
- Dòng lệnh: `--text`, `--uninstall`, `--vpn`.

Trình gỡ ứng dụng và VPN chỉ có trên Windows. VPN không có hai giao thức Dausos và IKEv2 của Surfshark; trình soạn thảo không dùng được plugin của Notepad++.

## 0.20.0

Máy chủ ngay trong trình quản lý file, dòng lệnh SSH, khôi phục file đã xoá, trình sửa CSV và video cho Telegram.

- **FTP và SFTP trong trình quản lý file**: bấm `Ctrl + F`, chọn máy chủ, nó mở ra trong một bên cửa sổ như một thư mục. Chép hai chiều, đổi tên, xoá, tạo thư mục, đổi quyền, và sửa file bằng trình soạn thảo của bạn: lưu xong ứng dụng hỏi có gửi trả lên không. Có FTP qua TLS.
- **Tài khoản được mã hoá**: địa chỉ, tên đăng nhập và mật khẩu mã hoá theo tài khoản Windows của bạn, thêm được một mật khẩu chính. Ứng dụng cảnh báo khi khoá hoặc chứng chỉ của máy chủ khác với lần trước.
- **Dòng lệnh** kiểu PuTTY: SSH, Telnet, TCP thô và cổng COM, mở nhiều thẻ. Dùng được khoá của PuTTY và OpenSSH, Pageant, đi qua máy chủ trung gian, chuyển tiếp cổng, năm bộ màu, tìm chữ, lưu nội dung ra file. Nhập được các phiên của PuTTY.
- **Khôi phục file đã xoá** từ ổ NTFS, FAT, exFAT, thẻ nhớ và file ảnh đĩa. *Quét nhanh* tìm file mới xoá, còn nguyên tên và thư mục, xem trước được rồi mới lưu. *Quét sâu* dùng [PhotoRec](https://www.cgsecurity.org/wiki/PhotoRec), tải thêm 27 MB, nhận ra file theo nội dung, kể cả trên ổ đã format. Ổ đang cứu chỉ bị đọc, không bị ghi.
- **Trình sửa CSV**: mở được file lớn, tự nhận dấu ngăn cột và bảng mã, lưu lại đúng kiểu cũ. Lọc theo cột, sắp xếp, tìm và thay bằng biểu thức chính quy, chuyển và tách cột, bỏ dòng trùng, tính tổng các ô đang chọn, hoàn tác.
- **Video cho Telegram**: file MP4 xem được ngay trong khung chat và nằm dưới 2 GB, 4 GB (Premium) hoặc 50 MB (bot), bằng cách nén lại hoặc chia phần mà không giảm chất lượng.
- Trong trình quản lý file, `Ctrl + F` nay mở danh sách máy chủ; tìm file là `Alt + F7`.
- Cửa sổ biến mất ngay khi bấm đóng, phần dọn dẹp làm tiếp phía sau.
- Gỡ menu chuột phải không còn treo một phút rưỡi khi menu của Windows 11 vừa được dùng, nên gỡ cài đặt cũng nhanh trở lại.
- Dòng lệnh: `--files sftp://ten@may-chu/thu-muc`, `--ssh`, `--recover`, `--table`.

Khôi phục file chỉ có trên Windows và cần quyền quản trị để đọc ổ đĩa. File xoá khỏi ổ SSD thường mất hẳn sau vài phút, không chương trình nào lấy lại được.

## 0.19.0

Bộ gõ cho tiếng Việt, Hàn, Nhật, Trung, Bồ Đào Nha, và menu chuột phải hiện đủ mục trở lại.

- **Bộ gõ** (*Cài đặt > Bộ gõ*): gõ tiếng của bạn trong mọi chương trình. Ứng dụng đưa kiểu gõ hợp với ngôn ngữ đang dùng lên trước, các thứ tiếng khác bấm một cái là thấy.
  - **Tiếng Việt**: Telex, VNI, VIQR và Telex giản lược, cách gõ theo UniKey và EVKey: bỏ dấu ở đâu trong từ cũng được, kiểm tra chính tả để không phá từ tiếng Anh, đặt dấu kiểu cũ hoặc kiểu mới, bảng mã Unicode, TCVN3 (ABC) và VNI Windows.
  - **Tiếng Hàn**: bàn phím 2 bộ. **Tiếng Bồ Đào Nha**: gõ dấu như `n~ao` trên bàn phím kiểu Mỹ.
  - **Tiếng Nhật** (romaji), **Trung giản thể** (bính âm) và **Trung phồn thể** (chú âm): chọn chữ trong bảng nhỏ cạnh con trỏ. Mỗi thứ cần một từ điển, tải một lần ngay trong trang đó.
- **Bật tắt** bằng Ctrl + Shift (hoặc phím khác bạn chọn), hay bấm vào biểu tượng cạnh đồng hồ; biểu tượng cho biết đang gõ tiếng gì. Ứng dụng nhớ lựa chọn cho từng chương trình.
- **Gõ tắt**: gõ `vn` rồi phím cách ra `Việt Nam`. Nhập được danh sách gõ tắt của UniKey và EVKey.
- **Sửa lỗi menu con trống trong menu chuột phải.** Windows 11 chỉ hiện một cấp bên trong menu của ứng dụng, nên *Công cụ video* hay *Định dạng khác* mở ra không có gì. Các mục đó nay mở menu riêng ngay tại con trỏ chuột, ở cả menu đầu tiên của Windows 11 lẫn *Show more options*.
- Dòng lệnh: `--typing`.

Bộ gõ chỉ có trên Windows, không có tác dụng ở màn hình khoá và trong chương trình chạy bằng quyền quản trị. Hãy thoát UniKey, EVKey hoặc bộ gõ khác trước, không thì mỗi chữ bị sửa hai lần.

## 0.18.0

Đổi phím, tự đặt phím tắt, giữ máy thức và đổi tên nhiều file cùng lúc.

- **Đổi một phím** (*Cài đặt > Bàn phím*): cho phím đó thành phím hay phím tắt khác, gõ một đoạn chữ, mở một thứ gì đó, hoặc không làm gì.
- **Phím tắt của riêng bạn**: giao việc cho một tổ hợp phím, trong mọi chương trình hoặc chỉ một chương trình. Việc đó có thể là bấm phím khác, gõ đoạn chữ nhiều dòng, mở chương trình, file hoặc trang web, hay chạy một tính năng của Ctrl-Alt-Kit.
- **Giữ máy thức** (*Cài đặt > Giữ máy thức*): không để máy ngủ tới khi bạn tắt, trong một khoảng thời gian, hoặc tới một giờ trong ngày, giữ cả màn hình sáng hay không tuỳ bạn. Cũng có trong menu của biểu tượng cạnh đồng hồ.
- **Lấy thiết lập từ PowerToys sang**: một nút chép phím và phím tắt của Keyboard Manager, cùng Awake. PowerToys không bị thay đổi gì; lấy xong hãy tắt hai mục đó bên PowerToys.
- **Đổi tên hàng loạt**, nay có cả trong menu chuột phải: biểu thức chính quy, số thứ tự, ngày của file hoặc ngày chụp ảnh, chữ hoa chữ thường, cả file nằm trong thư mục. Tên mới hiện ra hết trước khi đổi, và nút *Hoàn tác* trả lại tên cũ. Mã của PowerRename dùng được.
- Trang **Giới thiệu** trong *Cài đặt*: phiên bản, kiểm tra bản mới và nút *Cập nhật ngay*.
- Dòng lệnh: `--rename`, `--keyboard`, `--awake`, `--keep-awake`, `--about`.

Đổi phím và giữ máy thức chỉ có trên Windows. Phím đã đổi không có tác dụng ở màn hình khoá và trong chương trình chạy bằng quyền quản trị.

## 0.17.0

Ứng dụng hợp với từng nước, không chỉ dịch menu.

- **Chỉ hiện mô hình AI bạn dùng được**: *Cài đặt > Thành phần*, danh sách giọng đọc và danh sách ngôn ngữ đều theo ngôn ngữ của ứng dụng. Dùng tiếng Indonesia thì chỉ thấy mô hình tiếng Indonesia, không bao giờ thấy mô hình tiếng Việt. Mô hình đã tải từ trước vẫn hiện để bạn xoá được.
- **Giọng đọc AI mới cho tiếng Indonesia, Bồ Đào Nha, Hàn và Nhật** (Supertonic 3, 10 giọng), dùng cho audiobook và lồng tiếng. Số tiền, phần trăm, số lẻ được đọc thành lời.
- **Đọc chữ trong ảnh (OCR) cho tiếng Indonesia, Bồ Đào Nha, Nhật, Hàn, Trung giản thể và phồn thể**, cho những máy mà Windows không có sẵn. Chữ Nhật, chữ Trung không còn bị chèn khoảng trắng giữa các chữ.
- **Gửi vào ứng dụng chat người nước đó hay dùng**: Zalo (tiếng Việt), WhatsApp (Anh, Indonesia, Bồ Đào Nha, Trung phồn thể), LINE (Nhật, Trung phồn thể), KakaoTalk (Hàn), WeChat (Trung giản thể). Telegram thì nước nào cũng có. File được chép sẵn và ứng dụng chat tự mở: chọn người nhận rồi bấm Ctrl + V.
- **Ô lệnh hiểu thêm tiếng Indonesia, Bồ Đào Nha, Nhật, Hàn và Trung**, ví dụ *hapus latar belakang*, *動画を8MBに圧縮* hay *일본어로 번역*.
- Soi chính tả theo đúng ngôn ngữ của văn bản, khi Windows có từ điển của tiếng đó. Trước đây chỉ có tiếng Việt và tiếng Anh.
- *Đọc thành giọng nói* tự nhận ra ngôn ngữ của văn bản và chọn giọng Windows đọc được tiếng đó. Sách không ghi ngôn ngữ cũng được tự nhận ra khi làm audiobook.
- File văn bản cũ và file ZIP cũ được đọc theo bảng mã của nước bạn, kể cả trên Windows tiếng Anh.
- Sách chữ Trung phồn thể được đọc đúng âm với những chữ có nhiều cách đọc.
- Trang mục lục của sách đã chuyển đổi mang tiêu đề bằng tiếng của sách.
- Chép lời không còn bỏ mất cả câu khi hai câu nói sát nhau, lỗi hay gặp nhất ở tiếng Hàn và tiếng Nhật. Trong phép thử tiếng Hàn của chúng tôi (10 cặp câu), tỉ lệ sai giảm từ 8,2% xuống 0,9%.
- Sửa lỗi: nút *Bắt đầu* của cửa sổ lồng tiếng bị dịch thành "điểm đầu" ở sáu ngôn ngữ, và vài nhãn khác dịch sai nghĩa. Câu mô tả dài không còn đẩy nút *Tải về* ra khỏi trang *Thành phần*.
- README bằng cả tám ngôn ngữ.

## 0.16.0

Gõ điều bạn muốn làm, và để thư mục tự làm việc.

- **Ô lệnh**: chọn file trong Explorer, bấm Ctrl + Alt + K rồi gõ điều muốn làm, ví dụ *nén*, *mp3* hay *xoá nền*. Ô này chỉ gợi ý việc hợp với các file đó, hiểu tiếng Việt có dấu lẫn không dấu, và đưa việc bạn hay dùng lên đầu. Không chọn file nào thì làm với ảnh hoặc chữ vừa chép. Phím tắt cần thanh công cụ ẩn đang bật; nút *Ô lệnh* trong cửa sổ chính thì lúc nào cũng dùng được.
- **Thư mục tự làm việc** (*Cài đặt > Thư mục tự làm việc*): thả file vào thư mục là quy trình hoặc preset tự chạy. File có sẵn từ trước thì không đụng tới, file đang tải dở thì chờ tải xong, và file gốc có thể tự chuyển vào thư mục con khi xong. Chương trình nền phải đang chạy.
- **Cập nhật ngay**: ứng dụng tải bản mới từ GitHub, kiểm tra SHA-256, cài rồi tự mở lại. Có từ bản này trở đi, nên riêng bản 0.16.0 bạn vẫn lấy ở trang tải về.
- Quy trình đặt được kết quả vào thư mục bạn chọn.
- Dòng lệnh: `--command`, `--watch-folders`.
- Thêm [trang quyền riêng tư](PRIVACY.md) (tiếng Anh): mọi kết nối mạng của ứng dụng và lý do.

## 0.15.0

Bấm đúp vào file là mở bằng trình xem.

- **Cài đặt > Mở mặc định**: chọn những loại file mở bằng trình xem của Ctrl-Alt-Kit khi bấm đúp, theo nhóm (ảnh, ảnh RAW, video, nhạc, thiết kế, PDF, sách, văn bản, file nén) hoặc từng đuôi một.
- Loại chưa chương trình nào giữ thì mở bằng trình xem ngay khi bấm *Áp dụng*. Loại đã có chương trình mặc định, ví dụ JPG với IrfanView, thì Windows bắt buộc bạn tự xác nhận: trang này liệt kê từng loại kèm chương trình đang giữ, và có nút mở đúng trang trong Cài đặt Windows.
- *Thôi dùng cho mọi loại file* trả các loại đó về chương trình trước. Gỡ cài đặt cũng vậy.
- Bộ cài có thêm lựa chọn mở trang này sau khi cài xong, mặc định không chọn.
- Trong menu File của trình xem: *Mở file bằng trình xem này...* và *Mở bằng chương trình khác*.
- Dòng lệnh: `--default-apps`.

## 0.14.0

Trình xem cho hầu hết mọi loại file, và trình quản lý file hai khung.

- **Trình xem** kiểu IrfanView: bấm phải vào file, chọn *Xem*. Mở được khoảng 340 đuôi file: ảnh và ảnh RAW của máy ảnh, PDF, sách điện tử, Word, Excel, video, nhạc, bản vẽ (SVG, DXF, DWG, HP-GL), phông chữ, file nén và chữ. File lạ thì xem dưới dạng chữ hoặc byte.
- Trong trình xem: qua lại giữa các file cùng thư mục, phóng to, xoay, lật, cắt, đổi cỡ, tự chỉnh màu, ảnh thu nhỏ, trình chiếu, toàn màn hình, EXIF kèm vị trí trên bản đồ, tìm trong chữ, lưu thành, in, đặt làm hình nền. File gốc không đổi, trừ khi bạn tự lưu đè.
- PDF, TIFF nhiều trang và DjVu xem từng trang; GIF, PNG, WebP và MNG động thì chạy.
- **Quản lý file** hai khung kiểu Total Commander: F3 xem, F4 sửa, F5 chép, F6 chuyển, F7 tạo thư mục, F8 xoá, có thẻ, mục yêu thích, ảnh thu nhỏ và xem nhanh ở khung bên kia.
- Việc chép chạy nền. Trùng tên thì bạn thấy cả hai file rồi chọn: thay, thay nếu cũ hơn, giữ cả hai hoặc bỏ qua.
- Trong trình quản lý file còn có: đổi tên hàng loạt theo mẫu, có xem trước; so sánh và đồng bộ hai thư mục; tìm theo tên, nội dung, cỡ và ngày; vào trong file nén như một thư mục.
- Xoá là bỏ vào Thùng rác. Shift + Delete xoá hẳn và luôn hỏi lại trước.
- Bấm phải vào một hoặc hai thư mục để mở trong trình quản lý file.
- Ctrl-Alt-Kit có mặt trong *Mở bằng* của Windows. Chương trình mặc định của bạn không bị đổi.
- Dòng lệnh: `--view` và `--files`.

## 0.13.0

Dịch phụ đề và lồng tiếng. Mọi thứ chạy ngay trên máy bạn.

- Công cụ mới: **Dịch phụ đề sang tiếng khác**, cho video, file tiếng, SRT và VTT. Ứng dụng tự chép lời, hoặc lấy file phụ đề có sẵn, rồi dịch sang khoảng 100 thứ tiếng. Lưu thành SRT hoặc VTT, để song ngữ nếu muốn, hoặc gắn thẳng vào hình.
- Công cụ mới: **Lồng tiếng, thuyết minh**. Ứng dụng nhận ra từng người nói (tối đa 8 người), cho mỗi người một giọng, rồi thay hẳn tiếng gốc mà vẫn giữ nhạc và tiếng động, hoặc đọc đè lên tiếng gốc vặn nhỏ.
- Giọng đọc: tiếng Việt dùng VieNeu-TTS; tiếng Anh, Tây Ban Nha, Pháp, Hindi, Ý, Bồ Đào Nha, Trung dùng Kokoro.
- **Bạn duyệt từng câu trước khi xuất**: sửa lời, đổi người nói và giọng, đặt cách xưng hô (khi dịch sang tiếng Việt), nghe thử từng câu hoặc dịch lại. Câu nào dài quá so với chỗ của nó thì được đánh dấu. Việc đang làm tự lưu và giữ 7 ngày.
- Giọng đọc có thể giống người nói gốc, chỉ với tiếng Việt. Mặc định tắt, bật riêng cho từng người. Chỉ dùng khi người đó đã cho phép.
- Phần dịch dùng Hy-MT3: mô hình nhỏ (1,3 GB), hoặc mô hình lớn (4,8 GB) cho máy có card đồ hoạ 8 GB.
- Chọn nhiều file thì cả hai công cụ làm thẳng một lượt, không qua bước duyệt.
- Công cụ cần nhiều thành phần thì liệt kê chung và tải bằng một nút.

## 0.12.0

Chép lời mà không phải tải nặng.

- **Chép lời** và **phụ đề** có mô hình AI mới là [tinyasr](https://github.com/dkaraush/tinyasr): khoảng 40 MB mỗi tiếng thay vì 557 MB. Một phút rưỡi lời nói chép hết khoảng 3 giây trên máy để bàn. Có dấu câu, viết hoa, viết số, và tự chia đoạn cho bài dài.
- Cần tiếng nào tải tiếng đó: Việt, Anh, Tây Ban Nha, Ý, Bồ Đào Nha, Trung, Nhật, Hàn, Indonesia, Mã Lai, Pháp, Đức, Nga, Ukraina, Thái.
- *Tự nhận ra* sẽ nhận ra tiếng đang nói trong từng file; thiếu mô hình thì báo cần tải phần nào.
- Vẫn còn Whisper: chọn ở ô *Mô hình AI*. Ai đã tải Whisper thì ứng dụng vẫn dùng nó cho đến khi tải một mô hình nhẹ.
- Phụ đề làm bằng tinyasr được chia dòng đều nhau, ưu tiên ngắt sau dấu phẩy hoặc chỗ ngừng.
- Bản chép tiếng Trung, tiếng Nhật không còn dấu cách thừa giữa các câu.

## 0.11.0

Quy trình. Một lần bấm chạy nhiều công cụ, cho bao nhiêu file cũng được.

- **Quy trình**: xếp các công cụ nối nhau, đặt tên, rồi nó hiện trong menu chuột phải. File nào cũng đi qua đủ các bước; chỉ giữ kết quả cuối, đặt cạnh file gốc.
- Có sẵn hai quy trình. *Ảnh sản phẩm*: tách nền, cắt vuông, đóng logo, nén dưới 200 KB. *Video dọc*: cắt khoảng lặng, đổi sang dọc, gắn phụ đề, chuẩn âm lượng.
- Tạo và sửa trong *Cài đặt > Quy trình*. Chỉ những công cụ nối tiếp được bước trước mới hiện ra để chọn.
- Công cụ mới: **Gắn phụ đề thẳng vào video**, lấy từ lời nói (AI chạy trên máy) hoặc từ file SRT, VTT. Chọn cỡ chữ, màu, vị trí, viền chữ hoặc nền sau chữ, có xem trước trên một khung hình của video.
- **Ghim công cụ**: bấm *Ghim* trong cửa sổ công cụ thì nó lên đầu menu chuột phải. Danh sách đầy đủ ở *Cài đặt > Ứng dụng*.
- Dòng lệnh: `--recipe "Video dọc" *.mp4 --no-window` và `--list-recipes`.

## 0.10.1

Sửa lỗi menu chuột phải.

- Sửa lỗi: cài đè lên bản cũ xong, menu chuột phải của Windows 11 vẫn hiện các mục cũ cho tới khi khởi động lại máy.
- Cửa sổ *Đọc thành giọng nói*, vốn dùng giọng của Windows, có nút chuyển sang giọng AI.

## 0.10.0

Audiobook. Biến một cuốn sách hay tài liệu thành audiobook bằng giọng đọc AI chạy ngay trên máy.

- Công cụ mới: **Tạo audiobook bằng giọng AI**, dùng cho EPUB, AZW3, MOBI, FB2, HTML, Word, PDF, TXT và Markdown.
- **Tiếng Việt**: 25 giọng ba miền Bắc, Trung, Nam của VieNeu-TTS. Đọc được cả từ tiếng Anh xen trong bài.
- **Tiếng Anh (Mỹ, Anh), Tây Ban Nha, Pháp, Hindi, Ý, Bồ Đào Nha, Trung**: 32 giọng của Kokoro.
- Lưu thành M4B có chương và ảnh bìa, một file MP3, hoặc mỗi chương một file MP3. Tốc độ chỉnh từ 0.5x đến 2x.
- Tự chọn ngôn ngữ theo sách. Mục *Chỉ đọc thử khoảng một phút* để nghe giọng trước.
- Bỏ số trang, trang mục lục và dấu chú thích. Số, ngày tháng, số tiền được đọc thành chữ.
- Sách dài dừng giữa chừng rồi làm tiếp được: phần đã đọc được giữ 14 ngày, kể cả khi máy treo hay mất điện.
- Công cụ chạy lâu nay hiện thời gian còn lại.

Giọng đọc là phần tải thêm trong *Cài đặt > Thành phần*: 227 MB cho tiếng Việt, 115 MB cho các tiếng khác, thêm ONNX Runtime (92 MB) nếu máy chưa có thành phần AI nào. Bộ cài không nặng thêm chừng đó.

Nên biết: việc đọc chạy bằng CPU, nhanh khoảng bốn đến năm lần tốc độ nói trên máy 8 nhân, nên sách mười tiếng mất chừng hai đến ba tiếng. Chưa có tiếng Nhật. PDF quét từ giấy cần chạy OCR trước.

## 0.9.0

Sách điện tử. Chuyển đổi qua lại các định dạng của máy đọc sách, ngay từ menu chuột phải.

- **Đọc** EPUB, AZW3, MOBI, AZW, PRC, FB2, HTML, TXT, Markdown, truyện tranh CBZ và CBR, Word và PDF.
- **Ghi** EPUB, AZW3, MOBI, FB2, Word (DOCX), HTML, TXT và PDF.
- Bảy preset mới: *To Epub*, *To Azw3*, *To Mobi*, *To Docx*, *To Txt*, *More formats > To Fb2* và *To Html*. *To Pdf* nhận thêm sách. Thiết lập đang dùng cũng được bổ sung.
- Giữ bìa, mục lục, liên kết, chú thích, ảnh, bảng, tên sách và tác giả.
- **PDF thành sách**: các dòng được nối lại thành đoạn văn vừa với mọi màn hình. Bỏ số trang và dòng đầu trang, đọc đúng thứ tự cột, chia chương theo mục lục của PDF hoặc theo tiêu đề.
- **Sách thành PDF**: có bìa, trang mục lục và mục lục ở khung bên. Khổ trang (A4 đến A6, hoặc máy đọc sách 6" và 10") và cỡ chữ chỉnh trong preset.
- Soi chính tả, đọc thành giọng nói và so sánh hai file nhận cả sách.

Nên biết: sách khoá bản quyền (DRM) bị từ chối. PDF quét từ giấy cần chạy OCR trước. Hình vẽ bằng nét trong PDF không giữ được, chỉ giữ ảnh. Sách thành PDF dùng Microsoft Edge có sẵn trong Windows. Chưa đọc được sách KFX.

## 0.8.0

Công cụ mới: **Tách nhạc, tiếng** từ video ra MP3, M4A, WAV, FLAC, hoặc giữ nguyên tiếng gốc.

Và 50 lượt cải tiến nhỏ, mỗi dòng một lượt.

### Chuyển đổi

1. Preset mặc định nhận thêm nhiều loại file: ASF, DIVX, F4V, M2TS, MTS, MXF, VOB, AIF, CAF, AC3, AMR, DTS, MKA... Thiết lập đang dùng cũng được bổ sung.
2. MP4, MOV và M4A phát được ngay khi chưa tải xong, ví dụ trên trang web.
3. WebM và OGV luôn dùng kiểu màu mà trình duyệt phát được.
4. Card đồ hoạ không nén được video thì chuyển sang CPU, thay vì báo lỗi.
5. Máy không tự ngủ khi đang chuyển đổi.
6. File đang mở ở chương trình khác có thông báo riêng.
7. Ổ đĩa đầy cũng có thông báo riêng.
8. Công cụ nhận ảnh JPEG XL, HEIF, DDS và thêm nhiều loại video, âm thanh.
9. Chọn được thư mục lưu kết quả: mục *Lưu vào* ở màn hình chính, `--output-folder` ở dòng lệnh.

### Màn hình chính, tiến trình và cài đặt

10. Bỏ được từng file khỏi danh sách.
11. Thả thư mục vào thì đổi được thành các file bên trong.
12. Ctrl+V dán file đã chép trong Explorer, Ctrl+O chọn file, Enter chuyển đổi.
13. Danh sách cho biết số file, dung lượng và các loại file.
14. Preset dùng lần trước cho từng loại file được chọn lại sẵn.
15. Cắt và ghép chạy được với danh sách file rất dài.
16. *Thử lại* chỉ làm lại các file bị lỗi.
17. Nút *Mở* mở ngay kết quả.
18. Hiện dung lượng trước và sau, kèm phần trăm chênh lệch.
19. Tiêu đề cửa sổ hiện phần trăm, nút trên thanh tác vụ nhấp nháy khi xong.
20. Chép được nội dung lỗi, và hiện số file bị lỗi.
21. Đóng Cài đặt khi chưa lưu thì được hỏi; Ctrl+S để lưu.

### Dòng lệnh

22. Tên preset và công cụ không cần đúng chữ hoa hay khoảng trắng; gõ sai thì được gợi ý tên gần nhất.
23. Mỗi file được in ra ngay khi xong.

### Công cụ file

24. USB và ổ mạng không có Thùng rác: file được giữ lại, thay vì bị xoá hẳn.
25. TAR.GZ không còn báo nhầm là có mật khẩu.
26. Giải nén xong mà không bỏ được file nén thì vẫn báo các file đã giải nén. Có liên kết bị bỏ qua thì giữ lại file nén.
27. Đặt mật khẩu cho thư mục giữ được thư mục trống và ngày của file.
28. Lọc dòng trùng giữ nguyên các trang khác của file Excel; công cụ chỉ đọc một trang thì nói rõ.
29. "12.50" và "9.00" trong CSV thành số trong Excel mà vẫn hiện đủ số lẻ.
30. Hộp chữ trong file Word không còn bị đọc hai lần.
31. Đọc cả chú thích chân trang, chú thích cuối, đầu trang và chân trang của file Word.
32. File chữ cũ tiếng Nhật, Trung, Hàn được đọc đúng trên máy dùng các ngôn ngữ đó; file tiếng Việt cũ có dấu dính liền chữ.
33. Gộp bảng thành nhiều trang thì tên trang luôn cho biết nó từ file nào.
34. CSV giữ dấu ngăn cột của file gốc, TSV vẫn là TSV.
35. Nén ảnh không bao giờ làm ảnh to hơn.
36. File trùng tên từ nhiều thư mục nén chung được.
37. Tách PDF: *Các trang tôi chọn, trong một file*, theo thứ tự bạn gõ.

### Video, âm thanh và cắt ghép

38. Cắt thông minh dùng được cùng lúc với đổi số khung hình mỗi giây; các chương theo đúng tốc độ mới.
39. `phim.mp4` và `phim.mkv` cùng thư mục không còn ghi đè dự án của nhau.
40. Tải video bị lỗi thì file cũ cùng tên vẫn còn nguyên.
41. Lọc ồn và chuẩn âm lượng chạy được với OGG, Opus, WAV có ảnh bìa.
42. Video có điểm ảnh không vuông (DVD, máy quay cũ) không còn bị bóp hình.
43. Ctrl+Z hoàn tác cả việc đánh dấu chọn đoạn.
44. Không có ảnh nào hợp điều kiện thì được báo rõ, không để lại thư mục trống.

### Chụp và chỉnh sửa ảnh

45. Lưu, chép hoặc gửi ảnh chụp bị lỗi thì ảnh mở ra trong trình chỉnh sửa, không bị mất.
46. Bấm Delete khi đang kéo hình không còn làm trình chỉnh sửa đóng đột ngột.
47. Ctrl+Shift+Z là làm lại.
48. Lưu ảnh GIF động từ trình chỉnh sửa thì phải đặt tên mới, vì chỉ có khung đầu được mở.
49. Bỏ bản quay phải bấm hai lần.
50. Không đặt được chữ hoặc số đơn lẻ làm phím tắt toàn máy; công cụ lấy màu lấy đúng màu đang thấy, kể cả của hình đã vẽ.

## Các bản trước

Xem [trang phát hành](https://github.com/abeveno/ctrlaltkit/releases).
