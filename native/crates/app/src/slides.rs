//! A PowerPoint presentation in the file view: `talia-native --slide-worker`, the process that reads
//! it, as one reads a workbook. Its slides are the pages of the view for a PDF, so it is asked the
//! same things in the same words.

use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::time::Duration;

use talia_native_office::slides::{Deck, Line};
use talia_native_office::{Picture, Refused};

use crate::page::host::FONT_VARIABLES;
use crate::pdf::host::{Patience, Pdf, Talk};
use crate::pdf::wire::{Ask, Run, Said};
use crate::pdf::worker::bounded;
use crate::sheets::worker::process;

/// The worker that reads a presentation.
pub struct Slides;

impl Talk for Slides {
    type Ask = Ask;
    type Said = Said;
    const KIND: &'static str = "--slide-worker";
    const KEEP: &'static [&'static str] = &FONT_VARIABLES;

    fn send(ask: &Ask, to: &mut impl Write) -> io::Result<()> {
        ask.send(to)
    }

    fn receive(from: &mut impl Read) -> io::Result<Said> {
        Said::receive(from)
    }

    fn fits(ask: &Ask, said: &Said) -> bool {
        match (ask, said) {
            (Ask::Open { .. }, said) => matches!(said, Said::Slides { .. } | Said::Refused(_)),
            _ => Pdf::fits(ask, said),
        }
    }

    fn limit(ask: &Ask, patience: &Patience) -> Duration {
        Pdf::limit(ask, patience)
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
    let deck = match open(&bytes) {
        Ok(deck) => deck,
        Err(why) => return Said::Refused(why).send(to),
    };
    drop(bytes);
    opened(&deck).send(to)?;
    while let Ok(ask) = asked.recv() {
        let Some(said) = answer(&deck, &ask) else {
            return Ok(());
        };
        said.send(to)?;
    }
    Ok(())
}

pub(crate) fn open(bytes: &[u8]) -> Result<Deck, Refused> {
    catch_unwind(|| Deck::open(bytes)).unwrap_or(Err(Refused::Damaged))
}

pub(crate) fn opened(deck: &Deck) -> Said {
    Said::Slides {
        size: deck.size(),
        slides: deck.slides().to_vec(),
    }
}

/// None for a second file.
pub(crate) fn answer(deck: &Deck, ask: &Ask) -> Option<Said> {
    let draw = |page, scale| deck.draw(page, scale);
    answer_with(ask, |_| Some(deck.size()), draw, |page| deck.lines(page))
}

/// The answer of what gives the size of a page, its picture and its lines. None for a second file.
pub(crate) fn answer_with(
    ask: &Ask,
    size: impl FnOnce(usize) -> Option<[f32; 2]>,
    draw: impl FnOnce(usize, f32) -> Option<Picture>,
    lines: impl FnOnce(usize) -> Option<Vec<Line>>,
) -> Option<Said> {
    let failed = |page: usize, text: bool| Said::Failed { page, text };
    Some(match *ask {
        Ask::Open { .. } => return None,
        Ask::Draw { page, scale } => {
            let drawn = catch_unwind(AssertUnwindSafe(|| {
                let [width, height] = size(page)?;
                draw(page, bounded(width, height, scale))
            }));
            match drawn.ok().flatten() {
                Some(drawn) => Said::Drawn {
                    page,
                    scale,
                    width: drawn.width,
                    height: drawn.height,
                    rgba: drawn.rgba,
                },
                None => failed(page, false),
            }
        }
        Ask::Text { page } => {
            let lines = catch_unwind(AssertUnwindSafe(|| lines(page)));
            match lines.ok().flatten() {
                Some(lines) => {
                    let runs = lines.into_iter().map(|line| Run {
                        text: line.text,
                        xs: line.xs,
                        top: line.top,
                        bottom: line.bottom,
                    });
                    Said::Text {
                        page,
                        runs: runs.collect(),
                    }
                }
                None => failed(page, true),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use talia_native_office::slides::{MAX_SLIDES, Slide};

    use super::*;

    fn over(said: &Said) -> io::Result<Said> {
        let mut pipe = Vec::new();
        said.send(&mut pipe)?;
        Slides::receive(&mut pipe.as_slice())
    }

    #[test]
    fn what_is_said_of_slides_arrives_and_what_cannot_be_is_refused() {
        let slide = Slide {
            is_hidden: true,
            notes: "Speak \"slowly\".\nAnd wait.".into(),
        };
        let slides = |size, count| Said::Slides {
            size,
            slides: vec![slide.clone(); count],
        };
        let open = Ask::Open {
            password: String::new(),
            bytes: vec![1].into(),
        };
        for said in [slides([960.0, 540.0], 2), Said::Refused(Refused::NoSlides)] {
            assert_eq!(over(&said).expect("reads"), said);
            assert!(Slides::fits(&open, &said) && !Pdf::fits(&open, &said));
        }
        assert!(!Slides::fits(&open, &Said::Broken));
        for wrong in [
            slides([960.0, 540.0], 0),
            slides([960.0, 540.0], MAX_SLIDES + 1),
            slides([0.0, 540.0], 1),
        ] {
            assert!(over(&wrong).is_err());
        }
    }
}
