//! How tall the pages were that agents showed in conversations, on this device: a thread that is
//! opened gives each its room before it is drawn, so that nothing moves when it is.

use std::io;

use serde_json::json;

use crate::store::Store;

const FILE: &str = "page-heights.json";
/// Of so many pages, those laid out last.
const MOST: usize = 4_000;

/// One page as it was laid out: its attachment, how wide it was, all else its layout depends on
/// ([`stamp`]), how tall it was, both in points, and what of it could not be shown, which stands
/// below it: empty when nothing was missing.
pub type Height = (String, u32, String, f32, String);

/// A short name for what a page's layout depends on beside its width.
#[must_use]
pub fn stamp(of: &str) -> String {
    let mut digest = crate::offline::digest(of);
    digest.truncate(12);
    digest
}

fn is_same(one: &Height, other: &Height) -> bool {
    (&one.0, one.1, &one.2) == (&other.0, other.1, &other.2)
}

impl Store {
    /// The oldest first.
    #[must_use]
    pub fn page_heights(&self) -> Vec<Height> {
        let kept = std::fs::read(self.folder().join(FILE)).ok();
        kept.and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_default()
    }

    /// Adds these to what is kept, which another server's part of the app may have added to.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn keep_page_heights(&self, new: &[Height]) -> io::Result<()> {
        let _held = self.hold_choices()?;
        let mut kept = self.page_heights();
        kept.retain(|one| !new.iter().any(|new| is_same(one, new)));
        kept.extend_from_slice(new);
        let more = kept.len().saturating_sub(MOST);
        kept.drain(..more);
        let kept = talia_json::stringify(&json!(kept));
        self.put_private_as::<Vec<Height>>(FILE, kept.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_height_of_a_page_is_kept_and_the_oldest_pages_go() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let of =
            |name: &str, height: f32| (name.to_owned(), 728, stamp("dark"), height, String::new());
        store
            .keep_page_heights(&[of("a", 10.0), of("b", 20.0)])
            .expect("kept");
        store.keep_page_heights(&[of("a", 30.5)]).expect("kept");
        assert_eq!(store.page_heights(), [of("b", 20.0), of("a", 30.5)]);
        let many: Vec<Height> = (0..MOST).map(|at| of(&at.to_string(), 1.0)).collect();
        store.keep_page_heights(&many).expect("kept");
        assert_eq!(store.page_heights(), many);
    }
}
