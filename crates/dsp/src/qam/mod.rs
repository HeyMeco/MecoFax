//! Building blocks for the QAM fax modems V.29 and V.17: complex arithmetic, pulse
//! shaping, scrambler, receiver front end (AGC, matched filter, Gardner timing recovery),
//! fractionally spaced LMS equalizer, carrier PLL, V.17 trellis code with Viterbi decoder,
//! and a telephone channel simulator ([`sim`]) for tests.
//!
//! Signal levels inside the receivers are normalised so that the data constellation has
//! unit average energy.

pub mod complex;
pub(crate) mod equalizer;
pub mod filters;
pub(crate) mod frontend;
pub(crate) mod rxcore;
pub mod scrambler;
pub mod sim;
pub(crate) mod v17const;

pub use complex::Cf;
