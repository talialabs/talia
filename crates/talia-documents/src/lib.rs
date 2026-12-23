//! The text of an attached document: `docx`, `xlsx`, `pptx`, OpenDocument,
//! `rtf`, `epub` and `ipynb`, as upstream's `documentTextWorker.ts` reads
//! them.
//!
//! The files come from strangers, so [`DocumentText`] has each read in a
//! process of its own with limited memory ([`child`]). Nothing is written while
//! one is read, nothing is fetched and no name in an archive is used as a path.
//! Sizes, entry counts, expansion, nesting, output and time are bounded as
//! upstream bounds them; see the limits below.

#[cfg(test)]
mod bounds;
pub mod child;
mod docx;
mod entities;
mod epub;
mod js;
mod mathml;
mod notebook;
mod office_math;
mod opendocument;
mod output;
mod package;
mod parse;
mod paths;
mod pptx;
#[cfg(test)]
mod recorded;
mod rtf;
mod service;
mod stop;
mod walk;
mod word;
mod xlsx;
mod xml;
mod zip;

pub use paths::{extracted, extracted_text_path, is_document, storage_paths};
pub use service::{DocumentText, Reader};
pub use stop::Cancel;

use stop::Stop;

/// The largest file that is read.
pub const MAX_INPUT: u64 = 16 * 1024 * 1024;
/// What an archive's parts may expand to in all.
const MAX_EXPANDED: u64 = 32 * 1024 * 1024;
/// The text, in UTF-16 units.
const MAX_OUTPUT: usize = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Docx,
    Xlsx,
    Pptx,
    Odt,
    Ods,
    Odp,
    Rtf,
    Epub,
    Ipynb,
}

impl Format {
    /// From a file extension without its dot, in any case.
    #[must_use]
    pub fn of(extension: &str) -> Option<Self> {
        Some(match extension.to_ascii_lowercase().as_str() {
            "docx" => Self::Docx,
            "xlsx" => Self::Xlsx,
            "pptx" => Self::Pptx,
            "odt" => Self::Odt,
            "ods" => Self::Ods,
            "odp" => Self::Odp,
            "rtf" => Self::Rtf,
            "epub" => Self::Epub,
            "ipynb" => Self::Ipynb,
            _ => return None,
        })
    }

    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Pptx => "pptx",
            Self::Odt => "odt",
            Self::Ods => "ods",
            Self::Odp => "odp",
            Self::Rtf => "rtf",
            Self::Epub => "epub",
            Self::Ipynb => "ipynb",
        }
    }
}

/// Why there is no text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("No text extracted")]
    NoText,
    #[error("{0}")]
    Invalid(&'static str),
    #[error("Document extraction was cancelled")]
    Cancelled,
}

fn read(data: &[u8], format: Format, cancel: &Cancel, out: &mut output::Writer) -> stop::Flow {
    if data.len() as u64 > MAX_INPUT {
        return Err(Stop::Truncated);
    }
    match format {
        Format::Rtf => return rtf::read(data, cancel, out),
        Format::Ipynb => return notebook::read(data, cancel, out),
        _ => {}
    }
    let parts = match format {
        Format::Docx => docx::read,
        Format::Xlsx => xlsx::read,
        Format::Pptx => pptx::read,
        Format::Odt | Format::Ods | Format::Odp => opendocument::read,
        Format::Epub => epub::read,
        Format::Rtf | Format::Ipynb => return Err(Stop::Invalid("Unsupported document")),
    };
    let mut package = package::Package::open(data, format, cancel)?;
    parts(&mut package, out)?;
    for note in std::mem::take(&mut package.notes) {
        out.push(walk::Part::Text(note.into()))?;
    }
    Ok(())
}

/// The text of a document. A limit reached on the way ends the text with a
/// notice and is not an error.
///
/// Blocking, and bounded only by the sizes above until `cancel` is set: a file
/// from a stranger goes to [`DocumentText`], never here.
///
/// # Errors
///
/// The file is not a document of this format, holds no text, or the parse was
/// cancelled.
pub fn extract(data: &[u8], format: Format, cancel: &Cancel) -> Result<String, Error> {
    let mut out = output::Writer::new(format);
    match read(data, format, cancel, &mut out) {
        Ok(()) => out.finish(false),
        Err(Stop::Truncated | Stop::NodeLimit) => out.finish(true),
        Err(Stop::Cancelled) => Err(Error::Cancelled),
        Err(Stop::Invalid(reason)) => Err(Error::Invalid(reason)),
        Err(Stop::Enough) => Err(Error::Invalid("unexpected end of a search")),
    }
}
