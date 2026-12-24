//! 按前缀预建的键区间表，查询时缩小二分的范围。

use super::Dictionary;

/// 按首 1 / 首 2 字节预建的键区间表（约 6 KB）：每次查询不必从百万键全局二分起跳。
#[derive(Debug, Default)]
pub(super) struct PrefixBuckets {
    one: [(u32, u32); 26],
    two: Vec<(u32, u32)>,
}

impl PrefixBuckets {
    pub(super) fn build(dict: &Dictionary) -> Self {
        let len = dict.index.len();
        if len == 0 {
            return Self::default();
        }
        let mut one = [(0u32, 0u32); 26];
        let mut two = vec![(0u32, 0u32); 26 * 27];
        for (i, slot) in one.iter_mut().enumerate() {
            let b0 = b'a' + i as u8;
            let p1 = [b0];
            let s1 = std::str::from_utf8(&p1).unwrap();
            let r1 = dict.prefix_range(s1, 0..len);
            *slot = (r1.start as u32, r1.end as u32);
            if r1.is_empty() {
                continue;
            }
            for j in 0..27usize {
                let b1 = if j == 0 { b' ' } else { b'a' + (j - 1) as u8 };
                let p2 = [b0, b1];
                let s2 = std::str::from_utf8(&p2).unwrap();
                let r2 = dict.prefix_range(s2, r1.clone());
                two[i * 27 + j] = (r2.start as u32, r2.end as u32);
            }
        }
        Self { one, two }
    }

    #[inline]
    pub(super) fn range_for(&self, prefix: &str, full_len: usize) -> std::ops::Range<usize> {
        if self.two.is_empty() {
            return 0..full_len;
        }
        let bytes = prefix.as_bytes();
        let Some(&b0) = bytes.first() else {
            return 0..full_len;
        };
        if !b0.is_ascii_lowercase() {
            return 0..full_len;
        }
        let i = (b0 - b'a') as usize;
        if let Some(&b1) = bytes.get(1) {
            let j = if b1 == b' ' {
                Some(0)
            } else if b1.is_ascii_lowercase() {
                Some((b1 - b'a') as usize + 1)
            } else {
                None
            };
            if let Some(j) = j {
                let (s, e) = self.two[i * 27 + j];
                return s as usize..e as usize;
            }
        }
        let (s, e) = self.one[i];
        s as usize..e as usize
    }
}
