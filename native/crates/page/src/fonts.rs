//! The fonts pages are set in: the system's, and those the app brings along.

use std::sync::Arc;

use blitz_dom::{BULLET_FONT, FontContext};
use fontique::{Blob, Collection, CollectionOptions, SourceCache};

/// The fonts, found once and shared by all pages: looking for the system's takes longer than
/// laying out a page.
#[derive(Clone)]
pub struct Fonts(FontContext);

impl Fonts {
    /// The system's fonts and the given files, which go by the names in them.
    #[must_use]
    pub fn new(files: impl IntoIterator<Item = Arc<[u8]>>) -> Self {
        Self::from_files(true, files)
    }

    /// Only the given files, so that a page has the same measures on every machine.
    #[must_use]
    pub fn only(files: impl IntoIterator<Item = Arc<[u8]>>) -> Self {
        let mut fonts = Self::from_files(false, files);
        let collection = &mut fonts.0.collection;
        let names: Vec<String> = collection.family_names().map(str::to_owned).collect();
        let first = names.iter().find_map(|name| collection.family_id(name));
        for generic in fontique::GenericFamily::all() {
            collection.set_generic_families(*generic, first.into_iter());
        }
        fonts
    }

    /// Sets what `sans-serif` and `monospace` are, and every other generic name with the first.
    /// The system's own choice need not be a font a page is meant to be read in.
    #[must_use]
    pub fn with_generic(mut self, sans: &[&str], mono: &[&str]) -> Self {
        let collection = &mut self.0.collection;
        let mut ids = |names: &[&str]| -> Vec<_> {
            let found = names.iter().map(|name| collection.family_id(name));
            found.flatten().collect()
        };
        let (sans, mono) = (ids(sans), ids(mono));
        for generic in fontique::GenericFamily::all() {
            let families = match generic {
                fontique::GenericFamily::Monospace | fontique::GenericFamily::UiMonospace => &mono,
                fontique::GenericFamily::Emoji => continue,
                _ => &sans,
            };
            if !families.is_empty() {
                collection.set_generic_families(*generic, families.iter().copied());
            }
        }
        self
    }

    fn from_files(system_fonts: bool, files: impl IntoIterator<Item = Arc<[u8]>>) -> Self {
        let mut collection = Collection::new(CollectionOptions {
            shared: true,
            system_fonts,
        });
        for file in files {
            collection.register_fonts(Blob::new(Arc::new(file)), None);
        }
        // A list's dots and triangles.
        collection.register_fonts(Blob::new(Arc::new(BULLET_FONT)), None);
        Self(FontContext {
            collection,
            source_cache: SourceCache::new_shared(),
        })
    }

    pub(crate) fn context(&self) -> FontContext {
        self.0.clone()
    }
}
