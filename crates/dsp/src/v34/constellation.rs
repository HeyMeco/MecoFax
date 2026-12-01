//! ITU-T V.34 §9 two-dimensional superconstellation, O(1) lattice subset slicer, and
//! 16-state four-dimensional Wei trellis encoder + 4D Viterbi decoder.
//!
//! * 2D points lie on the odd integer lattice `(2x + 1, 2y + 1)`, partitioned into four
//!   90°-rotation-symmetric cosets `s ∈ {0, 1, 2, 3}`:
//!   * `s = 0`: `(x mod 4, y mod 4) = (1, 1)`
//!   * `s = 1`: `(x mod 4, y mod 4) = (3, 1)`
//!   * `s = 2`: `(x mod 4, y mod 4) = (3, 3)`
//!   * `s = 3`: `(x mod 4, y mod 4) = (1, 3)`
//!     Intra-subset `d_min^2 = 16`, same-parity `d_min^2 = 8`, overall `d_min^2 = 4`.
//! * Each 4D symbol pairs two 2D subsets `(s0, s1)` indexed by `(y3, y2, y1, y0)`:
//!   `s0 = (y3 << 1) | y1`, `s1 = ((y3 ^ y2) << 1) | (y1 ^ y0)`.
//!   Flipping `y3` alone maps `(s0, s1) ↔ (s0 ^ 2, s1 ^ 2)` with 4D squared distance `16`.
//! * The 16-state rate-2/3 Wei convolutional encoder (ITU-T V.34 §9.6.3.1, Table 10:
//!   `h0 = 23_8, h1 = 04_8, h2 = 16_8`) maps `(y2, y1)` to redundant bit `y0`, giving
//!   exact 4D minimum free squared distance `d_free^2 = 16` (verified in unit tests).

use crate::qam::complex::Cf;

/// A single 2D constellation point with its lattice coordinates and labels.
#[derive(Debug, Clone, Copy)]
pub struct Point2D {
    /// Odd integer lattice coordinates `(x, y)`.
    pub ix: i16,
    pub iy: i16,
    /// Normalised complex coordinate (unit average constellation energy).
    pub pos: Cf,
    /// Subset index `0..4`.
    pub subset: u8,
    /// Ring index `0..M`.
    pub ring: u8,
    /// Uncoded Q-bits `0..(1 << q)`.
    pub q_bits: u8,
}

/// Subset `(x mod 4, y mod 4)` offsets in `0..4`.
const SUBSET_OFF: [(i16, i16); 4] = [(1, 1), (3, 1), (3, 3), (1, 3)];

/// Precomputed V.34 2D constellation with O(1) per-subset lattice slicer.
#[derive(Debug, Clone)]
pub struct V34Constellation {
    pub m: usize,
    pub q: usize,
    /// `by_sub[s][ring * (1 << q) + q_bits]` -> `Point2D`.
    by_sub: [Vec<Point2D>; 4],
    /// Flat list of all points (for energy / diagnostics).
    pub all: Vec<Point2D>,
    /// Scale factor from integer lattice to unit-average-energy complex plane.
    pub scale: f32,
    pub inv_scale: f32,
    /// Grid lookup: index `(gx + half) * side + (gy + half)` where `gx = (ix - 1) / 2`.
    half: i16,
    side: usize,
    /// Index into `by_sub[subset]` (or `u16::MAX` if outside the constellation).
    grid: Vec<u16>,
    /// Maximum integer coordinate magnitude in the constellation.
    max_coord: i16,
}

impl V34Constellation {
    /// Build a V.34 2D constellation with `m` rings and `2^q` points per ring per subset
    /// (`L = 4 * m * 2^q` total points), normalised to unit uniform average energy.
    pub fn new(m: usize, q: usize) -> Self {
        Self::with_ring_weights(m, q, None)
    }

    /// Build a V.34 2D constellation normalised to unit average energy under the shell-shaped
    /// ring distribution for `k` shell-mapping bits (`0..=31`).
    pub fn new_shaped(m: usize, q: usize, k: usize, shell: &crate::v34::shell::ShellMapper) -> Self {
        if m <= 1 || k == 0 {
            return Self::new(m, q);
        }
        // Sample the shell mapper uniformly over 0..2^k to obtain exact ring probabilities.
        let mut counts = vec![0.0f64; m];
        let total_vals = 1u64 << k;
        let samples = total_vals.min(2048);
        let step = (total_vals / samples).max(1);
        for i in 0..samples {
            let r = ((i * step) % total_vals) as u32;
            for ring in shell.map(r) {
                counts[ring as usize] += 1.0;
            }
        }
        Self::with_ring_weights(m, q, Some(&counts))
    }

    fn with_ring_weights(m: usize, q: usize, ring_weights: Option<&[f64]>) -> Self {
        let per_ring = 1usize << q;
        let per_sub = m * per_ring;

        // Generate subset 0 points `(4a + 1, 4b + 1)` in a bounding box large enough for `per_sub`.
        let r_bound = (((per_sub as f64) * 16.0 / std::f64::consts::PI).sqrt() as i16 + 12) / 4 + 2;
        let mut s0_pts: Vec<(i16, i16)> = Vec::new();
        for a in -r_bound..=r_bound {
            for b in -r_bound..=r_bound {
                s0_pts.push((4 * a + 1, 4 * b + 1));
            }
        }
        s0_pts.sort_by_key(|&(x, y)| {
            let e = (x as i32) * (x as i32) + (y as i32) * (y as i32);
            (e, x.abs(), y.abs(), x, y)
        });
        s0_pts.truncate(per_sub);

        // Average integer energy weighted by the shell-mapping ring distribution (when present).
        let avg_e: f64 = if let Some(w) = ring_weights {
            let mut num = 0.0f64;
            let mut den = 0.0f64;
            for (idx, &(x, y)) in s0_pts.iter().enumerate() {
                let ring = idx / per_ring;
                let wt = w[ring];
                num += wt * ((x as f64) * (x as f64) + (y as f64) * (y as f64));
                den += wt;
            }
            if den > 0.0 { num / den } else { 1.0 }
        } else {
            s0_pts
                .iter()
                .map(|&(x, y)| (x as f64) * (x as f64) + (y as f64) * (y as f64))
                .sum::<f64>()
                / per_sub as f64
        };
        let scale = (1.0 / avg_e.sqrt()) as f32;
        let inv_scale = 1.0 / scale;

        let mut max_coord = 1i16;
        let mut by_sub: [Vec<Point2D>; 4] = [
            Vec::with_capacity(per_sub),
            Vec::with_capacity(per_sub),
            Vec::with_capacity(per_sub),
            Vec::with_capacity(per_sub),
        ];
        for (idx, &(x0, y0)) in s0_pts.iter().enumerate() {
            let ring = (idx / per_ring) as u8;
            let q_bits = (idx % per_ring) as u8;
            let rots = [(x0, y0), (-y0, x0), (-x0, -y0), (y0, -x0)];
            for (s, &(ix, iy)) in rots.iter().enumerate() {
                max_coord = max_coord.max(ix.abs()).max(iy.abs());
                by_sub[s].push(Point2D {
                    ix,
                    iy,
                    pos: Cf::new(ix as f32 * scale, iy as f32 * scale),
                    subset: s as u8,
                    ring,
                    q_bits,
                });
            }
        }

        let half = (max_coord / 2) + 2;
        let side = (2 * half + 1) as usize;
        let mut grid = vec![u16::MAX; side * side];
        let mut all = Vec::with_capacity(4 * per_sub);
        for (s, pts) in by_sub.iter().enumerate() {
            for (idx, p) in pts.iter().enumerate() {
                let gx = (p.ix - 1).div_euclid(2) + half;
                let gy = (p.iy - 1).div_euclid(2) + half;
                debug_assert!(gx >= 0 && (gx as usize) < side && gy >= 0 && (gy as usize) < side);
                grid[gx as usize * side + gy as usize] = idx as u16;
                debug_assert_eq!(p.subset as usize, s);
                all.push(*p);
            }
        }

        Self { m, q, by_sub, all, scale, inv_scale, half, side, grid, max_coord }
    }

    /// Encode a 2D symbol from `(subset, ring, q_bits)`.
    #[inline]
    pub fn point(&self, subset: u8, ring: u8, q_bits: u8) -> Cf {
        let idx = ((ring as usize) << self.q) | (q_bits as usize);
        self.by_sub[subset as usize][idx].pos
    }

    /// Look up a grid coordinate `(ix, iy)` (both odd integers) in subset `s`.
    #[inline]
    fn grid_lookup(&self, s: usize, ix: i16, iy: i16) -> Option<Point2D> {
        let gx = (ix - 1).div_euclid(2) + self.half;
        let gy = (iy - 1).div_euclid(2) + self.half;
        if gx < 0 || gy < 0 || gx as usize >= self.side || gy as usize >= self.side {
            return None;
        }
        let idx = self.grid[gx as usize * self.side + gy as usize];
        if idx == u16::MAX {
            None
        } else {
            let p = self.by_sub[s][idx as usize];
            if p.ix == ix && p.iy == iy { Some(p) } else { None }
        }
    }

    /// Find the nearest point in subset `s` (`0..4`) to received normalised symbol `y`.
    /// Returns `(squared_distance, Point2D)`.
    #[inline]
    pub fn nearest_in_subset(&self, s: usize, y: Cf) -> (f32, Point2D) {
        let fx = y.re * self.inv_scale;
        let fy = y.im * self.inv_scale;
        let (ox, oy) = SUBSET_OFF[s];
        let lim = self.max_coord as f32;

        // Fast path: the Voronoi cell of a square sublattice guarantees that if the
        // rounded sublattice point `(cx, cy)` is inside the constellation, it is the
        // exact global nearest point in subset `s` (O(1)).
        if fx.abs() <= lim + 4.0 && fy.abs() <= lim + 4.0 {
            let cx = (((fx - ox as f32) * 0.25).round() as i32) * 4 + ox as i32;
            let cy = (((fy - oy as f32) * 0.25).round() as i32) * 4 + oy as i32;
            if let (Ok(ix), Ok(iy)) = (i16::try_from(cx), i16::try_from(cy))
                && let Some(p) = self.grid_lookup(s, ix, iy)
            {
                return ((y - p.pos).norm_sqr(), p);
            }
        }

        // Exact fallback for points outside the circular boundary.
        let mut best_d = f32::MAX;
        let mut best_p = self.by_sub[s][0];
        for &p in &self.by_sub[s] {
            let d = (y - p.pos).norm_sqr();
            if d < best_d {
                best_d = d;
                best_p = p;
            }
        }
        (best_d, best_p)
    }

    /// Find the nearest constellation point across all 4 subsets (for decision-directed EQ/PLL).
    #[inline]
    pub fn nearest_any(&self, y: Cf) -> Cf {
        let mut best_d = f32::MAX;
        let mut best = Cf::ZERO;
        for s in 0..4 {
            let (d, p) = self.nearest_in_subset(s, y);
            if d < best_d {
                best_d = d;
                best = p.pos;
            }
        }
        best
    }
}

// ---------------------------------------------------------------------------------------
// 16-state 4D Wei trellis encoder & 4D Viterbi decoder (ITU-T V.34 §9.6.3.1)

/// Map 4-bit 4D subset label `(y3, y2, y1, y0)` to two 2D subset indices `(s0, s1)`.
#[inline]
pub const fn subset_4d_to_2d(y3: u8, y2: u8, y1: u8, y0: u8) -> (u8, u8) {
    let s0 = ((y3 & 1) << 1) | (y1 & 1);
    let s1 = (((y3 ^ y2) & 1) << 1) | ((y1 ^ y0) & 1);
    (s0, s1)
}

/// ITU-T V.34 §9.6.3.1 16-state rate-2/3 systematic Wei convolutional encoder
/// (`h0 = 23_8, h1 = 04_8, h2 = 16_8`).
///
/// State `s ∈ 0..16` packs delay elements `(w3, w2, w1, w0)` with `y0 = w0`:
/// * `w3' = w0`
/// * `w2' = w3 ^ y2`
/// * `w1' = w2 ^ y2 ^ y1`
/// * `w0' = w1 ^ y2 ^ w0`
///
/// Returns `(y0, next_state)`.
#[inline]
pub const fn wei16_step(state: u8, y1: u8, y2: u8) -> (u8, u8) {
    let w3 = (state >> 3) & 1;
    let w2 = (state >> 2) & 1;
    let w1 = (state >> 1) & 1;
    let w0 = state & 1;
    let y0 = w0;
    let n3 = y0;
    let n2 = w3 ^ y2;
    let n1 = w2 ^ y2 ^ y1;
    let n0 = w1 ^ y2 ^ y0;
    (y0, (n3 << 3) | (n2 << 2) | (n1 << 1) | n0)
}

/// Decoded 4D symbol output from the 4D Viterbi decoder.
#[derive(Debug, Clone, Copy, Default)]
pub struct Decoded4D {
    /// The 3 coded bits `(y3 << 2) | (y2 << 1) | y1`.
    pub coded3: u8,
    pub ring0: u8,
    pub q0: u8,
    pub ring1: u8,
    pub q1: u8,
}

/// Traceback depth in 4D symbols (each 4D symbol = 2 two-dimensional symbols).
pub const VITERBI_4D_TRACEBACK: usize = 20;

#[derive(Debug, Clone)]
struct Wei16Table {
    next: [[u8; 4]; 16],
    /// 3-bit 4D coset index `(y2 << 2) | (y1 << 1) | y0` for each `(state, u = y1 | (y2 << 1))`.
    coset: [[u8; 4]; 16],
}

impl Wei16Table {
    fn new() -> Self {
        let mut next = [[0u8; 4]; 16];
        let mut coset = [[0u8; 4]; 16];
        for s in 0..16u8 {
            for u in 0..4u8 {
                let y1 = u & 1;
                let y2 = (u >> 1) & 1;
                let (y0, ns) = wei16_step(s, y1, y2);
                next[s as usize][u as usize] = ns;
                coset[s as usize][u as usize] = (y2 << 2) | (y1 << 1) | y0;
            }
        }
        Self { next, coset }
    }
}

/// 16-state 4D Viterbi decoder for ITU-T V.34.
#[derive(Debug, Clone)]
pub struct Viterbi4D {
    table: Wei16Table,
    metric: [f32; 16],
    surv: Vec<[(u8, Decoded4D); 16]>,
    t: usize,
    filled: usize,
}

impl Viterbi4D {
    pub fn new() -> Self {
        Self {
            table: Wei16Table::new(),
            metric: [0.0; 16],
            surv: vec![[(0, Decoded4D::default()); 16]; VITERBI_4D_TRACEBACK],
            t: 0,
            filled: 0,
        }
    }

    pub fn reset(&mut self, known_zero_state: bool) {
        self.metric = [if known_zero_state { 100.0 } else { 0.0 }; 16];
        self.metric[0] = 0.0;
        self.t = 0;
        self.filled = 0;
    }

    /// Feed one received 4D symbol `(y0_sym, y1_sym)` (two consecutive normalised 2D symbols).
    /// Returns the decoded 4D symbol from `VITERBI_4D_TRACEBACK - 1` 4D steps earlier.
    pub fn push(&mut self, cons: &V34Constellation, r0: Cf, r1: Cf) -> Option<Decoded4D> {
        // 1. Slice both 2D symbols against all 4 subsets in O(1).
        let mut d0 = [0.0f32; 4];
        let mut p0 = [cons.all[0]; 4];
        let mut d1 = [0.0f32; 4];
        let mut p1 = [cons.all[0]; 4];
        for s in 0..4 {
            let (dist0, pt0) = cons.nearest_in_subset(s, r0);
            d0[s] = dist0;
            p0[s] = pt0;
            let (dist1, pt1) = cons.nearest_in_subset(s, r1);
            d1[s] = dist1;
            p1[s] = pt1;
        }

        // 2. For each of the 8 4D cosets `(y2, y1, y0)`, pick the better of the two parallel
        //    transitions (`y3 = 0` vs `y3 = 1`).
        let mut coset_d = [f32::MAX; 8];
        let mut coset_dec = [Decoded4D::default(); 8];
        for c in 0..8u8 {
            let y0 = c & 1;
            let y1 = (c >> 1) & 1;
            let y2 = (c >> 2) & 1;
            for y3 in 0..2u8 {
                let (s0, s1) = subset_4d_to_2d(y3, y2, y1, y0);
                let dist = d0[s0 as usize] + d1[s1 as usize];
                if dist < coset_d[c as usize] {
                    coset_d[c as usize] = dist;
                    let pt0 = p0[s0 as usize];
                    let pt1 = p1[s1 as usize];
                    coset_dec[c as usize] = Decoded4D {
                        coded3: (y3 << 2) | (y2 << 1) | y1,
                        ring0: pt0.ring,
                        q0: pt0.q_bits,
                        ring1: pt1.ring,
                        q1: pt1.q_bits,
                    };
                }
            }
        }

        // 3. Add-Compare-Select over 16 states × 4 transitions.
        let mut nm = [f32::MAX; 16];
        let mut row = [(0u8, Decoded4D::default()); 16];
        for s in 0..16 {
            let m = self.metric[s];
            for u in 0..4 {
                let c = self.table.coset[s][u] as usize;
                let ns = self.table.next[s][u] as usize;
                let cost = m + coset_d[c];
                if cost < nm[ns] {
                    nm[ns] = cost;
                    row[ns] = (s as u8, coset_dec[c]);
                }
            }
        }
        let mn = nm.iter().copied().fold(f32::MAX, f32::min);
        for v in nm.iter_mut() {
            *v -= mn;
        }
        self.metric = nm;
        let slot = self.t % VITERBI_4D_TRACEBACK;
        self.surv[slot] = row;
        self.t += 1;
        self.filled = (self.filled + 1).min(VITERBI_4D_TRACEBACK);
        if self.filled < VITERBI_4D_TRACEBACK {
            return None;
        }
        Some(self.traceback(VITERBI_4D_TRACEBACK))
    }

    fn traceback(&self, depth: usize) -> Decoded4D {
        let mut state = (0..16)
            .min_by(|&a, &b| self.metric[a].total_cmp(&self.metric[b]))
            .unwrap_or(0);
        let mut dec = Decoded4D::default();
        for k in 0..depth {
            let slot = (self.t - 1 - k) % VITERBI_4D_TRACEBACK;
            let (ps, d) = self.surv[slot][state];
            dec = d;
            state = ps as usize;
        }
        dec
    }

    pub fn flush(&mut self) -> Vec<Decoded4D> {
        let n = if self.filled == VITERBI_4D_TRACEBACK {
            VITERBI_4D_TRACEBACK - 1
        } else {
            self.filled
        };
        let mut out = Vec::with_capacity(n);
        for depth in (1..=n).rev() {
            out.push(self.traceback(depth));
        }
        self.filled = 0;
        out
    }
}

impl Default for Viterbi4D {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Rng;

    /// Exact integer 4D squared distance between coset `(y2, y1, y0)` and the all-zero coset `(0,0,0)`.
    fn coset_weight_sq(c: u8) -> u32 {
        if c == 0 {
            return 0;
        }
        let y0 = c & 1;
        let y1 = (c >> 1) & 1;
        let y2 = (c >> 2) & 1;
        let d2 = |a: u8, b: u8| -> u32 {
            if a == b {
                0
            } else if (a ^ b) == 2 {
                8
            } else {
                4
            }
        };
        // Minimum 4D squared distance from any point in coset `c` to coset `0` (`{(0,0), (2,2)}`).
        let mut best = u32::MAX;
        for y3 in 0..2u8 {
            let (s0, s1) = subset_4d_to_2d(y3, y2, y1, y0);
            for z3 in 0..2u8 {
                let (t0, t1) = subset_4d_to_2d(z3, 0, 0, 0);
                best = best.min(d2(s0, t0) + d2(s1, t1));
            }
        }
        best
    }

    #[test]
    fn wei16_code_has_free_squared_distance_16() {
        // Compute exact d_free^2 from state 0 back to state 0 via Bellman-Ford on non-zero paths.
        let tbl = Wei16Table::new();
        let mut dist = [u32::MAX / 4; 16];
        // First step: take any non-zero transition out of state 0.
        for u in 1..4 {
            let ns = tbl.next[0][u] as usize;
            let w = coset_weight_sq(tbl.coset[0][u]);
            dist[ns] = dist[ns].min(w);
        }
        let mut d_free = 16u32; // parallel transition upper bound
        for _ in 0..32 {
            let mut next = [u32::MAX / 4; 16];
            for s in 1..16 {
                if dist[s] >= u32::MAX / 8 {
                    continue;
                }
                for u in 0..4 {
                    let ns = tbl.next[s][u] as usize;
                    let w = dist[s] + coset_weight_sq(tbl.coset[s][u]);
                    if ns == 0 {
                        d_free = d_free.min(w);
                    } else {
                        next[ns] = next[ns].min(w);
                    }
                }
            }
            for s in 1..16 {
                dist[s] = dist[s].min(next[s]);
            }
        }
        assert_eq!(d_free, 16, "expected 16-state Wei 4D d_free^2 = 16, got {d_free}");
    }

    #[test]
    fn slicer_matches_brute_force_at_1664_qam() {
        let cons = V34Constellation::new(13, 5); // 1664-QAM (33,600 bps)
        assert_eq!(cons.all.len(), 1664);
        let mut rng = Rng::new(77);
        for _ in 0..2000 {
            let y = Cf::new(rng.gaussian() as f32 * 0.9, rng.gaussian() as f32 * 0.9);
            for s in 0..4 {
                let (d_fast, p_fast) = cons.nearest_in_subset(s, y);
                let mut best_d = f32::MAX;
                for &p in &cons.by_sub[s] {
                    best_d = best_d.min((y - p.pos).norm_sqr());
                }
                assert!(
                    (d_fast - best_d).abs() < 1e-5,
                    "s={s} y={y:?} fast={d_fast} ({:?}) brute={best_d}",
                    p_fast
                );
            }
        }
    }

    #[test]
    fn viterbi_4d_decodes_1664_qam_with_noise() {
        let cons = V34Constellation::new(13, 5); // 1664-QAM
        let mut vit = Viterbi4D::new();
        vit.reset(true);
        let mut rng = Rng::new(99);
        let mut state = 0u8;
        let mut sent = Vec::new();
        let mut got = Vec::new();
        // SNR ~ 35.4 dB -> sigma per dimension = sqrt(1 / (2 * 10^3.54)) ≈ 0.012.
        let sigma = 0.012f32;
        for _ in 0..300 {
            let coded3 = (rng.next_u64() & 7) as u8;
            let ring0 = (rng.next_u64() % 13) as u8;
            let ring1 = (rng.next_u64() % 13) as u8;
            let q0 = (rng.next_u64() & 31) as u8;
            let q1 = (rng.next_u64() & 31) as u8;
            let y1 = coded3 & 1;
            let y2 = (coded3 >> 1) & 1;
            let y3 = (coded3 >> 2) & 1;
            let (y0, ns) = wei16_step(state, y1, y2);
            state = ns;
            let (s0, s1) = subset_4d_to_2d(y3, y2, y1, y0);
            let c0 = cons.point(s0, ring0, q0)
                + Cf::new(rng.gaussian() as f32 * sigma, rng.gaussian() as f32 * sigma);
            let c1 = cons.point(s1, ring1, q1)
                + Cf::new(rng.gaussian() as f32 * sigma, rng.gaussian() as f32 * sigma);
            sent.push((coded3, ring0, q0, ring1, q1));
            if let Some(d) = vit.push(&cons, c0, c1) {
                got.push((d.coded3, d.ring0, d.q0, d.ring1, d.q1));
            }
        }
        for d in vit.flush() {
            got.push((d.coded3, d.ring0, d.q0, d.ring1, d.q1));
        }
        assert_eq!(got, sent);
    }
}
