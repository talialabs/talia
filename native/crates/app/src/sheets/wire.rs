//! What the app and its workbook worker say to each other, sent as with the PDF's worker.

use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_office::Refused;
use talia_native_office::sheets::{Cells, Layout, MAX_COLUMNS, MAX_ROWS, MAX_SHEETS};

use crate::page::host::FONT_VARIABLES;
use crate::pdf::host::{Patience, Talk};
use crate::pdf::wire::{receive, send};

/// How large the pictures are that a sheet is drawn in, in points.
pub const TILE: [u32; 2] = [1_024, 512];
/// No picture has more pixels to a point.
pub const DENSITY: f32 = 2.0;
const PIXELS: u32 = 2;
/// Which picture of a sheet: how many are to the left of it and above it.
pub type Tile = [u32; 2];

/// The worker that reads a workbook.
pub struct Sheets;

/// What the app asks.
#[derive(Clone, PartialEq)]
pub enum Ask {
    Open(Arc<[u8]>),
    /// Where the cells of a sheet are.
    Layout(usize),
    Draw(usize, Tile),
    /// The words of cells, to be copied.
    Words(usize, Cells),
}

/// What the worker answers, one to each question.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Open {
        /// Of the sheets that are not hidden.
        names: Vec<String>,
        active: usize,
    },
    Refused(Refused),
    Layout(usize, Option<Layout>),
    Drawn {
        sheet: usize,
        tile: Tile,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    /// This picture could not be drawn.
    NotDrawn(usize, Tile),
    Words(usize, Cells, Option<String>),
}

fn index(value: &Value) -> Option<usize> {
    usize::try_from(value.as_u64()?).ok()
}

fn small(value: &Value) -> Option<u32> {
    u32::try_from(value.as_u64()?).ok()
}

fn numbers<const N: usize>(value: &Value) -> Option<[u32; N]> {
    let numbers: Vec<u32> = value.as_array()?.iter().map(small).collect::<Option<_>>()?;
    numbers.try_into().ok()
}

fn places(bytes: &[u8]) -> Option<Vec<f32>> {
    let places: Vec<f32> = { bytes.as_chunks::<4>().0.iter() }
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect();
    let fine = places.len() > 1
        && places.first() == Some(&0.0)
        && places.iter().all(|place| place.is_finite())
        && places.is_sorted();
    fine.then_some(places)
}

/// The worker reads files nobody vouches for: what it says is checked.
fn layout(head: &Value, body: &[u8]) -> Option<Layout> {
    let columns = index(&head["columns"])?;
    let (columns, rows) = body.split_at_checked(columns.checked_mul(4)?)?;
    let (columns, rows) = (places(columns)?, places(rows)?);
    if columns.len() > MAX_COLUMNS as usize + 1 || rows.len() > MAX_ROWS as usize + 1 {
        return None;
    }
    let [down, right] = numbers(&head["frozen"])?;
    if down as usize >= rows.len() || right as usize >= columns.len() {
        return None;
    }
    #[expect(clippy::cast_possible_truncation, reason = "places on a sheet")]
    let start = |at: usize| {
        let place = head["start"][at].as_f64().unwrap_or_default() as f32;
        if place.is_finite() {
            place.max(0.0)
        } else {
            0.0
        }
    };
    let merged = { head["merged"].as_array()?.iter() }
        .map(numbers)
        .collect::<Option<Vec<Cells>>>()?;
    let is_in = |[_, _, bottom, right]: &Cells| {
        (*bottom as usize) < rows.len() - 1 && (*right as usize) < columns.len() - 1
    };
    if !merged.iter().all(is_in) {
        return None;
    }
    Some(Layout {
        columns,
        rows,
        frozen: [down, right],
        merged,
        start: [start(0), start(1)],
        is_cut: head["cut"] == true,
    })
}

impl Ask {
    /// # Errors
    /// When what it says is no question.
    pub fn receive(from: &mut impl Read) -> io::Result<Self> {
        let (head, bytes) = receive(from)?;
        let ask = || {
            if head["open"] == true {
                return Some(Self::Open(bytes.into()));
            }
            if head["layout"].is_u64() {
                return Some(Self::Layout(index(&head["layout"])?));
            }
            if head["draw"].is_u64() {
                return Some(Self::Draw(index(&head["draw"])?, numbers(&head["tile"])?));
            }
            Some(Self::Words(
                index(&head["words"])?,
                numbers(&head["cells"])?,
            ))
        };
        ask().ok_or_else(|| io::ErrorKind::InvalidData.into())
    }
}

impl Said {
    /// # Errors
    /// When the app is gone.
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Open { names, active } => send(to, &json!({"open": active, "names": names}), &[]),
            Self::Refused(why) => {
                let number = Refused::ALL.iter().position(|one| one == why);
                send(to, &json!({"refused": number}), &[])
            }
            Self::Layout(sheet, None) => send(to, &json!({"layout": sheet, "none": true}), &[]),
            Self::Layout(sheet, Some(layout)) => {
                let head = json!({"layout": sheet, "columns": layout.columns.len(),
                    "frozen": layout.frozen, "merged": layout.merged, "start": layout.start,
                    "cut": layout.is_cut});
                let places = layout.columns.iter().chain(&layout.rows);
                let body: Vec<u8> = places.flat_map(|place| place.to_le_bytes()).collect();
                send(to, &head, &body)
            }
            Self::Drawn {
                sheet,
                tile,
                width,
                height,
                rgba,
            } => send(
                to,
                &json!({"drawn": sheet, "tile": tile, "width": width, "height": height}),
                rgba,
            ),
            Self::NotDrawn(sheet, tile) => send(to, &json!({"failed": sheet, "tile": tile}), &[]),
            Self::Words(sheet, cells, words) => send(
                to,
                &json!({"words": sheet, "cells": cells, "none": words.is_none()}),
                words.as_deref().unwrap_or_default().as_bytes(),
            ),
        }
    }

    fn read(head: &Value, body: Vec<u8>) -> Option<Self> {
        if head["drawn"].is_u64() {
            let (width, height) = (small(&head["width"])?, small(&head["height"])?);
            let most = TILE.map(|side| side * PIXELS);
            let bytes = u64::from(width) * u64::from(height) * 4;
            if width > most[0] || height > most[1] || bytes == 0 || bytes != body.len() as u64 {
                return None;
            }
            return Some(Self::Drawn {
                sheet: index(&head["drawn"])?,
                tile: numbers(&head["tile"])?,
                width,
                height,
                rgba: body,
            });
        }
        if head["failed"].is_u64() {
            return Some(Self::NotDrawn(
                index(&head["failed"])?,
                numbers(&head["tile"])?,
            ));
        }
        let none = head["none"] == true;
        if head["layout"].is_u64() {
            let sheet = index(&head["layout"])?;
            let layout = if none {
                None
            } else {
                Some(layout(head, &body)?)
            };
            return Some(Self::Layout(sheet, layout));
        }
        if head["words"].is_u64() {
            let words = if none {
                None
            } else {
                Some(String::from_utf8(body).ok()?)
            };
            let cells = numbers(&head["cells"])?;
            return Some(Self::Words(index(&head["words"])?, cells, words));
        }
        if head["refused"].is_u64() {
            let why = Refused::ALL.get(index(&head["refused"])?)?;
            return Some(Self::Refused(*why));
        }
        let names: Vec<String> = { head["names"].as_array()?.iter() }
            .map(|name| name.as_str().map(str::to_owned))
            .collect::<Option<_>>()?;
        let active = index(&head["open"]).filter(|active| *active < names.len())?;
        if names.len() > MAX_SHEETS {
            return None;
        }
        Some(Self::Open { names, active })
    }
}

impl Talk for Sheets {
    type Ask = Ask;
    type Said = Said;
    const KIND: &'static str = "--sheet-worker";
    const KEEP: &'static [&'static str] = &FONT_VARIABLES;

    fn send(ask: &Ask, to: &mut impl Write) -> io::Result<()> {
        match ask {
            Ask::Open(bytes) => send(to, &json!({"open": true}), bytes),
            Ask::Layout(sheet) => send(to, &json!({"layout": sheet}), &[]),
            Ask::Draw(sheet, tile) => send(to, &json!({"draw": sheet, "tile": tile}), &[]),
            Ask::Words(sheet, cells) => send(to, &json!({"words": sheet, "cells": cells}), &[]),
        }
    }

    fn receive(from: &mut impl Read) -> io::Result<Said> {
        let (head, body) = receive(from)?;
        Said::read(&head, body).ok_or_else(|| io::ErrorKind::InvalidData.into())
    }

    fn fits(ask: &Ask, said: &Said) -> bool {
        match (ask, said) {
            (Ask::Open(_), Said::Open { .. } | Said::Refused(_)) => true,
            (Ask::Layout(sheet), Said::Layout(of, _)) => sheet == of,
            (
                Ask::Draw(sheet, tile),
                Said::Drawn {
                    sheet: of,
                    tile: at,
                    ..
                }
                | Said::NotDrawn(of, at),
            ) => (sheet, tile) == (of, at),
            (Ask::Words(sheet, cells), Said::Words(of, at, _)) => (sheet, cells) == (of, at),
            _ => false,
        }
    }

    fn limit(ask: &Ask, patience: &Patience) -> Duration {
        match ask {
            Ask::Open(_) => patience.open,
            Ask::Layout(_) | Ask::Draw(..) => patience.draw,
            Ask::Words(..) => patience.text,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(said: &Said) -> io::Result<Said> {
        let mut pipe = Vec::new();
        said.send(&mut pipe)?;
        Sheets::receive(&mut pipe.as_slice())
    }

    #[test]
    fn what_is_sent_arrives_and_a_wrong_answer_is_refused() {
        for ask in [
            Ask::Open(b"PK".as_slice().into()),
            Ask::Layout(3),
            Ask::Draw(0, [2, 5]),
            Ask::Words(1, [0, 1, 2, 3]),
        ] {
            let mut pipe = Vec::new();
            Sheets::send(&ask, &mut pipe).expect("writes");
            assert!(Ask::receive(&mut pipe.as_slice()).expect("reads") == ask);
        }
        let layout = Layout {
            columns: vec![0.0, 64.0, 128.5],
            rows: vec![0.0, 20.0],
            frozen: [0, 1],
            merged: vec![[0, 0, 0, 1]],
            start: [10.0, 0.0],
            is_cut: true,
        };
        let drawn = |width| Said::Drawn {
            sheet: 1,
            tile: [0, 7],
            width,
            height: 1,
            rgba: vec![9; 8],
        };
        for said in [
            Said::Open {
                names: vec!["A".into(), "B".into()],
                active: 1,
            },
            Said::Refused(Refused::Locked),
            Said::Layout(2, None),
            Said::Layout(2, Some(layout.clone())),
            drawn(2),
            Said::NotDrawn(1, [1, 1]),
            Said::Words(0, [0, 0, 1, 1], Some("a\tb".into())),
            Said::Words(0, [0, 0, 1, 1], None),
        ] {
            assert_eq!(over(&said).expect("reads"), said);
        }
        assert!(over(&drawn(3)).is_err());
        let upside = Layout {
            rows: vec![0.0, 20.0, 10.0],
            ..layout.clone()
        };
        assert!(over(&Said::Layout(0, Some(upside))).is_err());
        let frozen = Layout {
            frozen: [2, 0],
            ..layout
        };
        assert!(over(&Said::Layout(0, Some(frozen))).is_err());
        let none = Said::Open {
            names: Vec::new(),
            active: 0,
        };
        assert!(over(&none).is_err());
    }
}
