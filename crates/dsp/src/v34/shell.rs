//! ITU-T V.34 §8.1 / §8.2 eight-dimensional shell mapper and demapper.
//!
//! Maps a `K`-bit integer (`0 <= K <= 31`, `0 <= val < 2^K`) bijectively onto an 8-tuple of
//! ring indices `(m_0, ..., m_7)` with `0 <= m_i < M` (`1 <= M <= 16`), preferring tuples
//! with minimal ring-index sum `m_0 + ... + m_7` (spherical 8D shaping).
//!
//! Uses the exact ITU-T V.34 dynamic-programming count tables `g2`, `g4`, `g8`, and `z8`.

/// Maximum number of rings per subset (`M <= 16`, ITU-T V.34 §8).
pub const MAX_M: usize = 16;

/// Precomputed shell-mapping tables for a given ring count `M` (`1..=16`).
#[derive(Debug, Clone)]
pub struct ShellMapper {
    pub m: usize,
    /// `g2[p]`: number of pairs `(a, b) ∈ [0, M)^2` with `a + b == p`.
    g2: Vec<u64>,
    /// `g4[p]`: number of 4-tuples in `[0, M)^4` with sum `p`.
    g4: Vec<u64>,
    /// `g8[p]`: number of 8-tuples in `[0, M)^8` with sum `p`.
    g8: Vec<u64>,
    /// `z8[p]`: number of 8-tuples in `[0, M)^8` with sum strictly `< p`.
    z8: Vec<u64>,
}

/// Smallest ring count `M` (`1..=16`) whose 8D shell count `M^8` is at least `2^k`.
pub fn min_rings_for_k(k: usize) -> Option<usize> {
    if k == 0 {
        return Some(1);
    }
    if k > 31 {
        return None;
    }
    let need = 1u64 << k;
    for m in 1..=MAX_M {
        let cap = (m as u64).checked_pow(8).unwrap_or(u64::MAX);
        if cap >= need {
            return Some(m);
        }
    }
    None
}

impl ShellMapper {
    pub fn new(m: usize) -> Self {
        assert!((1..=MAX_M).contains(&m), "M must be in 1..=16");
        let max2 = 2 * (m - 1);
        let mut g2 = vec![0u64; max2 + 1];
        for a in 0..m {
            for b in 0..m {
                g2[a + b] += 1;
            }
        }
        let max4 = 4 * (m - 1);
        let mut g4 = vec![0u64; max4 + 1];
        for (a, &va) in g2.iter().enumerate() {
            for (b, &vb) in g2.iter().enumerate() {
                g4[a + b] += va * vb;
            }
        }
        let max8 = 8 * (m - 1);
        let mut g8 = vec![0u64; max8 + 1];
        for (a, &va) in g4.iter().enumerate() {
            for (b, &vb) in g4.iter().enumerate() {
                g8[a + b] += va * vb;
            }
        }
        let mut z8 = vec![0u64; max8 + 2];
        for p in 0..=max8 {
            z8[p + 1] = z8[p] + g8[p];
        }
        Self { m, g2, g4, g8, z8 }
    }

    /// Total number of representable 8-tuples (`M^8`).
    pub fn capacity(&self) -> u64 {
        *self.z8.last().unwrap()
    }

    /// Map an integer `r` (`0 <= r < M^8`) to 8 ring indices `[m0, ..., m7]` in `[0, M)`.
    pub fn map(&self, r: u32) -> [u8; 8] {
        if self.m == 1 {
            return [0; 8];
        }
        let r = r as u64;
        // 1. Find shell sum `p` such that z8[p] <= r < z8[p+1].
        let mut p = 0usize;
        while p + 1 < self.g8.len() && self.z8[p + 1] <= r {
            p += 1;
        }
        let mut rem = r - self.z8[p];

        // 2. Split 8-tuple sum `p` into two 4-tuple sums `(p_a, p_b)`.
        let max4 = self.g4.len() - 1;
        let lo = p.saturating_sub(max4);
        let hi = p.min(max4);
        let mut p_a = lo;
        for a in lo..=hi {
            let cnt = self.g4[a] * self.g4[p - a];
            if rem < cnt {
                p_a = a;
                break;
            }
            rem -= cnt;
        }
        let p_b = p - p_a;
        let r_b = rem % self.g4[p_b];
        let r_a = rem / self.g4[p_b];

        // 3. Split each 4-tuple into two pairs, and each pair into two ring indices.
        let a4 = self.unrank4(p_a, r_a);
        let b4 = self.unrank4(p_b, r_b);
        [a4[0], a4[1], a4[2], a4[3], b4[0], b4[1], b4[2], b4[3]]
    }

    fn unrank4(&self, p: usize, mut rem: u64) -> [u8; 4] {
        let max2 = self.g2.len() - 1;
        let lo = p.saturating_sub(max2);
        let hi = p.min(max2);
        let mut p0 = lo;
        for a in lo..=hi {
            let cnt = self.g2[a] * self.g2[p - a];
            if rem < cnt {
                p0 = a;
                break;
            }
            rem -= cnt;
        }
        let p1 = p - p0;
        let r1 = rem % self.g2[p1];
        let r0 = rem / self.g2[p1];
        let (m0, m1) = self.unrank2(p0, r0);
        let (m2, m3) = self.unrank2(p1, r1);
        [m0, m1, m2, m3]
    }

    fn unrank2(&self, p: usize, rem: u64) -> (u8, u8) {
        let lo = p.saturating_sub(self.m - 1);
        let a = lo + rem as usize;
        let b = p - a;
        (a as u8, b as u8)
    }

    /// Inverse of [`map`]: recover the shell-mapping integer `r` from 8 ring indices.
    pub fn demap(&self, rings: [u8; 8]) -> u32 {
        if self.m == 1 {
            return 0;
        }
        let m: [usize; 8] = rings.map(|v| (v as usize).min(self.m - 1));
        let p01 = m[0] + m[1];
        let p23 = m[2] + m[3];
        let p45 = m[4] + m[5];
        let p67 = m[6] + m[7];
        let p_a = p01 + p23;
        let p_b = p45 + p67;
        let p = p_a + p_b;

        let r_a = self.rank4(p01, p23, m[0], m[2]);
        let r_b = self.rank4(p45, p67, m[4], m[6]);

        let max4 = self.g4.len() - 1;
        let lo = p.saturating_sub(max4);
        let mut acc = self.z8[p];
        for a in lo..p_a {
            acc += self.g4[a] * self.g4[p - a];
        }
        acc += r_a * self.g4[p_b] + r_b;
        acc as u32
    }

    fn rank4(&self, p0: usize, p1: usize, m0: usize, m2: usize) -> u64 {
        let r0 = self.rank2(p0, m0);
        let r1 = self.rank2(p1, m2);
        let p = p0 + p1;
        let max2 = self.g2.len() - 1;
        let lo = p.saturating_sub(max2);
        let mut acc = 0u64;
        for a in lo..p0 {
            acc += self.g2[a] * self.g2[p - a];
        }
        acc + r0 * self.g2[p1] + r1
    }

    fn rank2(&self, p: usize, m0: usize) -> u64 {
        let lo = p.saturating_sub(self.m - 1);
        (m0 - lo) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_mapper_roundtrip_all_m() {
        // Exhaustive check for small M, sampled check for large M up to 16 (K = 31).
        for m in 1..=MAX_M {
            let sm = ShellMapper::new(m);
            assert_eq!(sm.capacity(), (m as u64).pow(8));
            let cap = sm.capacity().min(1u64 << 31) as u32;
            if cap <= 4096 {
                for r in 0..cap {
                    let rings = sm.map(r);
                    assert!(rings.iter().all(|&x| (x as usize) < m));
                    assert_eq!(sm.demap(rings), r, "m={m} r={r}");
                }
            } else {
                let step = (cap / 2048).max(1);
                let mut r = 0u32;
                while r < cap {
                    let rings = sm.map(r);
                    assert!(rings.iter().all(|&x| (x as usize) < m));
                    assert_eq!(sm.demap(rings), r, "m={m} r={r}");
                    r = r.saturating_add(step);
                    if r == u32::MAX {
                        break;
                    }
                }
                // Also test top boundary.
                let rings = sm.map(cap - 1);
                assert_eq!(sm.demap(rings), cap - 1);
            }
        }
    }

    #[test]
    fn spherical_shaping_prefers_lower_rings() {
        let sm = ShellMapper::new(13); // 33600 bps (K = 27)
        let mut sum_low = 0u64;
        let n = 4096u32;
        for i in 0..n {
            let r = i * ((1u32 << 27) / n);
            let rings = sm.map(r);
            sum_low += rings.iter().map(|&x| x as u64).sum::<u64>();
        }
        let avg_ring = sum_low as f64 / (n as f64 * 8.0);
        // Uniform average over 0..13 would be 6.0; spherical shaping pushes it noticeably lower.
        assert!(avg_ring < 4.5, "avg_ring={avg_ring}");
    }
}
