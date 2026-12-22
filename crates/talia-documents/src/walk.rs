//! Turning a tree into the run of text and marks that the writer takes:
//! `text`, `paragraphs` and `table`. Each pushes into a sink, which stops the
//! walk by returning an error.

use std::borrow::Cow;
use std::sync::Arc;

use crate::MAX_OUTPUT;
use crate::js::{self, re};
use crate::stop::{Flow, Stop};
use crate::xml::tree::{Child, Id, Tree};

/// One `TextPart`.
pub(crate) enum Part<'a> {
    Text(Cow<'a, str>),
    CellStart,
    CellEnd,
    LineStart,
    PreStart,
    PreEnd,
    ThematicBreak,
    MathBoundary,
    MathmlSpace,
    RtfNoteStart,
    RtfNoteEnd,
    ColumnGap(usize),
    Image(&'a Arc<str>),
    /// A cell's stored value, written if the cell showed nothing.
    Fallback(Cow<'a, str>),
}

impl<'a> Part<'a> {
    pub fn text(text: &'a str) -> Self {
        Part::Text(Cow::Borrowed(text))
    }
}

pub(crate) type Sink<'s> = dyn FnMut(Part<'_>) -> Flow + 's;

/// Parts the document never displays.
pub(crate) fn hidden(name: &str) -> bool {
    matches!(
        name,
        "head"
            | "script"
            | "style"
            | "binary-data"
            | "rPh"
            | "delText"
            | "moveFrom"
            | "instrText"
            | "delInstrText"
            | "tracked-changes"
            | "pPr"
            | "positionH"
            | "positionV"
            | "sizeRelH"
            | "sizeRelV"
            | "fldData"
            | "table-of-content-source"
            | "illustration-index-source"
            | "table-index-source"
            | "object-index-source"
            | "user-index-source"
            | "alphabetical-index-source"
            | "bibliography-source"
    )
}

/// `Number.parseInt(value, 10) || 0`, held to what an `i64` takes.
pub(crate) fn parse_int(value: &str) -> i64 {
    let value = js::trim_start(value);
    let (sign, digits) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.strip_prefix('+').unwrap_or(value)),
    };
    let number = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0_i64, |sum, digit| {
            sum.saturating_mul(10)
                .saturating_add(i64::from(digit - b'0'))
        });
    sign * number
}

pub(crate) fn text(tree: &Tree, id: Id, sink: &mut Sink<'_>) -> Flow {
    tree.cancel.check()?;
    let node = tree.node(id);
    if hidden(&node.name) {
        return Ok(());
    }
    if node.epub_svg_label_break {
        sink(Part::ThematicBreak)?;
    }
    if node.math_expression && node.name == "mspace" {
        return sink(Part::MathmlSpace);
    }
    if node.math_expression {
        sink(Part::MathBoundary)?;
    }
    if let Some(description) = &node.image_description {
        return sink(Part::Image(description));
    }
    // Word text boxes and floating ODF drawings hold their own paragraphs
    // inside the anchoring one.
    match node.name.as_str() {
        "txbxContent" => paragraphs(tree, id, sink)?,
        _ if node.odf_floating => paragraphs(tree, id, sink)?,
        _ if node.odt_table => table(tree, id, sink)?,
        _ if node.odf_inline_paragraphs => inline_paragraphs(tree, id, sink)?,
        "tab" | "ptab" | "cell" => sink(Part::text("\t"))?,
        "br" | "line-break" | "cr" => sink(Part::text("\n"))?,
        "noBreakHyphen" => sink(Part::text("\u{2011}"))?,
        _ if node.space_count.is_some() => {
            let count = node.space_count.unwrap_or_default();
            let written = count.min(MAX_OUTPUT as u64) as usize;
            sink(Part::Text(Cow::Owned(" ".repeat(written))))?;
            if count > MAX_OUTPUT as u64 {
                return Err(Stop::Truncated);
            }
        }
        _ => {
            for child in &node.children {
                match child {
                    Child::Text(value) => sink(Part::text(value))?,
                    Child::Node(child) if tree.node(*child).quoted_mathml_cell => {
                        quoted(tree, *child, sink)?;
                    }
                    Child::Node(child) => text(tree, *child, sink)?,
                }
            }
        }
    }
    if node.math_expression {
        sink(Part::MathBoundary)?;
    }
    Ok(())
}

/// A table cell whose text holds the table's own separators.
fn quoted(tree: &Tree, id: Id, sink: &mut Sink<'_>) -> Flow {
    let escape = |value: &str| js::head(value, MAX_OUTPUT).replace('"', "\"\"");
    sink(Part::text("\""))?;
    text(tree, id, &mut |part| match part {
        Part::Text(value) => sink(Part::Text(Cow::Owned(escape(&value)))),
        Part::Image(description) => sink(Part::Image(&Arc::from(escape(description)))),
        other => sink(other),
    })?;
    sink(Part::text("\""))
}

/// ODF boxes and notes can sit inline, so breaks go only between their own
/// paragraphs.
fn inline_paragraphs(tree: &Tree, id: Id, sink: &mut Sink<'_>) -> Flow {
    let mut seen_paragraph = false;
    for child in &tree.node(id).children {
        let child = match child {
            Child::Text(value) => {
                sink(Part::text(value))?;
                continue;
            }
            Child::Node(child) => *child,
        };
        if tree.node(child).odt_table {
            // A table that writes nothing ends no line.
            table(tree, child, &mut |part| {
                seen_paragraph = false;
                sink(part)
            })?;
            continue;
        }
        if matches!(tree.name(child), "p" | "h") {
            if seen_paragraph {
                sink(Part::text("\n"))?;
            }
            seen_paragraph = true;
        }
        text(tree, child, sink)?;
    }
    Ok(())
}

/// Whether `text` shows anything.
pub(crate) fn visible(value: &str) -> bool {
    let ignorable = re!(r"[\p{Cc}\p{Default_Ignorable_Code_Point}]");
    value
        .chars()
        .any(|c| !js::space(c) && !js::is(ignorable, c))
}

/// Turns the early end of a search into its answer.
fn found(flow: Flow) -> Flow<bool> {
    match flow {
        Ok(()) => Ok(false),
        Err(Stop::Enough) => Ok(true),
        Err(stop) => Err(stop),
    }
}

pub(crate) fn has_visible_text(tree: &Tree, id: Id) -> Flow<bool> {
    found(text(tree, id, &mut |part| match part {
        Part::Text(value) if visible(&value) => Err(Stop::Enough),
        Part::Image(value) if visible(value) => Err(Stop::Enough),
        _ => Ok(()),
    }))
}

fn heading_level(tree: &Tree, id: Id) -> Flow<usize> {
    let node = tree.node(id);
    if node.name == "h" {
        let level = node
            .attrs
            .get("outline-level")
            .and_then(|value| js::trim(value).parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value != 0.0);
        return match level {
            // `repeat` refuses a negative count, and the worker fails.
            Some(level) if level < 0.0 => Err(Stop::Invalid("negative heading level")),
            Some(level) => Ok(level.min(6.0) as usize),
            None => Ok(1),
        };
    }
    if let Some(digit) = xhtml_heading(&node.name) {
        return Ok(digit);
    }
    if let Some(level) = node.word_outline_heading_level {
        return Ok(usize::from(level));
    }
    let Some(style) = tree.first(id, "pStyle", &["pPrChange", "txbxContent"])? else {
        return Ok(0);
    };
    if let Some(level) = tree.node(style).word_outline_heading_level {
        return Ok(usize::from(level));
    }
    Ok(tree
        .attr(style, "val")
        .and_then(|value| {
            re!(r"^(?i-u:heading)([1-6])$")
                .captures(value)?
                .get(1)?
                .as_str()
                .parse()
                .ok()
        })
        .unwrap_or(0))
}

fn xhtml_heading(name: &str) -> Option<usize> {
    match name.as_bytes() {
        [b'h', digit @ b'1'..=b'6'] => Some(usize::from(digit - b'0')),
        _ => None,
    }
}

pub(crate) fn paragraphs(tree: &Tree, id: Id, sink: &mut Sink<'_>) -> Flow {
    tree.cancel.check()?;
    let node = tree.node(id);
    if hidden(&node.name) {
        return Ok(());
    }
    if node.image_description.is_some() || node.math_expression || node.epub_svg_label_break {
        return text(tree, id, sink);
    }
    for child in &node.children {
        let child = match child {
            Child::Text(value) => {
                sink(Part::text(value))?;
                continue;
            }
            Child::Node(child) => *child,
        };
        let element = tree.node(child);
        match element.name.as_str() {
            "br" | "line-break" | "cr" => sink(Part::text("\n"))?,
            "hr" => sink(Part::ThematicBreak)?,
            "tbl" | "table" => table(tree, child, sink)?,
            "pre" if element.has_text => {
                sink(Part::PreStart)?;
                text(tree, child, sink)?;
                sink(Part::PreEnd)?;
            }
            name if name == "p" || name == "h" || xhtml_heading(name).is_some() => {
                sink(Part::ThematicBreak)?;
                let level = heading_level(tree, child)?;
                if level > 0 && has_visible_text(tree, child)? {
                    let marks = format!("{} ", "#".repeat(level.min(6)));
                    sink(Part::Text(Cow::Owned(marks)))?;
                }
                text(tree, child, sink)?;
                sink(Part::text("\n"))?;
            }
            "blockquote" | "figure" | "figcaption" | "aside" | "address" | "header" | "footer"
            | "article"
                if element.has_text =>
            {
                sink(Part::LineStart)?;
                paragraphs(tree, child, sink)?;
                sink(Part::LineStart)?;
            }
            _ if element.epub_block && element.has_text => {
                sink(Part::LineStart)?;
                paragraphs(tree, child, sink)?;
                sink(Part::LineStart)?;
            }
            name => {
                if matches!(name, "ol" | "ul" | "dl") {
                    if !element.has_text {
                        continue;
                    }
                    sink(Part::LineStart)?;
                }
                let block = matches!(name, "li" | "div" | "section" | "dt" | "dd");
                // A nested block starts a new line once its content arrives.
                if block {
                    sink(Part::ThematicBreak)?;
                }
                paragraphs(tree, child, sink)?;
                if block {
                    sink(Part::text("\n"))?;
                }
            }
        }
    }
    Ok(())
}

/// Table repeats are positive integers.
pub(crate) fn repeat_count(value: Option<&str>, least: u64) -> Flow<u64> {
    let Some(value) = value else {
        return Ok(1);
    };
    let digits = value.trim_matches([' ', '\t', '\r', '\n']);
    let digits = digits.strip_prefix('+').unwrap_or(digits);
    let bad = Stop::Invalid("Invalid repeat count");
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad);
    }
    let count = digits.bytes().fold(0_u64, |sum, digit| {
        sum.saturating_mul(10)
            .saturating_add(u64::from(digit - b'0'))
    });
    if count < least {
        return Err(bad);
    }
    Ok(count)
}

fn odf_value(tree: &Tree, cell: Id) -> Cow<'_, str> {
    let attr = |name: &str| {
        tree.attr(cell, &format!("office:{name}"))
            .or_else(|| tree.attr(cell, name))
    };
    let Some(kind) = attr("value-type") else {
        return Cow::Borrowed(attr("value").unwrap_or_default());
    };
    let value = |name| attr(name).unwrap_or_default();
    match kind {
        "void" => Cow::Borrowed(""),
        "string" => Cow::Borrowed(value("string-value")),
        "boolean" => Cow::Borrowed(value("boolean-value")),
        "date" => Cow::Borrowed(value("date-value")),
        "time" => Cow::Borrowed(value("time-value")),
        "currency" if !js::blank(value("value")) => {
            Cow::Owned(js::trim(&format!("{} {}", value("value"), value("currency"))).to_owned())
        }
        "percentage" if !js::blank(value("value")) => {
            Cow::Owned(format!("{} [ODF value-type=percentage]", value("value")))
        }
        "currency" | "percentage" => Cow::Borrowed(""),
        _ => Cow::Borrowed(value("value")),
    }
}

pub(crate) fn skipped_columns(tree: &Tree, row: Id) -> u64 {
    tree.named_opt(tree.named(row, "trPr"), "gridBefore")
        .and_then(|before| tree.attr(before, "val"))
        .map_or(0, |value| parse_int(value).max(0).unsigned_abs())
}

pub(crate) fn column_span(tree: &Tree, properties: Option<Id>) -> u64 {
    tree.named_opt(properties, "gridSpan")
        .and_then(|span| tree.attr(span, "val"))
        .filter(|value| !value.is_empty())
        .map_or(1, |value| match parse_int(value) {
            0 => 1,
            span => span.max(1).unsigned_abs(),
        })
}

/// A flag that is XML Schema's `true`.
pub(crate) fn schema_true(value: &str) -> bool {
    matches!(value.trim_matches([' ', '\t', '\r', '\n']), "true" | "1")
}

/// A cell that a merge covers.
fn covered(tree: &Tree, cell: Id) -> bool {
    let node = tree.node(cell);
    node.name == "covered-table-cell"
        || node.word_merge_covered
        || (node.name == "tc"
            && ["hMerge", "vMerge"]
                .iter()
                .any(|flag| schema_true(tree.attr(cell, flag).unwrap_or_default())))
}

pub(crate) fn has_cell_text(tree: &Tree, cell: Id) -> Flow<bool> {
    tree.cancel.check()?;
    if covered(tree, cell) {
        return Ok(false);
    }
    let node = tree.node(cell);
    if node.image_description.is_some()
        || !js::blank(&odf_value(tree, cell))
        || node.name == "noBreakHyphen"
    {
        return Ok(true);
    }
    // Spaces can have enormous counts; emptiness never needs them written out.
    if hidden(&node.name) || node.space_count.is_some() {
        return Ok(false);
    }
    for child in &node.children {
        let has = match child {
            Child::Text(value) => !js::blank(value),
            Child::Node(child) => has_cell_text(tree, *child)?,
        };
        if has {
            return Ok(true);
        }
    }
    Ok(false)
}

const MAX_ROWS: u64 = 10_000;
const MAX_COLUMNS: u64 = 512;

pub(crate) fn table(tree: &Tree, id: Id, sink: &mut Sink<'_>) -> Flow {
    for caption in tree.elements(id) {
        if tree.name(caption) != "caption" {
            continue;
        }
        sink(Part::LineStart)?;
        paragraphs(tree, caption, sink)?;
        sink(Part::LineStart)?;
    }
    if tree.node(id).epub_table {
        return xhtml_table(tree, id, sink);
    }
    let mut row_count = 0_u64;
    for row in tree.all(id, &["tr", "table-row"], &["caption"])? {
        // Word nests a cell inside w:sdt when a content control wraps it.
        let mut cells = tree.all(
            row,
            &["tc", "table-cell", "covered-table-cell", "td", "th"],
            &[],
        )?;
        while let Some(last) = cells.last() {
            if has_cell_text(tree, *last)? {
                break;
            }
            cells.pop();
        }
        if cells.is_empty() {
            continue;
        }
        let repeat = repeat_count(tree.attr(row, "number-rows-repeated"), 1)?;
        // Word emits no cells for the grid columns w:gridBefore skips.
        let skipped = if tree.name(row) == "tr" {
            skipped_columns(tree, row)
        } else {
            0
        };
        for _ in 0..repeat {
            row_count += 1;
            if row_count > MAX_ROWS {
                return Err(Stop::Truncated);
            }
            if row_count == 1 {
                sink(Part::LineStart)?;
            }
            let mut column = skipped;
            let mut gap = skipped;
            for &cell in &cells {
                let count = repeat_count(tree.attr(cell, "number-columns-repeated"), 1)?;
                // Word emits no cell for columns covered by w:gridSpan.
                let span = if tree.name(cell) == "tc" {
                    column_span(tree, tree.named(cell, "tcPr"))
                } else {
                    1
                };
                for _ in 0..count {
                    tree.cancel.check()?;
                    column = column.saturating_add(span);
                    if column > MAX_COLUMNS {
                        return Err(Stop::Truncated);
                    }
                    if gap > 0 {
                        // At most 512, as `column` is.
                        sink(Part::ColumnGap(gap.min(MAX_OUTPUT as u64) as usize))?;
                    }
                    gap = span;
                    if covered(tree, cell) {
                        continue;
                    }
                    sink(Part::CellStart)?;
                    paragraphs(tree, cell, sink)?;
                    sink(Part::Fallback(odf_value(tree, cell)))?;
                    sink(Part::CellEnd)?;
                }
            }
            sink(Part::text("\n"))?;
        }
    }
    Ok(())
}

/// The leading digits of `colspan` or `rowspan`; 1 without any.
fn span(value: Option<&str>) -> u64 {
    let value = value
        .unwrap_or_default()
        .trim_start_matches(['\t', '\n', '\u{c}', '\r', ' ']);
    let value = value.strip_prefix('+').unwrap_or(value);
    if !value.starts_with(|c: char| c.is_ascii_digit()) {
        return 1;
    }
    value
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0_u64, |sum, digit| {
            sum.saturating_mul(10)
                .saturating_add(u64::from(digit - b'0'))
        })
}

/// A table of XHTML, whose cells can span rows as well as columns.
fn xhtml_table(tree: &Tree, id: Id, sink: &mut Sink<'_>) -> Flow {
    // The row up to which each column is taken. Not on the stack, which
    // nested tables share.
    let mut taken = vec![0_u64; MAX_COLUMNS as usize];
    let mut row_index = 0_u64;
    let mut row_count = 0_u64;
    // Legacy XHTML puts footers before the body; they are read last.
    let (footers, mut parts): (Vec<Id>, Vec<Id>) =
        tree.elements(id).partition(|it| tree.name(*it) == "tfoot");
    parts.extend(footers);
    for part in parts {
        let group = matches!(tree.name(part), "thead" | "tbody" | "tfoot");
        if !group && tree.name(part) != "tr" {
            continue;
        }
        if group {
            taken.fill(0);
        }
        let rows: Vec<Id> = if group {
            tree.elements(part).collect()
        } else {
            vec![part]
        };
        for row in rows {
            if tree.name(row) != "tr" {
                continue;
            }
            tree.cancel.check()?;
            row_index += 1;
            let cells: Vec<(Id, u64)> = tree
                .elements(row)
                .filter(|it| matches!(tree.name(*it), "td" | "th"))
                .map(|it| (it, span(tree.attr(it, "rowspan"))))
                .collect();
            // How many cells there are up to the last with text.
            let mut shown = cells.len();
            while shown > 0 && !has_cell_text(tree, cells[shown - 1].0)? {
                shown -= 1;
            }
            if shown > 0 {
                row_count += 1;
                if row_count > MAX_ROWS {
                    return Err(Stop::Truncated);
                }
                if row_count == 1 {
                    sink(Part::LineStart)?;
                }
            }
            // An empty cell can still reserve columns in later rows.
            let reserving = cells.iter().rposition(|cell| cell.1 != 1);
            let walked = shown.max(reserving.map_or(0, |at| at + 1));
            let mut column = 0_u64;
            let mut last_column = 0_u64;
            for (at, &(cell, row_span)) in cells.iter().take(walked).enumerate() {
                tree.cancel.check()?;
                while column < MAX_COLUMNS && taken[column as usize] > row_index {
                    column += 1;
                }
                let width = span(tree.attr(cell, "colspan")).clamp(1, 1000);
                let end = column.saturating_add(width);
                let inside = column < MAX_COLUMNS;
                if !inside && has_cell_text(tree, cell)? {
                    return Err(Stop::Truncated);
                }
                if row_span != 1 {
                    // A zero row span covers the rest of the row group.
                    let end_row = if row_span == 0 {
                        u64::from(u32::MAX)
                    } else {
                        row_index + row_span.min(65_534)
                    };
                    for slot in column.min(MAX_COLUMNS)..end.min(MAX_COLUMNS) {
                        let slot = &mut taken[slot as usize];
                        *slot = (*slot).max(end_row);
                    }
                }
                if inside && at < shown {
                    if column > last_column {
                        let gap = (column - last_column) as usize;
                        sink(Part::Text(Cow::Owned("\t".repeat(gap))))?;
                    }
                    sink(Part::CellStart)?;
                    paragraphs(tree, cell, sink)?;
                    sink(Part::Fallback(odf_value(tree, cell)))?;
                    sink(Part::CellEnd)?;
                    last_column = column;
                }
                column = end;
            }
            if shown > 0 {
                sink(Part::text("\n"))?;
            }
        }
        if group {
            taken.fill(0);
        }
    }
    Ok(())
}

/// What a math boundary was.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Boundary {
    Expression,
    Space,
}

/// `separateMathExpressions`: keeps a space where two expressions would
/// otherwise read as one number or name.
#[derive(Default)]
pub(crate) struct Separator {
    /// The end of the text before, enough to judge by.
    previous: String,
    boundary: Option<Boundary>,
}

fn last_chars(value: &str, count: usize) -> String {
    let start = value
        .char_indices()
        .rev()
        .nth(count.saturating_sub(1))
        .map_or(0, |(at, _)| at);
    value[start..].to_owned()
}

impl Separator {
    pub fn feed(&mut self, part: Part<'_>, sink: &mut Sink<'_>) -> Flow {
        let boundary = match part {
            Part::MathBoundary => Some(Boundary::Expression),
            Part::MathmlSpace => Some(Boundary::Space),
            _ => None,
        };
        if let Some(boundary) = boundary {
            if self.boundary != Some(Boundary::Space) {
                self.boundary = Some(boundary);
            }
            return Ok(());
        }
        if matches!(&part, Part::Text(value) if value.is_empty()) {
            return Ok(());
        }
        let current = match &part {
            Part::Text(value) => value.as_ref(),
            _ => "",
        };
        if let Some(boundary) = self.boundary {
            let space = boundary == Boundary::Space;
            let after = re!(r"(?:\p{L}|\p{M}|\p{Nd}|\))$").is_match(&self.previous)
                || (space && re!(r"\p{Nd}\.$").is_match(&self.previous));
            let before = re!(r"^[\p{L}\p{Nd}(]").is_match(current)
                || (space && re!(r"^\.\p{Nd}").is_match(current));
            if after && before {
                sink(Part::text(" "))?;
            }
        }
        // Pandoc can write a trailing decimal point in its own element.
        self.previous = if current == "." {
            last_chars(&self.previous, 2) + "."
        } else {
            last_chars(current, 3)
        };
        self.boundary = None;
        sink(part)
    }
}

/// The paragraphs of a tree with its expressions kept apart.
pub(crate) fn separated(tree: &Tree, id: Id, sink: &mut Sink<'_>) -> Flow {
    let mut separator = Separator::default();
    paragraphs(tree, id, &mut |part| separator.feed(part, sink))
}
