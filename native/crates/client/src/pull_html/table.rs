//! A table of raw HTML as a table of the Markdown, so that it is drawn as one, with the pictures
//! in its cells. One with more in a cell than a line holds, such as a list or a code block of
//! Markdown, is written row by row instead.

use rune_markdown::{Event, Parser, Tag};

use super::{Size, Written, attribute, page_options};

/// The toolkit draws no more columns than this.
const MOST_COLUMNS: usize = 128;
/// The most rows a cell goes down.
const MOST_DOWN: usize = 100;
/// The most cells all tables of a text have together. A few letters can ask for many.
const MOST_CELLS: usize = 10_000;

struct Cell {
    words: String,
    /// How many columns and rows it goes over.
    across: usize,
    down: usize,
}

/// A table that is being read.
#[derive(Default)]
pub(super) struct Open {
    rows: Vec<Vec<Cell>>,
    /// The cells of the row that is open.
    row: Vec<Cell>,
    /// How many columns and rows the cell that is open goes over.
    cell: Option<(usize, usize)>,
    /// Whether the first row is of heads alone.
    headed: Option<bool>,
    /// How many tables are open within a cell: those stay words.
    within: usize,
    /// What stands in no cell: before the first row, such as a caption, and after it.
    before: String,
    after: String,
}

impl Open {
    pub(super) fn in_cell(&self) -> bool {
        self.cell.is_some()
    }

    fn end_row(&mut self) {
        if self.row.is_empty() {
            return;
        }
        self.rows.push(std::mem::take(&mut self.row));
        // From here on a row has a head only where it says so.
        self.headed.get_or_insert(false);
    }

    /// The rows with an empty cell wherever one goes over others, all equally long; none where
    /// that makes more columns than are drawn, or more than `most` cells.
    fn grid(&self, most: usize) -> Option<Vec<Vec<&str>>> {
        let mut rows = Vec::with_capacity(self.rows.len());
        // For each column how many more rows a cell from above takes there.
        let mut taken: Vec<usize> = Vec::new();
        let mut columns = 0;
        for row in &self.rows {
            let mut cells = Vec::new();
            for cell in row {
                while let Some(more) = { taken.get_mut(cells.len()) }.filter(|more| **more > 0) {
                    *more -= 1;
                    cells.push("");
                }
                let column = cells.len();
                cells.push(cell.words.as_str());
                cells.resize(column + cell.across, "");
                if cells.len() > MOST_COLUMNS {
                    return None;
                }
                if cell.down > 1 {
                    taken.resize(taken.len().max(cells.len()), 0);
                    taken[column..cells.len()].fill(cell.down - 1);
                }
            }
            for more in taken.iter_mut().skip(cells.len()) {
                *more = more.saturating_sub(1);
            }
            columns = columns.max(cells.len());
            rows.push(cells);
            if columns * self.rows.len() > most {
                return None;
            }
        }
        for cells in &mut rows {
            cells.resize(columns, "");
        }
        Some(rows)
    }

    /// The table as Markdown, and how many cells it has; none where a cell has more than a line
    /// holds.
    fn lines(&self, most: usize) -> Option<(String, usize)> {
        let rows = self.grid(most)?;
        let columns = rows.first()?.len();
        let mut out = String::new();
        for (number, row) in rows.iter().enumerate() {
            for words in row {
                out.push_str("| ");
                out.push_str(&line(words)?);
                out.push(' ');
            }
            out.push_str("|\n");
            if number == 0 {
                out.push_str(&"|---".repeat(columns));
                out.push_str("|\n");
            }
        }
        Some((out, columns * rows.len()))
    }
}

/// The words of a cell in one line; none where they are more than paragraphs.
fn line(words: &str) -> Option<String> {
    let mut lines = String::with_capacity(words.len());
    if words.contains('\n') {
        let paragraphs = Parser::new_ext(words, page_options()).all(|event| {
            let Event::Start(tag) = event else {
                return !matches!(event, Event::Rule);
            };
            matches!(
                tag,
                Tag::Paragraph
                    | Tag::HtmlBlock
                    | Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. }
            )
        });
        if !paragraphs {
            return None;
        }
        for one in words.lines().map(str::trim) {
            // A break of the line is a backslash at its end.
            let one = one.strip_suffix('\\').unwrap_or(one).trim_end();
            if !one.is_empty() {
                if !lines.is_empty() {
                    lines.push(' ');
                }
                lines.push_str(one);
            }
        }
    } else {
        lines.push_str(words);
    }
    let mut out = String::with_capacity(lines.len());
    for one in lines.chars() {
        if one == '|' && !out.ends_with('\\') {
            out.push('\\');
        }
        out.push(one);
    }
    Some(out)
}

impl Written {
    /// What a tag is to a table; false where it is to be written like any other. `deep`: it stands
    /// in a list or a quote, whose marks a table of its own would lose.
    pub(super) fn table_tag(&mut self, name: &str, closes: bool, tag: &str, deep: bool) -> bool {
        let Some(open) = &mut self.open else {
            let begins = name == "table" && !closes && !deep && !self.in_line;
            if !begins || !self.links.is_empty() || self.fence.is_some() {
                return false;
            }
            self.apart();
            self.held = std::mem::take(&mut self.out);
            self.open = Some(Open::default());
            return true;
        };
        if name == "table" {
            if closes && open.within == 0 {
                self.end_table();
                return true;
            }
            open.within = if closes {
                open.within - 1
            } else {
                open.within + 1
            };
            return false;
        }
        if open.within > 0 || !matches!(name, "tr" | "td" | "th") {
            return false;
        }
        self.end_cell();
        let Some(open) = &mut self.open else {
            return true;
        };
        if name == "tr" {
            open.end_row();
        } else if !closes {
            let many = |name: &str, most: usize| {
                let said = attribute(tag, name).and_then(|said| said.trim().parse().ok());
                said.unwrap_or(1).clamp(1, most)
            };
            open.cell = Some((many("colspan", MOST_COLUMNS), many("rowspan", MOST_DOWN)));
            if open.rows.is_empty() {
                open.headed = Some(open.headed.unwrap_or(true) && name == "th");
            }
        }
        true
    }

    fn end_cell(&mut self) {
        // What was opened in a cell ends with it.
        while let Some(link) = self.links.pop() {
            self.out.push_str(&format!("]({link})"));
        }
        self.end_fence();
        let words = std::mem::take(&mut self.out);
        let Some(open) = &mut self.open else { return };
        match open.cell.take() {
            Some((across, down)) => open.row.push(Cell {
                words: words.trim().to_owned(),
                across,
                down,
            }),
            None if open.rows.is_empty() && open.row.is_empty() => open.before.push_str(&words),
            None => open.after.push_str(&words),
        }
    }

    /// Writes the table that is open, also one that the text does not end.
    pub(super) fn end_table(&mut self) {
        if self.open.is_none() {
            return;
        }
        self.end_cell();
        let Some(mut open) = self.open.take() else {
            return;
        };
        open.end_row();
        self.out = std::mem::take(&mut self.held);
        self.out.push_str(open.before.trim());
        self.apart();
        if let Some((lines, cells)) = open.lines(MOST_CELLS - self.cells) {
            self.cells += cells;
            self.headless |= open.headed == Some(false);
            self.out.push_str(&lines);
        } else {
            for row in &open.rows {
                for (at, cell) in row.iter().enumerate() {
                    // Code or a list begins and ends on lines of its own.
                    if at > 0 && (cell.words.contains('\n') || row[at - 1].words.contains('\n')) {
                        self.apart();
                    } else if at > 0 {
                        self.out.push_str("\u{2003}|\u{2003}");
                    }
                    self.out.push_str(&cell.words);
                }
                self.apart();
            }
        }
        self.apart();
        self.out.push_str(open.after.trim_start());
    }
}

impl Size {
    /// How large a tag says its picture is; none where it says nothing.
    pub(super) fn of(tag: &str) -> Option<Self> {
        let points = |name: &str| {
            let said = attribute(tag, name)?.trim().to_ascii_lowercase();
            let points: f32 = said.strip_suffix("px").unwrap_or(&said).parse().ok()?;
            (points.is_finite() && points > 0.0).then_some(points)
        };
        let size = Self {
            width: points("width"),
            height: points("height"),
        };
        (size.width.is_some() || size.height.is_some()).then_some(size)
    }

    /// How wide a picture of this many pixels is to be drawn.
    #[must_use]
    pub fn wide(self, [width, height]: [f32; 2]) -> f32 {
        let by_height = self.height.map(|said| said * width / height.max(1.0));
        self.width.or(by_height).unwrap_or(width)
    }
}
