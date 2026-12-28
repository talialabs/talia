//! The fonts a file is drawn in: the computer's own where it has the one that is named or one as
//! wide, else the one that the engine brings: for a workbook one as wide as Excel's usual Calibri,
//! for slides and documents
//! another, which it sets as wide as the font that is named.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use betteroffice_xlsx::fonts::{
    FontFaceHandle, FontProvider, FontSource, LastResortOffice, resolve_metric_compat_family,
    set_default_font_source,
};
use fontique::{
    Collection, CollectionOptions, FamilyInfo, FontStyle, FontWeight, FontWidth, Script,
    SourceCache,
};

/// The engine takes no larger font.
const MAX_BYTES: usize = 32 * 1024 * 1024;

/// How the engine calls the letters of a language, and how the system does.
const SCRIPTS: [(&str, [u8; 4]); 29] = [
    ("cjk-jp", *b"Jpan"),
    ("cjk-kr", *b"Kore"),
    ("cjk-tc", *b"Hant"),
    ("cjk-sc", *b"Hans"),
    ("arabic", *b"Arab"),
    ("hebrew", *b"Hebr"),
    ("thai", *b"Thai"),
    ("lao", *b"Laoo"),
    ("khmer", *b"Khmr"),
    ("myanmar", *b"Mymr"),
    ("devanagari", *b"Deva"),
    ("bengali", *b"Beng"),
    ("gurmukhi", *b"Guru"),
    ("gujarati", *b"Gujr"),
    ("oriya", *b"Orya"),
    ("tamil", *b"Taml"),
    ("telugu", *b"Telu"),
    ("kannada", *b"Knda"),
    ("malayalam", *b"Mlym"),
    ("sinhala", *b"Sinh"),
    ("armenian", *b"Armn"),
    ("georgian", *b"Geor"),
    ("ethiopic", *b"Ethi"),
    ("tibetan", *b"Tibt"),
    ("mongolian", *b"Mong"),
    ("syriac", *b"Syrc"),
    ("thaana", *b"Thaa"),
    ("cherokee", *b"Cher"),
    ("tifinagh", *b"Tfng"),
];

/// A family or a script, and whether it is bold and slanted.
type Asked = (String, bool, bool);

struct Found {
    collection: Collection,
    files: SourceCache,
    faces: HashMap<Asked, Option<FontFaceHandle>>,
}

struct Own {
    found: Mutex<Found>,
    /// It is for documents, for which the engine asks in the same words as for a workbook.
    is_document: bool,
}

/// Has the engine use these fonts, the first time it is called.
pub(crate) fn install() {
    use std::sync::Once;
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        // Somebody else's choice would stand; there is nobody else.
        let _ = set_default_font_source(FontSource::Provider(Arc::new(Own::new(false))));
    });
}

/// The fonts of documents.
pub(crate) fn of_documents() -> FontSource {
    static OWN: OnceLock<Arc<Own>> = OnceLock::new();
    let own = OWN.get_or_init(|| Arc::new(Own::new(true)));
    FontSource::Provider(Arc::clone(own) as Arc<dyn FontProvider>)
}

impl Found {
    fn face(&mut self, family: &FamilyInfo, bold: bool, italic: bool) -> Option<FontFaceHandle> {
        let weight = if bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
        let style = if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        };
        let font = family.match_font(FontWidth::NORMAL, style, weight, false)?;
        let file = font.load(Some(&mut self.files))?;
        let bytes: Arc<[u8]> = alone(file.as_ref(), font.index())?.into();
        // What it lacks of the two the engine makes itself.
        let is_bold = font.weight().value() >= 600.0;
        let is_italic = font.style() != FontStyle::Normal;
        Some(FontFaceHandle::new(
            family.name(),
            bold && is_bold,
            italic && is_italic,
            move || Ok(bytes.to_vec()),
        ))
    }
}

impl Own {
    fn new(is_document: bool) -> Self {
        let found = Found {
            collection: Collection::new(CollectionOptions {
                shared: false,
                system_fonts: true,
            }),
            files: SourceCache::default(),
            faces: HashMap::new(),
        };
        Self {
            found: Mutex::new(found),
            is_document,
        }
    }

    fn find(
        &self,
        name: &str,
        bold: bool,
        italic: bool,
        families: impl FnOnce(&mut Collection) -> Vec<FamilyInfo>,
    ) -> Option<FontFaceHandle> {
        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        let asked = (name.to_lowercase(), bold, italic);
        if let Some(face) = found.faces.get(&asked) {
            return face.clone();
        }
        let families = families(&mut found.collection);
        let face = { families.iter() }.find_map(|family| found.face(family, bold, italic));
        found.faces.insert(asked, face.clone());
        face
    }
}

impl FontProvider for Own {
    fn resolve_family(&self, family: &str, bold: bool, italic: bool) -> Option<FontFaceHandle> {
        self.find(family, bold, italic, |collection| {
            let names = [Some(family), resolve_metric_compat_family(family)];
            { names.into_iter().flatten() }
                .filter_map(|name| collection.family_by_name(name))
                .collect()
        })
    }

    fn resolve_script_fallback(
        &self,
        script: &str,
        bold: bool,
        italic: bool,
    ) -> Option<FontFaceHandle> {
        let (_, tag) = SCRIPTS.iter().find(|(name, _)| *name == script)?;
        // No family has a name like this.
        self.find(&format!("\0{script}"), bold, italic, |collection| {
            let ids: Vec<_> = collection
                .fallback_families(Script::from_bytes(*tag))
                .collect();
            { ids.into_iter() }
                .filter_map(|id| collection.family(id))
                .collect()
        })
    }

    fn resolve_glyph_fallback(
        &self,
        _: &str,
        _: bool,
        _: bool,
        _: LastResortOffice,
    ) -> Option<FontFaceHandle> {
        None
    }

    /// For a workbook a font without a byte, which the engine leaves out: then it uses the one that it
    /// brings. For slides and documents it wants a whole one.
    fn resolve_last_resort(
        &self,
        _: &str,
        bold: bool,
        italic: bool,
        office: LastResortOffice,
    ) -> FontFaceHandle {
        if self.is_document || office == LastResortOffice::PowerPoint {
            return FontFaceHandle::new(base_latin::FAMILY, bold, italic, move || {
                Ok(base_latin::face(bold, italic).to_vec())
            });
        }
        FontFaceHandle::new("Carlito", bold, italic, || Ok(Vec::new()))
    }
}

/// The font at `index` of a file as a file of its own: the engine reads the first of a collection
/// only.
fn alone(file: &[u8], index: u32) -> Option<Vec<u8>> {
    let number = |at: usize| -> Option<usize> {
        let bytes = file.get(at..at.checked_add(4)?)?;
        usize::try_from(u32::from_be_bytes(bytes.try_into().ok()?)).ok()
    };
    if !file.starts_with(b"ttcf") {
        return (file.len() <= MAX_BYTES).then(|| file.to_vec());
    }
    let index = usize::try_from(index).ok()?;
    if index >= number(8)? {
        return None;
    }
    let head = number(12 + index * 4)?;
    let count = number(head.checked_add(4)?)? >> 16;
    let mut font = file.get(head..head.checked_add(12 + count * 16)?)?.to_vec();
    for table in 0..count {
        let entry = 12 + table * 16;
        let (from, length) = (number(head + entry + 8)?, number(head + entry + 12)?);
        let bytes = file.get(from..from.checked_add(length)?)?;
        if font.len() + length > MAX_BYTES {
            return None;
        }
        let place = u32::try_from(font.len()).ok()?;
        font.get_mut(entry + 8..entry + 12)?
            .copy_from_slice(&place.to_be_bytes());
        font.extend_from_slice(bytes);
        font.resize(font.len().next_multiple_of(4), 0);
    }
    Some(font)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_of_a_collection_becomes_a_file_of_its_own() {
        // Two fonts with one table each: "abc" and "defgh".
        let mut file = b"ttcf\0\x01\0\0\0\0\0\x02".to_vec();
        for head in [20_u32, 48] {
            file.extend(head.to_be_bytes());
        }
        for (from, length) in [(76_u32, 3_u32), (79, 5)] {
            file.extend(b"\0\x01\0\0\0\x01\0\0\0\0\0\0name\0\0\0\0");
            file.extend(from.to_be_bytes());
            file.extend(length.to_be_bytes());
        }
        file.extend(b"abcdefgh");
        let second = alone(&file, 1).expect("the second");
        assert_eq!(&second[20..28], [0, 0, 0, 28, 0, 0, 0, 5]);
        assert_eq!(&second[28..], b"defgh\0\0\0");
        assert_eq!(alone(&file, 2), None);
        assert_eq!(alone(&file[..70], 1), None);
        assert_eq!(alone(b"whole", 0).as_deref(), Some(&b"whole"[..]));
    }
}
