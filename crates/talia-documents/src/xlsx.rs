//! A workbook: each sheet's rows as tab-separated cells, shared strings
//! resolved and a number's format named beside it.

use std::collections::HashMap;
use std::sync::Arc;

use crate::js::{self, re};
use crate::output::Writer;
use crate::package::{Package, Relationship, posix};
use crate::stop::{Flow, Stop};
use crate::walk::{self, Part};
use crate::word;
use crate::xml::tree::{Child, Id, ROOT, Script, Tree};

const MAX_COLUMNS: usize = 512;
const MAX_ROWS: u32 = 10_000;

/// Sheet names and cell strings are `ST_Xstring`: `_xHHHH_` is one UTF-16
/// unit, and `_x005F_xHHHH_` keeps the text `_xHHHH_`.
fn decode_xstring(value: &str) -> String {
    let escape = re!(r"_x005[Ff]_(x[0-9A-Fa-f]{4}_)|_x([0-9A-Fa-f]{4})_");
    if !value.contains("_x") {
        return value.to_owned();
    }
    let mut units: Vec<u16> = Vec::with_capacity(value.len());
    let mut from = 0;
    for found in escape.captures_iter(value) {
        let Some(whole) = found.get(0) else {
            continue;
        };
        units.extend(value[from..whole.start()].encode_utf16());
        from = whole.end();
        if let Some(literal) = found.get(1) {
            units.push(u16::from(b'_'));
            units.extend(literal.as_str().encode_utf16());
        } else if let Some(unit) = found
            .get(2)
            .and_then(|hex| u16::from_str_radix(hex.as_str(), 16).ok())
        {
            units.push(unit);
        }
    }
    units.extend(value[from..].encode_utf16());
    String::from_utf16_lossy(&units)
}

/// A sheet name is a heading, not a row of cells.
fn single_line(name: &str) -> String {
    re!(r"[\t\r\n]+").replace_all(name, " ").into_owned()
}

fn number_format_id(value: &str) -> String {
    if re!(r"^[\t\n\r ]*[+-]?[0-9]+[\t\n\r ]*$").is_match(value) {
        let id = js::number(value);
        if (0.0..=f64::from(u32::MAX)).contains(&id) {
            return format!("{:.0}", id.abs());
        }
    }
    value.to_owned()
}

fn is_true(value: Option<&str>) -> bool {
    matches!(
        value
            .unwrap_or_default()
            .trim_matches([' ', '\t', '\r', '\n']),
        "1" | "true"
    )
}

/// The first text child, or nothing.
fn first_text(tree: &Tree, id: Option<Id>) -> &str {
    id.and_then(|id| {
        tree.node(id).children.iter().find_map(|child| match child {
            Child::Text(text) => Some(text.as_str()),
            Child::Node(_) => None,
        })
    })
    .unwrap_or_default()
}

type Strings<'s> = dyn FnMut(String) -> Flow + 's;

/// The strings of a cell, with a Symbol run's glyphs and a raised or lowered
/// number.
fn xstring_text(tree: &Tree, id: Id, sink: &mut Strings<'_>) -> Flow {
    tree.cancel.check()?;
    let name = tree.name(id);
    if walk::hidden(name) {
        return Ok(());
    }
    let properties = (name == "r").then(|| tree.named(id, "rPr")).flatten();
    let value_of = |name| {
        tree.named_opt(properties, name)
            .and_then(|it| tree.attr(it, "val"))
    };
    let script = match value_of("vertAlign") {
        Some("superscript") => Some(Script::Super),
        Some("subscript") => Some(Script::Sub),
        _ => None,
    };
    let symbol =
        value_of("rFont").is_some_and(|font| js::trim(font).eq_ignore_ascii_case("symbol"));
    if symbol || script.is_some() {
        let mut value = String::new();
        for child in tree.elements(id) {
            xstring_text(tree, child, &mut |text| {
                value.push_str(&text);
                Ok(())
            })?;
        }
        if symbol {
            value = word::symbol_runs(&value);
        }
        // A raised or lowered run keeps its position only when it is a number.
        if let Some(script) = script {
            let number = js::trim(&value);
            if word::numberish(number) {
                value = value.replacen(number, &word::script_number(number, script), 1);
            }
        }
        return sink(value);
    }
    if name != "t" && name != "v" {
        for child in tree.elements(id) {
            xstring_text(tree, child, sink)?;
        }
        return Ok(());
    }
    sink(decode_xstring(&tree.joined(id)))
}

fn has_xstring_text(tree: &Tree, id: Id) -> Flow<bool> {
    let found = xstring_text(tree, id, &mut |text| {
        if js::blank(&text) {
            Ok(())
        } else {
            Err(Stop::Enough)
        }
    });
    match found {
        Ok(()) => Ok(false),
        Err(Stop::Enough) => Ok(true),
        Err(stop) => Err(stop),
    }
}

fn cell_string(tree: &Tree, id: Id, out: &mut Writer) -> Flow {
    out.push(Part::CellStart)?;
    xstring_text(tree, id, &mut |text| out.push(Part::Text(text.into())))?;
    out.push(Part::CellEnd)
}

struct Styles {
    /// The number format of each cell style.
    formats: Vec<Option<String>>,
    custom: HashMap<String, Option<String>>,
}

impl Styles {
    fn read(tree: &Tree) -> Flow<Self> {
        let mut custom = HashMap::new();
        for node in tree.all(ROOT, &["numFmt"], &["dxfs", "dxf"])? {
            if let Some(id) = tree.attr(node, "numFmtId") {
                // Wrapped formats must not introduce row or column separators.
                let code = tree.attr(node, "formatCode").map(single_line);
                custom.insert(number_format_id(id), code);
            }
        }
        let formats = tree
            .all(ROOT, &["cellXfs"], &[])?
            .first()
            .map(|&formats| {
                tree.elements(formats)
                    .map(|node| tree.attr(node, "numFmtId").map(number_format_id))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self { formats, custom })
    }

    /// What is said beside a number of this style.
    fn note(&self, style: &str, date_system: &str) -> Option<String> {
        let id = self.formats.get(js::index(style)?)?.as_deref()?;
        if id.is_empty() || id == "0" {
            return None;
        }
        let format = self.custom.get(id).and_then(Option::as_deref);
        // LibreOffice saves General as a custom format.
        if format.is_some_and(|format| format.eq_ignore_ascii_case("general")) {
            return None;
        }
        let format = format
            .filter(|format| !format.is_empty())
            .map_or_else(String::new, |format| format!("; format={format}"));
        Some(format!(
            " [Excel numFmtId={id}{format}; date system {date_system}]"
        ))
    }
}

struct Shared {
    tree: Tree,
    strings: Vec<Id>,
    populated: Vec<bool>,
}

impl Shared {
    fn read(tree: Tree) -> Flow<Self> {
        let strings = tree.all(ROOT, &["si"], &[])?;
        let populated = strings
            .iter()
            .map(|&item| has_xstring_text(&tree, item))
            .collect::<Flow<Vec<_>>>()?;
        Ok(Self {
            tree,
            strings,
            populated,
        })
    }
}

/// `worksheetColumnChildren`: through the chosen branch of a compatibility
/// wrapper.
fn column_children(tree: &Tree, parent: Id, name: &str, found: &mut Vec<Id>) -> Flow {
    tree.cancel.check()?;
    for child in tree.elements(parent) {
        let node = tree.node(child);
        if node.name == name && node.xlsx_spreadsheet == Some(true) {
            found.push(child);
        } else if let Some(Some(branch)) = node.xlsx_column_branch {
            column_children(tree, branch, name, found)?;
        }
    }
    Ok(())
}

/// The style each column gives its cells.
pub(crate) fn column_styles(sheet: &Tree) -> Flow<Vec<Option<Arc<str>>>> {
    let mut styles = vec![None; MAX_COLUMNS];
    let Some(worksheet) = sheet.named(ROOT, "worksheet") else {
        return Ok(styles);
    };
    let mut groups = Vec::new();
    column_children(sheet, worksheet, "cols", &mut groups)?;
    for group in groups {
        let mut columns = Vec::new();
        column_children(sheet, group, "col", &mut columns)?;
        for column in columns {
            sheet.cancel.check()?;
            let Some(style) = sheet.attr(column, "style") else {
                continue;
            };
            let number = |name| sheet.attr(column, name).map_or(f64::NAN, js::number);
            let (min, max) = (number("min"), number("max"));
            if min.fract() != 0.0 || max.fract() != 0.0 || !(min >= 1.0 && max >= min) {
                continue;
            }
            // Both are whole and at least 1.
            let end = max.min(MAX_COLUMNS as f64) as usize;
            let start = (min - 1.0).min(MAX_COLUMNS as f64) as usize;
            // One copy, however many columns take it.
            let style: Arc<str> = style.into();
            for slot in styles.iter_mut().take(end).skip(start) {
                *slot = Some(Arc::clone(&style));
            }
        }
    }
    Ok(styles)
}

/// The zero-based column a reference such as `BC7` names.
fn column_of(reference: Option<&str>) -> Option<u64> {
    let mut letters = reference?
        .bytes()
        .take_while(u8::is_ascii_uppercase)
        .peekable();
    letters.peek()?;
    let number = letters.fold(0_u64, |sum, letter| {
        sum.saturating_mul(26)
            .saturating_add(u64::from(letter - b'A') + 1)
    });
    Some(number - 1)
}

fn populated(sheet: &Tree, cell: Id, shared: Option<&Shared>) -> Flow<bool> {
    let value = sheet.all(cell, &["v"], &[])?.first().copied();
    match sheet.attr(cell, "t") {
        Some("s") => {
            let raw = js::trim(first_text(sheet, value));
            if raw.is_empty() {
                return Ok(false);
            }
            let Some(shared) = shared else {
                return Ok(false);
            };
            // A string past the node limit of the string table was never read.
            if shared.tree.node(ROOT).truncated && js::number(raw) >= shared.strings.len() as f64 {
                return Err(Stop::Truncated);
            }
            Ok(js::index(raw).and_then(|at| shared.populated.get(at)) == Some(&true))
        }
        Some("inlineStr") => has_xstring_text(sheet, cell),
        _ => {
            if let Some(value) = value
                && has_xstring_text(sheet, value)?
            {
                return Ok(true);
            }
            for formula in sheet.all(cell, &["f"], &[])? {
                if walk::has_cell_text(sheet, formula)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

struct Book {
    styles: Option<Styles>,
    shared: Option<Shared>,
    date_system: &'static str,
}

fn write_sheet(sheet: &Tree, book: &Book, out: &mut Writer) -> Flow {
    let columns = column_styles(sheet)?;
    let mut row_count = 0;
    for row in sheet.all(ROOT, &["row"], &[])? {
        let row_style =
            is_true(sheet.attr(row, "customFormat")).then(|| sheet.attr(row, "s").unwrap_or("0"));
        let mut cells: Vec<Option<Id>> = Vec::new();
        let mut next_column = 0_u64;
        let mut columns_cut = false;
        for cell in sheet.elements(row).filter(|&it| sheet.name(it) == "c") {
            let column = column_of(sheet.attr(cell, "r")).unwrap_or(next_column);
            next_column = column.saturating_add(1);
            if !populated(sheet, cell, book.shared.as_ref())? {
                continue;
            }
            if column >= MAX_COLUMNS as u64 {
                columns_cut = true;
                continue;
            }
            // Below 512.
            let column = column as usize;
            if cells.len() <= column {
                cells.resize(column + 1, None);
            }
            cells[column] = Some(cell);
        }
        if cells.is_empty() && !columns_cut {
            continue;
        }
        row_count += 1;
        if row_count > MAX_ROWS {
            return Err(Stop::Truncated);
        }
        for (column, cell) in cells.iter().enumerate() {
            sheet.cancel.check()?;
            if column > 0 {
                out.push(Part::text("\t"))?;
            }
            let Some(cell) = *cell else {
                continue;
            };
            let value = sheet.all(cell, &["v"], &[])?.first().copied();
            let raw = first_text(sheet, value);
            let kind = sheet.attr(cell, "t");
            match kind {
                Some("s") => {
                    if let Some(shared) = &book.shared
                        && let Some(&item) = js::index(raw).and_then(|at| shared.strings.get(at))
                    {
                        cell_string(&shared.tree, item, out)?;
                    }
                }
                Some("inlineStr") => cell_string(sheet, cell, out)?,
                Some("b") if matches!(js::trim(raw), "0" | "1") => {
                    out.push(Part::CellStart)?;
                    out.push(Part::text(if js::trim(raw) == "1" {
                        "true"
                    } else {
                        "false"
                    }))?;
                    out.push(Part::CellEnd)?;
                }
                _ => {
                    match value {
                        Some(value) if has_xstring_text(sheet, value)? => {
                            cell_string(sheet, value, out)?;
                        }
                        _ => {
                            for formula in sheet.all(cell, &["f"], &[])? {
                                out.push(Part::CellStart)?;
                                walk::text(sheet, formula, &mut |part| out.push(part))?;
                                out.push(Part::CellEnd)?;
                            }
                        }
                    }
                    let style = sheet
                        .attr(cell, "s")
                        .or(row_style)
                        .or(columns[column].as_deref())
                        .unwrap_or("0");
                    if matches!(kind, None | Some("n"))
                        && !js::blank(raw)
                        && let Some(note) = book
                            .styles
                            .as_ref()
                            .and_then(|styles| styles.note(style, book.date_system))
                    {
                        out.push(Part::Text(note.into()))?;
                    }
                }
            }
        }
        out.push(Part::text("\n"))?;
        if columns_cut {
            return Err(Stop::Truncated);
        }
    }
    Ok(())
}

pub(crate) fn read(package: &mut Package<'_>, out: &mut Writer) -> Flow {
    let workbook_path = package.main_part("xl/workbook.xml")?;
    let directory = format!("/{}", posix::dirname(&workbook_path));
    let workbook = package.read(&workbook_path)?;
    let relations = package.relations(&Package::relationships_of(&workbook_path))?;
    let part_of = |part: &str| {
        let suffix = format!("/{part}");
        let target = relations
            .iter()
            .find(|rel| rel.kind.as_deref().is_some_and(|it| it.ends_with(&suffix)))
            .and_then(|rel| rel.target.as_deref())
            .filter(|target| !target.is_empty());
        match target {
            Some(target) => posix::resolve(&directory, target),
            None => posix::resolve(&directory, &format!("{part}.xml")),
        }
    };
    let date1904 = workbook
        .all(ROOT, &["workbookPr"], &[])?
        .first()
        .and_then(|&it| workbook.attr(it, "date1904"))
        .map(str::to_owned);
    let styles_path = part_of("styles");
    let styles = if package.has(&styles_path) {
        Some(Styles::read(&package.read(&styles_path)?)?)
    } else {
        None
    };
    let shared_path = part_of("sharedStrings");
    let shared = if package.has(&shared_path) {
        Some(Shared::read(package.read_text(&shared_path, None)?)?)
    } else {
        None
    };
    let book = Book {
        styles,
        shared,
        date_system: if is_true(date1904.as_deref()) {
            "1904"
        } else {
            "1900"
        },
    };
    let sheets: Vec<(String, Option<String>)> = workbook
        .all(ROOT, &["sheet"], &[])?
        .into_iter()
        .map(|sheet| {
            let name = match workbook.attr(sheet, "name") {
                None => "undefined".to_owned(),
                Some(name) => single_line(&decode_xstring(name)),
            };
            let id = workbook
                .attr(sheet, "r:id")
                .or_else(|| workbook.attr(sheet, "id"));
            (name, id.map(str::to_owned))
        })
        .collect();
    // Not kept beside the tree of each sheet.
    drop(workbook);
    for (name, id) in sheets {
        // A sheet whose part is missing costs no output and reads nothing.
        package.cancel.check()?;
        out.push(Part::Text(format!("\n## Sheet: {name}\n").into()))?;
        let id = id.as_deref();
        let Some(target) = Relationship::target_of(&relations, id) else {
            package.skip(&format!("sheet relationship {name}"));
            continue;
        };
        let tree = package.read_text(&posix::resolve(&directory, target), None)?;
        write_sheet(&tree, &book, out)?;
        if tree.node(ROOT).truncated {
            return Err(Stop::Truncated);
        }
    }
    Ok(())
}
