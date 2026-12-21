use talia_app::Feature;

/// Every feature crate, one line each: `Box::new(talia_x::X)`. The order is the
/// order of the start hooks within a phase; stop hooks run in reverse.
pub fn features() -> Vec<Box<dyn Feature>> {
    vec![]
}
