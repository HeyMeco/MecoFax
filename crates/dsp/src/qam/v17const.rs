//! V.17 signal constellations (Figures 2/V.17 to 5/V.17) and the trellis encoder
//! (Figure 1/V.17), plus the Viterbi decoder for it.
//!
//! The tables are indexed by the binary label printed in the figures (most significant
//! bit first: `… Q4 Q3 Y2 Y1 Y0`), values are coordinates in the figures' units. The
//! synchronising points are A = (-6,-2), B = (2,-6), C = (6,2), D = (-2,6) at every rate.
//! A 90° counter-clockwise rotation of any point keeps the Q bits, inverts Y0 and
//! decrements `Y1 + 2·Y2` modulo 4 (checked in the unit tests), which together with the
//! differential encoder (Table 1/V.17) and the non-linear convolutional code makes the
//! scheme transparent to 90° phase ambiguities.

use super::complex::Cf;

pub(crate) const V17_7200: [(i8, i8); 16] = [
    (6, -6), (-2, 6), (6, 2), (-6, -6), (-6, 6), (2, -6), (-6, -2), (6, 6),
    (-2, 2), (6, -2), (-2, -6), (2, 2), (2, -2), (-6, 2), (2, 6), (-2, -2),
];
pub(crate) const V17_9600: [(i8, i8); 32] = [
    (-8, 2), (-6, -4), (-4, 6), (2, 8), (8, -2), (6, 4), (4, -6), (-2, -8),
    (0, 2), (-6, 4), (4, 6), (2, 0), (0, -2), (6, -4), (-4, -6), (-2, 0),
    (0, -6), (2, -4), (-4, -2), (-6, 0), (0, 6), (-2, 4), (4, 2), (6, 0),
    (8, 2), (2, 4), (4, -2), (2, -8), (-8, -2), (-2, -4), (-4, 2), (-2, 8),
];
pub(crate) const V17_12000: [(i8, i8); 64] = [
    (7, 1), (-5, -1), (-1, 5), (1, -7), (-7, -1), (5, 1), (1, -5), (-1, 7),
    (3, -3), (-1, 3), (3, 1), (-3, -3), (-3, 3), (1, -3), (-3, -1), (3, 3),
    (7, -7), (-5, 7), (7, 5), (-7, -7), (-7, 7), (5, -7), (-7, -5), (7, 7),
    (-1, -7), (3, 7), (7, -3), (-7, 1), (1, 7), (-3, -7), (-7, 3), (7, -1),
    (3, 5), (-1, -5), (-5, 1), (5, -3), (-3, -5), (1, 5), (5, -1), (-5, 3),
    (-1, 1), (3, -1), (-1, -3), (1, 1), (1, -1), (-3, 1), (1, 3), (-1, -1),
    (-5, 5), (7, -5), (-5, -7), (5, 5), (5, -5), (-7, 5), (5, 7), (-5, -5),
    (-5, -3), (7, 3), (3, -7), (-3, 5), (5, 3), (-7, -3), (-3, 7), (3, -5),
];
pub(crate) const V17_14400: [(i8, i8); 128] = [
    (-8, -3), (9, 2), (2, -9), (-3, 8), (8, 3), (-9, -2), (-2, 9), (3, -8),
    (-8, 1), (9, -2), (-2, -9), (1, 8), (8, -1), (-9, 2), (2, 9), (-1, -8),
    (-4, -3), (5, 2), (2, -5), (-3, 4), (4, 3), (-5, -2), (-2, 5), (3, -4),
    (-4, 1), (5, -2), (-2, -5), (1, 4), (4, -1), (-5, 2), (2, 5), (-1, -4),
    (4, -3), (-3, 2), (2, 3), (-3, -4), (-4, 3), (3, -2), (-2, -3), (3, 4),
    (4, 1), (-3, -2), (-2, 3), (1, -4), (-4, -1), (3, 2), (2, -3), (-1, 4),
    (0, -3), (1, 2), (2, -1), (-3, 0), (0, 3), (-1, -2), (-2, 1), (3, 0),
    (0, 1), (1, -2), (-2, -1), (1, 0), (0, -1), (-1, 2), (2, 1), (-1, 0),
    (8, -3), (-7, 2), (2, 7), (-3, -8), (-8, 3), (7, -2), (-2, -7), (3, 8),
    (8, 1), (-7, -2), (-2, 7), (1, -8), (-8, -1), (7, 2), (2, -7), (-1, 8),
    (-4, -7), (5, 6), (6, -5), (-7, 4), (4, 7), (-5, -6), (-6, 5), (7, -4),
    (-4, 5), (5, -6), (-6, -5), (5, 4), (4, -5), (-5, 6), (6, 5), (-5, -4),
    (4, -7), (-3, 6), (6, 3), (-7, -4), (-4, 7), (3, -6), (-6, -3), (7, 4),
    (4, 5), (-3, -6), (-6, 3), (5, -4), (-4, -5), (3, 6), (6, -3), (-5, 4),
    (0, -7), (1, 6), (6, -1), (-7, 0), (0, 7), (-1, -6), (-6, 1), (7, 0),
    (0, 5), (1, -6), (-6, -1), (5, 0), (0, -5), (-1, 6), (6, 1), (-5, 0),
];

/// Synchronising signal elements, index 0..4 = A, B, C, D. Each is the previous one
/// rotated by +90°.
pub(crate) const V17_ABCD: [(i8, i8); 4] = [(-6, -2), (2, -6), (6, 2), (-2, 6)];

/// Raw constellation for a number of data bits per symbol (3..=6).
pub(crate) fn raw_constellation(bits: usize) -> &'static [(i8, i8)] {
    match bits {
        3 => &V17_7200,
        4 => &V17_9600,
        5 => &V17_12000,
        _ => &V17_14400,
    }
}

/// Average energy of a raw constellation.
pub(crate) fn energy(c: &[(i8, i8)]) -> f32 {
    c.iter().map(|&(x, y)| (x as f32).powi(2) + (y as f32).powi(2)).sum::<f32>() / c.len() as f32
}

/// The systematic, non-linear 8-state convolutional encoder of Figure 1/V.17.
///
/// State bits `(w1, w2, w3)` are the outputs of the three delay elements from left to
/// right; `Y0n = w3`:
/// * `w1' = w3`
/// * `w2' = w1 ⊕ Y1 ⊕ Y2 ⊕ (w3 · (w2 ⊕ Y2))`
/// * `w3' = w2 ⊕ Y2 ⊕ (Y1 · w3)`
///
/// The state is packed as `w1<<2 | w2<<1 | w3`. Returns `(Y0, next_state)`.
#[inline]
pub(crate) fn trellis_step(state: u8, y1: u8, y2: u8) -> (u8, u8) {
    let w1 = (state >> 2) & 1;
    let w2 = (state >> 1) & 1;
    let w3 = state & 1;
    let n1 = w3;
    let n2 = w1 ^ y1 ^ y2 ^ (w3 & (w2 ^ y2));
    let n3 = w2 ^ y2 ^ (y1 & w3);
    (w3, (n1 << 2) | (n2 << 1) | n3)
}

/// Differential encoder of Table 1/V.17: `Y1 + 2·Y2 = (Q1 + 2·Q2 + Y1' + 2·Y2') mod 4`.
#[inline]
pub(crate) fn diff_encode(q: u8, prev: u8) -> u8 {
    (q + prev) & 3
}

/// Inverse of [`diff_encode`].
#[inline]
pub(crate) fn diff_decode(y: u8, prev: u8) -> u8 {
    (y + 4 - prev) & 3
}

/// Traceback depth of the Viterbi decoder, in symbols.
pub(crate) const TRACEBACK: usize = 24;

/// Precomputed trellis: for every state and input dibit (`Y1 + 2·Y2`), the subset label
/// (`Y2 Y1 Y0`) and next state.
#[derive(Debug, Clone)]
struct Trellis {
    next: [[u8; 4]; 8],
    subset: [[u8; 4]; 8],
}

impl Trellis {
    fn new() -> Self {
        let mut next = [[0u8; 4]; 8];
        let mut subset = [[0u8; 4]; 8];
        for s in 0..8u8 {
            for u in 0..4u8 {
                let y1 = u & 1;
                let y2 = u >> 1;
                let (y0, ns) = trellis_step(s, y1, y2);
                next[s as usize][u as usize] = ns;
                subset[s as usize][u as usize] = (y2 << 2) | (y1 << 1) | y0;
            }
        }
        Trellis { next, subset }
    }
}

/// Viterbi decoder for the V.17 trellis code. Branch metrics are the squared distance to
/// the nearest point of each of the 8 subsets; the uncoded bits are decided with the
/// branch (parallel transitions).
#[derive(Debug, Clone)]
pub(crate) struct Viterbi {
    trellis: Trellis,
    points: Vec<Cf>,
    metric: [f32; 8],
    /// Survivors: `[t][state] = (prev_state, label)`.
    surv: Vec<[(u8, u8); 8]>,
    t: usize,
    filled: usize,
}

impl Viterbi {
    /// `points` are the normalised constellation points indexed by label.
    pub fn new(points: Vec<Cf>) -> Self {
        Viterbi {
            trellis: Trellis::new(),
            points,
            metric: [0.0; 8],
            surv: vec![[(0, 0); 8]; TRACEBACK],
            t: 0,
            filled: 0,
        }
    }

    /// Restart; `known_zero_state` biases towards the all-zero encoder state.
    pub fn reset(&mut self, known_zero_state: bool) {
        self.metric = [if known_zero_state { 100.0 } else { 0.0 }; 8];
        self.metric[0] = 0.0;
        self.t = 0;
        self.filled = 0;
    }

    /// Feed one received (equalised, normalised) symbol. Returns the decided label of the
    /// symbol `TRACEBACK - 1` symbols earlier once the pipeline is full.
    pub fn push(&mut self, y: Cf) -> Option<u8> {
        // Best point per subset.
        let mut best_d = [f32::MAX; 8];
        let mut best_l = [0u8; 8];
        for (l, p) in self.points.iter().enumerate() {
            let d = (y - *p).norm_sqr();
            let s = l & 7;
            if d < best_d[s] {
                best_d[s] = d;
                best_l[s] = l as u8;
            }
        }
        let mut nm = [f32::MAX; 8];
        let mut row = [(0u8, 0u8); 8];
        for s in 0..8 {
            let m = self.metric[s];
            for u in 0..4 {
                let sub = self.trellis.subset[s][u] as usize;
                let ns = self.trellis.next[s][u] as usize;
                let c = m + best_d[sub];
                if c < nm[ns] {
                    nm[ns] = c;
                    row[ns] = (s as u8, best_l[sub]);
                }
            }
        }
        let mn = nm.iter().copied().fold(f32::MAX, f32::min);
        for v in nm.iter_mut() {
            *v -= mn;
        }
        self.metric = nm;
        let slot = self.t % TRACEBACK;
        self.surv[slot] = row;
        self.t += 1;
        self.filled = (self.filled + 1).min(TRACEBACK);
        if self.filled < TRACEBACK {
            return None;
        }
        Some(self.traceback(TRACEBACK))
    }

    /// Trace back `depth` steps from the best state and return the label found there.
    fn traceback(&self, depth: usize) -> u8 {
        let mut state = (0..8)
            .min_by(|&a, &b| self.metric[a].total_cmp(&self.metric[b]))
            .unwrap_or(0);
        let mut label = 0;
        for k in 0..depth {
            let slot = (self.t - 1 - k) % TRACEBACK;
            let (ps, l) = self.surv[slot][state];
            label = l;
            state = ps as usize;
        }
        label
    }

    /// Remaining decisions (oldest first) for the symbols still in the pipeline.
    pub fn flush(&mut self) -> Vec<u8> {
        let n = if self.filled == TRACEBACK { TRACEBACK - 1 } else { self.filled };
        let mut out = Vec::with_capacity(n);
        for depth in (1..=n).rev() {
            out.push(self.traceback(depth));
        }
        self.filled = 0;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_rotation(c: &[(i8, i8)]) {
        for (l, &(x, y)) in c.iter().enumerate() {
            let l2 = c.iter().position(|&p| p == (-y, x)).expect("rotated point exists");
            assert_eq!(l >> 3, l2 >> 3, "Q bits");
            assert_eq!((l & 1) ^ 1, l2 & 1, "Y0 inverted");
            let u = ((l >> 1) & 1) + 2 * ((l >> 2) & 1);
            let u2 = ((l2 >> 1) & 1) + 2 * ((l2 >> 2) & 1);
            assert_eq!((u + 3) % 4, u2);
        }
    }

    #[test]
    fn constellations_rotationally_consistent() {
        check_rotation(&V17_7200);
        check_rotation(&V17_9600);
        check_rotation(&V17_12000);
        check_rotation(&V17_14400);
        assert_eq!(energy(&V17_7200), 40.0);
        assert_eq!(energy(&V17_9600), 40.0);
        assert_eq!(energy(&V17_12000), 42.0);
        assert_eq!(energy(&V17_14400), 41.0);
    }

    #[test]
    fn diff_table() {
        // Table 1/V.17 rows: (Q1, Q2, Y1', Y2', Y1, Y2)
        let rows = [
            (0, 0, 0, 0, 0, 0), (0, 0, 0, 1, 0, 1), (0, 0, 1, 0, 1, 0), (0, 0, 1, 1, 1, 1),
            (0, 1, 0, 0, 0, 1), (0, 1, 0, 1, 0, 0), (0, 1, 1, 0, 1, 1), (0, 1, 1, 1, 1, 0),
            (1, 0, 0, 0, 1, 0), (1, 0, 0, 1, 1, 1), (1, 0, 1, 0, 0, 1), (1, 0, 1, 1, 0, 0),
            (1, 1, 0, 0, 1, 1), (1, 1, 0, 1, 1, 0), (1, 1, 1, 0, 0, 0), (1, 1, 1, 1, 0, 1),
        ];
        for (q1, q2, p1, p2, y1, y2) in rows {
            let y = diff_encode(q1 + 2 * q2, p1 + 2 * p2);
            assert_eq!(y, y1 + 2 * y2);
            assert_eq!(diff_decode(y, p1 + 2 * p2), q1 + 2 * q2);
        }
    }

    #[test]
    fn code_is_rotation_invariant() {
        // There must be a state mapping under which a 90° rotation (Y0 inverted,
        // Y1+2Y2 decremented) maps every transition to a valid transition.
        let perm = [7u8, 4, 5, 6, 3, 0, 1, 2];
        for s in 0..8u8 {
            for u in 0..4u8 {
                let (y0, ns) = trellis_step(s, u & 1, u >> 1);
                let r = (u + 3) & 3;
                let (y0b, nsb) = trellis_step(perm[s as usize], r & 1, r >> 1);
                assert_eq!(y0b, y0 ^ 1);
                assert_eq!(nsb, perm[ns as usize]);
            }
        }
    }

    #[test]
    fn viterbi_decodes_clean_sequence() {
        let raw = raw_constellation(6);
        let pts: Vec<Cf> = raw.iter().map(|&(x, y)| Cf::new(x as f32, y as f32)).collect();
        let mut v = Viterbi::new(pts.clone());
        v.reset(true);
        let mut state = 0u8;
        let mut sent = Vec::new();
        let mut got = Vec::new();
        let mut x = 12345u32;
        for _ in 0..500 {
            x = x.wrapping_mul(1103515245).wrapping_add(12345);
            let u = ((x >> 16) & 3) as u8;
            let q = ((x >> 20) & 15) as u8;
            let (y0, ns) = trellis_step(state, u & 1, u >> 1);
            state = ns;
            let label = (q << 3) | ((u >> 1) << 2) | ((u & 1) << 1) | y0;
            sent.push(label);
            if let Some(l) = v.push(pts[label as usize] + Cf::new(0.3, -0.2)) {
                got.push(l);
            }
        }
        got.extend(v.flush());
        assert_eq!(got.len(), sent.len());
        assert_eq!(got, sent);
    }
}
