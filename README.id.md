<p align="center"><img src="assets/logo.png" width="420" alt="Ctrl-Alt-Kit"></p>

# Ctrl-Alt-Kit

[English](README.md) · [Tiếng Việt](README.vi.md) · **Bahasa Indonesia** · [Português](README.pt-BR.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [简体中文](README.zh-Hans.md) · [繁體中文](README.zh-Hant.md)

Ubah format, tangkap layar, dan rekam layar langsung dari menu klik kanan Windows Explorer. Gratis, sumber terbuka, ditulis dengan Rust.

Semuanya berjalan di komputer Anda. File tidak dikirim ke mana pun, kecuali oleh alat "Google Drive". Aplikasi hanya menanyakan versi baru ke github.com paling banyak sekali sehari ([halaman privasi](PRIVACY.md), bahasa Inggris).

Sejak 0.21 juga ada editor teks dan kode, penghapus aplikasi, serta VPN lewat OpenVPN, WireGuard, dan Surfshark.

![Ctrl-Alt-Kit](docs/images/command.gif)

| | |
|---|---|
| ![Lihat hampir semua jenis file](docs/images/viewer.png) | ![Kelola file dalam dua panel](docs/images/files.png) |
| Lihat hampir semua jenis file | Kelola file dalam dua panel |
| ![Semua alat dalam satu jendela](docs/images/home.id.png) | ![Folder yang bekerja sendiri](docs/images/watch.png) |
| Semua alat dalam satu jendela | Folder yang bekerja sendiri |

## Pemasangan

| File | Untuk |
|---|---|
| `CtrlAltKit-<versi>-setup.exe` | Pengguna saat ini, tanpa hak administrator. Mengaktifkan menu klik kanan |
| `CtrlAltKit-<versi>-portable.zip` | Ekstrak lalu jalankan. Pengaturan disimpan di folder yang sama |

Unduh dari [halaman rilis](https://github.com/abeveno/ctrlaltkit/releases). Perlu Windows 10 atau 11 64-bit. File belum ditandatangani secara digital, jadi SmartScreen mungkin memberi peringatan.
Bahasa aplikasi mengikuti Windows; ubah di *Pengaturan > Aplikasi > Bahasa*.

## Dibuat untuk Indonesia

- **Suara AI bahasa Indonesia** ([Supertonic 3](https://huggingface.co/supertone-oss-archive/supertonic-3), 10 suara) untuk membuat buku audio dan menyulih suara video.
- **Ucapan ke teks dan subtitle bahasa Indonesia** ([tinyasr](https://github.com/dkaraush/tinyasr), sekitar 35 MB).
- **Pengenalan teks (OCR) bahasa Indonesia**, termasuk untuk membuat PDF hasil pindai bisa dicari.
- **Kirim lewat WhatsApp**: file disalin dan WhatsApp dibuka; pilih orangnya lalu tekan Ctrl+V.
- **Kotak perintah mengerti bahasa Indonesia**: ketik *hapus latar belakang*, *kompres 200kb*, *subtitle bahasa inggris*.
- Hanya model yang cocok dengan bahasa Anda yang ditampilkan.

## Yang bisa dilakukan

| Klik kanan | Alat |
|---|---|
| Gambar | Ubah format, hapus latar belakang\*, perbesar\*, hapus objek\*, potong 1:1, 4:5, 9:16, 16:9, tambah logo, kompres ke ukuran tertentu, salin teks (OCR), hapus EXIF dan GPS |
| Video | Ubah format, ambil suara ke MP3, subtitle\*, terjemahkan subtitle\*, sulih suara\*, pisahkan vokal\*, buang jeda, jadikan vertikal, kompres ke ukuran tertentu |
| Audio | Ubah format, transkrip\*, kurangi derau, ratakan volume |
| PDF, Word | Gabung, pisah, kompres, OCR, bacakan, buku audio\* |
| Excel, CSV | Lihat dan edit CSV, gabung, hapus baris ganda, pisah per kolom, grafik cepat |
| Server | FTP dan SFTP di pengelola file, terminal SSH bergaya PuTTY; akun disimpan terenkripsi |
| File terhapus | Pulihkan dari drive NTFS, FAT, exFAT dan kartu memori (Windows) |
| Arsip | Ekstrak ZIP, RAR, 7Z, TAR, ISO, dan lainnya, juga yang berkata sandi |
| Folder | Cari file ganda, lihat apa yang memakan ruang, rapikan file |

Juga ada penampil untuk sekitar 340 jenis file, pengelola file dua panel, pemotong video tanpa kompresi ulang, resep (beberapa alat berurutan), dan folder yang dipantau.

## Model AI

Alat bertanda \* memakai model AI yang berjalan di komputer Anda. Model tidak disertakan dalam pemasang: unduh dan hapus di *Pengaturan > Komponen*.
Terjemahan memakai [Hy-MT3](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF). Suara AI tidak boleh dipakai untuk meniru seseorang tanpa izin.

## Kotak perintah

Pilih file di Explorer, tekan `Ctrl + Alt + K`, lalu ketik apa yang Anda inginkan. Pintasan ini bekerja selama bilah alat tersembunyi aktif.

## Papan ketik, tetap menyala, dan ganti nama

- **Pengetikan** (*Pengaturan > Pengetikan*): ketik bahasa Vietnam, Korea, Jepang, Tionghoa, dan aksen Portugis di semua program. Singkatan bisa dijadikan teks lengkap. Kamus bahasa Jepang dan Tionghoa diunduh terpisah.
- **Papan ketik** (*Pengaturan > Keyboard*): ubah fungsi tombol, atau beri tugas pada pintasan: mengetik teks, membuka program atau situs, menjalankan fitur Ctrl-Alt-Kit. Pengaturan dari PowerToys bisa dibawa ke sini.
- **Tetap menyala** (*Pengaturan > Tetap menyala*): komputer tidak tidur selama waktu yang Anda pilih.
- **Ganti nama banyak file**: klik kanan file, lihat semua nama baru sebelum diubah, dan urungkan bila perlu.

## Tangkap dan rekam layar

Bilah alat tersembunyi muncul saat penunjuk menyentuh tepi atas layar. `PrtSc` menangkap layar penuh, `Ctrl + PrtSc` area tertentu, `Ctrl + Alt + PrtSc` jendela bergulir, dan `Ctrl + Shift + PrtSc` merekam layar.

## Selengkapnya

Penjelasan lengkap, baris perintah, dan cara membangun ada di [README bahasa Inggris](README.md). Perubahan tiap versi ada di [changelog](CHANGELOG.md). Terjemahan ada di `crates/fc-model/lang/id.po`; koreksi sangat diterima. Lisensi: GPL v3.
