//! A table of raw HTML as a table of the Markdown, so that it is drawn as one, with the pictures
//! in its cells. One with more in a cell than a line holds, such as a list or a code block of
//! Markdown, is written row by row instead.

use rune_markdown::{Event, Parser, Tag};

use super::{Size, Written, attribute, page_options};

/// The toolkit draws no more columns than this.
const MOST_COLUMNS: usize = 128;
/// The most rows a cell goes down.
const MOST_DOWN: usize = 100;

/// A table that is being read.
#[derive(Default)]
pub(super) struct Open {
    rows: Vec<Vec<String>>,
    /// The cells of the row that is open, each with how many columns and rows it goes over.
    row: Vec<(String, usize, usize)>,
    /// How many columns and rows the cell that is open goes over.
    cell: Option<(usize, usize)>,
    /// Whether the first row is of heads alone.
    headed: Option<bool>,
    /// For each column how many more rows a cell from above takes there.
    taken: Vec<usize>,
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
        let mut cells = Vec::new();
        for (words, across, down) in self.row.drain(..) {
            while let Some(more) = { self.taken.get_mut(cells.len()) }.filter(|more| **more > 0) {
                *more -= 1;
                cells.push(String::new());
            }
            let column = cells.len();
            cells.push(words);
            cells.resize(column + across, String::new());
            if down > 1 {
                self.taken.resize(self.taken.len().max(cells.len()), 0);
                self.taken[column..cells.len()].fill(down - 1);
            }
        }
        for more in self.taken.iter_mut().skip(cells.len()) {
            *more = more.saturating_sub(1);
        }
        self.rows.push(cells);
        // From here on a row has a head only where it says so.
        self.headed.get_or_insert(false);
    }

    /// The table as Markdown; none where a cell has more than a line holds.
    fn lines(&self) -> Option<String> {
        let columns = self.rows.iter().map(Vec::len).max()?;
        if columns > MOST_COLUMNS {
            return None;
        }
        let mut out = String::new();
        for (number, row) in self.rows.iter().enumerate() {
            for at in 0..columns {
                let words = line(row.get(at).map_or("", String::as_str))?;
                out.push_str("| ");
                out.push_str(&words);
                out.push(' ');
            }
            out.push_str("|\n");
            if number == 0 {
                out.push_str(&"|---".repeat(columns));
                out.push_str("|\n");
            }
        }
        Some(out)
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
            Some((across, down)) => open.row.push((words.trim().to_owned(), across, down)),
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
        if let Some(lines) = open.lines() {
            self.headless |= open.headed == Some(false);
            self.out.push_str(&lines);
        } else {
            for row in &open.rows {
                self.out.push_str(&row.join("\u{2003}|\u{2003}"));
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
