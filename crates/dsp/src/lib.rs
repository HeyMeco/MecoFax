//! Pure-Rust DSP for fax over G.711 audio.
//!
//! All audio is 8 kHz, signed 16-bit linear PCM. Modems pull bits to transmit from a
//! [`BitSource`] and push received bits into a [`BitSink`]. Bits are always in
//! *transmission order*; for byte-oriented data (HDLC, T.4) the convention is LSB first,
//! see [`bits`].
#![forbid(unsafe_code)]

pub mod bits;
pub mod g711;
pub mod hdlc;
pub mod tones;
pub mod v21;
pub mod v27ter;
pub mod v29;
pub mod v17;
pub mod v8;
pub mod v34;
pub mod common;
pub mod qam;

pub const SAMPLE_RATE: u32 = 8000;
/// Samples in one 20 ms RTP packet.
pub const FRAME_SAMPLES: usize = 160;

/// The modulations used by T.30 (including V.34 half-duplex Super G3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modulation {
    /// V.21 channel 2, 300 bit/s FSK (T.30 control/HDLC).
    V21,
    V27ter2400,
    V27ter4800,
    V29_7200,
    V29_9600,
    V17_7200,
    V17_9600,
    V17_12000,
    V17_14400,
    V34_2400,
    V34_4800,
    V34_7200,
    V34_9600,
    V34_12000,
    V34_14400,
    V34_16800,
    V34_19200,
    V34_21600,
    V34_24000,
    V34_26400,
    V34_28800,
    V34_31200,
    V34_33600,
}

impl Modulation {
    /// All 14 ITU-T V.34 primary channel rates in ascending order.
    pub const V34_RATES: &'static [Modulation] = &[
        Modulation::V34_2400,
        Modulation::V34_4800,
        Modulation::V34_7200,
        Modulation::V34_9600,
        Modulation::V34_12000,
        Modulation::V34_14400,
        Modulation::V34_16800,
        Modulation::V34_19200,
        Modulation::V34_21600,
        Modulation::V34_24000,
        Modulation::V34_26400,
        Modulation::V34_28800,
        Modulation::V34_31200,
        Modulation::V34_33600,
    ];

    pub fn bit_rate(self) -> u32 {
        match self {
            Modulation::V21 => 300,
            Modulation::V27ter2400 | Modulation::V34_2400 => 2400,
            Modulation::V27ter4800 | Modulation::V34_4800 => 4800,
            Modulation::V29_7200 | Modulation::V17_7200 | Modulation::V34_7200 => 7200,
            Modulation::V29_9600 | Modulation::V17_9600 | Modulation::V34_9600 => 9600,
            Modulation::V17_12000 | Modulation::V34_12000 => 12000,
            Modulation::V17_14400 | Modulation::V34_14400 => 14400,
            Modulation::V34_16800 => 16800,
            Modulation::V34_19200 => 19200,
            Modulation::V34_21600 => 21600,
            Modulation::V34_24000 => 24000,
            Modulation::V34_26400 => 26400,
            Modulation::V34_28800 => 28800,
            Modulation::V34_31200 => 31200,
            Modulation::V34_33600 => 33600,
        }
    }

    pub fn is_v34(self) -> bool {
        matches!(
            self,
            Modulation::V34_2400
                | Modulation::V34_4800
                | Modulation::V34_7200
                | Modulation::V34_9600
                | Modulation::V34_12000
                | Modulation::V34_14400
                | Modulation::V34_16800
                | Modulation::V34_19200
                | Modulation::V34_21600
                | Modulation::V34_24000
                | Modulation::V34_26400
                | Modulation::V34_28800
                | Modulation::V34_31200
                | Modulation::V34_33600
        )
    }

    pub fn v34_from_rate(bps: u32) -> Option<Modulation> {
        Some(match bps {
            2400 => Modulation::V34_2400,
            4800 => Modulation::V34_4800,
            7200 => Modulation::V34_7200,
            9600 => Modulation::V34_9600,
            12000 => Modulation::V34_12000,
            14400 => Modulation::V34_14400,
            16800 => Modulation::V34_16800,
            19200 => Modulation::V34_19200,
            21600 => Modulation::V34_21600,
            24000 => Modulation::V34_24000,
            26400 => Modulation::V34_26400,
            28800 => Modulation::V34_28800,
            31200 => Modulation::V34_31200,
            33600 => Modulation::V34_33600,
            _ => return None,
        })
    }

    /// Next lower V.34 primary rate (2400 bps step), or `None` if at 2400 or not V.34.
    pub fn v34_step_down(self) -> Option<Modulation> {
        if !self.is_v34() || self == Modulation::V34_2400 {
            return None;
        }
        Modulation::v34_from_rate(self.bit_rate() - 2400)
    }
}

/// V.17 has a long training sequence (first use after DCS) and a short one
/// (subsequent pages, if the previous training succeeded). Ignored by other modems.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Training {
    #[default]
    Long,
    Short,
}

/// Source of bits to transmit.
pub trait BitSource {
    /// Next bit to send, `None` when there is no more data. After `None` the
    /// modem transmits its shut-down/trailer sequence and finishes.
    fn next_bit(&mut self) -> Option<bool>;
}

/// Receive status reported by demodulators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RxStatus {
    /// Energy/carrier detected.
    CarrierUp,
    /// Training completed; data bits follow.
    TrainingSucceeded,
    /// Training could not be completed.
    TrainingFailed,
    /// Carrier lost: end of transmission.
    CarrierDown,
}

/// Sink for demodulated bits.
pub trait BitSink {
    fn put_bit(&mut self, bit: bool);
    fn status(&mut self, status: RxStatus);
}

/// A modulator.
pub trait TxModem: Send {
    fn modulation(&self) -> Modulation;
    /// Fill `out` with samples, pulling bits from `src` as needed. Returns the number of
    /// samples written; a value smaller than `out.len()` means the transmission is
    /// complete (remaining samples are untouched). Once complete, further calls return 0.
    fn generate(&mut self, src: &mut dyn BitSource, out: &mut [i16]) -> usize;
    fn is_done(&self) -> bool;
}

/// A demodulator. Continuously processes audio; reports carrier/training status and
/// bits through the sink. Must be robust to arbitrary audio (silence, other modems'
/// signals, tones) without spurious `TrainingSucceeded`.
pub trait RxModem: Send {
    fn modulation(&self) -> Modulation;
    fn process(&mut self, samples: &[i16], sink: &mut dyn BitSink);
    /// Reset to wait for a new carrier.
    fn reset(&mut self);
    /// Rough signal quality estimate (e.g. EQ mean-square error in dB, or carrier level).
    fn signal_quality(&self) -> Option<f32> {
        None
    }
}

/// Transmit level in dBm0 used for all modems (T.30 recommends -10 .. -13 dBm0 typical).
pub const DEFAULT_TX_LEVEL_DBM0: f32 = -10.0;

/// Create a modulator.
pub fn new_tx(m: Modulation, training: Training) -> Box<dyn TxModem> {
    match m {
        Modulation::V21 => Box::new(v21::V21Tx::new()),
        Modulation::V27ter2400 | Modulation::V27ter4800 => Box::new(v27ter::V27terTx::new(m)),
        Modulation::V29_7200 | Modulation::V29_9600 => Box::new(v29::V29Tx::new(m)),
        Modulation::V17_7200 | Modulation::V17_9600 | Modulation::V17_12000 | Modulation::V17_14400 => {
            Box::new(v17::V17Tx::new(m, training))
        }
        _ => Box::new(v34::V34Tx::new(m)),
    }
}

/// Create a demodulator.
pub fn new_rx(m: Modulation, training: Training) -> Box<dyn RxModem> {
    match m {
        Modulation::V21 => Box::new(v21::V21Rx::new()),
        Modulation::V27ter2400 | Modulation::V27ter4800 => Box::new(v27ter::V27terRx::new(m)),
        Modulation::V29_7200 | Modulation::V29_9600 => Box::new(v29::V29Rx::new(m)),
        Modulation::V17_7200 | Modulation::V17_9600 | Modulation::V17_12000 | Modulation::V17_14400 => {
            Box::new(v17::V17Rx::new(m, training))
        }
        _ => Box::new(v34::V34Rx::new(m)),
    }
}
