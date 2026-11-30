/// Standard fax page widths in pixels at 204 dpi (R8) horizontal resolution.
pub const WIDTH_A4: u32 = 1728;
pub const WIDTH_B4: u32 = 2048;
pub const WIDTH_A3: u32 = 2432;

/// Vertical/horizontal resolution of a fax page.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    /// 204 x 98 dpi ("normal").
    Standard,
    /// 204 x 196 dpi ("fine").
    #[default]
    Fine,
    /// 204 x 391 dpi ("superfine").
    SuperFine,
    /// 408 x 391 dpi ("ultrafine") — not supported for sending in MecoFax, receive only.
    UltraFine,
}

impl Resolution {
    /// Lines per inch (approximate, for display/PDF sizing).
    pub fn dpi_y(self) -> f32 {
        match self {
            Resolution::Standard => 97.79,
            Resolution::Fine => 195.58,
            Resolution::SuperFine | Resolution::UltraFine => 391.16,
        }
    }
    pub fn dpi_x(self) -> f32 {
        match self {
            Resolution::UltraFine => 408.0,
            _ => 204.0,
        }
    }
}

/// A bilevel page image. `1` bits are **black**. Rows are packed MSB first (pixel 0 is
/// bit 7 of byte 0), each row `stride = ceil(width/8)` bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub resolution: Resolution,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bitmap")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("resolution", &self.resolution)
            .finish()
    }
}

impl Bitmap {
    /// All-white page.
    pub fn new(width: u32, height: u32, resolution: Resolution) -> Self {
        let stride = width.div_ceil(8) as usize;
        Self {
            width,
            height,
            resolution,
            data: vec![0; stride * height as usize],
        }
    }
    pub fn stride(&self) -> usize {
        self.width.div_ceil(8) as usize
    }
    pub fn row(&self, y: u32) -> &[u8] {
        let s = self.stride();
        &self.data[y as usize * s..(y as usize + 1) * s]
    }
    pub fn row_mut(&mut self, y: u32) -> &mut [u8] {
        let s = self.stride();
        &mut self.data[y as usize * s..(y as usize + 1) * s]
    }
    pub fn get(&self, x: u32, y: u32) -> bool {
        self.row(y)[(x / 8) as usize] & (0x80 >> (x % 8)) != 0
    }
    pub fn set(&mut self, x: u32, y: u32, black: bool) {
        let m = 0x80 >> (x % 8);
        let b = &mut self.row_mut(y)[(x / 8) as usize];
        if black { *b |= m } else { *b &= !m }
    }
    /// Convert vertical resolution by line dropping/duplication (Fine->Standard drops every
    /// second line, Standard->Fine duplicates lines, etc.). Horizontal size is unchanged.
    pub fn convert_resolution(&self, target: Resolution) -> Bitmap {
        let factor = |r: Resolution| match r {
            Resolution::Standard => 1u32,
            Resolution::Fine => 2,
            Resolution::SuperFine | Resolution::UltraFine => 4,
        };
        let (from, to) = (factor(self.resolution), factor(target));
        if from == to {
            let mut b = self.clone();
            b.resolution = target;
            return b;
        }
        let new_h = (self.height as u64 * to as u64 / from as u64).max(1) as u32;
        let mut out = Bitmap::new(self.width, new_h, target);
        for y in 0..new_h {
            let src_y = ((y as u64 * from as u64) / to as u64).min(self.height as u64 - 1) as u32;
            out.row_mut(y).copy_from_slice(self.row(src_y));
        }
        out
    }
}
