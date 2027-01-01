//! Số ngẫu nhiên lặp lại được: cùng một câu luôn đọc ra cùng một kiểu.

pub struct Random(u64);

impl Random {
    pub fn new(text: &str, attempt: u64) -> Random {
        // FNV-1a.
        let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        Random(hash ^ attempt.wrapping_mul(0x9e37_79b9_7f4a_7c15))
    }

    /// SplitMix64.
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Từ 0 tới dưới 1.
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Phân phối chuẩn, theo Box-Muller.
    pub fn normal(&mut self) -> f32 {
        let radius = (-2.0 * (1.0 - self.unit()).ln()).sqrt();
        (radius * (std::f64::consts::TAU * self.unit()).cos()) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_spread_and_repeatable() {
        let mut random = Random::new("xin chào", 0);
        let values: Vec<f64> = (0..20_000).map(|_| random.unit()).collect();
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        assert!((mean - 0.5).abs() < 0.01 && values.iter().all(|v| (0.0..1.0).contains(v)), "{mean}");
        let normal: Vec<f32> = (0..20_000).map(|_| random.normal()).collect();
        let spread = normal.iter().map(|v| v * v).sum::<f32>() / normal.len() as f32;
        assert!((spread - 1.0).abs() < 0.05 && normal.iter().all(|v| v.is_finite()), "{spread}");
        assert_eq!(Random::new("a", 0).unit(), Random::new("a", 0).unit());
        assert_ne!(Random::new("a", 0).unit(), Random::new("a", 1).unit());
    }
}
