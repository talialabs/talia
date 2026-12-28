//! A Word document in the file view: `talia-native --document-worker`, the process that reads it, as
//! one reads a presentation. Its pages are those of the view for a PDF.

use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::time::Duration;

use talia_native_office::Refused;
use talia_native_office::document::{Document, Laid};

use crate::page::host::FONT_VARIABLES;
use crate::pdf::host::{Patience, Pdf, Talk};
use crate::pdf::wire::{Ask, Said};
use crate::sheets::worker::process;
use crate::slides::answer_with;

/// The worker that reads a document.
pub struct Documents;

impl Talk for Documents {
    type Ask = Ask;
    type Said = Said;
    const KIND: &'static str = "--document-worker";
    const KEEP: &'static [&'static str] = &FONT_VARIABLES;

    fn send(ask: &Ask, to: &mut impl Write) -> io::Result<()> {
        ask.send(to)
    }

    fn receive(from: &mut impl Read) -> io::Result<Said> {
        Said::receive(from)
    }

    fn fits(ask: &Ask, said: &Said) -> bool {
        match (ask, said) {
            (Ask::Open { .. }, said) => matches!(said, Said::Document { .. } | Said::Refused(_)),
            _ => Pdf::fits(ask, said),
        }
    }

    /// Before a page is read a long document may have to be laid out again.
    fn limit(ask: &Ask, patience: &Patience) -> Duration {
        match ask {
            Ask::Text { .. } => patience.text.max(patience.draw),
            _ => Pdf::limit(ask, patience),
        }
    }
}

/// Answers until the input ends, and then ends the process.
pub fn run() -> std::process::ExitCode {
    process(Ask::receive, serve)
}

fn serve(asked: &mpsc::Receiver<Ask>, to: &mut impl Write) -> io::Result<()> {
    let Ok(Ask::Open { bytes, .. }) = asked.recv() else {
        return Ok(());
    };
    let document = match open(&bytes) {
        Ok(document) => document,
        Err(why) => return Said::Refused(why).send(to),
    };
    drop(bytes);
    let mut is_opened = false;
    // What is asked of a page that is not among those laid out.
    let mut left: Option<Ask> = None;
    loop {
        let around = left.as_ref().and_then(page_of).unwrap_or(0);
        let first = left.take();
        let laid = catch_unwind(AssertUnwindSafe(|| {
            document.laid_out(around, |laid| {
                if !std::mem::replace(&mut is_opened, true) {
                    opened(&document, laid)
                        .unwrap_or_else(Said::Refused)
                        .send(to)?;
                }
                let mut asks = first.clone().into_iter().chain(asked.iter());
                asks.find_map(|ask| {
                    let page = page_of(&ask)?;
                    if page != around && !laid.has(page) {
                        return Some(Ok(ask));
                    }
                    answer(laid, &ask)?.send(to).err().map(Err)
                })
                .transpose()
            })
        }));
        match laid {
            Ok(Ok(next)) => match next? {
                Some(ask) => left = Some(ask),
                None => return Ok(()),
            },
            _ if !is_opened => return Said::Refused(Refused::Damaged).send(to),
            // The app starts another process.
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

fn page_of(ask: &Ask) -> Option<usize> {
    match *ask {
        Ask::Open { .. } => None,
        Ask::Draw { page, .. } | Ask::Text { page } => Some(page),
    }
}

pub(crate) fn open(bytes: &[u8]) -> Result<Document, Refused> {
    catch_unwind(|| Document::open(bytes)).unwrap_or(Err(Refused::Damaged))
}

fn opened(document: &Document, laid: &Laid<'_>) -> Result<Said, Refused> {
    let (sizes, total) = laid.sizes();
    if sizes.is_empty() {
        return Err(Refused::NoBody);
    }
    Ok(Said::Document {
        sizes,
        total,
        is_cut: document.is_cut(),
    })
}

/// None for a second file.
fn answer(laid: &Laid<'_>, ask: &Ask) -> Option<Said> {
    let has = |page: usize| laid.has(page).then_some(page);
    answer_with(
        ask,
        |page| laid.sizes().0.get(page).copied(),
        |page, scale| laid.draw(has(page)?, scale),
        |page| laid.lines(has(page)?),
    )
}

/// What is said of a document that is read in the app.
pub(crate) fn opened_alone(document: &Document) -> Result<Said, Refused> {
    document.laid_out(0, |laid| opened(document, laid))?
}

/// The answer where the document is read in the app: it is laid out for each.
pub(crate) fn answer_alone(document: &Document, ask: &Ask) -> Option<Said> {
    let page = page_of(ask)?;
    let failed = Said::Failed {
        page,
        text: matches!(ask, Ask::Text { .. }),
    };
    { document.laid_out(page, |laid| answer(laid, ask)) }.unwrap_or(Some(failed))
}

#[cfg(test)]
mod tests {
    use talia_native_office::document::MAX_PAGES;

    use super::*;

    fn over(said: &Said) -> io::Result<Said> {
        let mut pipe = Vec::new();
        said.send(&mut pipe)?;
        Documents::receive(&mut pipe.as_slice())
    }

    #[test]
    fn what_is_said_of_a_document_arrives_and_what_cannot_be_is_refused() {
        let pages = |count: usize, total, size| Said::Document {
            sizes: vec![size; count],
            total,
            is_cut: true,
        };
        let open = Ask::Open {
            password: String::new(),
            bytes: vec![1].into(),
        };
        let long = pages(MAX_PAGES, 1_200, [816.0, 1056.0]);
        for said in [long, Said::Refused(Refused::NoBody)] {
            assert_eq!(over(&said).expect("reads"), said);
            assert!(Documents::fits(&open, &said) && !Pdf::fits(&open, &said));
        }
        assert!(!Documents::fits(&open, &Said::Broken));
        for wrong in [
            pages(0, 0, [816.0, 1056.0]),
            pages(3, 2, [816.0, 1056.0]),
            pages(MAX_PAGES + 1, 1_200, [816.0, 1056.0]),
            pages(1, 1, [816.0, 0.0]),
        ] {
            assert!(over(&wrong).is_err());
        }
    }
}
