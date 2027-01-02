//! Thử với hai đĩa mẫu của Brian Carrier (dftt.sourceforge.net, GPL), có file bị phân mảnh và bị xoá.

use std::io::Read;

use md5::{Digest, Md5};

use crate::deep::{Deep, Kind, PROGRAM};
use crate::*;

fn image(name: &str, folder: &Path) -> PathBuf {
    let file = fs::File::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("images").join(name)).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        if entry.name().unwrap().ends_with(".dd") {
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            let path = folder.join("disk.dd");
            fs::write(&path, data).unwrap();
            return path;
        }
    }
    unreachable!()
}

/// (đường dẫn, cỡ, md5, trạng thái), xếp theo đường dẫn.
fn listing(disk: &Disk, scan: &Scan) -> Vec<(String, u64, String, State)> {
    let mut list: Vec<_> = scan.found.iter().map(|f| {
        let data = scan.read(disk, f, u64::MAX).unwrap();
        assert_eq!(data.len() as u64, f.size);
        (format!("{}/{}", f.folder, f.name), f.size, Md5::digest(&data).iter().map(|b| format!("{b:02x}")).collect(), f.state)
    }).collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list
}

#[test]
fn deleted_files_on_ntfs_come_back_whole() {
    let folder = tempfile::tempdir().unwrap();
    let disk = Disk::open(&image("7-undel-ntfs.zip", folder.path())).unwrap();
    let scan = scan(&disk, &Progress::default()).unwrap();
    assert_eq!(scan.system, "NTFS");
    let good = |path: &str, size, md5: &str| (path.to_owned(), size, md5.to_owned(), State::Good);
    assert_eq!(listing(&disk, &scan), [
        good("/frag1.dat", 1584, "7a3bc5b763bef201202108f4ba128149"),
        good("/frag2.dat", 3873, "0e80ab84ef0087e60dfc67b88a1cf13e"),
        good("/mult1.dat", 3801, "ffd27bd782bdce67750b6b9ee069d2ef"),
        good("/mult1.dat_ADS", 1234, "ba1b9eedb1c091ddca253d35dde8f616"),
        good("/res1.dat", 101, "9036637712b491904cd0bfbdbe648453"),
        good("/sing1.dat", 780, "59b20779f69ff9f0ac5fcd2c38835a79"),
        // Mục của thư mục dir3 đã được dùng lại cho res1.dat.
        good("?/sing2.dat", 1005, "c229626f6a71b167ad7e50c4f2fccdb1"),
        good("dir1/dir2/frag3.dat", 2027, "21121699487f3fbbdb9a4b3391b6d3e0"),
        good("dir1/mult2.dat", 1715, "59cf0e9cd107bc1e75afb7374f6e05bb"),
    ]);
    // Ngày 29 tháng 2 năm 2004.
    let days = scan.found.iter().map(|f| f.modified.unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 86400);
    assert!(days.into_iter().all(|d| (12476..=12478).contains(&d)));
}

#[test]
fn deleted_files_on_fat_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let disk = Disk::open(&image("6-undel-fat.zip", folder.path())).unwrap();
    let scan = scan(&disk, &Progress::default()).unwrap();
    let found = listing(&disk, &scan);
    let whole = |name: &str, md5: &str| assert!(found.iter().any(|f| f.0.ends_with(name) && f.2 == md5), "{name}");
    whole("ing.dat", "59b20779f69ff9f0ac5fcd2c38835a79");
    whole("ult1.dat", "ffd27bd782bdce67750b6b9ee069d2ef");
    whole("ult2.dat", "59cf0e9cd107bc1e75afb7374f6e05bb");
    // Ba file phân mảnh được tìm thấy nhưng nội dung không chắc đúng, vì FAT không còn ghi các mảnh.
    assert_eq!(found.len(), 6);
    assert!(scan.found.iter().all(|f| f.guess));
}

#[test]
fn saving_keeps_folders_and_never_overwrites() {
    let folder = tempfile::tempdir().unwrap();
    let disk = Disk::open(&image("7-undel-ntfs.zip", folder.path())).unwrap();
    let mut scan = scan(&disk, &Progress::default()).unwrap();
    let out = folder.path().join("ra");
    let at = scan.found.iter().position(|f| f.name == "frag3.dat").unwrap();
    let first = scan.save(&disk, &scan.found[at], &out, true, &Progress::default()).unwrap();
    assert_eq!(first, out.join("dir1").join("dir2").join("frag3.dat"));
    assert_eq!(first.metadata().unwrap().modified().unwrap(), scan.found[at].modified.unwrap());
    let second = scan.save(&disk, &scan.found[at], &out, true, &Progress::default()).unwrap();
    assert_eq!(second, out.join("dir1").join("dir2").join("frag3 (2).dat"));
    assert!(fs::read(first).unwrap() == fs::read(second).unwrap());
    // Tên xấu trên đĩa không dẫn ra ngoài.
    scan.found[at].name = "..".into();
    scan.found[at].folder = "../..//C:/con.txt".into();
    let path = scan.save(&disk, &scan.found[at], &out, true, &Progress::default()).unwrap();
    assert!(path.starts_with(&out) && path.components().all(|c| c != Component::ParentDir), "{}", path.display());
}

/// Đĩa hỏng bất kỳ chỗ nào cũng không được làm dừng chương trình hay đọc mãi.
#[test]
fn damaged_disks_do_no_harm() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["6-undel-fat.zip", "7-undel-ntfs.zip"] {
        let path = image(name, folder.path());
        let whole = fs::read(&path).unwrap();
        let mut noise = 12345u32;
        for round in 0..40 {
            let mut data = whole.clone();
            for _ in 0..if round % 4 == 0 { 4 } else { 3000 } {
                noise = noise.wrapping_mul(1664525).wrapping_add(1013904223);
                let most = if round % 4 == 0 { 512 } else { data.len() as u32 };
                let at = (noise >> 8) % most;
                data[at as usize] = noise as u8;
            }
            fs::write(&path, data).unwrap();
            let disk = Disk::open(&path).unwrap();
            if let Ok(scan) = scan(&disk, &Progress::default()) {
                for found in &scan.found {
                    let _ = scan.read(&disk, found, 1 << 20).unwrap();
                }
            }
        }
    }
}

// ---- exFAT và FAT32 tự dựng ----

fn put(disk: &mut [u8], at: usize, data: &[u8]) {
    disk[at..at + data.len()].copy_from_slice(data);
}

/// Một file trong danh mục exFAT: mục file, mục dữ liệu, các mục tên.
fn exfat_entry(name: &str, start: u32, size: u64, folder: bool, solid: bool, deleted: bool) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let names = units.len().div_ceil(15);
    let gone = if deleted { 0 } else { 0x80 };
    let mut list = vec![0; 32 * (2 + names)];
    list[0] = gone | 5;
    list[1] = 1 + names as u8;
    list[4] = if folder { 0x10 } else { 0x20 };
    // 1 tháng 7 năm 2026, 8:30, giờ UTC+7.
    put(&mut list, 12, &(8u16 << 11 | 30 << 5).to_le_bytes());
    put(&mut list, 14, &(46u16 << 9 | 7 << 5 | 1).to_le_bytes());
    list[23] = 0x80 | 28;
    list[32] = gone | 0x40;
    list[33] = if solid { 3 } else { 1 };
    list[35] = units.len() as u8;
    put(&mut list, 40, &size.to_le_bytes());
    put(&mut list, 52, &start.to_le_bytes());
    put(&mut list, 56, &size.to_le_bytes());
    for (n, part) in units.chunks(15).enumerate() {
        list[64 + n * 32] = gone | 0x41;
        for (i, unit) in part.iter().enumerate() {
            put(&mut list, 66 + n * 32 + i * 2, &unit.to_le_bytes());
        }
    }
    list
}

#[test]
fn deleted_files_on_exfat_come_back() {
    let mut disk = vec![0u8; 4 << 20];
    put(&mut disk, 3, b"EXFAT   ");
    for (at, value) in [(80, 64u32), (84, 64), (88, 512), (92, 900), (96, 4)] {
        put(&mut disk, at, &value.to_le_bytes());
    }
    (disk[108], disk[109]) = (9, 3);
    let (table, cluster) = (64 * 512, 4096);
    let place = |n: usize| 512 * 512 + (n - 2) * cluster;
    let link = |disk: &mut Vec<u8>, from: usize, to: u32| put(disk, table + from * 4, &to.to_le_bytes());
    link(&mut disk, 4, u32::MAX);
    // Bảng cụm đang dùng nằm ở cụm 2: các cụm 2, 4, 5 và 21 đang dùng.
    disk[place(2)] = 0b1101;
    disk[place(2) + 2] = 0b1000;
    let mut root = vec![0; 32];
    root[0] = 0x81;
    put(&mut root, 20, &2u32.to_le_bytes());
    put(&mut root, 24, &113u64.to_le_bytes());
    root.extend(exfat_entry("còn nguyên.txt", 5, 10, false, true, false));
    root.extend(exfat_entry("Chuyến đi biển mùa hè năm ngoái.jpg", 10, 6000, false, false, true));
    root.extend(exfat_entry("Ảnh cũ", 14, 4096, true, true, true));
    root.extend(exfat_entry("bị đè.bin", 20, 8192, false, true, true));
    put(&mut disk, place(4), &root);
    // File này nằm ở cụm 10 rồi cụm 12.
    link(&mut disk, 10, 12);
    link(&mut disk, 12, u32::MAX);
    disk[place(10)..place(11)].fill(b'a');
    disk[place(12)..place(13)].fill(b'b');
    put(&mut disk, place(14), &exfat_entry("trong thư mục.png", 16, 5, false, true, true));
    put(&mut disk, place(16), b"12345");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("disk.dd");
    fs::write(&path, disk).unwrap();
    let disk = Disk::open(&path).unwrap();
    let scan = scan(&disk, &Progress::default()).unwrap();
    let list: Vec<_> = scan.found.iter().map(|f| (f.folder.as_str(), f.name.as_str(), f.state, f.guess)).collect();
    assert_eq!(list, [("", "Chuyến đi biển mùa hè năm ngoái.jpg", State::Good, false), ("", "bị đè.bin", State::Partly(50), false), ("Ảnh cũ", "trong thư mục.png", State::Good, false)]);
    let data = scan.read(&disk, &scan.found[0], u64::MAX).unwrap();
    assert!(data[..4096].iter().all(|b| *b == b'a') && data[4096..].iter().all(|b| *b == b'b') && data.len() == 6000);
    assert_eq!(scan.read(&disk, &scan.found[2], 100).unwrap(), b"12345");
    let seconds = scan.found[0].modified.unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert_eq!(seconds, 1_782_869_400);
}

/// FAT32 của Windows mất nửa trên của số cụm khi xoá; phải tìm lại nhờ nội dung.
#[test]
fn the_lost_half_of_the_cluster_number_is_found() {
    let clusters = 70_000usize;
    let (reserved, size) = (32, (clusters + 2) * 4 / 512 + 1);
    let data = (reserved + size) * 512;
    let mut disk = vec![0u8; data + clusters * 512];
    put(&mut disk, 11, &512u16.to_le_bytes());
    (disk[13], disk[16]) = (1, 1);
    put(&mut disk, 14, &(reserved as u16).to_le_bytes());
    put(&mut disk, 32, &((reserved + size + clusters) as u32).to_le_bytes());
    put(&mut disk, 36, &(size as u32).to_le_bytes());
    put(&mut disk, 44, &2u32.to_le_bytes());
    put(&mut disk, 510, &[0x55, 0xaa]);
    let place = |n: usize| data + (n - 2) * 512;
    for n in [0, 1, 2] {
        put(&mut disk, reserved * 512 + n * 4, &0x0fff_ffffu32.to_le_bytes());
    }
    let entry = |name: &[u8; 11], kind: u8, start: usize, size: u32| {
        let mut entry = name.to_vec();
        entry.extend([kind, 0, 0]);
        entry.resize(32, 0);
        put(&mut entry, 24, &(40u16 << 9 | 5 << 5 | 9).to_le_bytes());
        put(&mut entry, 26, &(start as u16).to_le_bytes());
        put(&mut entry, 28, &size.to_le_bytes());
        entry
    };
    // Thật ra nằm ở 65536 + 100 và 65536 + 200.
    put(&mut disk, place(2), &entry(b"\xe5NH     JPG", 0x20, 100, 700));
    put(&mut disk, place(2) + 32, &entry(b"\xe5HUMUC     ", 0x10, 200, 0));
    put(&mut disk, place(65636), b"\xff\xd8\xff\xe0 anh that");
    let mut own = entry(b".          ", 0x10, 65736, 0);
    put(&mut own, 20, &1u16.to_le_bytes());
    put(&mut disk, place(65736), &own);
    put(&mut disk, place(65736) + 32, &entry(b"..         ", 0x10, 0, 0));
    put(&mut disk, place(65736) + 64, &entry(b"\xe5AN     TXT", 0x20, 300, 5));
    put(&mut disk, place(65836), b"chao!");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("disk.dd");
    fs::write(&path, disk).unwrap();
    let disk = Disk::open(&path).unwrap();
    let scan = scan(&disk, &Progress::default()).unwrap();
    assert_eq!(scan.system, "FAT32");
    let list: Vec<_> = scan.found.iter().map(|f| (f.folder.as_str(), f.name.as_str(), scan.read(&disk, f, 4).unwrap())).collect();
    assert_eq!(list, [("", "_NH.JPG", b"\xff\xd8\xff\xe0".to_vec()), ("_HUMUC", "_AN.TXT", b"chao".to_vec())]);
}

/// Đĩa cố tình khai sai: số cụm khổng lồ, thư mục đi vòng, chuỗi đi vòng.
#[test]
fn hostile_disks_neither_fill_memory_nor_run_forever() {
    let started = std::time::Instant::now();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("disk.dd");

    // FAT32 khai 4 tỉ cụm trên một đĩa 2 MB; thư mục gốc nối vòng về chính nó.
    let mut disk = vec![0u8; 2 << 20];
    put(&mut disk, 11, &512u16.to_le_bytes());
    (disk[13], disk[16]) = (1, 1);
    put(&mut disk, 14, &32u16.to_le_bytes());
    put(&mut disk, 32, &u32::MAX.to_le_bytes());
    put(&mut disk, 36, &32u32.to_le_bytes());
    put(&mut disk, 44, &2u32.to_le_bytes());
    put(&mut disk, 510, &[0x55, 0xaa]);
    put(&mut disk, 32 * 512 + 8, &2u32.to_le_bytes());
    for at in (64 * 512..65 * 512).step_by(32) {
        put(&mut disk, at, b"\xe5LD     TXT\x20");
        put(&mut disk, at + 26, &9u16.to_le_bytes());
        put(&mut disk, at + 28, &u32::MAX.to_le_bytes());
    }
    fs::write(&path, &disk).unwrap();
    let scanned = scan(&Disk::open(&path).unwrap(), &Progress::default()).unwrap();
    assert!(scanned.system == "FAT32" && scanned.found.len() == 16, "{}", scanned.found.len());

    // exFAT: chuỗi của file chạy vòng ở cụm 10, 11; thư mục gốc cũng vậy; bảng cụm đang dùng khai 1 GB.
    let mut disk = vec![0u8; 4 << 20];
    put(&mut disk, 3, b"EXFAT   ");
    for (at, value) in [(80, 64u32), (84, 64), (88, 512), (92, u32::MAX - 2), (96, 4)] {
        put(&mut disk, at, &value.to_le_bytes());
    }
    (disk[108], disk[109]) = (9, 3);
    for (from, to) in [(4, 4u32), (10, 11), (11, 10)] {
        put(&mut disk, 64 * 512 + from * 4, &to.to_le_bytes());
    }
    let mut root = vec![0; 32];
    root[0] = 0x81;
    put(&mut root, 20, &2u32.to_le_bytes());
    put(&mut root, 24, &(1u64 << 30).to_le_bytes());
    root.extend(exfat_entry("vòng", 10, 3 << 20, false, false, true));
    put(&mut disk, 512 * 512 + 2 * 4096, &root);
    fs::write(&path, &disk).unwrap();
    let scanned = scan(&Disk::open(&path).unwrap(), &Progress::default()).unwrap();
    assert!(scanned.found.len() == 1 && scanned.found[0].guess, "{:?}", scanned.found);

    // Một đoạn dài 2^40 cụm trên đĩa chỉ có 100 cụm.
    assert_eq!(state(&[Run { start: Some(0), count: 1 << 40 }], 100, |_| true), State::Partly(1));
    assert_eq!(state(&vec![Run { start: Some(0), count: 1 << 40 }; 100_000], 1 << 20, |_| false), State::Good);
    let stopped = Progress::default();
    stopped.cancel();
    assert!(scan(&Disk::open(&path).unwrap(), &stopped).is_err());
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

/// Cần PhotoRec thật: `FC_PHOTOREC=<thư mục>`. `FC_DISK=<MB>` cho đĩa lớn hơn để thấy tiến độ.
#[test]
fn photorec_finds_files_by_their_content() {
    let Some(program) = std::env::var_os("FC_PHOTOREC") else { return };
    let folder = tempfile::tempdir().unwrap();
    // Ảnh và PDF nằm giữa một đĩa không có hệ thống file.
    let size = std::env::var("FC_DISK").map_or(60, |s| s.parse().unwrap());
    let mut noise = 1u32;
    let mut disk: Vec<u8> = (0..size << 20).map(|_| { noise = noise.wrapping_mul(1664525).wrapping_add(1013904223); (noise >> 24) as u8 }).collect();
    let png = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/logo.png")).unwrap();
    for at in [1 << 20, 30 << 20, 50 << 20] {
        put(&mut disk, at, &png);
    }
    let path = folder.path().join("thẻ nhớ.dd");
    fs::write(&path, disk).unwrap();
    let out = folder.path().join("kết quả");
    let mut deep = Deep::start(&Path::new(&program).join(PROGRAM), &path, &out, &[Kind::Pictures], true, false).unwrap();
    let (mut seen, started) = (Vec::new(), std::time::Instant::now());
    let result = loop {
        seen.push(deep.read_bytes() >> 20);
        if let Some(result) = deep.finished() {
            break result;
        }
        assert!(started.elapsed().as_secs() < 60, "PhotoRec chạy mãi không xong");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    seen.dedup();
    println!("{seen:?} {:?}", started.elapsed());
    result.unwrap();
    assert!(seen.is_sorted() && *seen.last().unwrap() > size / 2);
    assert_eq!(deep.arrange(), 3);
    let files: Vec<_> = fs::read_dir(out.join("png")).unwrap().flatten().map(|f| fs::read(f.path()).unwrap()).collect();
    assert!(files.len() == 3 && files.iter().all(|f| *f == png));
    assert!(!out.join("photorec.1").exists());
}
