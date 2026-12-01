//! ITU-T V.8 call establishment signals for V.34 facsimile (Super G3).
//!
//! * **ANSam** (§6.2): 2100 Hz ± 1 Hz carrier, amplitude-modulated by a 15 Hz ± 0.1 Hz
//!   sine wave (20 % modulation depth), with 180° phase reversals every 450 ms ± 25 ms.
//! * **CI / CM / JM / CJ** (§7): 300 bit/s FSK on V.21 channel 1 (calling station:
//!   980/1180 Hz) and channel 2 (answering station: 1650/1850 Hz), encoded as 10-bit
//!   asynchronous octets (start bit `0`, 8 bits LSB first, stop bit `1`).
//!   * CM / JM preamble: 10 binary ones + sync octet `0xE0` (`0 00000111 1`) +
//!     information category octets (Call Function `0x81` = transmit fax, Modulation Modes
//!     `0x45` = V.34 half-duplex).
//!   * CJ terminator: three consecutive `0x00` octets (`0 00000000 1`), no preamble.
//!
//! The [`V8Menu`] codec is shared between the G.711 audio front-end and T.38 version 3
//! (`cm-message`, `jm-message`, `ci-message` IFP fields).

use crate::common::{
    ComplexFir, Goertzel, Nco, dbm0_to_amplitude, dbm0_to_power, lowpass_fir, sat16,
};
use crate::v21::{V21Channel, V21Rx, V21Tx};
use crate::{BitSink, BitSource, DEFAULT_TX_LEVEL_DBM0, RxModem, RxStatus, SAMPLE_RATE, TxModem};

/// ANSam carrier frequency (Hz).
pub const ANSAM_HZ: f32 = 2100.0;
/// ANSam amplitude modulation frequency (Hz).
pub const ANSAM_MOD_HZ: f32 = 15.0;
/// ANSam amplitude modulation depth (20 % nominal, V.8 §6.2 allows 18–22 %).
pub const ANSAM_MOD_DEPTH: f32 = 0.20;
/// ANSam phase-reversal interval (450 ms nominal, 3600 samples at 8 kHz).
pub const ANSAM_REVERSAL_SAMPLES: usize = 3600;
/// Default ANSam duration (ms); V.8 §6.2 specifies 2.6–4.0 s.
pub const ANSAM_MS: u32 = 3300;

/// V.8 CM/JM synchronization octet (transmitted LSB-first with start 0, stop 1: `0 00000111 1`).
pub const V8_SYNC_CM_JM: u8 = 0xE0;
/// V.8 CI synchronization / CJ terminator octet.
pub const V8_SYNC_CI_CJ: u8 = 0x00;

/// Call Function category tag (`b0..b4 = 10000`, mask `0x1F`).
pub const CAT_CALL_FUNCTION: u8 = 0x01;
/// Call Function: Transmit T.30 facsimile from calling station (`0b100_00001`).
pub const CALL_FUNC_TX_FAX: u8 = 0x81;
/// Call Function: Receive T.30 facsimile at calling station / polling (`0b101_00001`).
pub const CALL_FUNC_RX_FAX: u8 = 0xA1;
/// Call Function: General data (`0b110_00001`).
pub const CALL_FUNC_DATA: u8 = 0xC1;

/// Modulation Modes category tag (`b0..b4 = 10100`, mask `0x1F`).
pub const CAT_MODULATION: u8 = 0x05;
/// Modulation octet bit 5 (`0x20`): V.34 full duplex.
pub const MOD_V34_DUPLEX: u8 = 0x20;
/// Modulation octet bit 6 (`0x40`): V.34 half duplex (Super G3 fax).
pub const MOD_V34_HDX: u8 = 0x40;
/// Modulation octet bit 7 (`0x80`): V.90 / V.92.
pub const MOD_V90: u8 = 0x80;

const RAMP: usize = 16;

// ---------------------------------------------------------------------------------------
// ANSam generator & detector

/// ITU-T V.8 ANSam tone generator: 2100 Hz with 15 Hz (20 %) AM and 180° phase reversals
/// every 450 ms.
#[derive(Debug, Clone)]
pub struct AnsamGenerator {
    carrier: Nco,
    modulator: Nco,
    amp: f32,
    total: usize,
    pos: usize,
    phase_inv: f32,
    rev_count: usize,
}

impl AnsamGenerator {
    pub fn new(duration_ms: u32) -> Self {
        Self::with_level(duration_ms, DEFAULT_TX_LEVEL_DBM0)
    }

    pub fn with_level(duration_ms: u32, dbm0: f32) -> Self {
        // Peak-normalised slightly so RMS matches nominal level despite 20 % AM.
        let amp = dbm0_to_amplitude(dbm0) / (1.0 + 0.5 * ANSAM_MOD_DEPTH * ANSAM_MOD_DEPTH).sqrt();
        Self {
            carrier: Nco::new(ANSAM_HZ, SAMPLE_RATE as f32),
            modulator: Nco::new(ANSAM_MOD_HZ, SAMPLE_RATE as f32),
            amp,
            total: duration_ms as usize * SAMPLE_RATE as usize / 1000,
            pos: 0,
            phase_inv: 1.0,
            rev_count: 0,
        }
    }

    pub fn is_done(&self) -> bool {
        self.pos >= self.total
    }

    /// Fill `out`; returns samples written (fewer than `out.len()` when finished).
    pub fn generate(&mut self, out: &mut [i16]) -> usize {
        let mut n = 0;
        while n < out.len() && self.pos < self.total {
            let env = if self.pos < RAMP {
                ramp(self.pos)
            } else if self.total - self.pos <= RAMP {
                ramp(self.total - self.pos - 1)
            } else {
                1.0
            };
            let am = 1.0 + ANSAM_MOD_DEPTH * self.modulator.next_sin();
            let v = self.carrier.next_sin() * self.phase_inv * am * self.amp * env;
            out[n] = sat16(v);
            n += 1;
            self.pos += 1;
            self.rev_count += 1;
            if self.rev_count >= ANSAM_REVERSAL_SAMPLES {
                self.rev_count = 0;
                self.phase_inv = -self.phase_inv;
            }
        }
        n
    }
}

fn ramp(i: usize) -> f32 {
    0.5 - 0.5 * (core::f32::consts::PI * (i as f32 + 0.5) / RAMP as f32).cos()
}

/// Result of [`AnsamDetector`]: distinguishes ANSam (2100 Hz with 15 Hz AM) from plain
/// unmodulated CED (2100 Hz).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerTone {
    /// Unmodulated 2100 Hz CED.
    Ced,
    /// 2100 Hz with 15 Hz amplitude modulation (V.8 ANSam).
    Ansam,
}

/// 10 ms sub-block (80 samples at 8 kHz → 100 Hz envelope sampling rate).
const ENV_BLOCK: usize = 80;
/// 20 sub-blocks = 200 ms = exactly 3 cycles of 15 Hz.
const MOD_WINDOW: usize = 20;

/// Detects 2100 Hz answer tones and distinguishes V.8 ANSam (15 Hz AM) from plain CED.
#[derive(Debug, Clone)]
pub struct AnsamDetector {
    lo: Nco,
    lpf: ComplexFir,
    min_power: f32,
    sub_pos: usize,
    sub_total_e: f32,
    sub_car_e: f32,
    sub_env_sum: f32,
    env_buf: [f32; MOD_WINDOW],
    env_idx: usize,
    tone_blocks: u32,
    ansam_hits: u32,
    reported: Option<AnswerTone>,
}

impl Default for AnsamDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl AnsamDetector {
    pub fn new() -> Self {
        Self {
            lo: Nco::new(-ANSAM_HZ, SAMPLE_RATE as f32),
            lpf: ComplexFir::new(lowpass_fir(47, 80.0, SAMPLE_RATE as f32)),
            min_power: dbm0_to_power(-43.0),
            sub_pos: 0,
            sub_total_e: 0.0,
            sub_car_e: 0.0,
            sub_env_sum: 0.0,
            env_buf: [0.0; MOD_WINDOW],
            env_idx: 0,
            tone_blocks: 0,
            ansam_hits: 0,
            reported: None,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Process samples; returns newly confirmed [`AnswerTone`] (at most once per tone burst;
    /// if CED is later superseded by confirmed 15 Hz modulation, reports `Ansam`).
    pub fn process(&mut self, samples: &[i16]) -> Option<AnswerTone> {
        let mut found = None;
        for &s in samples {
            let x = s as f32;
            let z = self.lo.next() * x;
            let f = self.lpf.process(z);
            self.sub_total_e += x * x;
            // Complex baseband of a real sine A*sin(wt) has |f| = A/2, so 2*|f|^2 = A^2/2 = power.
            let p = 2.0 * f.norm_sqr();
            self.sub_car_e += p;
            self.sub_env_sum += f.abs();
            self.sub_pos += 1;
            if self.sub_pos == ENV_BLOCK
                && let Some(t) = self.end_sub_block()
            {
                found = Some(t);
            }
        }
        found
    }

    fn end_sub_block(&mut self) -> Option<AnswerTone> {
        let total_p = self.sub_total_e / ENV_BLOCK as f32;
        let car_p = self.sub_car_e / ENV_BLOCK as f32;
        let mean_env = self.sub_env_sum / ENV_BLOCK as f32;
        self.sub_pos = 0;
        self.sub_total_e = 0.0;
        self.sub_car_e = 0.0;
        self.sub_env_sum = 0.0;

        // During a 180° phase reversal the LPF dips briefly for 1 sub-block; allow small dip
        // if we were already tracking a tone.
        let is_2100 = total_p >= self.min_power && car_p >= 0.55 * total_p;
        if !is_2100 {
            if self.tone_blocks > 0 && total_p >= self.min_power && car_p >= 0.15 * total_p {
                // Brief phase reversal dip: store previous envelope value and keep going.
                let prev = self.env_buf[(self.env_idx + MOD_WINDOW - 1) % MOD_WINDOW];
                self.env_buf[self.env_idx] = prev;
                self.env_idx = (self.env_idx + 1) % MOD_WINDOW;
                self.tone_blocks += 1;
                return None;
            }
            self.tone_blocks = 0;
            self.ansam_hits = 0;
            self.reported = None;
            return None;
        }

        self.env_buf[self.env_idx] = mean_env;
        self.env_idx = (self.env_idx + 1) % MOD_WINDOW;
        self.tone_blocks += 1;

        // Wait at least 220 ms (22 sub-blocks) so the LPF has settled and we have a full
        // 200 ms window for the 15 Hz Goertzel.
        if self.tone_blocks >= (MOD_WINDOW as u32 + 2) {
            let mean: f32 = self.env_buf.iter().sum::<f32>() / MOD_WINDOW as f32;
            if mean > 1e-3 {
                let mut g15 = Goertzel::new(ANSAM_MOD_HZ, 100.0);
                for &v in &self.env_buf {
                    g15.push(v - mean);
                }
                // For x[n] = m * mean * sin(2π * 15 * n / 100), |X| = m * mean * N / 2.
                let mod_index = 2.0 * g15.power().sqrt() / (MOD_WINDOW as f32 * mean);
                if (0.08..=0.45).contains(&mod_index) {
                    self.ansam_hits += 1;
                } else {
                    self.ansam_hits = self.ansam_hits.saturating_sub(1);
                }
            }
            if self.ansam_hits >= 5 && self.reported != Some(AnswerTone::Ansam) {
                self.reported = Some(AnswerTone::Ansam);
                return Some(AnswerTone::Ansam);
            }
            // If we have seen 450 ms of steady 2100 Hz without 15 Hz AM, report plain CED.
            if self.tone_blocks >= 45 && self.reported.is_none() && self.ansam_hits == 0 {
                self.reported = Some(AnswerTone::Ced);
                return Some(AnswerTone::Ced);
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------------------
// V.8 Menu (CM / JM) codec

/// Decoded V.8 Call Menu (CM) or Joint Menu (JM).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V8Menu {
    /// Call function octet (e.g. [`CALL_FUNC_TX_FAX`] = `0x81`).
    pub call_function: u8,
    /// V.34 half-duplex (Super G3 fax) supported/selected.
    pub v34_hdx: bool,
    /// V.34 full-duplex supported/selected.
    pub v34_duplex: bool,
}

impl V8Menu {
    /// Standard V.34 half-duplex fax menu (Call Function = transmit fax, Modulation = V.34 HDX).
    pub fn fax_v34_hdx() -> Self {
        Self { call_function: CALL_FUNC_TX_FAX, v34_hdx: true, v34_duplex: false }
    }

    /// Fallback non-V.34 fax menu (no V.34 modulation bits set).
    pub fn fax_no_v34() -> Self {
        Self { call_function: CALL_FUNC_TX_FAX, v34_hdx: false, v34_duplex: false }
    }

    /// Encode the information category octets (without `0xE0` sync).
    /// Suitable for both V.8 FSK framing and T.38 `cm-message`/`jm-message` fields.
    pub fn encode_octets(&self) -> Vec<u8> {
        let mut out = vec![self.call_function];
        if self.v34_hdx || self.v34_duplex {
            let mut m = CAT_MODULATION;
            if self.v34_duplex {
                m |= MOD_V34_DUPLEX;
            }
            if self.v34_hdx {
                m |= MOD_V34_HDX;
            }
            out.push(m);
        }
        out
    }

    /// Decode V.8 CM/JM information octets (accepts an optional leading `0xE0` sync octet).
    pub fn decode_octets(octets: &[u8]) -> Option<Self> {
        let mut s = octets;
        if s.first() == Some(&V8_SYNC_CM_JM) {
            s = &s[1..];
        }
        let &cf = s.first()?;
        if cf & 0x1F != CAT_CALL_FUNCTION {
            return None;
        }
        let mut menu = Self { call_function: cf, v34_hdx: false, v34_duplex: false };
        let mut i = 1;
        while i < s.len() {
            let b = s[i];
            if b & 0x01 == 0 {
                // Extension octet of the previous category; skip.
                i += 1;
                continue;
            }
            let tag = b & 0x1F;
            if tag == CAT_MODULATION {
                menu.v34_duplex = b & MOD_V34_DUPLEX != 0;
                menu.v34_hdx = b & MOD_V34_HDX != 0;
            }
            i += 1;
        }
        Some(menu)
    }
}

// ---------------------------------------------------------------------------------------
// V.8 asynchronous 10-bit framing (V.8 §7)

/// Encode one octet as 10 bits: start `0`, 8 data bits LSB first, stop `1`.
fn push_octet_bits(bits: &mut Vec<bool>, byte: u8) {
    bits.push(false);
    for i in 0..8 {
        bits.push((byte >> i) & 1 != 0);
    }
    bits.push(true);
}

/// Build the bit sequence for one CM or JM repetition: 10 ones + `0xE0` sync + menu octets.
pub fn encode_menu_bits(menu: &V8Menu, repeats: usize) -> Vec<bool> {
    let octets = menu.encode_octets();
    let mut bits = Vec::with_capacity(repeats * (10 + 10 * (1 + octets.len())) + 10);
    for _ in 0..repeats {
        bits.extend(std::iter::repeat_n(true, 10));
        push_octet_bits(&mut bits, V8_SYNC_CM_JM);
        for &o in &octets {
            push_octet_bits(&mut bits, o);
        }
    }
    // Trailing mark bits so the last stop bit settles cleanly.
    bits.extend(std::iter::repeat_n(true, 10));
    bits
}

/// Build the bit sequence for CJ (CM terminator): three `0x00` octets (V.8 §7.4).
pub fn encode_cj_bits() -> Vec<bool> {
    let mut bits = Vec::with_capacity(40);
    for _ in 0..3 {
        push_octet_bits(&mut bits, V8_SYNC_CI_CJ);
    }
    bits.extend(std::iter::repeat_n(true, 10));
    bits
}

/// Events emitted by [`V8BitDecoder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V8FrameEvent {
    /// Two consecutive identical CM/JM menus were received.
    Menu(V8Menu),
    /// CJ (three consecutive `0x00` octets) was received.
    Cj,
}

/// Decodes V.8 CM/JM/CJ messages from a 300 bit/s V.21 bit stream.
#[derive(Debug, Clone)]
pub struct V8BitDecoder {
    /// Sliding 20-bit shift register (MSB = oldest, LSB = newest).
    shift: u32,
    in_frame: bool,
    bit_pos: usize,
    cur_byte: u8,
    cur_octets: Vec<u8>,
    last_octets: Option<Vec<u8>>,
    menu_reported: bool,
    /// CJ detection: independent 10-bit framing for consecutive `0x00` octets.
    cj_zeros: u8,
    cj_reported: bool,
}

impl Default for V8BitDecoder {
    fn default() -> Self {
        Self::new()
    }
}

/// 20-bit CM/JM sync pattern: ten 1s + start(0) + 0xE0 LSB-first (`00000111`) + stop(1)
/// = `1111111111_0_00000111_1` = `0xFFC0F`.
const CM_JM_SYNC_20: u32 = 0xF_FC0F;
/// 30-bit CJ pattern: three consecutive `0 00000000 1` (`0b0000000001` × 3).
const CJ_30_MASK: u32 = (1 << 30) - 1;
const CJ_30_PAT: u32 = (0b0000000001 << 20) | (0b0000000001 << 10) | 0b0000000001;

impl V8BitDecoder {
    pub fn new() -> Self {
        Self {
            shift: 0,
            in_frame: false,
            bit_pos: 0,
            cur_byte: 0,
            cur_octets: Vec::new(),
            last_octets: None,
            menu_reported: false,
            cj_zeros: 0,
            cj_reported: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn put_bit(&mut self, bit: bool) -> Option<V8FrameEvent> {
        self.shift = (self.shift << 1) | (bit as u32);

        // Check for CJ (3 consecutive 0x00 octets = 30 bits).
        if !self.cj_reported && (self.shift & CJ_30_MASK) == CJ_30_PAT {
            self.cj_reported = true;
            self.in_frame = false;
            return Some(V8FrameEvent::Cj);
        }

        if self.in_frame {
            match self.bit_pos {
                0 => {
                    if !bit {
                        // Start bit of next octet.
                        self.bit_pos = 1;
                        self.cur_byte = 0;
                    } else {
                        // Mark bit = end of this repetition's octets (start of next 10-ones preamble).
                        let ev = self.finish_frame();
                        self.in_frame = false;
                        if ev.is_some() {
                            return ev;
                        }
                    }
                }
                1..=8 => {
                    if bit {
                        self.cur_byte |= 1 << (self.bit_pos - 1);
                    }
                    self.bit_pos += 1;
                }
                9 => {
                    if bit {
                        // Valid stop bit.
                        if self.cur_byte == 0x00 {
                            self.cj_zeros += 1;
                            if self.cj_zeros >= 3 && !self.cj_reported {
                                self.cj_reported = true;
                                self.in_frame = false;
                                return Some(V8FrameEvent::Cj);
                            }
                        } else {
                            self.cj_zeros = 0;
                            self.cur_octets.push(self.cur_byte);
                            if self.cur_octets.len() > 32 {
                                self.in_frame = false;
                            }
                        }
                        self.bit_pos = 0;
                    } else {
                        // Framing error.
                        self.in_frame = false;
                    }
                }
                _ => self.in_frame = false,
            }
        }

        // Check for CM/JM preamble + sync (`1111111111` + `0_00000111_1`).
        if !self.in_frame && (self.shift & 0xF_FFFF) == CM_JM_SYNC_20 {
            self.in_frame = true;
            self.bit_pos = 0;
            self.cur_octets.clear();
            self.cj_zeros = 0;
        }
        None
    }

    fn finish_frame(&mut self) -> Option<V8FrameEvent> {
        if self.cur_octets.is_empty() {
            return None;
        }
        let octets = std::mem::take(&mut self.cur_octets);
        if self.last_octets.as_ref() == Some(&octets) {
            if !self.menu_reported
                && let Some(menu) = V8Menu::decode_octets(&octets)
            {
                self.menu_reported = true;
                return Some(V8FrameEvent::Menu(menu));
            }
        } else {
            self.last_octets = Some(octets);
        }
        None
    }
}

// ---------------------------------------------------------------------------------------
// V.8 audio transmitter & receiver helpers

struct VecBitSource {
    bits: Vec<bool>,
    pos: usize,
}

impl BitSource for VecBitSource {
    fn next_bit(&mut self) -> Option<bool> {
        let b = self.bits.get(self.pos).copied();
        if b.is_some() {
            self.pos += 1;
        }
        b
    }
}

/// Transmits a V.8 CM, JM, or CJ signal over V.21 (Ch1 for caller, Ch2 for answerer).
pub struct V8Tx {
    modem: V21Tx,
    src: VecBitSource,
}

impl V8Tx {
    /// Transmit CM (calling station, V.21 Ch1) or JM (answering station, V.21 Ch2).
    pub fn menu(is_jm: bool, menu: &V8Menu, repeats: usize) -> Self {
        let ch = if is_jm { V21Channel::Ch2 } else { V21Channel::Ch1 };
        let mut bits = vec![true; 30]; // ~100 ms mark lead-in so receiver carrier detect locks
        bits.extend(encode_menu_bits(menu, repeats));
        Self { modem: V21Tx::new_channel(ch), src: VecBitSource { bits, pos: 0 } }
    }

    /// Transmit CJ (calling station, V.21 Ch1).
    pub fn cj() -> Self {
        let mut bits = vec![true; 15];
        bits.extend(encode_cj_bits());
        Self { modem: V21Tx::new_channel(V21Channel::Ch1), src: VecBitSource { bits, pos: 0 } }
    }

    pub fn generate(&mut self, out: &mut [i16]) -> usize {
        self.modem.generate(&mut self.src, out)
    }

    pub fn is_done(&self) -> bool {
        self.modem.is_done()
    }
}

/// Receives V.8 CM/CJ (Ch1, when we are answering) or JM (Ch2, when we are calling).
pub struct V8Rx {
    ch1: V21Rx,
    ch2: V21Rx,
    dec1: V8BitDecoder,
    dec2: V8BitDecoder,
    ansam: AnsamDetector,
}

impl Default for V8Rx {
    fn default() -> Self {
        Self::new()
    }
}

/// Events produced by [`V8Rx`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V8RxEvent {
    AnswerTone(AnswerTone),
    /// Received CM (from caller on Ch1) or JM (from answerer on Ch2).
    Menu { is_jm: bool, menu: V8Menu },
    /// Received CJ (from caller on Ch1).
    Cj,
}

struct DecSink<'a> {
    dec: &'a mut V8BitDecoder,
    is_jm: bool,
    out: &'a mut Vec<V8RxEvent>,
}

impl BitSink for DecSink<'_> {
    fn put_bit(&mut self, bit: bool) {
        if let Some(ev) = self.dec.put_bit(bit) {
            match ev {
                V8FrameEvent::Menu(menu) => self.out.push(V8RxEvent::Menu { is_jm: self.is_jm, menu }),
                V8FrameEvent::Cj => self.out.push(V8RxEvent::Cj),
            }
        }
    }
    fn status(&mut self, status: RxStatus) {
        if status == RxStatus::CarrierDown {
            self.dec.reset();
        }
    }
}

impl V8Rx {
    pub fn new() -> Self {
        Self {
            ch1: V21Rx::new_channel(V21Channel::Ch1),
            ch2: V21Rx::new_channel(V21Channel::Ch2),
            dec1: V8BitDecoder::new(),
            dec2: V8BitDecoder::new(),
            ansam: AnsamDetector::new(),
        }
    }

    pub fn reset(&mut self) {
        self.ch1.reset();
        self.ch2.reset();
        self.dec1.reset();
        self.dec2.reset();
        self.ansam.reset();
    }

    pub fn process(&mut self, samples: &[i16]) -> Vec<V8RxEvent> {
        let mut out = Vec::new();
        if let Some(t) = self.ansam.process(samples) {
            out.push(V8RxEvent::AnswerTone(t));
        }
        {
            let mut s1 = DecSink { dec: &mut self.dec1, is_jm: false, out: &mut out };
            self.ch1.process(samples, &mut s1);
        }
        {
            let mut s2 = DecSink { dec: &mut self.dec2, is_jm: true, out: &mut out };
            self.ch2.process(samples, &mut s2);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tones::ToneGenerator;

    #[test]
    fn menu_encode_decode_roundtrip() {
        let m = V8Menu::fax_v34_hdx();
        let octets = m.encode_octets();
        assert_eq!(octets, vec![0x81, 0x45]);
        assert_eq!(V8Menu::decode_octets(&octets), Some(m.clone()));
        // Also accepts leading 0xE0 sync octet (some T.38 gateways include it).
        assert_eq!(V8Menu::decode_octets(&[0xE0, 0x81, 0x45]), Some(m));
        // Extension octets (b0 == 0) are tolerated.
        assert_eq!(
            V8Menu::decode_octets(&[0x81, 0x45, 0x02, 0x10]),
            Some(V8Menu::fax_v34_hdx())
        );
    }

    #[test]
    fn ansam_vs_ced_detection() {
        let mut g = AnsamGenerator::new(2000);
        let mut buf = vec![0i16; 16000];
        let n = g.generate(&mut buf);
        assert_eq!(n, 16000);
        let mut det = AnsamDetector::new();
        let mut got = Vec::new();
        for c in buf.chunks(160) {
            if let Some(t) = det.process(c) {
                got.push(t);
            }
        }
        assert!(got.contains(&AnswerTone::Ansam), "expected Ansam, got {got:?}");

        // Plain CED should be detected as Ced, NOT Ansam.
        let mut ced = ToneGenerator::ced();
        let mut cbuf = vec![0i16; 16000];
        ced.generate(&mut cbuf);
        let mut det2 = AnsamDetector::new();
        let mut got2 = Vec::new();
        for c in cbuf.chunks(160) {
            if let Some(t) = det2.process(c) {
                got2.push(t);
            }
        }
        assert_eq!(got2, vec![AnswerTone::Ced]);
    }

    #[test]
    fn v8_cm_jm_cj_audio_roundtrip() {
        // CM (caller -> Ch1)
        let mut tx = V8Tx::menu(false, &V8Menu::fax_v34_hdx(), 4);
        let mut audio = vec![0i16; 16000];
        let n = tx.generate(&mut audio);
        audio.truncate(n);
        audio.extend(vec![0i16; 800]);
        let audio = crate::common::sim::Channel::new(42)
            .snr_db(20.0)
            .codec(crate::common::sim::Codec::ALaw)
            .apply(&audio);
        let mut rx = V8Rx::new();
        let evs = rx.process(&audio);
        assert!(
            evs.contains(&V8RxEvent::Menu { is_jm: false, menu: V8Menu::fax_v34_hdx() }),
            "got {evs:?}"
        );

        // JM (answerer -> Ch2)
        let mut tx = V8Tx::menu(true, &V8Menu::fax_v34_hdx(), 4);
        let mut audio = vec![0i16; 16000];
        let n = tx.generate(&mut audio);
        audio.truncate(n);
        audio.extend(vec![0i16; 800]);
        let mut rx = V8Rx::new();
        let evs = rx.process(&audio);
        assert!(
            evs.contains(&V8RxEvent::Menu { is_jm: true, menu: V8Menu::fax_v34_hdx() }),
            "got {evs:?}"
        );

        // CJ (caller -> Ch1)
        let mut tx = V8Tx::cj();
        let mut audio = vec![0i16; 16000];
        let n = tx.generate(&mut audio);
        audio.truncate(n);
        audio.extend(vec![0i16; 800]);
        let mut rx = V8Rx::new();
        let evs = rx.process(&audio);
        assert!(evs.contains(&V8RxEvent::Cj), "got {evs:?}");
    }
}
