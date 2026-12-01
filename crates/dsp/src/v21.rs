//! ITU-T V.21 channel No. 2 — the 300 bit/s FSK channel used by T.30 for HDLC control frames
//! (T.30 § 5.3).
//!
//! * V.21 § 2: channel No. 2 characteristic frequencies: F_Z (binary 1, "mark") = 1650 Hz,
//!   F_A (binary 0, "space") = 1850 Hz; nominal mean frequency 1750 Hz.
//! * V.21 § 1: 300 bit/s, frequency modulation; the transmitter is continuous-phase.
//! * Received line signal detector (as in V.27 ter § 5.3 / T.30 practice): ON for signals
//!   above -43 dBm0, OFF below -48 dBm0, with hysteresis (we switch on at -45 dBm0).
//!
//! The receiver mixes the signal down to baseband around 1750 Hz, low-pass filters it, uses a
//! phase-difference frequency discriminator and integrates the discriminator output over each
//! bit; a digital PLL locked to the discriminator zero crossings recovers the bit clock.

use crate::common::{Complex, ComplexFir, Nco, dbm0_to_amplitude, dbm0_to_power, lowpass_fir, power_to_dbm0, sat16};
use crate::*;

/// V.21 bit rate.
pub const V21_BIT_RATE: u32 = 300;
/// Channel 1 mark frequency (binary 1, F_Z — V.8 calling station).
pub const CH1_MARK_HZ: f32 = 980.0;
/// Channel 1 space frequency (binary 0, F_A — V.8 calling station).
pub const CH1_SPACE_HZ: f32 = 1180.0;
/// Channel 2 mark frequency (binary 1, F_Z — T.30 control / V.8 answering station).
pub const CH2_MARK_HZ: f32 = 1650.0;
/// Channel 2 space frequency (binary 0, F_A — T.30 control / V.8 answering station).
pub const CH2_SPACE_HZ: f32 = 1850.0;
/// Ramp-down at the end of a transmission (3 ms).
const TAIL_SAMPLES: usize = 24;

/// V.21 FSK channel selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum V21Channel {
    /// Channel 1 (low band: 980 Hz mark / 1180 Hz space), used by V.8 calling station.
    Ch1,
    /// Channel 2 (high band: 1650 Hz mark / 1850 Hz space), used by T.30 and V.8 answerer.
    #[default]
    Ch2,
}

impl V21Channel {
    pub const fn mark_hz(self) -> f32 {
        match self {
            V21Channel::Ch1 => CH1_MARK_HZ,
            V21Channel::Ch2 => CH2_MARK_HZ,
        }
    }
    pub const fn space_hz(self) -> f32 {
        match self {
            V21Channel::Ch1 => CH1_SPACE_HZ,
            V21Channel::Ch2 => CH2_SPACE_HZ,
        }
    }
    pub const fn center_hz(self) -> f32 {
        0.5 * (self.mark_hz() + self.space_hz())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TxState {
    Idle,
    Running,
    Tail(usize),
    Done,
}

/// V.21 FSK modulator (channel 2 by default; channel 1 for V.8 calling station).
#[derive(Debug, Clone)]
pub struct V21Tx {
    m: Modulation,
    ch: V21Channel,
    amp: f32,
    phase: f64,
    clock: u32,
    freq: f32,
    state: TxState,
}

impl Default for V21Tx {
    fn default() -> Self {
        Self::new()
    }
}

impl V21Tx {
    /// Channel 2 modulator at [`DEFAULT_TX_LEVEL_DBM0`].
    pub fn new() -> Self {
        Self::with_level(DEFAULT_TX_LEVEL_DBM0)
    }

    /// Modulator for a specific V.21 channel at [`DEFAULT_TX_LEVEL_DBM0`].
    pub fn new_channel(ch: V21Channel) -> Self {
        Self::with_channel_and_level(ch, DEFAULT_TX_LEVEL_DBM0)
    }

    /// Channel 2 modulator at the given level.
    pub fn with_level(dbm0: f32) -> Self {
        Self::with_channel_and_level(V21Channel::Ch2, dbm0)
    }

    /// Modulator for a specific V.21 channel and level.
    pub fn with_channel_and_level(ch: V21Channel, dbm0: f32) -> Self {
        Self {
            m: Modulation::V21,
            ch,
            amp: dbm0_to_amplitude(dbm0),
            phase: 0.0,
            clock: 0,
            freq: ch.mark_hz(),
            state: TxState::Idle,
        }
    }

    fn freq_of(&self, bit: bool) -> f32 {
        if bit { self.ch.mark_hz() } else { self.ch.space_hz() }
    }
}

impl TxModem for V21Tx {
    fn modulation(&self) -> Modulation {
        self.m
    }

    fn generate(&mut self, src: &mut dyn BitSource, out: &mut [i16]) -> usize {
        use std::f64::consts::TAU;
        let fs = SAMPLE_RATE as f64;
        let mut n = 0;
        while n < out.len() {
            match self.state {
                TxState::Done => break,
                TxState::Idle => match src.next_bit() {
                    Some(b) => {
                        self.freq = self.freq_of(b);
                        self.state = TxState::Running;
                    }
                    None => {
                        self.state = TxState::Done;
                        break;
                    }
                },
                TxState::Running => {
                    out[n] = sat16(self.amp * self.phase.sin() as f32);
                    n += 1;
                    let c = self.clock + V21_BIT_RATE;
                    if c >= SAMPLE_RATE {
                        // the bit boundary lies inside this sample: split the phase advance
                        let a = (SAMPLE_RATE - self.clock) as f64 / V21_BIT_RATE as f64;
                        let old = self.freq as f64;
                        self.clock = c - SAMPLE_RATE;
                        match src.next_bit() {
                            Some(b) => {
                                self.freq = self.freq_of(b);
                                self.phase += TAU * (old * a + self.freq as f64 * (1.0 - a)) / fs;
                            }
                            None => {
                                self.phase += TAU * old / fs;
                                self.state = TxState::Tail(TAIL_SAMPLES);
                            }
                        }
                    } else {
                        self.clock = c;
                        self.phase += TAU * self.freq as f64 / fs;
                    }
                    if self.phase > TAU {
                        self.phase -= TAU;
                    }
                }
                TxState::Tail(left) => {
                    if left == 0 {
                        self.state = TxState::Done;
                        break;
                    }
                    let env = left as f32 / (TAIL_SAMPLES + 1) as f32;
                    out[n] = sat16(self.amp * env * self.phase.sin() as f32);
                    n += 1;
                    self.phase += TAU * self.freq as f64 / fs;
                    self.state = TxState::Tail(left - 1);
                }
            }
        }
        n
    }

    fn is_done(&self) -> bool {
        self.state == TxState::Done
    }
}

const MA_LEN: usize = 8;

/// V.21 FSK demodulator (channel 2 by default; channel 1 for V.8 calling station).
#[derive(Debug, Clone)]
pub struct V21Rx {
    m: Modulation,
    ch: V21Channel,
    lo: Nco,
    lpf: ComplexFir,
    prev: Complex,
    ma: [f32; MA_LEN],
    ma_pos: usize,
    ma_sum: f32,
    power: f32,
    plaus: f32,
    carrier: bool,
    on_count: u32,
    on_power: f32,
    off_power: f32,
    bit_phase: f32,
    acc: f32,
    last_pos: bool,
    transitions: u32,
}

impl Default for V21Rx {
    fn default() -> Self {
        Self::new()
    }
}

impl V21Rx {
    /// Channel 2 demodulator with the default carrier thresholds: ON at -45 dBm0, OFF below -48 dBm0.
    /// (The detector must be ON for any signal above -43 dBm0 and OFF below -48 dBm0 with at
    /// least 2 dB hysteresis; switching on at -45 dBm0 guarantees the first requirement
    /// despite measurement ripple.)
    pub fn new() -> Self {
        Self::with_channel_and_thresholds(V21Channel::Ch2, -45.0, -48.0)
    }

    /// Demodulator for a specific V.21 channel with default carrier thresholds.
    pub fn new_channel(ch: V21Channel) -> Self {
        Self::with_channel_and_thresholds(ch, -45.0, -48.0)
    }

    /// Channel 2 demodulator with custom carrier detect thresholds (dBm0).
    pub fn with_thresholds(on_dbm0: f32, off_dbm0: f32) -> Self {
        Self::with_channel_and_thresholds(V21Channel::Ch2, on_dbm0, off_dbm0)
    }

    /// Demodulator for a specific V.21 channel and custom carrier detect thresholds (dBm0).
    pub fn with_channel_and_thresholds(ch: V21Channel, on_dbm0: f32, off_dbm0: f32) -> Self {
        Self {
            m: Modulation::V21,
            ch,
            lo: Nco::new(-ch.center_hz(), SAMPLE_RATE as f32),
            lpf: ComplexFir::new(lowpass_fir(63, 330.0, SAMPLE_RATE as f32)),
            prev: Complex::ZERO,
            ma: [0.0; MA_LEN],
            ma_pos: 0,
            ma_sum: 0.0,
            power: 0.0,
            plaus: 0.0,
            carrier: false,
            on_count: 0,
            on_power: dbm0_to_power(on_dbm0),
            off_power: dbm0_to_power(off_dbm0),
            bit_phase: 0.0,
            acc: 0.0,
            last_pos: false,
            transitions: 0,
        }
    }

    /// True while a V.21 carrier is detected.
    pub fn carrier_present(&self) -> bool {
        self.carrier
    }

    /// Current in-band power in dBm0.
    pub fn power_dbm0(&self) -> f32 {
        power_to_dbm0(self.power)
    }

    fn start_bits(&mut self) {
        self.bit_phase = 0.0;
        self.acc = 0.0;
        self.transitions = 0;
    }
}

impl RxModem for V21Rx {
    fn modulation(&self) -> Modulation {
        self.m
    }

    fn process(&mut self, samples: &[i16], sink: &mut dyn BitSink) {
        const HZ_PER_RAD: f32 = SAMPLE_RATE as f32 / core::f32::consts::TAU;
        let bit_step = V21_BIT_RATE as f32 / SAMPLE_RATE as f32;
        for &s in samples {
            let z = self.lpf.process(self.lo.next() * s as f32);
            // a real sine of power P gives |z|^2 = P / 2
            self.power += (2.0 * z.norm_sqr() - self.power) * (1.0 / 24.0);
            let d = (z * self.prev.conj()).arg() * HZ_PER_RAD;
            self.prev = z;
            self.ma_sum += d - self.ma[self.ma_pos];
            self.ma[self.ma_pos] = d;
            self.ma_pos = (self.ma_pos + 1) % MA_LEN;
            let f = self.ma_sum / MA_LEN as f32; // baseband frequency: -100 Hz mark, +100 Hz space
            let fsk_like = (35.0..=210.0).contains(&f.abs());
            self.plaus += ((if fsk_like { 1.0 } else { 0.0 }) - self.plaus) * (1.0 / 128.0);

            if !self.carrier {
                if self.power >= self.on_power && self.plaus >= 0.6 {
                    self.on_count += 1;
                    if self.on_count >= 64 {
                        self.carrier = true;
                        self.start_bits();
                        self.last_pos = f > 0.0;
                        sink.status(RxStatus::CarrierUp);
                        // V.21 has no training; report success so front-ends treat all modems alike.
                        sink.status(RxStatus::TrainingSucceeded);
                    }
                } else {
                    self.on_count = 0;
                }
                continue;
            }
            if self.power < self.off_power || self.plaus < 0.2 {
                self.carrier = false;
                self.on_count = 0;
                sink.status(RxStatus::CarrierDown);
                continue;
            }
            // bit clock recovery: zero crossings of the discriminator mark bit boundaries
            let pos = f > 0.0;
            if pos != self.last_pos {
                let e = if self.bit_phase < 0.5 { self.bit_phase } else { self.bit_phase - 1.0 };
                let g = if self.transitions < 8 { 0.6 } else { 0.15 };
                self.bit_phase -= g * e;
                self.transitions = self.transitions.saturating_add(1);
                self.last_pos = pos;
            }
            self.acc += f;
            self.bit_phase += bit_step;
            if self.bit_phase >= 1.0 {
                self.bit_phase -= 1.0;
                sink.put_bit(self.acc < 0.0);
                self.acc = 0.0;
            }
        }
    }

    fn reset(&mut self) {
        let (ch, on, off) = (self.ch, self.on_power, self.off_power);
        *self = Self::new_channel(ch);
        self.on_power = on;
        self.off_power = off;
    }

    fn signal_quality(&self) -> Option<f32> {
        if self.carrier { Some(self.power_dbm0()) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::{ByteBitSink, ByteBitSource};

    #[test]
    fn tx_frequencies_and_level() {
        let mut tx = V21Tx::new();
        // all ones -> 1650 Hz
        struct Ones(usize);
        impl BitSource for Ones {
            fn next_bit(&mut self) -> Option<bool> {
                if self.0 == 0 {
                    return None;
                }
                self.0 -= 1;
                Some(true)
            }
        }
        let mut out = vec![0i16; 8000];
        let n = tx.generate(&mut Ones(300), &mut out);
        assert!((8000 - 2..=8000 + TAIL_SAMPLES).contains(&n));
        let mut g1 = crate::common::Goertzel::new(1650.0, 8000.0);
        let mut g2 = crate::common::Goertzel::new(1850.0, 8000.0);
        for &s in &out[..4000] {
            g1.push(s as f32);
            g2.push(s as f32);
        }
        assert!(g1.power() > 1000.0 * g2.power());
        assert!((crate::common::level_dbm0(&out[..4000]) - DEFAULT_TX_LEVEL_DBM0).abs() < 0.1);
    }

    #[test]
    fn loopback_bytes() {
        let data: Vec<u8> = (0..200u32).map(|i| (i * 37 + 11) as u8).collect();
        let mut tx = V21Tx::new();
        let mut src = ByteBitSource::new([vec![0xFF; 10], data.clone(), vec![0xFF; 2]].concat());
        let mut audio = vec![0i16; 800];
        let mut buf = vec![0i16; 160];
        loop {
            let n = tx.generate(&mut src, &mut buf);
            audio.extend_from_slice(&buf[..n]);
            if n < buf.len() {
                break;
            }
        }
        audio.extend(vec![0i16; 800]);
        let mut rx = V21Rx::new();
        let mut sink = ByteBitSink::new();
        rx.process(&audio, &mut sink);
        assert_eq!(sink.statuses, vec![RxStatus::CarrierUp, RxStatus::TrainingSucceeded, RxStatus::CarrierDown]);
        // find the data in the bitstream (bit alignment unknown)
        let bits: Vec<bool> = sink.bytes.iter().flat_map(|b| (0..8).map(move |i| (b >> i) & 1 == 1)).collect();
        let want: Vec<bool> = data.iter().flat_map(|b| (0..8).map(move |i| (b >> i) & 1 == 1)).collect();
        let found = (0..bits.len().saturating_sub(want.len())).any(|o| bits[o..o + want.len()] == want[..]);
        assert!(found);
    }
}
