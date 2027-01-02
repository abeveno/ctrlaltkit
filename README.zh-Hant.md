<p align="center"><img src="assets/logo.png" width="420" alt="Ctrl-Alt-Kit"></p>

# Ctrl-Alt-Kit

[English](README.md) · [Tiếng Việt](README.vi.md) · [Bahasa Indonesia](README.id.md) · [Português](README.pt-BR.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [简体中文](README.zh-Hans.md) · **繁體中文**

在 Windows 檔案總管的右鍵選單中轉換檔案、擷取螢幕和錄影。免費、開放原始碼，以 Rust 撰寫。

所有處理都在您的電腦上完成。除了「Google Drive」工具以外，不會把檔案傳送到任何地方。應用程式每天最多向 github.com 詢問一次是否有新版本（[隱私權說明](PRIVACY.md)，英文）。

自 0.21 起也提供文字和程式碼編輯器、應用程式解除安裝工具，以及支援 OpenVPN、WireGuard 和 Surfshark 的 VPN。

![Ctrl-Alt-Kit](docs/images/command.gif)

| | |
|---|---|
| ![檢視幾乎所有檔案](docs/images/viewer.png) | ![雙窗格管理檔案](docs/images/files.png) |
| 檢視幾乎所有檔案 | 雙窗格管理檔案 |
| ![所有工具都在同一個視窗](docs/images/home.zh-Hant.png) | ![自動處理的資料夾](docs/images/watch.png) |
| 所有工具都在同一個視窗 | 自動處理的資料夾 |

## 安裝

| 檔案 | 說明 |
|---|---|
| `CtrlAltKit-<版本>-setup.exe` | 為目前的使用者安裝，不需要系統管理員權限，並啟用右鍵選單 |
| `CtrlAltKit-<版本>-portable.zip` | 解壓縮即可執行，設定儲存在同一個資料夾 |

請至[發行頁面](https://github.com/abeveno/ctrlaltkit/releases)下載。需要 64 位元的 Windows 10 或 11。檔案尚未進行程式碼簽署，SmartScreen 可能會顯示警告。
介面語言跟隨 Windows，可在「設定 > 應用程式 > 語言」變更。

## 為繁體中文使用者準備

- **中文 AI 語音**（[Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M)，8 種聲音），可製作有聲書和配音；繁體字的多音字也能正確讀出。
- **中文語音轉文字和字幕**（[tinyasr](https://github.com/dkaraush/tinyasr)，約 48 MB）。
- **繁體中文文字辨識 (OCR)**，也可以使用 Windows 內建的辨識。中文字之間不會再出現多餘的空格。
- **透過 LINE 傳送**：檔案會先複製好並開啟 LINE，選擇對象後按 Ctrl+V。也支援 WhatsApp。
- **指令框聽得懂中文**：輸入「去背」「壓縮圖片200kb」「翻譯成日文」即可。
- 正確讀取舊的 Big5 文字檔和 ZIP 檔名。
- 只顯示適合您語言的 AI 模型。

## 可以做什麼

| 按右鍵 | 工具 |
|---|---|
| 圖片 | 轉換格式、去背\*、放大並變清晰\*、消除物體\*、裁切為 1:1、4:5、9:16、16:9、加上標誌、壓縮到指定大小、擷取文字 (OCR)、移除 EXIF 和 GPS |
| 影片 | 轉換格式、擷取聲音為 MP3、字幕\*、翻譯字幕\*、配音\*、分離人聲\*、剪掉靜音、橫向轉直向、壓縮到指定大小 |
| 音訊 | 轉換格式、語音轉文字\*、降低雜音、統一音量 |
| PDF、Word | 合併、分割、壓縮、OCR、朗讀、有聲書\* |
| Excel、CSV | 檢視與編輯 CSV、合併、刪除重複列、依欄分割、快速圖表 |
| 伺服器 | 檔案管理員支援 FTP 與 SFTP，類似 PuTTY 的 SSH 終端機；帳戶加密儲存 |
| 已刪除的檔案 | 從 NTFS、FAT、exFAT 磁碟機與記憶卡還原（Windows） |
| 壓縮檔 | 解壓縮 ZIP、RAR、7Z、TAR、ISO 等，支援密碼 |
| 資料夾 | 尋找重複檔案、查看空間用量、整理檔案 |

另有可開啟約 340 種檔案的檢視器、雙窗格檔案管理員、不重新編碼的影片剪輯、流程（依序執行多個工具）以及資料夾監看。

## AI 模型

標有 \* 的工具使用在您電腦上執行的 AI 模型。安裝檔不含這些模型，請在「設定 > 元件」下載和刪除。
翻譯使用 [Hy-MT3](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF)。未經本人同意，請勿用 AI 語音模仿他人。

## 指令框

在檔案總管選取檔案，按 `Ctrl + Alt + K`，然後輸入您想做的事。隱藏工具列開啟時可以使用此快速鍵。

## 鍵盤、保持喚醒與批次重新命名

- **輸入法**（「設定 > 輸入法」）：在所有程式中用注音輸入繁體中文，按 Shift 開關。首次使用需下載詞庫（5 MB）。也支援拼音、日文、韓文、越南文與葡萄牙文重音符號。
- **鍵盤**（「設定 > 鍵盤」）：變更按鍵的作用，或為快速鍵指派工作：輸入一段文字、開啟程式或網頁、執行 Ctrl-Alt-Kit 的功能。PowerToys 中的設定可以匯入。
- **保持喚醒**（「設定 > 保持喚醒」）：在您選擇的時間內電腦不會睡眠。
- **批次重新命名檔案**：在檔案上按右鍵即可開啟，變更前可以看到所有新名稱，也可以復原。

## 螢幕擷取與錄影

指標碰到螢幕上緣時會滑出隱藏工具列。`PrtSc` 擷取全螢幕，`Ctrl + PrtSc` 擷取區域，`Ctrl + Alt + PrtSc` 擷取捲動視窗，`Ctrl + Shift + PrtSc` 錄製螢幕。

## 更多

完整說明、命令列和建置方法請見[英文 README](README.md)，各版本的變更請見[更新日誌](CHANGELOG.md)。翻譯檔是 `crates/fc-model/lang/zh-Hant.po`，歡迎指正。授權：GPL v3。
