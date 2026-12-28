//! Excel workbooks for the File tab: what is in one, and its sheets as pictures. The engine is the
//! web app's own (betteroffice), here as Rust. A workbook is a file anyone may have made: the app
//! has it read in a process of its own.
//!
//! Places are in points of the sheet at its full size, counted from the top left corner of A1.

mod check;
mod fonts;

use std::collections::HashSet;
use std::io::Cursor;

use betteroffice_xlsx::{
    CalculationOptions, CellPosition, CellRef, ChartAnchor, Op, PngTarget, RangeAddress,
    RangeTarget, ReadRequest, RenderOptions, SheetId, Viewport, Workbook, XlsxSheetVisibility,
};

pub use check::{MAX_COLUMNS, MAX_ROWS, MAX_SHEETS, Refused};

/// The most cells whose words are given at once.
pub const MAX_WORDS: u64 = 200_000;
/// The engine reads no more cells than this in one go.
const READ: u32 = 100_000;
/// What an empty sheet, or a small one, shows.
const LEAST_COLUMNS: u32 = 26;
const LEAST_ROWS: u32 = 60;
/// Empty rows and columns after the last one with something in it.
const AFTER: u32 = 2;
/// How far to the left of a picture and above it cells are drawn too: the engine draws only those
/// from the first one of its view on, and the words of an earlier cell may run into it. As in the
/// web app (`sheet-frame.ts`).
const REACH: [f32; 2] = [1024.0, 512.0];
/// At the far edges of a view the engine draws the cut cells in another way.
const EDGE: f32 = 8.0;
/// Ranges of merged cells that are told about.
const MAX_MERGED: usize = 20_000;
/// The engine copies all cells to change something: only up to this many are worth that.
const MAX_THAWED: u64 = 200_000;

/// A range of cells: the first row and column and the last ones, counted from 0.
pub type Cells = [u32; 4];

/// Where the rows and columns of a sheet are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// Where each column begins, and where the last one ends.
    pub columns: Vec<f32>,
    pub rows: Vec<f32>,
    /// How many rows and columns stay in place when the sheet is scrolled.
    pub frozen: [u32; 2],
    pub merged: Vec<Cells>,
    /// Where the file says that the sheet is scrolled to: how far to the right and down.
    pub start: [f32; 2],
    /// There are more columns than are shown.
    pub is_cut: bool,
}

/// Pixels, four bytes each.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

struct Sheet {
    id: SheetId,
    /// What the engine calls it.
    key: String,
    name: String,
    /// How many rows and columns stay in place.
    frozen: [u32; 2],
    /// Where the file says that it is scrolled to.
    start: [f32; 2],
}

pub struct Book {
    workbook: Workbook,
    sheets: Vec<Sheet>,
    active: usize,
}

impl Book {
    /// # Errors
    /// When the file is no workbook, is locked, or is over a limit.
    pub fn open(bytes: &[u8]) -> Result<Self, Refused> {
        let cells = check::file(bytes)?;
        fonts::install();
        let mut workbook = Workbook::open_for_read(bytes).map_err(|_| Refused::Damaged)?;
        let catalog = workbook.read_cells(&ReadRequest::default());
        let Ok(Ok(catalog)) = catalog else {
            return Err(Refused::Damaged);
        };
        // Many of them may name the same part.
        if catalog.sheets.len() > MAX_SHEETS {
            return Err(Refused::NoSheets);
        }
        let hidden = |visibility| {
            matches!(
                visibility,
                XlsxSheetVisibility::Hidden | XlsxSheetVisibility::VeryHidden
            )
        };
        let sheets: Vec<Sheet> = (0..)
            .zip(catalog.sheets)
            .filter(|(_, sheet)| !hidden(sheet.visibility))
            .map(|(index, sheet)| {
                let id = SheetId(index);
                let info = workbook.sheet_info_for(id).ok();
                let (frozen, start) = info.map_or_else(Default::default, |info| {
                    (
                        [info.frozen_rows, info.frozen_cols],
                        [info.initial_scroll_x, info.initial_scroll_y],
                    )
                });
                Sheet {
                    id,
                    key: sheet.sheet_id,
                    name: sheet.name,
                    frozen,
                    start,
                }
            })
            .collect();
        if sheets.is_empty() {
            return Err(Refused::NoSheets);
        }
        // The engine cuts words where the frozen cells end, a title over all columns too. The app
        // keeps these cells in place itself, so the engine need not know of them. No value depends
        // on it, and when it cannot be done the words are cut.
        let frozen = sheets.iter().filter(|sheet| sheet.frozen != [0, 0]);
        let thaw: Vec<Op> = frozen
            .map(|sheet| Op::SetFreezePane {
                sheet: sheet.id,
                pane: None,
            })
            .collect();
        if cells <= MAX_THAWED && !thaw.is_empty() {
            let _ = workbook.apply_ops(thaw, CalculationOptions::default());
        }
        let active = workbook.active_sheet();
        let active = sheets.iter().position(|sheet| sheet.id == active);
        Ok(Self {
            workbook,
            sheets,
            active: active.unwrap_or_default(),
        })
    }

    /// The names of the sheets that are not hidden.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        { self.sheets.iter() }
            .map(|sheet| sheet.name.clone())
            .collect()
    }

    /// The sheet that was open when the file was saved.
    #[must_use]
    pub fn active(&self) -> usize {
        self.active
    }

    /// The last row and column that are to be seen, counted from 1.
    fn extent(&self, id: SheetId) -> Option<[u32; 2]> {
        let sheet = self.workbook.sheet(id).ok()?;
        let mut last = [0, 0];
        let mut reach = |row: u32, column: u32| {
            last = [last[0].max(row), last[1].max(column)];
        };
        if let Some(used) = sheet.used_range() {
            reach(used.end.row, used.end.col);
        }
        let pictures = self.workbook.sheet_pictures(id);
        let drawings = { sheet.charts.iter().map(|chart| chart.anchor) }
            .chain(pictures.iter().map(|picture| picture.anchor));
        for anchor in drawings {
            match anchor {
                ChartAnchor::TwoCell { to, .. } => reach(to.row, to.col),
                // Its size is not in cells: room for one of the usual size.
                ChartAnchor::OneCell { from, .. } => {
                    reach(from.row.saturating_add(20), from.col.saturating_add(10));
                }
                ChartAnchor::Absolute { .. } => {}
            }
        }
        Some([
            last[0].saturating_add(1 + AFTER).max(LEAST_ROWS),
            last[1].saturating_add(1 + AFTER).max(LEAST_COLUMNS),
        ])
    }

    /// Where the top left corner of a cell is.
    fn corner(&self, id: SheetId, row: u32, column: u32) -> Option<[f32; 2]> {
        let rect = self
            .workbook
            .cell_rect(id, CellRef::new(row, column))
            .ok()?;
        Some([rect.x, rect.y])
    }

    /// None when there is no such sheet.
    #[must_use]
    pub fn layout(&self, sheet: usize) -> Option<Layout> {
        let &Sheet {
            id, frozen, start, ..
        } = self.sheets.get(sheet)?;
        let [rows, columns] = self.extent(id)?;
        let is_cut = columns > MAX_COLUMNS + AFTER;
        let (rows, columns) = (rows.min(MAX_ROWS), columns.min(MAX_COLUMNS));
        let merged = { self.workbook.sheet(id).ok()?.merges.iter() }
            .filter(|range| range.start.row < rows && range.start.col < columns)
            .take(MAX_MERGED)
            .map(|range| {
                let end = [range.end.row.min(rows - 1), range.end.col.min(columns - 1)];
                [range.start.row, range.start.col, end[0], end[1]]
            })
            .collect();
        Some(Layout {
            columns: (0..=columns)
                .map(|column| Some(self.corner(id, 0, column)?[0]))
                .collect::<Option<_>>()?,
            rows: (0..=rows)
                .map(|row| Some(self.corner(id, row, 0)?[1]))
                .collect::<Option<_>>()?,
            frozen: [frozen[0].min(rows), frozen[1].min(columns)],
            merged,
            start,
            is_cut,
        })
    }

    /// A part of a sheet, `scale` pixels to a point: where it begins to the right and down, how
    /// wide and how high it is. A part that is too much for the engine comes with fewer pixels.
    #[must_use]
    pub fn draw(
        &self,
        sheet: usize,
        [x, y, width, height]: [u32; 4],
        scale: f32,
    ) -> Option<Picture> {
        let id = self.sheets.get(sheet)?.id;
        // None are, unless the engine still knows of them.
        let info = self.workbook.sheet_info_for(id).ok()?;
        let frozen = self.corner(id, info.frozen_rows, info.frozen_cols)?;
        let tries = [
            (REACH, scale),
            ([0.0; 2], scale),
            ([0.0; 2], 1.0),
            ([0.0; 2], 0.5),
        ];
        tries
            .into_iter()
            .find_map(|(reach, scale)| self.part(id, frozen, [x, y, width, height], reach, scale))
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "places on a sheet"
    )]
    fn part(
        &self,
        id: SheetId,
        frozen: [f32; 2],
        [x, y, width, height]: [u32; 4],
        reach: [f32; 2],
        scale: f32,
    ) -> Option<Picture> {
        // A view of the engine is the frozen cells and, after them, those it is scrolled to. In
        // whole points, so that what is cut out begins with a whole pixel.
        let scrolled =
            |from: u32, frozen: f32, reach: f32| (from as f32 - frozen - reach).max(0.0).floor();
        let left = scrolled(x, frozen[0], reach[0]);
        let top = scrolled(y, frozen[1], reach[1]);
        let before = [x as f32 - left, y as f32 - top];
        let viewport = Viewport {
            x: left,
            y: top,
            width: before[0] + width as f32 + EDGE,
            height: before[1] + height as f32 + EDGE,
        };
        let options = RenderOptions {
            scale,
            ..RenderOptions::default()
        };
        let target = PngTarget::Viewport {
            sheet: id,
            viewport,
        };
        let drawn = self.workbook.render_png(target, &options).ok()?;
        let pixels = |points: f32| (points * scale).round() as usize;
        cut(
            &drawn.bytes,
            [pixels(before[0]), pixels(before[1])],
            [pixels(width as f32), pixels(height as f32)],
        )
    }

    /// What the cells show, a tab between two columns and a line for each row. None when that are
    /// too many.
    #[must_use]
    pub fn words(&self, sheet: usize, [top, left, bottom, right]: Cells) -> Option<String> {
        let sheet = self.sheets.get(sheet)?;
        let across = right.checked_sub(left)?.checked_add(1)?;
        let down = bottom.checked_sub(top)?.checked_add(1)?;
        if u64::from(across) * u64::from(down) > MAX_WORDS {
            return None;
        }
        let at_once = (READ / across).max(1);
        let mut lines = Vec::new();
        let mut row = top;
        while row <= bottom {
            let last = row.saturating_add(at_once - 1).min(bottom);
            let range = RangeAddress::RowCol {
                start: CellPosition { row, col: left },
                end: CellPosition {
                    row: last,
                    col: right,
                },
            };
            let request = ReadRequest {
                ranges: vec![RangeTarget {
                    sheet_id: sheet.key.clone(),
                    range,
                }],
                include: Vec::new(),
            };
            let read = self.workbook.read_cells(&request).ok()?.ok()?;
            for cells in read.ranges.iter().flat_map(|range| &range.cells) {
                let cells = cells.iter().map(|cell| quoted(&cell.display_text));
                lines.push(cells.collect::<Vec<_>>().join("\t"));
            }
            row = last + 1;
        }
        Some(lines.join("\n"))
    }
}

/// The words of a cell as other apps paste them: in quotes when they would break the table.
fn quoted(words: &str) -> String {
    if words.contains(['\t', '\n', '\r', '"']) {
        format!("\"{}\"", words.replace('"', "\"\""))
    } else {
        words.to_owned()
    }
}

/// The part of a PNG picture that begins at `from` and is `size` large.
fn cut(file: &[u8], from: [usize; 2], size: [usize; 2]) -> Option<Picture> {
    let mut reader = png::Decoder::new(Cursor::new(file)).read_info().ok()?;
    let mut all = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut all).ok()?;
    if (info.color_type, info.bit_depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return None;
    }
    let line = info.line_size;
    let mut rgba = Vec::with_capacity(size[0] * size[1] * 4);
    for row in all.chunks(line).skip(from[1]).take(size[1]) {
        rgba.extend_from_slice(row.get(from[0] * 4..(from[0] + size[0]) * 4)?);
    }
    (!rgba.is_empty() && rgba.len() == size[0] * size[1] * 4).then_some(Picture {
        width: u32::try_from(size[0]).ok()?,
        height: u32::try_from(size[1]).ok()?,
        rgba,
    })
}

/// A file of these parts, by their paths: for tests and pictures of the app, so that no workbook of
/// anyone has to be kept.
#[must_use]
pub fn made(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut seen = HashSet::new();
    let parts: Vec<(String, Vec<u8>)> = { parts.iter() }
        .filter(|(path, _)| seen.insert(*path))
        .map(|(path, words)| ((*path).to_owned(), words.as_bytes().to_vec()))
        .collect();
    ooxml_opc::rezip_parts(&parts).unwrap_or_default()
}
