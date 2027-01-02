//! Kiểu nén của NTFS. Dữ liệu hỏng thì trả phần đã giải được.

pub fn unpack(data: &[u8], most: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(most);
    let mut at = 0;
    while at + 2 <= data.len() && out.len() < most {
        let header = u16::from_le_bytes([data[at], data[at + 1]]);
        if header == 0 {
            break;
        }
        let end = (at + 3 + (header & 0xfff) as usize).min(data.len());
        let chunk = &data[at + 2..end];
        let start = out.len();
        if header & 0x8000 == 0 {
            out.extend_from_slice(chunk);
        } else {
            unpack_chunk(chunk, &mut out, start);
        }
        // Mỗi mảnh ứng với đúng 4096 byte, trừ mảnh cuối.
        if end < data.len() && data.get(end..end + 2).is_some_and(|h| h != [0, 0]) {
            out.resize(start + 4096, 0);
        }
        at = end;
    }
    out.truncate(most);
    out
}

fn unpack_chunk(chunk: &[u8], out: &mut Vec<u8>, start: usize) {
    let mut at = 0;
    while at < chunk.len() {
        let flags = chunk[at];
        at += 1;
        for bit in 0..8 {
            if at >= chunk.len() || out.len() - start >= 4096 {
                return;
            }
            if flags >> bit & 1 == 0 {
                out.push(chunk[at]);
                at += 1;
                continue;
            }
            let Some(pair) = chunk.get(at..at + 2) else { return };
            at += 2;
            let pair = u16::from_le_bytes([pair[0], pair[1]]);
            // Càng về sau, số bit dành cho khoảng lùi càng nhiều.
            let written = out.len() - start;
            let mut bits = 4;
            while bits < 12 && written > 1 << bits {
                bits += 1;
            }
            let back = (pair >> (16 - bits)) as usize + 1;
            let length = (pair & ((1 << (16 - bits)) - 1)) as usize + 3;
            if back > written {
                return;
            }
            for _ in 0..length.min(4096 - written) {
                out.push(out[out.len() - back]);
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetCompressionWorkSpaceSize(format: u16, size: *mut u32, fragment: *mut u32) -> i32;
        fn RtlCompressBuffer(format: u16, from: *const u8, from_size: u32, to: *mut u8, to_size: u32, chunk: u32, size: *mut u32, work: *mut u8) -> i32;
    }

    /// Nén bằng chính hàm của Windows rồi giải bằng hàm của mình.
    #[test]
    fn what_windows_packs_is_unpacked() {
        let mut noise = 7u32;
        let mut data: Vec<u8> = (0..65536u32).map(|i| if i % 9000 < 3000 { b'a' + (i / 7 % 20) as u8 } else { (i / 300) as u8 }).collect();
        for byte in &mut data[20000..26000] {
            noise = noise.wrapping_mul(1664525).wrapping_add(1013904223);
            *byte = (noise >> 24) as u8;
        }
        let (mut work, mut other, mut size) = (0, 0, 0);
        let mut packed = vec![0; 70000];
        unsafe {
            assert_eq!(RtlGetCompressionWorkSpaceSize(2, &mut work, &mut other), 0);
            let mut space = vec![0u8; work as usize];
            assert_eq!(RtlCompressBuffer(2, data.as_ptr(), data.len() as u32, packed.as_mut_ptr(), packed.len() as u32, 4096, &mut size, space.as_mut_ptr()), 0);
        }
        packed.truncate(size as usize);
        assert!(packed.len() < 40000);
        assert!(unpack(&packed, data.len()) == data);
        packed.extend([0; 5000]);
        assert!(unpack(&packed, data.len()) == data);
        // Dữ liệu hỏng không được làm dừng chương trình.
        for at in (0..packed.len()).step_by(97) {
            packed[at] ^= 0x5a;
            assert!(unpack(&packed, data.len()).len() <= data.len());
        }
    }
}
