//! Pure helpers that several orchestration handlers share: upstream's
//! functions of the same names, without I/O, clocks or random numbers.
//!
//! A function that reads one list takes it as a slice; a function that reads
//! several takes [`talia_model::ThreadRecords`], of which the lists it names
//! must have been read.

mod runs;
mod sessions;

pub use runs::*;
pub use sessions::*;
