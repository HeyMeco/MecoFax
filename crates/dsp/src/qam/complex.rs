//! A minimal single-precision complex number type.

use core::ops::{Add, AddAssign, Mul, MulAssign, Neg, Sub, SubAssign};

/// Complex number with `f32` parts.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cf {
    pub re: f32,
    pub im: f32,
}

impl Cf {
    pub const ZERO: Cf = Cf { re: 0.0, im: 0.0 };

    #[inline]
    pub const fn new(re: f32, im: f32) -> Self {
        Cf { re, im }
    }

    /// `e^{j theta}`.
    #[inline]
    pub fn from_angle(theta: f32) -> Self {
        let (s, c) = theta.sin_cos();
        Cf { re: c, im: s }
    }

    #[inline]
    pub fn conj(self) -> Self {
        Cf { re: self.re, im: -self.im }
    }

    #[inline]
    pub fn norm_sqr(self) -> f32 {
        self.re * self.re + self.im * self.im
    }

    #[inline]
    pub fn abs(self) -> f32 {
        self.norm_sqr().sqrt()
    }

    #[inline]
    pub fn arg(self) -> f32 {
        self.im.atan2(self.re)
    }

    #[inline]
    pub fn scale(self, k: f32) -> Self {
        Cf { re: self.re * k, im: self.im * k }
    }
}

impl Add for Cf {
    type Output = Cf;
    #[inline]
    fn add(self, o: Cf) -> Cf {
        Cf { re: self.re + o.re, im: self.im + o.im }
    }
}

impl Sub for Cf {
    type Output = Cf;
    #[inline]
    fn sub(self, o: Cf) -> Cf {
        Cf { re: self.re - o.re, im: self.im - o.im }
    }
}

impl Mul for Cf {
    type Output = Cf;
    #[inline]
    fn mul(self, o: Cf) -> Cf {
        Cf { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }
}

impl Mul<f32> for Cf {
    type Output = Cf;
    #[inline]
    fn mul(self, k: f32) -> Cf {
        self.scale(k)
    }
}

impl Neg for Cf {
    type Output = Cf;
    #[inline]
    fn neg(self) -> Cf {
        Cf { re: -self.re, im: -self.im }
    }
}

impl AddAssign for Cf {
    #[inline]
    fn add_assign(&mut self, o: Cf) {
        self.re += o.re;
        self.im += o.im;
    }
}

impl SubAssign for Cf {
    #[inline]
    fn sub_assign(&mut self, o: Cf) {
        self.re -= o.re;
        self.im -= o.im;
    }
}

impl MulAssign for Cf {
    #[inline]
    fn mul_assign(&mut self, o: Cf) {
        *self = *self * o;
    }
}
