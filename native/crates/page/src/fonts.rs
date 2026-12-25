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
        Self::from_files(true, files).0
    }

    /// Only the given files, so that a page has the same measures on every machine.
    #[must_use]
    pub fn only(files: impl IntoIterator<Item = Arc<[u8]>>) -> Self {
        let (mut fonts, first) = Self::from_files(false, files);
        for generic in fontique::GenericFamily::all() {
            let collection = &mut fonts.0.collection;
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

    /// Also the family of the first file.
    fn from_files(
        system_fonts: bool,
        files: impl IntoIterator<Item = Arc<[u8]>>,
    ) -> (Self, Option<fontique::FamilyId>) {
        let mut collection = Collection::new(CollectionOptions {
            shared: true,
            system_fonts,
        });
        let mut first = None;
        for file in files {
            let families = collection.register_fonts(Blob::new(Arc::new(file)), None);
            first = first.or_else(|| families.first().map(|(family, _)| *family));
        }
        // A list's dots and triangles.
        collection.register_fonts(Blob::new(Arc::new(BULLET_FONT)), None);
        let fonts = Self(FontContext {
            collection,
            source_cache: SourceCache::new_shared(),
        });
        (fonts, first)
    }

    pub(crate) fn context(&self) -> FontContext {
        self.0.clone()
    }
}
