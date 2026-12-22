//! Where the text of a document is kept: beside it, under a name that changes
//! whenever upstream's extraction changes (`attachmentPaths.ts`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::Format;

/// `decodeURIComponent`, which refuses what is not escaped UTF-8.
pub(crate) fn decode_component(value: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // A character's bytes are all escaped, so one run of escapes is
        // checked as a whole.
        let mut run = Vec::new();
        while let Some(escape) = rest.strip_prefix('%') {
            let hex = escape.get(..2)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            run.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &escape[2..];
        }
        out.push_str(std::str::from_utf8(&run).ok()?);
    }
    out.push_str(rest);
    Some(out)
}

fn format_of(path: &Path) -> Option<Format> {
    Format::of(path.extension()?.to_str()?)
}

/// Whether a file of this name has text to extract.
#[must_use]
pub fn is_document(path: &Path) -> bool {
    format_of(path).is_some()
}

/// The version of upstream's text for each format.
fn version(format: Format) -> u32 {
    match format {
        Format::Docx => 33,
        Format::Pptx | Format::Epub => 27,
        Format::Odt => 23,
        Format::Rtf => 16,
        Format::Odp => 12,
        Format::Ipynb => 11,
        Format::Ods | Format::Xlsx => 7,
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

/// `<file>.<extension>`, the extension in lower case.
fn base(path: &Path) -> PathBuf {
    let Some(extension) = path.extension().and_then(|it| it.to_str()) else {
        return path.to_owned();
    };
    with_suffix(
        &path.with_extension(""),
        &format!(".{}", extension.to_ascii_lowercase()),
    )
}

/// `extractedTextPath`
#[must_use]
pub fn extracted_text_path(path: &Path) -> PathBuf {
    match format_of(path) {
        Some(format) => with_suffix(&base(path), &format!("-v{}.txt", version(format))),
        None => with_suffix(path, ".txt"),
    }
}

/// A file and every name its text has been kept under
/// (`attachmentStoragePaths`), to remove them together.
#[must_use]
pub fn storage_paths(path: &Path) -> Vec<PathBuf> {
    let mut paths = vec![path.to_owned()];
    if let Some(format) = format_of(path) {
        let base = base(path);
        paths.extend(
            (2..=version(format))
                .rev()
                .map(|version| with_suffix(&base, &format!("-v{version}.txt"))),
        );
    }
    paths.push(with_suffix(path, ".txt"));
    paths
}

/// The extracted text of a document, if it was made
/// (`resolveExtractedTextPath`). Looks at the disk.
#[must_use]
pub fn extracted(path: &Path) -> Option<PathBuf> {
    if !is_document(path) {
        return None;
    }
    let sidecar = extracted_text_path(path);
    sidecar.exists().then_some(sidecar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_as_upstream_names_them() {
        let name = |path: &str| extracted_text_path(Path::new(path));
        assert_eq!(name("/a/x.DOCX"), Path::new("/a/x.docx-v33.txt"));
        assert_eq!(name("/a/x.xlsx"), Path::new("/a/x.xlsx-v7.txt"));
        assert_eq!(name("/a/x.pdf"), Path::new("/a/x.pdf.txt"));
        assert_eq!(storage_paths(Path::new("/a/x.rtf")).len(), 17);
    }
}
