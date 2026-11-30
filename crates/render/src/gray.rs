//! 8-bit grayscale rasters: resampling, rotation, tone adjustment and dithering to bilevel.

use crate::{Dither, RasterOptions};
use mecofax_t4::Bitmap;

/// 8-bit grayscale image, 0 = black, 255 = white.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Gray {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Gray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Gray({}x{})", self.w, self.h)
    }
}

impl Gray {
    pub fn new(w: u32, h: u32, value: u8) -> Self {
        Self {
            w,
            h,
            data: vec![value; w as usize * h as usize],
        }
    }

    #[inline]
    pub fn row(&self, y: u32) -> &[u8] {
        let w = self.w as usize;
        &self.data[y as usize * w..(y as usize + 1) * w]
    }

    /// Expand a bilevel bitmap (1 = black) to grayscale.
    pub fn from_bitmap(b: &Bitmap) -> Self {
        let mut g = Gray::new(b.width, b.height, 255);
        let w = b.width as usize;
        for y in 0..b.height {
            let src = b.row(y);
            let dst = &mut g.data[y as usize * w..(y as usize + 1) * w];
            for (x, d) in dst.iter_mut().enumerate() {
                if src[x / 8] & (0x80 >> (x % 8)) != 0 {
                    *d = 0;
                }
            }
        }
        g
    }

    /// Rotate clockwise by `quarter_turns` × 90°.
    pub fn rotate(&self, quarter_turns: u32) -> Gray {
        let (w, h) = (self.w as usize, self.h as usize);
        match quarter_turns % 4 {
            0 => self.clone(),
            2 => {
                let mut data = self.data.clone();
                data.reverse();
                Gray {
                    w: self.w,
                    h: self.h,
                    data,
                }
            }
            q => {
                // Output is h × w.
                let mut out = vec![0u8; w * h];
                for y in 0..h {
                    let src = &self.data[y * w..(y + 1) * w];
                    for (x, &v) in src.iter().enumerate() {
                        // cw: (x, y) -> (h-1-y, x); ccw: (x, y) -> (y, w-1-x)
                        let (nx, ny) = if q == 1 {
                            (h - 1 - y, x)
                        } else {
                            (y, w - 1 - x)
                        };
                        out[ny * h + nx] = v;
                    }
                }
                Gray {
                    w: self.h,
                    h: self.w,
                    data: out,
                }
            }
        }
    }

    /// Crop rows `y0..y1`.
    pub fn crop_rows(&self, y0: u32, y1: u32) -> Gray {
        let w = self.w as usize;
        Gray {
            w: self.w,
            h: y1 - y0,
            data: self.data[y0 as usize * w..y1 as usize * w].to_vec(),
        }
    }

    /// Resample to `tw × th`: area averaging when shrinking, linear interpolation when
    /// enlarging (each axis independently).
    pub fn resample(&self, tw: u32, th: u32) -> Gray {
        let tw = tw.max(1);
        let th = th.max(1);
        if tw == self.w && th == self.h {
            return self.clone();
        }
        let xw = weights(self.w, tw);
        let yw = weights(self.h, th);
        // Horizontal pass: src.h rows × tw, in 8.8 fixed point (values 0..=255*256).
        let mut tmp = vec![0u16; tw as usize * self.h as usize];
        for y in 0..self.h as usize {
            let src = self.row(y as u32);
            let dst = &mut tmp[y * tw as usize..(y + 1) * tw as usize];
            for (d, ws) in dst.iter_mut().zip(&xw) {
                let mut acc = 0u32;
                for &(i, wgt) in &ws.taps {
                    acc += src[i as usize] as u32 * wgt;
                }
                // weights sum to 65536 -> acc / 256 keeps 8 fractional bits
                *d = ((acc + 128) >> 8).min(255 * 256) as u16;
            }
        }
        // Vertical pass.
        let mut out = Gray::new(tw, th, 255);
        let mut acc = vec![0u64; tw as usize];
        for (oy, ws) in yw.iter().enumerate() {
            acc.iter_mut().for_each(|a| *a = 0);
            for &(i, wgt) in &ws.taps {
                let row = &tmp[i as usize * tw as usize..(i as usize + 1) * tw as usize];
                for (a, &v) in acc.iter_mut().zip(row) {
                    *a += v as u64 * wgt as u64;
                }
            }
            let dst = &mut out.data[oy * tw as usize..(oy + 1) * tw as usize];
            for (d, &a) in dst.iter_mut().zip(&acc) {
                *d = ((a + (1 << 23)) >> 24).min(255) as u8;
            }
        }
        out
    }
}

struct Taps {
    /// (source index, weight in 1/65536)
    taps: Vec<(u32, u32)>,
}

/// Filter taps mapping `src` samples to `dst` samples.
fn weights(src: u32, dst: u32) -> Vec<Taps> {
    let scale = src as f64 / dst as f64;
    let mut out = Vec::with_capacity(dst as usize);
    for o in 0..dst {
        let mut taps: Vec<(u32, f64)> = Vec::with_capacity(4);
        if scale >= 1.0 {
            // Box filter over [o*scale, (o+1)*scale).
            let s0 = o as f64 * scale;
            let s1 = s0 + scale;
            let mut i = s0.floor() as u32;
            while (i as f64) < s1 && i < src {
                let lo = (i as f64).max(s0);
                let hi = ((i + 1) as f64).min(s1);
                if hi > lo {
                    taps.push((i, hi - lo));
                }
                i += 1;
            }
        } else {
            // Linear interpolation (pixel centres).
            let c = (o as f64 + 0.5) * scale - 0.5;
            let i0 = c.floor();
            let f = c - i0;
            let a = i0.max(0.0) as u32;
            let b = ((i0 + 1.0).max(0.0) as u32).min(src - 1);
            let a = a.min(src - 1);
            taps.push((a, 1.0 - f));
            taps.push((b, f));
        }
        let sum: f64 = taps.iter().map(|t| t.1).sum();
        let mut fixed: Vec<(u32, u32)> = taps
            .iter()
            .map(|&(i, w)| (i, (w / sum * 65536.0).round() as u32))
            .collect();
        // Make weights sum to exactly 65536.
        let total: i64 = fixed.iter().map(|t| t.1 as i64).sum();
        if let Some(last) = fixed.iter_mut().max_by_key(|t| t.1) {
            last.1 = (last.1 as i64 + 65536 - total).max(0) as u32;
        }
        out.push(Taps { taps: fixed });
    }
    out
}

/// Brightness/contrast lookup table (values -100..100, 0 = unchanged).
pub(crate) fn tone_lut(brightness: i8, contrast: i8) -> [u8; 256] {
    let b = brightness.clamp(-100, 100) as f32 * 2.55;
    let c = contrast.clamp(-100, 100) as f32 * 2.55;
    // Standard contrast correction factor.
    let f = (259.0 * (c + 255.0)) / (255.0 * (259.0 - c));
    let mut lut = [0u8; 256];
    for (v, l) in lut.iter_mut().enumerate() {
        let x = f * (v as f32 - 128.0) + 128.0 + b;
        *l = x.round().clamp(0.0, 255.0) as u8;
    }
    lut
}

const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Convert `gray` to black/white according to `opts` and paint it into `page` at
/// (`x0`, `y0`) (clipped). Only black pixels are set; the page is expected to be white.
pub(crate) fn dither_into(gray: &Gray, opts: &RasterOptions, page: &mut Bitmap, x0: i64, y0: i64) {
    let lut = tone_lut(opts.brightness, opts.contrast);
    let (w, h) = (gray.w as i64, gray.h as i64);
    let (pw, ph) = (page.width as i64, page.height as i64);
    match opts.dither {
        Dither::Threshold | Dither::Ordered => {
            let thr = opts.threshold;
            for y in 0..h {
                let py = y0 + y;
                if py < 0 || py >= ph {
                    continue;
                }
                let src = gray.row(y as u32);
                let row = page.row_mut(py as u32);
                for x in 0..w {
                    let px = x0 + x;
                    if px < 0 || px >= pw {
                        continue;
                    }
                    let v = lut[src[x as usize] as usize];
                    let black = if opts.dither == Dither::Threshold {
                        v < thr
                    } else {
                        // Threshold in 1..=255 so that pure white never and pure black
                        // always become black.
                        let t = (BAYER8[(py & 7) as usize][(px & 7) as usize] as u32 * 4 + 2) as u8;
                        v < t.max(1)
                    };
                    if black {
                        row[(px / 8) as usize] |= 0x80 >> (px % 8);
                    }
                }
            }
        }
        Dither::FloydSteinberg => {
            // Serpentine Floyd–Steinberg with errors in 1/16 units.
            let wu = w as usize;
            let mut cur = vec![0i32; wu + 2];
            let mut next = vec![0i32; wu + 2];
            for y in 0..h {
                let src = gray.row(y as u32);
                let py = y0 + y;
                let ltr = y % 2 == 0;
                next.iter_mut().for_each(|e| *e = 0);
                for i in 0..wu {
                    let x = if ltr { i } else { wu - 1 - i };
                    let v = lut[src[x] as usize] as i32 * 16 + cur[x + 1];
                    let black = v < 128 * 16;
                    let err = if black { v } else { v - 255 * 16 };
                    let err = err.clamp(-255 * 16, 255 * 16);
                    if ltr {
                        cur[x + 2] += err * 7 / 16;
                        next[x] += err * 3 / 16;
                        next[x + 1] += err * 5 / 16;
                        next[x + 2] += err / 16;
                    } else {
                        cur[x] += err * 7 / 16;
                        next[x + 2] += err * 3 / 16;
                        next[x + 1] += err * 5 / 16;
                        next[x] += err / 16;
                    }
                    let px = x0 + x as i64;
                    if black && py >= 0 && py < ph && px >= 0 && px < pw {
                        page.row_mut(py as u32)[(px / 8) as usize] |= 0x80 >> (px % 8);
                    }
                }
                std::mem::swap(&mut cur, &mut next);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecofax_t4::Resolution;

    #[test]
    fn resample_preserves_mean() {
        let mut g = Gray::new(100, 50, 255);
        for (i, v) in g.data.iter_mut().enumerate() {
            *v = (i % 7 * 30) as u8;
        }
        let mean = |g: &Gray| g.data.iter().map(|&v| v as f64).sum::<f64>() / g.data.len() as f64;
        let small = g.resample(33, 17);
        assert!(
            (mean(&g) - mean(&small)).abs() < 1.5,
            "{} {}",
            mean(&g),
            mean(&small)
        );
        let big = g.resample(250, 120);
        assert!((mean(&g) - mean(&big)).abs() < 3.0);
        // Uniform stays uniform.
        let u = Gray::new(40, 40, 77).resample(13, 91);
        assert!(u.data.iter().all(|&v| v == 77));
    }

    #[test]
    fn rotation() {
        let mut g = Gray::new(3, 2, 0);
        g.data = vec![1, 2, 3, 4, 5, 6];
        let r = g.rotate(1);
        assert_eq!((r.w, r.h), (2, 3));
        assert_eq!(r.data, vec![4, 1, 5, 2, 6, 3]);
        let r = g.rotate(3);
        assert_eq!(r.data, vec![3, 6, 2, 5, 1, 4]);
        assert_eq!(g.rotate(2).data, vec![6, 5, 4, 3, 2, 1]);
        assert_eq!(g.rotate(1).rotate(3), g);
    }

    fn black_fraction(b: &Bitmap) -> f64 {
        let mut n = 0u64;
        for y in 0..b.height {
            for x in 0..b.width {
                n += b.get(x, y) as u64;
            }
        }
        n as f64 / (b.width as f64 * b.height as f64)
    }

    #[test]
    fn dithering_reproduces_gray_levels() {
        for level in [32u8, 96, 160, 224] {
            let g = Gray::new(256, 256, level);
            for d in [Dither::FloydSteinberg, Dither::Ordered] {
                let mut b = Bitmap::new(256, 256, Resolution::Fine);
                let opts = RasterOptions {
                    dither: d,
                    ..Default::default()
                };
                dither_into(&g, &opts, &mut b, 0, 0);
                let expect = 1.0 - level as f64 / 255.0;
                let got = black_fraction(&b);
                assert!(
                    (got - expect).abs() < 0.03,
                    "{d:?} {level}: {got} vs {expect}"
                );
            }
            let mut b = Bitmap::new(256, 256, Resolution::Fine);
            dither_into(&g, &RasterOptions::default(), &mut b, 0, 0);
            assert_eq!(black_fraction(&b), if level < 160 { 1.0 } else { 0.0 });
        }
        // Pure white stays white, pure black stays black with every method.
        for d in [Dither::Threshold, Dither::FloydSteinberg, Dither::Ordered] {
            let opts = RasterOptions {
                dither: d,
                ..Default::default()
            };
            let mut b = Bitmap::new(64, 64, Resolution::Fine);
            dither_into(&Gray::new(64, 64, 255), &opts, &mut b, 0, 0);
            assert_eq!(black_fraction(&b), 0.0, "{d:?}");
            dither_into(&Gray::new(64, 64, 0), &opts, &mut b, 0, 0);
            assert_eq!(black_fraction(&b), 1.0, "{d:?}");
        }
    }

    #[test]
    fn tone_adjustment() {
        let id = tone_lut(0, 0);
        assert!(
            id.iter()
                .enumerate()
                .all(|(i, &v)| (v as i32 - i as i32).abs() <= 1)
        );
        let bright = tone_lut(50, 0);
        assert!(bright[100] > 200);
        let contrast = tone_lut(0, 80);
        assert!(contrast[100] < 60 && contrast[160] > 200);
    }
}
