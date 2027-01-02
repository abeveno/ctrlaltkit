# Changelog

**English** · [Tiếng Việt](CHANGELOG.vi.md)

## 0.22.0

A version for Linux, a review of the whole app for security holes and lost data, and the same version number on Windows, Linux and macOS.

- **Linux**: an AppImage and a `.tar.gz` for 64-bit Intel/AMD computers, made with Bazzite in mind: it installs without an administrator password and adds itself to the right-click menu of Dolphin and GNOME Files. Converting, the tools, the viewer, the file manager with servers, the terminal, the CSV, text and video editors are included. Screen recording, the capture toolbar, VPN, uninstaller, file recovery, typing and keyboard tools are not available on Linux yet.
- **Files from strangers**
  - Pictures (SVG), e-books and web pages can no longer load files from your computer or your network, which could give away your Windows sign-in.
  - A playlist posing as a video is refused, for the same reason.
  - Word, Excel and PowerPoint never run the macros of a document they convert. Documents with a password give an error instead of hanging.
  - Damaged or hostile PDF, MOBI, EPUB, Excel, icon, DICOM and archive files no longer fill the memory or the disk, and no longer crash the app.
  - Unpacked files keep the "downloaded from the internet" mark in every archive type.
- **VPN**: a prepared `.ovpn` file could hide commands from the check; this is closed. The app refuses a VPN service that is not its own, and accepts keys only from the profile's own folder.
- **Administrator rights**: PhotoRec is checked and copied to a protected folder before it runs as administrator, and the app loads Windows libraries only from the Windows folder.
- **Servers**: a changed FTPS certificate now gives a red warning. A password typed for one server is never sent to another. Pasting several lines into the terminal asks first. Silent or flooding servers no longer block the app.
- **Nothing is lost**
  - Moving a file to a server deletes your copy only after the server confirms the size.
  - Closing warns about files you edited on a server and have not sent back, and about unsaved segments in the video cutter.
  - The CSV editor keeps a copy of an unsaved table in case the app stops, and, like the text editor, warns before saving over a file it could not read completely.
  - An interrupted batch rename is put back the next time.
  - Damaged settings are kept beside the new ones, and two windows no longer overwrite each other's settings.
- **Recording** can be stopped during the countdown, and goes on when the screen resolution changes.
- The typing tool does nothing in password boxes, except in browsers and apps built like one, where it cannot see them.

## 0.21.0

An uninstaller, a VPN client for OpenVPN, WireGuard and Surfshark, and a text and code editor in the style of Notepad++.

- **Uninstall apps**: desktop and Store apps in one list with size and date. Remove several in a row; afterwards the app shows what they left behind and you choose what to clean. Folders go to the Recycle Bin and registry keys are saved first, so both can be brought back.
- **VPN**: add `.ovpn` and WireGuard `.conf` files, or use your Surfshark subscription over WireGuard or OpenVPN (UDP, TCP) with a list of countries, how busy each server is, and favourites. It can block the internet when the VPN drops. OpenVPN (6 MB) and WireGuard (3 MB) are downloaded the first time you need them.
- **Text and code editor**: tabs, colours for many languages, folding, many carets, column selection, macros, bookmarks, find and replace in files with regular expressions, comparing two files, two views, a list of functions, encodings and line ends. Open files and unsaved text come back the next time.
- Text and code files can open in the editor with a double-click (*Settings > Default apps*).
- F4 in the file manager and *Edit* in the viewer now open the new editor.
- Command line: `--text`, `--uninstall`, `--vpn`.

The uninstaller and the VPN are for Windows only. The VPN does not include Surfshark's Dausos and IKEv2 protocols, and Notepad++ plugins do not work in the editor.

## 0.20.0

Servers in the file manager, an SSH terminal, recovery of deleted files, a CSV editor and video for Telegram.

- **FTP and SFTP in the file manager**: press `Ctrl + F`, pick a server, and it opens in a pane like a folder. Copy both ways, rename, delete, create folders, change permissions, and edit a file in your own editor: the app offers to send it back when you save. FTP over TLS is supported.
- **Saved servers, encrypted**: addresses, user names and passwords are encrypted for your Windows account, with a master password on top if you want one. The app warns when a server's key or certificate is not the one it knows.
- **Terminal** in the style of PuTTY: SSH, Telnet, raw TCP and serial (COM) ports, in tabs. Keys made by PuTTY or OpenSSH, Pageant, a server to go through, port forwarding, five colour schemes, search, and saving the output to a file. It can import your PuTTY sessions.
- **Recover deleted files** from NTFS, FAT and exFAT drives, memory cards and disk images. The *quick scan* finds recently deleted files with their names and folders, and shows them before you save. The *deep scan* uses [PhotoRec](https://www.cgsecurity.org/wiki/PhotoRec), a 27 MB download, to recognize files by their content, also on a formatted drive. The drive being recovered is only read.
- **CSV editor**: opens big files, detects the separator and the encoding, and writes the file back the same way. Filter by column, sort, find and replace with regular expressions, move and split columns, remove duplicate rows, sums for the selected cells, undo.
- **Video for Telegram**: an MP4 that plays inside the chat and stays under 2 GB, 4 GB (Premium) or 50 MB (bots), by compressing or by cutting into parts without losing quality.
- In the file manager, `Ctrl + F` now opens the servers; search is `Alt + F7`.
- Windows disappear the moment you close them; cleaning up goes on behind.
- Removing the right-click menu no longer hangs for a minute and a half when the Windows 11 menu had just been used. Uninstalling waits for it, so it is quick again too.
- Command line: `--files sftp://user@host/folder`, `--ssh`, `--recover`, `--table`.

Recovery is for Windows only and asks for administrator permission to read a drive. Files deleted from an SSD are often gone within minutes, and no program can bring them back.

## 0.19.0

A typing tool for Vietnamese, Korean, Japanese, Chinese and Portuguese, and a right-click menu that shows everything again.

- **Typing tool** (*Settings > Typing*): type your language in every program. The app offers the ways of typing that fit its language first; the others are one click away.
  - **Vietnamese**: Telex, VNI, VIQR and Simple Telex, working the way UniKey and EVKey do: marks typed anywhere in the word, spell check that leaves English words alone, old or new mark placement, and the Unicode, TCVN3 (ABC) and VNI Windows encodings.
  - **Korean**: the 2-set keyboard. **Portuguese**: accents such as `n~ao` on a US keyboard.
  - **Japanese** (romaji), **Simplified Chinese** (pinyin) and **Traditional Chinese** (zhuyin): pick the characters from a small list next to the cursor. Each needs a dictionary, which you download once from the same page.
- **On and off** with Ctrl + Shift (or another key you choose), or a click on the icon next to the clock, which shows what you are typing. It remembers the choice for each program.
- **Abbreviations**: `vn` and a space gives `Việt Nam`. Lists from UniKey and EVKey can be imported.
- **Fixed: empty submenus in the right-click menu.** Windows 11 shows only one level inside an app's menu, so *Video tools* and *More formats* opened to nothing. Those entries now open their own menu at the mouse pointer, in the first Windows 11 menu and in *Show more options*.
- Command line: `--typing`.

The typing tool is for Windows only. It does not work on the lock screen or in programs run as administrator. Close UniKey, EVKey or another typing tool first, or every letter is changed twice.

## 0.18.0

Change your keys, make your own shortcuts, keep the computer awake and rename many files at once.

- **Change a key** (*Settings > Keyboard*): make a key act as another key or shortcut, type a text, open something, or do nothing.
- **Your own shortcuts**: give a key combination a job, in every program or only one. It can press other keys, type a text with several lines, open a program, file or web page, or run a Ctrl-Alt-Kit feature.
- **Keep awake** (*Settings > Keep awake*): no sleep until you turn it off, for some time, or until a time of day, with or without the screen. Also in the menu of the icon next to the clock.
- **Bring over your PowerToys settings**: one button copies the keys and shortcuts of Keyboard Manager, and Awake. PowerToys itself is not changed; turn those two off there afterwards.
- **Rename many files**, now from the right-click menu too: regular expressions, counters, dates from the file or the photo, upper and lower case, files inside folders. Every new name is shown first, and *Undo* brings the old names back. PowerRename's codes work.
- **About** page in *Settings*: the version, a check for updates and *Update now*.
- Command line: `--rename`, `--keyboard`, `--awake`, `--keep-awake`, `--about`.

Keys and keep-awake are for Windows only. Changed keys do not work on the lock screen or in programs run as administrator.

## 0.17.0

The app now fits the country, not only the language of the menus.

- **Only the AI models you can use**: *Settings > Components*, the voice lists and the language lists follow the language of the app. In Indonesian you see Indonesian models, never the Vietnamese ones. Models you already downloaded stay listed, so you can remove them.
- **New AI voices for Indonesian, Portuguese, Korean and Japanese** (Supertonic 3, 10 voices), for audiobooks and dubbing. Amounts of money, percentages and decimals are read as words.
- **Text recognition (OCR) for Indonesian, Portuguese, Japanese, Korean, Simplified and Traditional Chinese**, for computers where Windows does not have it. Words in Japanese and Chinese are no longer split by spaces.
- **Send to the chat app people use where you live**: WhatsApp (English, Indonesian, Portuguese, Traditional Chinese), LINE (Japanese, Traditional Chinese), KakaoTalk (Korean), WeChat (Simplified Chinese), Zalo (Vietnamese). Telegram is everywhere. The file is copied and the app opens: choose the person, then press Ctrl + V.
- **The command box understands Indonesian, Portuguese, Japanese, Korean and Chinese**, such as *hapus latar belakang*, *動画を8MBに圧縮* or *일본어로 번역*.
- Spelling is checked in the language of the text, when Windows has its dictionary. Before, only Vietnamese and English were checked.
- *Read aloud* recognizes the language of the text and picks a Windows voice that speaks it. Audiobooks without a stated language are recognized too.
- Old text files and old ZIP archives are read with the encoding used in your country, even on an English Windows.
- Traditional Chinese books are read with the right sound for characters that have several.
- The contents page of converted books is titled in the language of the book.
- Speech to text no longer skips a whole sentence when two follow each other closely, which happened above all in Korean and Japanese. In our Korean test (10 pairs of sentences) the errors went from 8.2% to 0.9%.
- Fixed: the *Start* button of the dubbing window said "start point" in six languages, and a few other labels had the wrong meaning. Long descriptions no longer push the *Download* buttons out of the *Components* page.
- README in all eight languages.

## 0.16.0

Type what you want to do, and let folders work by themselves.

- **Command box**: select files in Explorer, press Ctrl + Alt + K and type what you want, such as *compress*, *mp3* or *remove background*. It lists only what fits those files, understands Vietnamese with or without accents, and puts what you use most first. With no file selected it works on the picture or text you copied. The shortcut needs the hidden toolbar to be on; the *Command box* button in the main window always works.
- **Watched folders** (*Settings > Watched folders*): drop a file into a folder and a recipe or a preset runs on it by itself. Files already there are left alone, unfinished downloads are waited for, and the original can move to a subfolder when it is done. The background program must be running.
- **Update now**: the app downloads the new version from GitHub, checks its SHA-256, installs it and opens again. It works from this version on, so get 0.16.0 itself from the download page.
- Recipes can put their results in a folder of your choice.
- Command line: `--command`, `--watch-folders`.
- New [privacy page](PRIVACY.md): every connection the app makes, and why.

## 0.15.0

Double-click a file to open it in the viewer.

- **Settings > Default apps**: choose the files that open in the Ctrl-Alt-Kit viewer when you double-click them, by group (pictures, camera RAW, video, music, design, PDF, e-books, text, archives) or one extension at a time.
- Types no program holds yet open in the viewer as soon as you press *Apply*. For types that already have a default program, such as JPG with IrfanView, Windows requires you to confirm: the page lists them with the program that holds them, and a button opens the right page of Windows Settings.
- *Stop using it for all files* gives the types back to the program they had before. Uninstalling does the same.
- The setup program has a new option that opens this page after installing. It is off unless you tick it.
- In the viewer's File menu: *Open files with this viewer...*, and *Open in another program*.
- Command line: `--default-apps`.

## 0.14.0

A viewer for almost any file, and a two-pane file manager.

- **Viewer**, in the manner of IrfanView: right-click a file and pick *View*. It opens about 340 file extensions: pictures and camera RAW, PDF, e-books, Word, Excel, video, music, drawings (SVG, DXF, DWG, HP-GL), fonts, archives and text. Anything else can be read as text or as bytes.
- In the viewer: next and previous file in the folder, zoom, rotate, flip, crop, resize, automatic colours, thumbnails, slideshow, full screen, EXIF with the place on a map, search in text, save as, print, set as wallpaper. The original file is never changed unless you save over it.
- PDF, multi-page TIFF and DjVu show page by page; animated GIF, PNG, WebP and MNG play.
- **File manager** with two panes, in the manner of Total Commander: F3 view, F4 edit, F5 copy, F6 move, F7 new folder, F8 delete, with tabs, favourites, thumbnails and quick view in the other pane.
- Copying runs in the background. When a name is already taken you see both files and choose: replace, replace if older, keep both or skip.
- Also in the file manager: rename many files with a pattern and a preview, compare and synchronize two folders, search by name, text, size and date, and go into an archive as if it were a folder.
- Deleting uses the Recycle Bin. Shift + Delete removes for good and always asks first.
- Right-click a folder, or two, to open them in the file manager.
- Ctrl-Alt-Kit is listed under *Open with*. It does not change your default programs.
- Command line: `--view` and `--files`.

## 0.13.0

Translated subtitles and dubbing. Everything runs on your computer.

- New tool: **Translate the subtitles**, for videos, sound files, SRT and VTT. It writes down what is said, or takes a subtitle file you already have, and translates it into about 100 languages. Save it as SRT or VTT, with both languages if you like, or burn it into the picture.
- New tool: **Dub into another language**. It tells the speakers apart (up to 8), gives each one a voice, and either replaces the original voices while keeping the music and sound effects, or reads over the quieter original sound.
- Voices: VieNeu-TTS for Vietnamese; Kokoro for English, Spanish, French, Hindi, Italian, Portuguese and Chinese.
- **You check every line before the file is made**: correct the text, change who is speaking and with which voice, set how each person says "I" and "you" (in Vietnamese), listen to a line, or translate it again. Lines that are too long for their place are marked. Your work is saved as you go and kept for 7 days.
- The voice can sound like the original speaker, in Vietnamese only. This is off unless you turn it on for a person. Only use it with that person's permission.
- Translation uses Hy-MT3: a small model (1.3 GB), or a large one (4.8 GB) for a graphics card with 8 GB.
- With several files selected, both tools do everything in one go without the review.
- When a tool needs several components, they are listed together and downloaded with one button.

## 0.12.0

Speech to text without the big download.

- **Speech to text** and **subtitles** have a new AI model, [tinyasr](https://github.com/dkaraush/tinyasr): about 40 MB per language instead of 557 MB. A minute and a half of speech takes about 3 seconds on a desktop computer. It writes punctuation, capital letters and numbers, and splits long transcripts into paragraphs.
- Download only the languages you need: Vietnamese, English, Spanish, Italian, Portuguese, Chinese, Japanese, Korean, Indonesian, Malay, French, German, Russian, Ukrainian, Thai.
- *Detect* recognizes the language of each file; when its model is missing, the tool says which one to download.
- Whisper is still there: choose it under *AI model*. If you have already downloaded it, it stays the default until you download a small model.
- Subtitles from tinyasr are split into even lines, after a comma or a pause where possible.
- Chinese and Japanese transcripts no longer have spaces between sentences.

## 0.11.0

Recipes. Several tools in one click, on as many files as you select.

- **Recipes**: put tools one after the other, give the recipe a name, and it shows up in the right-click menu. Every file goes through all the steps; only the final result is kept, next to the original.
- Two recipes are ready to use. *Product picture*: remove the background, crop to a square, add your logo, compress to under 200 KB. *Vertical video*: cut the silence, turn to portrait, burn in the subtitles, normalize the loudness.
- Make and edit recipes in *Settings > Recipes*. Only tools that can follow the previous step are offered.
- New tool: **Burn subtitles into the video**, from speech (AI, on your computer) or from an SRT or VTT file. Choose the size, colour, position, and an outline or a box behind the text, with a preview on a frame of the video.
- **Pinned tools**: press *Pin* in the window of a tool and it moves to the top of the right-click menu. The full list is in *Settings > Application*.
- Command line: `--recipe "Vertical video" *.mp4 --no-window` and `--list-recipes`.

## 0.10.1

A fix for the right-click menu.

- Fixed: after installing over an older version, the Windows 11 right-click menu kept showing the old items until a restart.
- *Read aloud*, which uses the voices of Windows, has a button that switches to the AI voices.

## 0.10.0

Audiobooks. Turn a book or a document into an audiobook with an AI voice that runs on your computer.

- New tool: **Make an audiobook with an AI voice**, for EPUB, AZW3, MOBI, FB2, HTML, Word, PDF, TXT and Markdown.
- **Vietnamese**: 25 voices from the north, centre and south, by VieNeu-TTS. English words inside Vietnamese text are read too.
- **English (American and British), Spanish, French, Hindi, Italian, Portuguese and Chinese**: 32 voices by Kokoro.
- Saved as M4B with chapters and a cover, as one MP3, or as one MP3 per chapter. The speed can be set from 0.5x to 2x.
- The language is chosen from the book. *Only read about one minute* lets you try a voice first.
- Page numbers, contents pages and footnote marks are left out. Numbers, dates and money are read as words.
- A long book can be stopped and continued: what was read is kept for 14 days, even after a crash or a power cut.
- Tools that take long now show the time left.

The voices are optional downloads in *Settings > Components*: 227 MB for Vietnamese and 115 MB for the other languages, plus ONNX Runtime (92 MB) if no other AI component is installed. The installer does not grow by that size.

Good to know: reading runs on the processor, at about four to five times the speed of speech on an 8-core computer, so a ten-hour book takes two to three hours. Japanese is not supported. A scanned PDF needs the OCR tool first.

## 0.9.0

E-books. Convert back and forth between the formats of e-readers, from the right-click menu.

- **Reads** EPUB, AZW3, MOBI, AZW, PRC, FB2, HTML, TXT, Markdown, the comics CBZ and CBR, Word and PDF.
- **Writes** EPUB, AZW3, MOBI, FB2, Word (DOCX), HTML, TXT and PDF.
- Seven new presets: *To Epub*, *To Azw3*, *To Mobi*, *To Docx*, *To Txt*, *More formats > To Fb2* and *To Html*. *To Pdf* accepts books too. Existing settings get them as well.
- Cover, table of contents, links, footnotes, pictures, tables, title and author are carried over.
- **PDF to book**: lines are joined back into paragraphs that fit any screen. Page numbers and running heads are removed, columns are read in order, chapters come from the PDF outline or from the headings.
- **Book to PDF**: with a cover, a contents page and an outline. Page size (A4 to A6, or 6" and 10" e-reader) and text size are in the settings of the preset.
- Spelling check, reading aloud and file comparison accept books.

Good to know: books protected against copying (DRM) are refused. A scanned PDF needs the OCR tool first. Drawings made of lines in a PDF are not kept, only pictures. Book to PDF uses Microsoft Edge, which is part of Windows. KFX books are not supported.

## 0.8.0

New tool: **Extract the sound** of a video as MP3, M4A, WAV, FLAC, or the original sound untouched.

Then fifty small improvements, one per line.

### Convert

1. The default presets accept more files: ASF, DIVX, F4V, M2TS, MTS, MXF, VOB, AIF, CAF, AC3, AMR, DTS, MKA and others. Existing settings get them too.
2. MP4, MOV and M4A start playing before the whole file has arrived, for example on a web page.
3. WebM and OGV always use a colour format that browsers can play.
4. If the graphics card cannot encode a video, the processor takes over instead of failing.
5. The computer does not go to sleep during a conversion.
6. A file that is open in another program gets its own message.
7. So does a full disk.
8. The tools accept JPEG XL, HEIF and DDS pictures, and more kinds of video and sound.
9. Results can go to a folder you choose: *Save in* on the main window, `--output-folder` on the command line.

### Main window, progress and settings

10. One file can be taken off the list.
11. A dropped folder can be replaced by the files inside it.
12. Ctrl+V pastes files copied in Explorer, Ctrl+O chooses files, Enter converts.
13. The list shows how many files there are, their size and their kinds.
14. The last preset used for each file type is selected again.
15. Cutting and merging work with very long lists of files.
16. *Try again* repeats only the files that failed.
17. *Open* opens a result straight away.
18. The size before and after is shown, with the difference in percent.
19. The window title shows the percentage, and the taskbar button flashes at the end.
20. An error can be copied, and the number of failed files is shown.
21. Settings ask before closing with unsaved changes; Ctrl+S saves.

### Command line

22. Preset and tool names no longer need exact capitals or spaces, and a wrong name gets a suggestion.
23. Each file is printed as soon as it is finished.

### File tools

24. On USB sticks and network drives, which have no Recycle Bin, files are kept instead of being deleted for good.
25. TAR.GZ no longer claims to have a password.
26. If the archive cannot be removed after extracting, the extracted files are still reported. It is kept when links were skipped.
27. Locking a folder keeps empty folders and file dates.
28. Removing duplicate rows keeps the other sheets of an Excel file, and tools that read one sheet say so.
29. "12.50" and "9.00" in a CSV file become numbers in Excel and keep their decimals.
30. Text boxes in Word files are no longer read twice.
31. Footnotes, endnotes, headers and footers of Word files are read as well.
32. Old Japanese, Chinese and Korean text files are read correctly on computers in those languages, and old Vietnamese ones get properly joined accents.
33. Merging tables into sheets always names each sheet after its file.
34. CSV files keep their own separator, and TSV files stay TSV.
35. Compressing a picture never makes it larger.
36. Files with the same name from different folders can go into one archive.
37. Split a PDF: *the pages I choose, in one file*, in the order you type them.

### Video, sound and cutting

38. Smart cut works together with a changed frame rate, and chapters follow the new speed.
39. `film.mp4` and `film.mkv` in one folder no longer overwrite each other's project.
40. A failed download leaves an existing file with the same name alone.
41. Removing noise and normalizing loudness work on OGG, Opus and WAV files with a cover picture.
42. Videos with non-square pixels, such as DVDs and old camcorders, are no longer squashed.
43. Ctrl+Z also undoes ticking a segment.
44. When no picture matches, the cutter says so and leaves no empty folder.

### Capture and picture editor

45. If saving, copying or sending a capture fails, the picture opens in the editor instead of being lost.
46. Pressing Delete while dragging a shape no longer closes the editor.
47. Ctrl+Shift+Z redoes.
48. Saving an animated GIF from the editor asks for a new name, because only its first frame is open.
49. Discarding a recording takes two clicks.
50. A plain letter or digit can no longer become a global hotkey, and the colour picker takes the colour you see, including shapes.

## Earlier versions

See the [releases page](https://github.com/abeveno/ctrlaltkit/releases).
