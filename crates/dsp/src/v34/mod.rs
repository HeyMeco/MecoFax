//! Pure-Rust ITU-T V.34 half-duplex facsimile modem (Super G3, 2400–33600 bit/s).
//!
//! Modules:
//! * [`params`]: ITU-T V.34 symbol rates (2400–3429 baud), Table 2 carriers, and Table 7
//!   superframe / mapping-frame parameters for all 14 bit rates.
//! * [`shell`]: 8-dimensional spherical shell mapper and demapper (`M = 1..=16`, `K = 0..=31`).
//! * [`constellation`]: 2D superconstellation up to 1664-QAM, O(1) lattice slicer, and
//!   16-state 4D Wei trellis encoder + 4D Viterbi decoder.
//! * [`scrambler`]: V.34 GPC (`1 + x^-18 + x^-23`) and GPA (`1 + x^-5 + x^-23`) scramblers.
//! * [`resampler`]: arbitrary-baud-rate SRRC pulse shaper, matched filter, Gardner timing
//!   recovery, 49-tap T/2 NLMS equalizer, and receiver core.
//! * [`probe`]: Phase 2 `L1`/`L2` 21-tone probing comb, SNR/bandwidth estimator, and `MPh`
//!   modulation parameter frame codec.
//! * [`control`]: 1200 bit/s (600 baud QPSK) V.34 Control Channel modem.
//! * [`primary`]: 2400–33600 bit/s V.34 Primary Channel modem.

pub mod constellation;
pub mod control;
pub mod params;
pub mod primary;
pub mod probe;
pub mod resampler;
pub mod scrambler;
pub mod shell;

pub use control::{V34ControlRx, V34ControlTx};
pub use params::{SymbolRate, V34Params};
pub use primary::{V34Rx, V34Tx};
pub use probe::{MphMessage, ProbeAnalyzer, ProbeGenerator, ProbeResult};
pub use scrambler::ScramblerPoly;
