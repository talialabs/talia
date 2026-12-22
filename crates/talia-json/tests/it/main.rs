//! talia-json against what Node and upstream recorded in `tests/data/`
//! (`tests/regenerate.sh`).

#![allow(clippy::unwrap_used)]

mod recorded;
mod serde_shapes;

#[test]
fn an_indented_value_stops_soon_after_its_limit() {
    use serde::ser::{Serialize, SerializeSeq as _, Serializer};
    use std::cell::Cell;

    /// A long list that counts the entries asked of it.
    struct Counting<'a>(&'a Cell<usize>);
    impl Serialize for Counting<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut list = serializer.serialize_seq(None)?;
            for _ in 0..1_000_000 {
                self.0.set(self.0.get() + 1);
                list.serialize_element(&1)?;
            }
            list.end()
        }
    }

    let asked = Cell::new(0);
    let cut = talia_json::to_string_pretty_within(&Counting(&asked), 100).unwrap_err();
    assert!(cut.starts_with("[\n  1,\n  1") && cut.len() < 110, "{cut}");
    assert!(asked.get() < 30, "{}", asked.get());
    assert_eq!(
        talia_json::to_string_pretty_within(&[1], 100),
        Ok("[\n  1\n]".to_owned())
    );
}
