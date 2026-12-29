//! The parts of Effect and of JavaScript whose results show on the wire or in
//! stored data, as upstream uses them, and the sources of time and chance
//! that everything else takes as arguments. Beside them [`descriptors`], which
//! whatever starts a program needs, and [`stack`], which whatever starts a
//! runtime does.

pub mod answer_files;
pub mod app_image;
pub mod clock;
pub mod collate;
mod date_parse;
pub mod datetime;
pub mod descriptors;
pub mod duration;
pub mod feature_flags;
pub mod ids;
pub mod js;
pub mod meter;
pub mod random;
pub mod schedule;
pub mod stack;
pub mod uuid;

pub use clock::{Clock, ManualClock, SystemClock, timeout};
pub use datetime::{DateTimeUtc, Zone};
pub use duration::Duration;
pub use random::{Random, SeededRandom, SystemRandom};
pub use schedule::Schedule;
pub use uuid::{UuidSource, Uuids};
