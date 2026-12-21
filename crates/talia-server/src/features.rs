use talia_app::Feature;

/// Every feature crate, one line each. The order is the order of the start
/// hooks within a phase; stop hooks run in reverse.
pub const FEATURES: &[&dyn Feature] = &[];
