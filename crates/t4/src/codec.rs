//! MH (T.4 one-dimensional), MR (T.4 two-dimensional) and MMR (T.6) encoders and decoders.
//!
//! Rows are handled as lists of *changing elements* (pixel positions where the colour
//! differs from the pixel to the left; each row starts with an imaginary white pixel).
//! The lists are terminated by three copies of the row width as sentinels.
use crate::bitio::{BitReader, BitWriter};
use crate::tables::{self, Entry, Kind};
use crate::{Bitmap, Resolution};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Compression {
    /// Modified Huffman, T.4 one-dimensional.
    MH,
    /// Modified READ, T.4 two-dimensional (K = 2 at standard, 4 at fine/superfine).
    MR,
    /// Modified Modified READ, T.6 (only with ECM).
    MMR,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeOptions {
    pub compression: Compression,
    /// Minimum bits per coded scan line incl. EOL (T.30 minimum scan line time × bit rate),
    /// fill bits are inserted before EOL. 0 = no minimum (always 0 for ECM/MMR).
    pub min_bits_per_row: u32,
    /// Emit RTC (6×EOL) at the end for MH/MR, EOFB for MMR.
    pub end_of_page: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("invalid code at row {row}")]
    InvalidCode { row: u32 },
    #[error("data ended unexpectedly")]
    Truncated,
}

/// Maximum number of rows decoded from one page when the height is not known.
pub const MAX_ROWS: u32 = 65_535;

/// The K factor used by the MR encoder: every K-th row is coded one-dimensionally.
pub fn mr_k_factor(resolution: Resolution) -> u32 {
    match resolution {
        Resolution::Standard => 2,
        _ => 4,
    }
}

/// Encode a page. Output is LSB-first packed (see crate docs).
///
/// MH/MR: the stream starts with EOL (MR: EOL + tag bit) and every coded row is followed
/// by an EOL, with fill bits inserted before the EOL to honour `min_bits_per_row`. With
/// `end_of_page` the EOL after the last row is the first EOL of the RTC (6 × EOL, for MR
/// 6 × EOL+1); without it the stream ends with a single EOL (MR: EOL+1).
///
/// MMR: rows are coded back to back without EOLs; with `end_of_page` the stream ends with
/// EOFB. The output is padded with zero bits to a byte boundary.
pub fn encode(page: &Bitmap, opts: &EncodeOptions) -> Vec<u8> {
    let width = page.width;
    let mut w = BitWriter::with_capacity(page.data.len() / 8 + 64);
    if width == 0 {
        return w.finish();
    }
    let mut cur: Vec<u32> = Vec::with_capacity(64);
    let mut reference: Vec<u32> = white_changes(width);
    match opts.compression {
        Compression::MH | Compression::MR => {
            let two_d = opts.compression == Compression::MR;
            let k = mr_k_factor(page.resolution);
            let eol_bits = if two_d { 13 } else { 12 };
            let min_bits = opts.min_bits_per_row as u64;
            let put_eol = |w: &mut BitWriter, tag: bool| {
                w.put(tables::EOL);
                if two_d {
                    w.put_bit(tag);
                }
            };
            // The initial EOL precedes the first row; it is not part of any coded line.
            put_eol(&mut w, true);
            for y in 0..page.height {
                row_changes(page.row(y), width, &mut cur);
                let one_d = !two_d || y % k == 0;
                let start = w.bit_len();
                if one_d {
                    encode_1d(&mut w, &cur, width);
                } else {
                    encode_2d(&mut w, &cur, &reference, width);
                }
                let line_bits = w.bit_len() - start + eol_bits;
                if line_bits < min_bits {
                    w.put_zeros(min_bits - line_bits);
                }
                if y + 1 < page.height {
                    put_eol(&mut w, !two_d || (y + 1) % k == 0);
                }
                std::mem::swap(&mut cur, &mut reference);
            }
            if opts.end_of_page {
                for _ in 0..6 {
                    put_eol(&mut w, true);
                }
            } else if page.height > 0 {
                put_eol(&mut w, true);
            }
        }
        Compression::MMR => {
            for y in 0..page.height {
                row_changes(page.row(y), width, &mut cur);
                encode_2d(&mut w, &cur, &reference, width);
                std::mem::swap(&mut cur, &mut reference);
            }
            if opts.end_of_page {
                w.put(tables::EOL);
                w.put(tables::EOL);
            }
        }
    }
    w.finish()
}

/// Decode a page with the given width and compression. Tolerant: rows with errors are
/// replaced by the previous row where possible (counted in the result) unless nothing can
/// be decoded. Stops at RTC/EOFB or end of data.
pub fn decode(
    data: &[u8],
    compression: Compression,
    width: u32,
    resolution: crate::Resolution,
) -> Result<DecodeResult, DecodeError> {
    decode_with(data, &DecodeOptions::new(compression, width, resolution))
}

/// Options for [`decode_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeOptions {
    pub compression: Compression,
    pub width: u32,
    pub resolution: Resolution,
    /// Known number of rows (e.g. from a TIFF header). 0 = unknown: decode until
    /// RTC/EOFB or the end of the data. When given, decoding stops after this many rows and
    /// the result is padded with white rows (counted as bad) if fewer could be decoded.
    pub rows: u32,
    /// MH only: rows are coded back to back without EOLs (TIFF Compression = 2, or G3
    /// TIFFs that omit EOLs).
    pub no_eols: bool,
    /// With `no_eols`: every row starts on a byte boundary (TIFF Compression = 2).
    pub byte_aligned_rows: bool,
}

impl DecodeOptions {
    pub fn new(compression: Compression, width: u32, resolution: Resolution) -> Self {
        Self {
            compression,
            width,
            resolution,
            rows: 0,
            no_eols: false,
            byte_aligned_rows: false,
        }
    }
}

/// Decode with extended options (see [`DecodeOptions`]).
pub fn decode_with(data: &[u8], opts: &DecodeOptions) -> Result<DecodeResult, DecodeError> {
    let width = opts.width;
    if width == 0 {
        return Err(DecodeError::InvalidCode { row: 0 });
    }
    let max_rows = if opts.rows > 0 { opts.rows } else { MAX_ROWS };
    let mut sink = RowSink::new(width, max_rows);
    let mut r = BitReader::new(data);
    match opts.compression {
        Compression::MH if opts.no_eols => decode_no_eol(&mut r, &mut sink, opts.byte_aligned_rows),
        Compression::MH => decode_t4(&mut r, &mut sink, false),
        Compression::MR => decode_t4(&mut r, &mut sink, true),
        Compression::MMR => decode_t6(&mut r, &mut sink, opts.resolution),
    }
    if sink.good == 0 {
        return Err(if sink.bad > 0 || sink.errors > 0 {
            DecodeError::InvalidCode { row: 0 }
        } else {
            DecodeError::Truncated
        });
    }
    if opts.rows > 0 {
        while sink.height < opts.rows {
            sink.push_white();
            sink.bad += 1;
        }
    }
    let RowSink {
        data, height, bad, ..
    } = sink;
    Ok(DecodeResult {
        bitmap: Bitmap {
            width,
            height,
            resolution: opts.resolution,
            data,
        },
        bad_rows: bad,
    })
}

#[derive(Debug, Clone)]
pub struct DecodeResult {
    pub bitmap: Bitmap,
    /// Rows that had errors and were concealed.
    pub bad_rows: u32,
}

// ---------------------------------------------------------------------------------------
// Row <-> changing elements

fn white_changes(width: u32) -> Vec<u32> {
    vec![width; 3]
}

/// Compute the changing elements of a packed row (MSB first, 1 = black), followed by
/// three `width` sentinels.
pub(crate) fn row_changes(row: &[u8], width: u32, out: &mut Vec<u32>) {
    out.clear();
    let mut color_mask = 0u8; // 0x00 while white, 0xFF while black
    for (i, &b) in row.iter().enumerate() {
        let base = i as u32 * 8;
        if base >= width {
            break;
        }
        let valid: u8 = if width - base >= 8 {
            0xFF
        } else {
            0xFFu8 << (8 - (width - base))
        };
        let mut x = (b ^ color_mask) & valid;
        while x != 0 {
            let lz = x.leading_zeros();
            out.push(base + lz);
            color_mask = !color_mask;
            x = (x ^ (0xFFu8 >> lz)) & valid;
        }
    }
    out.extend_from_slice(&[width; 3]);
}

/// Paint a row from changing elements (values >= width are ignored).
fn fill_row(row: &mut [u8], changes: &[u32], width: u32) {
    row.fill(0);
    let mut it = changes.iter().copied().take_while(|&c| c < width);
    while let Some(start) = it.next() {
        let end = it.next().unwrap_or(width);
        set_span(row, start, end);
    }
}

fn set_span(row: &mut [u8], start: u32, end: u32) {
    if start >= end {
        return;
    }
    let (s, e) = (start as usize, end as usize);
    let (sb, eb) = (s / 8, (e - 1) / 8);
    let first_mask = 0xFFu8 >> (s % 8);
    let last_mask = 0xFFu8 << (7 - (e - 1) % 8);
    if sb == eb {
        row[sb] |= first_mask & last_mask;
    } else {
        row[sb] |= first_mask;
        row[sb + 1..eb].fill(0xFF);
        row[eb] |= last_mask;
    }
}

// ---------------------------------------------------------------------------------------
// Encoding

fn put_run(w: &mut BitWriter, mut run: u32, black: bool) {
    let (term, makeup) = if black {
        (&tables::BLACK_TERM, &tables::BLACK_MAKEUP)
    } else {
        (&tables::WHITE_TERM, &tables::WHITE_MAKEUP)
    };
    while run > 2560 {
        w.put(tables::EXT_MAKEUP[12]);
        run -= 2560;
    }
    if run >= 64 {
        let m = run / 64;
        if m <= 27 {
            w.put(makeup[m as usize - 1]);
        } else {
            w.put(tables::EXT_MAKEUP[m as usize - 28]);
        }
        run -= m * 64;
    }
    w.put(term[run as usize]);
}

fn encode_1d(w: &mut BitWriter, changes: &[u32], width: u32) {
    let mut prev = 0;
    let mut black = false;
    for &c in changes.iter().take_while(|&&c| c < width) {
        put_run(w, c - prev, black);
        prev = c;
        black = !black;
    }
    put_run(w, width - prev, black);
}

fn encode_2d(w: &mut BitWriter, cur: &[u32], reference: &[u32], width: u32) {
    let mut a0: i64 = -1;
    let mut ci = 0usize;
    let mut ri = 0usize;
    loop {
        let color = ci & 1;
        while reference[ri] as i64 <= a0 {
            ri += 1;
        }
        let j = ri + ((ri & 1) != color) as usize;
        let b1 = reference[j];
        let b2 = reference[j + 1];
        let a1 = cur[ci];
        if b2 < a1 {
            w.put(tables::MODE_PASS);
            a0 = b2 as i64;
        } else {
            let d = a1 as i64 - b1 as i64;
            if (-3..=3).contains(&d) {
                w.put(tables::MODE_VERTICAL[(d + 3) as usize]);
                a0 = a1 as i64;
                ci += 1;
            } else {
                let a2 = cur[ci + 1];
                w.put(tables::MODE_HORIZONTAL);
                let start = a0.max(0) as u32;
                put_run(w, a1 - start, color == 1);
                put_run(w, a2 - a1, color == 0);
                a0 = a2 as i64;
                ci += 2;
            }
        }
        if a0 >= width as i64 {
            break;
        }
    }
}

// ---------------------------------------------------------------------------------------
// Decoding

/// Why a row could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineError {
    /// Invalid code word or run lengths exceeding the row width.
    Invalid,
    /// An EOL was found inside the row (it has been consumed).
    Eol,
    /// The data ended inside the row.
    Truncated,
}

struct RowSink {
    width: u32,
    stride: usize,
    max_rows: u32,
    data: Vec<u8>,
    height: u32,
    good: u32,
    bad: u32,
    /// Errors that did not produce a row (e.g. garbage before the first EOL).
    errors: u32,
}

impl RowSink {
    fn new(width: u32, max_rows: u32) -> Self {
        let stride = width.div_ceil(8) as usize;
        Self {
            width,
            stride,
            max_rows,
            data: Vec::with_capacity(stride * 2400),
            height: 0,
            good: 0,
            bad: 0,
            errors: 0,
        }
    }
    fn full(&self) -> bool {
        self.height >= self.max_rows
    }
    fn push_changes(&mut self, changes: &[u32]) {
        let start = self.data.len();
        self.data.resize(start + self.stride, 0);
        fill_row(&mut self.data[start..], changes, self.width);
        self.height += 1;
        self.good += 1;
    }
    fn push_white(&mut self) {
        self.data.resize(self.data.len() + self.stride, 0);
        self.height += 1;
    }
    /// Repeat the previous row (white if there is none) for a row that had errors.
    fn conceal(&mut self) {
        if self.height == 0 {
            self.push_white();
        } else {
            let start = self.data.len() - self.stride;
            self.data.extend_from_within(start..);
            self.height += 1;
        }
        self.bad += 1;
    }
}

/// An error at (or past) the end of the data means the row was cut off.
fn check_overrun(r: &BitReader<'_>, e: LineError) -> LineError {
    if r.overrun() || r.remaining() == 0 {
        LineError::Truncated
    } else {
        e
    }
}

/// Decode one run (make-up codes followed by a terminating code). `max` is the largest
/// acceptable run length.
#[inline]
fn decode_run(r: &mut BitReader<'_>, table: &[Entry], max: u32) -> Result<u32, LineError> {
    let mut total = 0u32;
    loop {
        let e = table[r.peek(tables::LOOKUP_BITS) as usize];
        match e.kind {
            Kind::Terminating => {
                r.consume(e.len as u32);
                total += e.value as u32;
                return if total > max {
                    Err(check_overrun(r, LineError::Invalid))
                } else {
                    Ok(total)
                };
            }
            Kind::Makeup => {
                r.consume(e.len as u32);
                total += e.value as u32;
                if total > max {
                    return Err(check_overrun(r, LineError::Invalid));
                }
            }
            Kind::Eol => {
                if r.remaining() < 12 {
                    return Err(LineError::Truncated);
                }
                r.consume(e.len as u32);
                return Err(LineError::Eol);
            }
            _ => return Err(check_overrun(r, LineError::Invalid)),
        }
    }
}

/// Append a changing element (values >= width are implied by the row end; a zero-length
/// run cancels the previous change).
#[inline]
fn push_change(out: &mut Vec<u32>, x: u32, width: u32) {
    if x >= width {
        return;
    }
    if out.last() == Some(&x) {
        out.pop();
    } else {
        out.push(x);
    }
}

fn decode_1d(r: &mut BitReader<'_>, width: u32, out: &mut Vec<u32>) -> Result<(), LineError> {
    let t = tables::tables();
    out.clear();
    let mut pos = 0u32;
    let mut black = false;
    while pos < width {
        let table = if black { &t.black } else { &t.white };
        let run = decode_run(r, table, width - pos)?;
        pos += run;
        push_change(out, pos, width);
        black = !black;
    }
    if r.overrun() {
        return Err(LineError::Truncated);
    }
    out.extend_from_slice(&[width; 3]);
    Ok(())
}

fn decode_2d(
    r: &mut BitReader<'_>,
    reference: &[u32],
    width: u32,
    out: &mut Vec<u32>,
) -> Result<(), LineError> {
    let t = tables::tables();
    out.clear();
    let w = width as i64;
    let mut a0: i64 = -1;
    let mut color = 0usize;
    let mut ri = 0usize;
    while a0 < w {
        while reference[ri] as i64 <= a0 {
            ri += 1;
        }
        let j = ri + ((ri & 1) != color) as usize;
        let b1 = reference[j] as i64;
        let b2 = reference[j + 1] as i64;
        let e = t.mode[r.peek(tables::LOOKUP_BITS) as usize];
        match e.kind {
            Kind::Pass => {
                r.consume(e.len as u32);
                a0 = b2;
            }
            Kind::Horizontal => {
                r.consume(e.len as u32);
                let start = a0.max(0) as u32;
                let (t1, t2) = if color == 0 {
                    (&t.white, &t.black)
                } else {
                    (&t.black, &t.white)
                };
                let a1 = start + decode_run(r, t1, width - start)?;
                let a2 = a1 + decode_run(r, t2, width - a1)?;
                if a2 as i64 <= a0 {
                    return Err(check_overrun(r, LineError::Invalid));
                }
                push_change(out, a1, width);
                push_change(out, a2, width);
                a0 = a2 as i64;
            }
            Kind::Vertical => {
                r.consume(e.len as u32);
                let a1 = b1 + e.value as i64 - 3;
                if a1 > w || a1 < 0 || (a1 <= a0 && a0 >= 0) {
                    return Err(check_overrun(r, LineError::Invalid));
                }
                push_change(out, a1 as u32, width);
                a0 = a1;
                color ^= 1;
            }
            Kind::Eol => {
                if r.remaining() < 12 {
                    return Err(LineError::Truncated);
                }
                r.consume(e.len as u32);
                return Err(LineError::Eol);
            }
            _ => return Err(check_overrun(r, LineError::Invalid)),
        }
    }
    if r.overrun() {
        return Err(LineError::Truncated);
    }
    out.extend_from_slice(&[width; 3]);
    Ok(())
}

/// MH/MR with EOLs, tolerant of leading garbage, a missing initial EOL, fill bits and
/// errored rows (resynchronisation at the next EOL, concealment by repeating the previous
/// row).
fn decode_t4(r: &mut BitReader<'_>, sink: &mut RowSink, two_d: bool) {
    let width = sink.width;
    let mut cur: Vec<u32> = Vec::with_capacity(64);
    let mut reference = white_changes(width);
    // Whether `reference` holds the correctly decoded previous row (MR).
    let mut ref_valid = true;

    // Synchronise on the first EOL; if the data does not start with one, try to decode a
    // one-dimensional row right away (missing initial EOL).
    if !r.try_eol() {
        let save = r.clone();
        let ok = decode_1d(r, width, &mut cur).is_ok() && (r.try_eol() || r.remaining() == 0);
        if ok {
            sink.push_changes(&cur);
            std::mem::swap(&mut cur, &mut reference);
            if r.remaining() == 0 {
                return;
            }
        } else {
            *r = save;
            sink.errors += 1;
            if !r.find_eol() {
                return;
            }
        }
    }

    // Invariant: the reader is positioned just after an EOL.
    loop {
        if sink.full() || r.remaining() == 0 {
            return;
        }
        let one_d = if two_d { r.read_bit() } else { true };
        if r.try_eol() {
            if sink.height > 0 {
                return; // two consecutive EOLs: RTC
            }
            continue; // repeated EOLs before the first row
        }
        if r.peek(11) == 0 {
            // Only zero (fill) bits up to the end of the data.
            return;
        }
        let result = if one_d {
            decode_1d(r, width, &mut cur)
        } else if ref_valid {
            decode_2d(r, &reference, width, &mut cur)
        } else {
            // The reference row is lost: this 2-D row cannot be decoded correctly.
            sink.conceal();
            if !r.find_eol() {
                return;
            }
            continue;
        };
        match result {
            Ok(()) => {
                if r.try_eol() {
                    sink.push_changes(&cur);
                    std::mem::swap(&mut cur, &mut reference);
                    ref_valid = true;
                } else if r.remaining() < 12 || r.rest_is_zero() {
                    // Stream ends after the row without EOL/RTC.
                    sink.push_changes(&cur);
                    return;
                } else {
                    // Junk after the row: the row itself is suspect.
                    sink.conceal();
                    ref_valid = false;
                    if !r.find_eol() {
                        return;
                    }
                }
            }
            Err(LineError::Eol) => {
                sink.conceal();
                ref_valid = false;
            }
            Err(LineError::Truncated) => return,
            Err(LineError::Invalid) => {
                sink.conceal();
                ref_valid = false;
                if !r.find_eol() {
                    return;
                }
            }
        }
    }
}

/// MH without EOLs (TIFF "CCITT RLE"). No resynchronisation is possible: decoding stops at
/// the first error.
fn decode_no_eol(r: &mut BitReader<'_>, sink: &mut RowSink, byte_aligned: bool) {
    let width = sink.width;
    let mut cur: Vec<u32> = Vec::with_capacity(64);
    while !sink.full() && r.remaining() > 0 {
        // Tolerate EOLs anyway.
        while r.try_eol() {}
        if r.remaining() == 0 || (r.peek(11) == 0 && r.rest_is_zero()) {
            return;
        }
        match decode_1d(r, width, &mut cur) {
            Ok(()) => sink.push_changes(&cur),
            Err(LineError::Truncated) => return,
            Err(_) => {
                sink.conceal();
                return;
            }
        }
        if byte_aligned {
            r.align();
        }
    }
}

/// Nominal page height (rows) for a page width, used to conceal the rest of a damaged MMR
/// page: A4 for 1728/3456 px, B4 for 2048/4096, A3 for 2432/4864.
pub fn nominal_height(width: u32, resolution: Resolution) -> u32 {
    let a4 = match resolution {
        Resolution::Standard => 1143,
        Resolution::Fine => 2287,
        Resolution::SuperFine | Resolution::UltraFine => 4573,
    };
    let mm = match width {
        2048 | 4096 => 364,
        2432 | 4864 => 420,
        _ => 297,
    };
    a4 * mm / 297
}

/// MMR: rows back to back, terminated by EOFB or the end of the data.
fn decode_t6(r: &mut BitReader<'_>, sink: &mut RowSink, resolution: Resolution) {
    let width = sink.width;
    let mut cur: Vec<u32> = Vec::with_capacity(64);
    let mut reference = white_changes(width);
    loop {
        if sink.full() || r.remaining() == 0 {
            return;
        }
        if r.remaining() >= 12 && r.peek(12) == 0x800 {
            return; // EOFB
        }
        let row_start = r.clone();
        match decode_2d(r, &reference, width, &mut cur) {
            Ok(()) => {
                sink.push_changes(&cur);
                std::mem::swap(&mut cur, &mut reference);
            }
            Err(LineError::Truncated) => return,
            Err(_) => {
                if row_start.rest_is_zero() {
                    return; // zero padding at the end
                }
                // No way to resynchronise: conceal the rest of the page.
                if sink.height > 0 || sink.good > 0 {
                    sink.conceal();
                    let target = if sink.max_rows < MAX_ROWS {
                        sink.max_rows
                    } else {
                        nominal_height(width, resolution)
                    };
                    while sink.height < target {
                        sink.push_white();
                        sink.bad += 1;
                    }
                } else {
                    sink.errors += 1;
                }
                return;
            }
        }
    }
}

/// Encode rows as MH without EOLs (TIFF "CCITT RLE" when `byte_aligned`).
pub fn encode_mh_no_eols(page: &Bitmap, byte_aligned: bool) -> Vec<u8> {
    let mut w = BitWriter::with_capacity(page.data.len() / 8 + 16);
    let mut cur = Vec::new();
    for y in 0..page.height {
        row_changes(page.row(y), page.width, &mut cur);
        encode_1d(&mut w, &cur, page.width);
        if byte_aligned {
            w.align();
        }
    }
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_changes_and_fill_are_inverse() {
        let width = 21;
        let mut row = vec![0u8; 3];
        set_span(&mut row, 0, 3);
        set_span(&mut row, 7, 9);
        set_span(&mut row, 15, 21);
        let mut ch = Vec::new();
        row_changes(&row, width, &mut ch);
        assert_eq!(ch, vec![0, 3, 7, 9, 15, 21, 21, 21]);
        let mut back = vec![0u8; 3];
        fill_row(&mut back, &ch, width);
        assert_eq!(back, row);
        // Padding bits beyond the width are ignored.
        let mut padded = row.clone();
        padded[2] |= 0x07;
        row_changes(&padded, width, &mut ch);
        assert_eq!(ch, vec![0, 3, 7, 9, 15, 21, 21, 21]);
    }

    #[test]
    fn rle_without_eols_round_trip() {
        let mut page = Bitmap::new(50, 7, Resolution::Fine);
        for y in 0..7 {
            for x in (y * 3)..(y * 3 + 10) {
                page.set(x, y, true);
            }
        }
        for aligned in [false, true] {
            let data = encode_mh_no_eols(&page, aligned);
            let mut o = DecodeOptions::new(Compression::MH, 50, Resolution::Fine);
            o.no_eols = true;
            o.byte_aligned_rows = aligned;
            o.rows = 7;
            let r = decode_with(&data, &o).unwrap();
            assert_eq!(r.bitmap, page);
            assert_eq!(r.bad_rows, 0);
        }
    }
}
