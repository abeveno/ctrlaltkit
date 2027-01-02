<p align="center"><img src="assets/logo.png" width="420" alt="Ctrl-Alt-Kit"></p>

# Ctrl-Alt-Kit

**English** · [Tiếng Việt](README.vi.md) · [Bahasa Indonesia](README.id.md) · [Português](README.pt-BR.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [简体中文](README.zh-Hans.md) · [繁體中文](README.zh-Hant.md)

Convert, capture and record from the Windows Explorer right-click menu. Ctrl-Alt-Kit is a native toolbox written in Rust: a
rewrite of [Tichau/FileConverter](https://github.com/Tichau/FileConverter), plus tools for each file type, screen capture and
recording in the style of FastStone Capture, lossless video cutting in the style of LosslessCut, a viewer for almost any file,
a two-pane file manager with FTP and SFTP, an SSH terminal, a CSV editor, a text and code editor, an uninstaller, a VPN client, recovery of deleted files, and a typing tool for several languages, key remapping, shortcuts, keep-awake and batch renaming in the style of PowerToys.

Everything runs on your computer. Files are sent nowhere, except by the "Google Drive" tool and to the servers you connect to. The app asks
github.com at most once a day whether there is a new version; turn it off in *Settings > About*. The [privacy page](PRIVACY.md) lists every
connection.

![Typing what to do with the selected files](docs/images/command.gif)

| | |
|---|---|
| ![Viewer](docs/images/viewer.png) | ![File manager](docs/images/files.png) |
| View almost any file | Manage files in two panes |
| ![Main window](docs/images/home.png) | ![Watched folders](docs/images/watch.png) |
| Every tool in one window | Folders that do the work by themselves |

See what is new in the [changelog](CHANGELOG.md).

## Install

| File | For |
|---|---|
| `CtrlAltKit-<version>-setup.exe` | Current user, no administrator rights needed. Turns on the right-click menu |
| `CtrlAltKit-<version>-portable.zip` | Unpack and run. Settings stay in the same folder |

- Needs 64-bit Windows 10 or 11. ffmpeg is included in both packages.
- On Windows 11 the menu shows up at the first level, without *Show more options*. Windows only allows this for programs with a
  package identity, so it asks for administrator permission once.
- The files are not code-signed yet, so SmartScreen may warn about a downloaded copy.
- From 0.16.0 on, *Update now* (in *Settings > About*, and in the main window when there is a new version) downloads, checks and installs the next version and keeps your settings.
- Silent install: `setup.exe /S`, with `/D=C:\folder` last to change the folder.

### Linux

Two files with the same app, for 64-bit Intel/AMD computers with glibc 2.39 or later (Bazzite, Fedora 40, Ubuntu 24.04, Debian 13 and later):

| File | For |
|---|---|
| `CtrlAltKit-<version>-linux-x86_64.AppImage` | A single file: make it executable and double-click it |
| `CtrlAltKit-<version>-linux-x86_64.tar.gz` | Unpack it and run `./install.sh`. It installs into `~/.local` without an administrator password, which suits read-only systems such as Bazzite. `./install.sh --remove` uninstalls it |

- Ctrl-Alt-Kit appears in the right-click menu of Dolphin (KDE), and under *Scripts* in Files (GNOME). For the AppImage, turn this on at the
  bottom of the main window.
- ffmpeg, the transcription program and the unpacking program are included. Office files to PDF need LibreOffice; books to PDF need Chrome,
  Chromium, Edge or Brave. Flatpak versions work. Reading text in pictures needs Tesseract: `brew install tesseract tesseract-lang`.
- *New capture* uses the screenshot window of KDE or GNOME. Server passwords are kept in KWallet or GNOME Keyring.
- Not available yet: screen recording, the capture toolbar, pinned pictures, VPN, uninstaller, file recovery, typing tools, key remapping,
  keep awake, watched folders, default apps, JPEG XL pictures, Google Drive, and chat apps other than Telegram.

### macOS

For Macs with an Apple chip (M1 or later, macOS 12 or later): `CtrlAltKit-<version>-macos-arm64.dmg`. GitHub Actions builds it and tries it on
GitHub's Macs; nobody has reported using it on their own Mac yet.

- Drag the app into *Applications* and open it. It is not signed by Apple, so the first time macOS refuses: go to
  *System Settings > Privacy & Security* and click *Open Anyway*.
- Turn on *Finder context menu* at the bottom of the main window to get *Quick Actions > Ctrl-Alt-Kit*, which opens the app with the
  selected files.
- Not available: OCR, reading aloud with system voices, Excel, PowerPoint and old Word files to PDF, writing JPEG XL, screen capture and
  recording, and the Windows-only parts listed under Linux. Books or Word files to PDF need Google Chrome or Microsoft Edge.

## Languages

English, Vietnamese, Traditional Chinese, Simplified Chinese, Indonesian, Portuguese (Brazil), Korean and Japanese, in the app, the
right-click menu and the installer. The app follows Windows; change it in *Settings > Application > Language*.

The language also decides what the app offers: AI models, voices, text recognition, chat apps and the words the command box understands.
In Indonesian, for example, you see Indonesian voices and WhatsApp, and no Vietnamese models.

English and Vietnamese live in the source code; the others are in `crates/fc-model/lang/*.po` (Poedit opens them) and
`installer/languages.nsh`. Corrections are welcome. `cargo test -p fc-model` lists missing translations.

## Command box

Select files in Explorer, press `Ctrl + Alt + K` and type what you want: *compress*, *mp3*, *remove background*, *subtitles*. Only what fits those files is
listed, with what you use most first. It understands all eight languages of the app; Vietnamese works with or without accents. With no file selected, it offers what it can do with the picture or text
you copied.

The shortcut works while the hidden toolbar is on. Change it in the toolbar's settings, or use the *Command box* button in the main window.

## View

Right-click a file and pick *View*. The arrow keys move through the folder, `F11` is full screen, `F1` lists the keys.

| Kind | Opens |
|---|---|
| Pictures | JPG, PNG, WebP, AVIF, HEIC, JPEG XL, JPEG 2000, JPEG XR, TIFF, GIF, BMP, TGA, PCX, PSD, XCF, KRA, ORA, PSP, DDS, EXR, HDR, DICOM, FITS, WSQ, DjVu, icons, old Amiga, Atari, C64 and Mac pictures, and more |
| Camera RAW | CR2, CR3, NEF, ARW, DNG, RAF, ORF, RW2 and others |
| Drawings | SVG, DXF, DWG, HP-GL, WMF, EMF; EPS and PostScript with Ghostscript installed |
| Documents | PDF, EPUB, MOBI, AZW3, FB2, CBZ, CBR, Markdown, HTML, Word, Excel, CSV, PowerPoint |
| Video and sound | Everything ffmpeg reads, and MIDI |
| Other | Fonts, the contents of archives, text in any encoding, bytes of any file |

The decoders are this project's own or open source; IrfanView's plugins are closed and are not used. Not supported: MrSID, ECW, CGM,
JPM, FPX. Camera RAW files usually show the picture the camera stored inside. Word and PowerPoint show their layout when Microsoft
Office is installed, and only the text otherwise.

**Open files with a double-click.** In *Settings > Default apps*, tick the kinds of files the viewer should open and press *Apply*. Where
another program is already the default, Windows asks you to confirm: press *Open Windows Settings*, click the file type and pick
Ctrl-Alt-Kit. (Windows only.)

## Manage files

*File manager* in the main window, or right-click a folder. Two panes side by side, each with tabs.

| Key | Action |
|---|---|
| F3, F4 | View, edit |
| F5, F6 | Copy, move to the other side |
| F7, F8 | New folder, delete to the Recycle Bin |
| Alt + F5, Alt + F9 | Pack, unpack |
| Ctrl + M, Ctrl + Q, Alt + F7 | Rename many files, quick view, find |

Archives open like folders; to change a file inside one, copy it out first. Files cannot be dragged out to Explorer
yet (use Ctrl + C and Ctrl + V).

### FTP and SFTP

Press `Ctrl + F` or click the globe next to the drives. Pick a saved server, or type an address such as `sftp://user@example.com/folder`. The server opens in a pane like a folder: copy with F5,
rename, create folders, delete, change permissions. F4 opens a file in your editor and offers to send it back when you save.

- Kinds of connection: SFTP (SSH), FTP over TLS, and plain FTP, which is not encrypted.
- Accounts are encrypted for your Windows account. Add a master password with *Protection*. Nobody can recover it if you forget it.
- Deleting on a server is for good; servers have no Recycle Bin.
- Comparing, packing, renaming many files and searching work only on files on this computer.

## Terminal (SSH)

*Terminal (SSH)* in the main window, or `CtrlAltKit.exe --ssh user@example.com`. It uses the same saved servers as the file manager.

- SSH, Telnet, raw TCP and serial (COM) ports, each in a tab. *Files on this server* opens the same server in the file manager.
- Sign in with a password, a PuTTY (`.ppk`) or OpenSSH key, Pageant or ssh-agent. Go through another server, and lead ports of your computer through the server.
- As in PuTTY, selecting copies and right-click pastes; turn either off in *Settings*. Pasting several lines asks first.
- *Import from PuTTY* brings your saved sessions over. PuTTY does not store passwords, so there are none to bring.

## Recover deleted files

*Recover deleted files* in the main window (Windows only). **Stop using the drive first**: new files may be written over the lost ones, so the app refuses to save to the same drive.

| | Quick scan | Deep scan |
|---|---|---|
| Finds | Deleted files on NTFS, FAT and exFAT | Files by their content, also on a formatted or damaged drive |
| Names and folders | Kept | Lost |
| Time | Seconds to minutes | Hours on a big drive |
| Needs | Nothing | [PhotoRec](https://www.cgsecurity.org/wiki/PhotoRec) 7.2, a 27 MB download |

*Good* means no other file uses the space now; click a file to look inside before you save it. SSDs often wipe deleted data within minutes, and then nothing can bring it back.
Reading a drive needs administrator permission. Disk images (`.dd`, `.img`) do not.

## Edit CSV files

Right-click a CSV or TSV file and pick *View and edit the table...*. The separator and the encoding are detected, and saving keeps them, with every cell you did not touch left exactly as it was: no lost
leading zeros, no changed dates.

- Filter a column from its arrow, sort, and find and replace with regular expressions. The sum and average of the selected cells are shown at the bottom.
- Insert, delete, move, rename and split columns; remove duplicate or empty rows; change upper and lower case. Everything can be undone.
- Save as another separator or encoding, or export to Excel, JSON, Markdown or HTML. F1 lists the keys.

## Edit text and code

*Text editor* in the main window, or F4 in the file manager. It works the way Notepad++ does: tabs, and open files and unsaved text come back after you close the window.

- Colours for many programming languages, folding, a list of functions, a folder tree, a small map, bracket matching, and word suggestions.
- Many carets (Ctrl + click), column selection (Alt + drag), moving and sorting lines, bookmarks, comments, and macros you can name and repeat.
- Find and replace in the file, in all open files or in a folder, with regular expressions.
- Compare two files side by side, or a file with its saved version. Two views of files at once.
- Encodings and line ends are detected and kept: UTF-8, UTF-16, and the older ones. Tidy up JSON and XML, Base64, hashes.
- A file Windows protects can be saved after you give administrator permission.

Notepad++ plugins do not work in it. To open text and code files with a double-click, tick them in *Settings > Default apps*.

## Uninstall apps

*Uninstall apps* in the main window (Windows only) lists desktop and Store apps with their size and date. Choose one or several: each app's own uninstaller runs first, then you see what it left
behind and pick what to clean. Places the app declared are ticked; things that only share its name are not, because they are often your own settings. Folders go to the Recycle Bin, and registry keys
are saved to a file that brings them back with a double-click.

## VPN

*VPN* in the main window (Windows only) connects through OpenVPN and WireGuard. Add the `.ovpn` or `.conf` file your office or provider gave you, or use your Surfshark subscription.

**Surfshark**: this uses Surfshark's own *Manual setup* page, once. For WireGuard, copy the key the app shows into that page; for OpenVPN, copy the name and password shown there. Then pick a country and press *Connect*.
Dausos and IKEv2, the other protocols of the Surfshark app, are not included, and neither are its extras such as CleanWeb.

- The first connection downloads OpenVPN (6 MB) or WireGuard (3 MB). Windows asks for administrator permission each time the VPN starts.
- *Block the internet if the VPN drops* stops everything outside the VPN, and keeps it stopped until you unblock it.
- The VPN stays on when you close the window; the icon next to the clock shows it and can disconnect.
- Lines in a profile that run programs or change other parts of Windows are left out, and the app tells you which.

Do not run another VPN app at the same time. This project is not connected with Surfshark, OpenVPN Inc. or WireGuard.

## Rename many files

Right-click files or folders and pick *Rename...*, or press `Ctrl + M` in the file manager. Every new name is shown before anything changes, and *Undo* puts
the old names back.

- Find and replace, with regular expressions if you want, in the name, the extension or both.
- Build names from codes: `[N]` old name, `[C]` counter, `[P]` folder, `[YMD]` date. PowerRename's `$YYYY` and `${start=1,padding=3}` work too.
- Dates come from the file or from when the photo was taken. Change upper and lower case, and include what is inside folders.

## Typing

*Settings > Typing* (Windows only). The ways of typing that fit the language of the app come first; the others are folded below.

| Language | Way of typing | Example | Download |
|---|---|---|---|
| Vietnamese | Telex, VNI, VIQR, Simple Telex | `tieengs Vieetj` → tiếng Việt | None |
| Korean | 2-set keyboard | `dkssud` → 안녕 | None |
| Portuguese | Accent after the letter | `n~ao` → não | None |
| Japanese | Romaji | `nihongo` → 日本語 | 92 MB |
| Simplified Chinese | Pinyin | `nihao` → 你好 | 16 MB |
| Traditional Chinese | Zhuyin | `su3cl3` → 你好 | 5 MB |

- Press `Ctrl + Shift` or click the icon next to the clock to turn it on or off. You can choose another key; Korean starts with the right Alt, Chinese with Shift, Japanese with Ctrl + Space.
- Vietnamese works the way UniKey and EVKey do. The code is this project's own.
- Japanese: Space converts, arrows or digits choose, Enter accepts, F7 gives katakana.
- *Abbreviations* can be imported from UniKey and EVKey.
- Close other typing tools first. It does not work in programs run as administrator.

## Keyboard and sleep

*Settings > Keyboard* (Windows only):

- **Change a key**: make it act as another key or shortcut, type a text, open something, or do nothing.
- **Add a shortcut**: give a key combination a job, in every program or only one. It can press other keys, type a text, open a program, file or
  web page, or run a Ctrl-Alt-Kit feature such as copying text from the screen.
- **Coming from PowerToys**: *Bring them over* copies your Keyboard Manager keys and shortcuts, and Awake. Then turn those off in PowerToys, so only
  one program changes your keys.

*Settings > Keep awake* stops the computer from going to sleep: until you turn it off, for some time, or until a time of day. The icon next to the clock
shows it and can switch it.

Both need a small background program, which starts with Windows while you use them. Windows does not let changed keys work on the lock screen
or in programs run as administrator.

## Convert

| Kind | Output |
|---|---|
| Video | MP4, MKV, MOV, WebM, AVI, OGV, GIF |
| Audio | MP3, M4A, AAC, Opus, OGG, FLAC, WAV |
| Pictures | JPG, PNG, WebP, AVIF, HEIC, JPEG XL, TIFF, BMP, ICO, PDF |
| E-books, Word, PDF, text | EPUB, AZW3, MOBI, FB2, DOCX, HTML, TXT, PDF |

Presets decide what the right-click menu offers; edit or add your own in *Settings*. Word, Excel and PowerPoint files need Microsoft
Office on the computer; turning DOCX into an e-book does not.

E-books can be EPUB, AZW3, MOBI, AZW, PRC, FB2, HTML, TXT, Markdown, CBZ or CBR. Choose AZW3 for a Kindle, EPUB for Kobo, PocketBook, Boox,
phones and tablets. Books protected against copying (DRM) and KFX books cannot be read, and a scanned PDF needs the OCR tool first.
Making a PDF from a book uses Microsoft Edge.

## Tools by file type

| Right-click | What you can do |
|---|---|
| Pictures | Remove the background\*, upscale\*, erase objects\*, crop to 1:1, 4:5, 9:16, 16:9, add a logo, compress to a size in KB, OCR, remove EXIF and GPS |
| Video | Fit for Telegram (under 2 GB, 4 GB or 50 MB, compressed or in parts), extract the sound (MP3, M4A, WAV, FLAC or the original sound untouched), subtitles as a file or burned into the picture\*, transcripts\*, translated subtitles\*, dubbing with several voices\*, separate vocals\*, cut silence, turn landscape into portrait, normalize loudness, extract frames, make proxies, compress to a size, remove noise |
| Audio | Transcripts\*, subtitles\*, translation\*, dubbing\*, separate vocals\*, remove noise, cut silence, normalize loudness, trim |
| Subtitles (SRT, VTT) | Translate into another language\* |
| PDF, Word | Merge, split, compress, make scans searchable, check spelling, read aloud, make an audiobook\* |
| E-books | Make an audiobook with chapters and a cover\*, check spelling, read aloud |
| Excel, CSV | View and edit CSV, merge, remove duplicate rows, split by a column, quick charts |
| Archives | Extract ZIP, RAR, 7Z, TAR, GZ, BZ2, XZ, ZST, ISO, CAB and more, with passwords and split parts; test for damage |
| Folders | Find duplicates, see what takes up space, sort files by date or type, create a project folder tree, list files |
| Any file | Compress to ZIP, 7Z or TAR.GZ, copy a Google Drive link, QR code, lock with a password, compare two files, send to the chat app of your country (WhatsApp, LINE, KakaoTalk, WeChat, Zalo) or Telegram |

Tools marked \* use AI models that run locally. They are not part of the installer: download and delete them in *Settings > Components*.
That page lists the ones that fit the language of the app, and any you already downloaded.

| Component | Download | Model |
|---|---|---|
| Background removal | 214 MB | BiRefNet lite |
| Picture upscaling | 5 MB | Real-ESRGAN |
| Object eraser | 198 MB | LaMa |
| Speech to text, one per language group | 36 to 43 MB | [tinyasr](https://github.com/dkaraush/tinyasr): Vietnamese; English, Spanish, Italian, Portuguese; Chinese; Japanese; Korean; Indonesian, Malay; French, German; Russian, Ukrainian; Thai |
| Speech to text, every language | 557 MB | Whisper large-v3-turbo |
| Vocal separation | 64 MB | UVR MDX-Net Voc FT (its author states no licence) |
| Text recognition, one per language | 13 to 25 MB | Tesseract: Vietnamese, Indonesian, Portuguese, Japanese, Korean, Chinese. Not needed when Windows already reads your language |
| Vietnamese AI voices | 227 MB | [VieNeu-TTS](https://github.com/pnnbao97/VieNeu-TTS) v3 Turbo, 25 voices |
| Multilingual AI voices | 115 MB | [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M), 32 voices: English, Spanish, French, Hindi, Italian, Portuguese, Chinese |
| AI voices for Indonesian, Portuguese, Korean, Japanese, English | 383 MB | [Supertonic 3](https://huggingface.co/supertone-oss-archive/supertonic-3), 10 voices. Its OpenRAIL-M licence forbids, among other things, imitating someone without permission |
| Translation, small | 1.3 GB | [Hy-MT3 1.8B](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF), run by llama.cpp |
| Translation, large | 4.8 GB | [Hy-MT3 7B](https://huggingface.co/tencent/Hy-MT3-7B-GGUF), for a graphics card with 8 GB |
| Speaker recognition | 79 MB | [Nemotron 3 Diarization](https://huggingface.co/onnx-community/Nemotron-3-Diarization-ONNX), up to 8 speakers |
| Voice likeness | 70 MB | VieNeu-TTS v3 Turbo, Vietnamese only |
| Deep scan for deleted files (not AI) | 27 MB | [PhotoRec](https://www.cgsecurity.org/wiki/PhotoRec) 7.2 |
| VPN (not AI) | 6 MB, 3 MB | [OpenVPN](https://openvpn.net/community/) 2.7.10, [WireGuard](https://www.wireguard.com/) 1.1.1 |

### Translate and dub

*Translate the subtitles* and *Dub into another language* listen to the file, translate it, then show every line for you to check: text, speaker, voice and, in
Vietnamese, how each person says "I" and "you". AI translation makes mistakes, mostly with names, jokes and forms of address, so read it before you publish. Lines that
are too long for their place are marked; shorten them yourself for a natural pace. Check whether each speaker was taken for a man or a woman, since a
high or low voice can be misjudged. Unfinished work stays in the `Dubbing` folder next to the settings for 7 days.

A dubbed file is tagged as read by an AI voice. The option to sound like the original speaker is off by default: use it only with that person's
permission.

### Recipes and pinned tools

A recipe runs several tools one after the other on every selected file and keeps only the final result. *Product picture* (remove the background,
crop to a square, add a logo, compress to under 200 KB) and *Vertical video* (cut the silence, turn to portrait, burn in subtitles, normalize the
loudness) are ready to use. Change them or make your own in *Settings > Recipes*. A file a step needs, such as the logo, is asked for once and
remembered. Conversion presets cannot be a step yet.

Recipes come first in the right-click menu, after the tools you pinned with *Pin* in their window.

### Watched folders

In *Settings > Watched folders*, pick a folder and a recipe or a preset. Every file you drop there afterwards is processed by itself, and the results go to its
`Results` subfolder or a folder you choose. Files that were already there are left alone. The background program must be running; the page shows whether it is
and can start it with Windows. (Windows only.)

## Capture and record

A hidden toolbar sits at the top edge of the screen and slides out when the pointer touches it. It captures the full screen, a
window, an object, a region, a scrolling window or text, and records the screen with system sound, microphone, webcam and, if you
want, the keys you press. The
image editor adds notes, blur, borders and watermarks; the video editor cuts, zooms and exports to MP4, WebM or GIF.

| Default keys | Action |
|---|---|
| PrtSc | Full screen |
| Alt + PrtSc | Active window |
| Shift + PrtSc | Window or object |
| Ctrl + PrtSc | Rectangular region |
| Ctrl + Alt + PrtSc | Scrolling window |
| Ctrl + Shift + PrtSc | Record the screen |

## Cut and merge without re-encoding

Picture and sound are copied as they are, so cutting takes seconds and loses no quality. It handles many segments, labels, chapters,
tracks and tags, finds silence, black frames and scene changes, and reads LosslessCut projects (`.llc`). A cut can only start at a
keyframe; the experimental "smart" mode re-encodes just the first part.

## Command line

```powershell
CtrlAltKit.exe --conversion-preset "To Mp3" --no-window a.wav b.flac
CtrlAltKit.exe --conversion-preset "To Mp4" --output-folder D:\out --no-window film.mkv
CtrlAltKit.exe --recipe "Vertical video" --no-window talk.mp4
CtrlAltKit.exe --tool crop-ratio --option ratio=9:16 --option mode=blur --no-window photo.jpg
CtrlAltKit.exe --tool dub --option to=es --no-window talk.mp4
CtrlAltKit.exe --view photo.psd
CtrlAltKit.exe --command photo.jpg
CtrlAltKit.exe --default-apps
CtrlAltKit.exe --watch-folders
CtrlAltKit.exe --files C:\left D:\right
CtrlAltKit.exe --files C:\site sftp://user@example.com/www
CtrlAltKit.exe --ssh user@example.com:22
CtrlAltKit.exe --table sales.csv
CtrlAltKit.exe --recover E:
CtrlAltKit.exe --text main.rs --line 120
CtrlAltKit.exe --uninstall
CtrlAltKit.exe --vpn office.ovpn
CtrlAltKit.exe --tool telegram-video --option account=free --no-window film.mkv
CtrlAltKit.exe --rename C:\photos
CtrlAltKit.exe --keep-awake 90
CtrlAltKit.exe --help
```

## Build

```powershell
cargo test --workspace
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

On a Mac, `scripts/whisper-mac.sh` builds the speech program and `scripts/package-mac.sh` makes the `.dmg`. On Linux, `scripts/whisper-linux.sh`,
`scripts/bsdtar-linux.sh` and `scripts/package-linux.sh` make the AppImage and the `.tar.gz`. `scripts/try.sh` tries both; [macos.yml](.github/workflows/macos.yml)
and [linux.yml](.github/workflows/linux.yml) show how they fit together.

[windows.yml](.github/workflows/windows.yml) builds the Windows packages on GitHub, and [docs/signing.md](docs/signing.md) explains how they will be signed.

The Windows script needs Rust 1.95, [NSIS](https://nsis.sourceforge.io) 3, the Windows SDK (`makeappx.exe`) and `ffmpeg.exe` in PATH. It writes the
setup program and the portable zip to `release\`.

| Crate | Role |
|---|---|
| `fc-model` | Presets, settings, file name templates, menu tree, translations |
| `fc-engine` | Conversion and its queue |
| `fc-capture` | Capture, recording, picture notes, toolbar (Win32) |
| `fc-book` | Reading and writing e-books, text from PDF |
| `sea-g2p` | Vietnamese text to phonemes for VieNeu-TTS (Apache-2.0, trimmed copy) |
| `tinyasr` | Small speech-to-text engine (Apache-2.0, copy without the AVX-512 code) |
| `fc-cut` | Lossless cutting and merging |
| `fc-view` | Opens any file for the viewer: picture decoders, pages, text, tables |
| `fc-files` | Copying, moving, comparing, renaming and searching for the file manager |
| `fc-remote` | SFTP, FTP, SSH, Telnet and serial connections, and the encrypted list of servers |
| `fc-recover` | Finds deleted files on NTFS, FAT and exFAT; runs PhotoRec |
| `fc-csv` | Reads, edits and writes CSV files without changing what was not touched |
| `fc-text` | The text editor without its window: documents, carets, colours, search, compare |
| `fc-uninstall` | Lists installed apps, runs their uninstallers and finds what is left |
| `fc-vpn` | Reads OpenVPN and WireGuard profiles, runs the two engines and the firewall rules |
| `fc-keys` | The keyboard hook: typing, changed keys, shortcuts; keep-awake (Win32) |
| `fc-typing` | The core of the typing tool: Telex, VNI, Hangul, romaji, pinyin, zhuyin, dictionaries |
| `fc-tools` | Tools by file type and the AI components |
| `fc-app` | `CtrlAltKit.exe`: egui interface and command line |
| `fc-shell` | `FileConverterShell.dll`: right-click menu (`IExplorerCommand`) |

Some internal names still say `FileConverter`, so that new versions install over the old ones and keep their settings.

## Licence

GPL v3, like the original project by Adrien Allard. The default presets come from the original project. `crates/sea-g2p` and
`crates/tinyasr` are Apache-2.0 and keep their own licences. The AI components are downloaded from their authors under the licence shown in *Settings > Components*.

SSH comes from [russh](https://github.com/Eugeny/russh) and the terminal screen from [alacritty_terminal](https://github.com/alacritty/alacritty) (both Apache-2.0). `vendor/pageant` is russh's Pageant library (Apache-2.0) with one line changed.
OpenVPN (GPL-2.0) and WireGuard for Windows (MIT) are downloaded from their authors and run as separate programs.
PhotoRec by Christophe Grenier is GPL-2.0 or later; it is downloaded from its author and runs as a separate program. The two small disk images in `crates/fc-recover/images` are Brian Carrier's
[Digital Forensics Tool Testing](https://dftt.sourceforge.net) images (GPL).

The typing dictionaries come from their original publishers: Japanese from [Mozc](https://github.com/google/mozc) (BSD-3-Clause, with data from IPAdic and ICOT, see
[its notice](https://github.com/google/mozc/blob/35102abb61974c3688ba8db6aea47c0798918fa4/src/data/dictionary_oss/README.txt)), Simplified Chinese from [rime-ice](https://github.com/iDvel/rime-ice) (GPL-3.0), Traditional Chinese from
[libchewing-data](https://codeberg.org/chewing/libchewing-data) (LGPL-2.1 or later).
