//! CSV and TSV as a table (`packages/shared/src/delimitedPreview.ts`, and what
//! `LargeTextViewer.tsx` makes of it): which files, how their text is split, what stands over the
//! columns and which of them hold numbers or dates.

/// The most columns shown (`LARGE_TEXT_MAX_COLUMNS`).
pub const MAX_COLUMNS: usize = 1024;
/// The rows the kinds of the columns are read from: a first page of the web app, without the
/// head.
const KINDS_FROM: usize = 31;

/// What stands between the cells of a file of this name, if it is a table.
#[must_use]
pub fn delimiter(path: &str) -> Option<char> {
    let ending = path.rsplit_once('.')?.1;
    if ending.eq_ignore_ascii_case("csv") {
        Some(',')
    } else if ending.eq_ignore_ascii_case("tsv") {
        Some('\t')
    } else {
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    pub rows: Vec<Vec<String>>,
    /// Columns were left out, or a quote is not closed.
    pub truncated: bool,
}

/// `parseDelimitedPreview`, without a limit of rows or of a cell's length. With `,`, a file that
/// is split by semicolons is found out. `complete` says that the text is the whole file.
#[must_use]
pub fn parse(text: &str, delimiter: char, max_columns: usize, complete: bool) -> Parsed {
    let delimiter = if delimiter == ',' {
        csv_delimiter(text, complete)
    } else {
        delimiter
    };
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut has_content = false;
    let mut quoted = false;
    let mut truncated = false;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // Blank lines before the first record are left out.
    let text = text.trim_start_matches(['\r', '\n']);
    // Something stands after the last line break.
    let mut open = false;
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        open = true;
        if letter == '"' {
            if quoted && letters.next_if_eq(&'"').is_some() {
                if row.len() < max_columns {
                    cell.push('"');
                }
                has_content = true;
                continue;
            }
            if quoted || !has_content {
                quoted = !quoted;
                continue;
            }
        }
        if !quoted && (letter == delimiter || letter == '\n' || letter == '\r') {
            end_cell(&mut row, &mut cell, max_columns, &mut truncated);
            has_content = false;
            if letter != delimiter {
                rows.push(std::mem::take(&mut row));
                if letter == '\r' {
                    letters.next_if_eq(&'\n');
                }
                open = false;
            }
            continue;
        }
        has_content = true;
        if row.len() < max_columns {
            cell.push(letter);
        }
    }
    if open {
        end_cell(&mut row, &mut cell, max_columns, &mut truncated);
        rows.push(row);
    }
    Parsed {
        rows,
        truncated: truncated || quoted,
    }
}

fn end_cell(row: &mut Vec<String>, cell: &mut String, max_columns: usize, truncated: &mut bool) {
    if row.len() < max_columns {
        row.push(std::mem::take(cell));
    } else {
        cell.clear();
        *truncated = true;
    }
}

/// `createCsvPreviewDetector`, given the whole sample at once: a comma or a semicolon.
#[must_use]
pub fn csv_delimiter(text: &str, complete: bool) -> char {
    let mut detector = Detector::default();
    if text.is_empty() {
        return detector.finish(complete);
    }
    match detector.push(text) {
        Some(found) => found,
        None => detector.finish(complete),
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Quote {
    #[default]
    Plain,
    Quoted,
    Closed,
}

#[derive(Default)]
struct Detector {
    header: (usize, usize),
    commas: usize,
    semicolons: usize,
    past_header: bool,
    data_records: usize,
    has_content: bool,
    quote: Quote,
    separator: Option<char>,
    quoted_delimiter: Option<char>,
    after_cr: bool,
}

impl Detector {
    fn end_record(&mut self) -> Option<char> {
        let content = std::mem::take(&mut self.has_content);
        let commas = std::mem::take(&mut self.commas);
        let semicolons = std::mem::take(&mut self.semicolons);
        if !content {
            return None;
        }
        if !self.past_header {
            self.past_header = true;
            self.header = (commas, semicolons);
            return (semicolons == 0).then_some(',');
        }
        self.data_records += 1;
        let (header_commas, header_semicolons) = self.header;
        if semicolons != header_semicolons {
            // Comma-free records that both hold semicolons are a ragged semicolon file.
            let ragged = header_commas == 0 && commas == 0 && semicolons > 0;
            return Some(if ragged { ';' } else { ',' });
        }
        (header_commas == 0 || commas != header_commas).then_some(';')
    }

    fn push(&mut self, text: &str) -> Option<char> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let text = text.trim_start_matches(['\r', '\n']);
        // Calc may quote the whole `sep=;` line.
        let named = ["sep=;", "\"sep=;\""].into_iter().any(|line| {
            let start = text.get(..line.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(line))
                && text[line.len()..].starts_with(['\r', '\n'])
        });
        if named {
            return Some(';');
        }
        for letter in text.chars() {
            if self.quote == Quote::Quoted {
                self.has_content = true;
                if letter == '"' {
                    self.quote = Quote::Closed;
                }
                continue;
            }
            if std::mem::take(&mut self.after_cr) && letter == '\n' {
                continue;
            }
            if self.quote == Quote::Closed {
                if letter == '"' {
                    self.quote = Quote::Quoted;
                    continue;
                }
                self.quote = Quote::Plain;
                let candidate = matches!(letter, ',' | ';');
                // A record's first field is quoted under either delimiter, so what follows its
                // close decides.
                if self.separator.is_none() && candidate {
                    return Some(letter);
                }
                if Some(letter) == self.separator || matches!(letter, '\r' | '\n') {
                    self.quoted_delimiter = self.quoted_delimiter.or(self.separator);
                }
            }
            if matches!(letter, '\n' | '\r') {
                if let Some(found) = self.end_record() {
                    return Some(found);
                }
                self.after_cr = letter == '\r';
                self.separator = None;
                continue;
            }
            let record_start = !std::mem::replace(&mut self.has_content, true);
            if letter == '"' && (record_start || self.separator.is_some()) {
                self.quote = Quote::Quoted;
                continue;
            }
            match letter {
                ',' => self.commas += 1,
                ';' => self.semicolons += 1,
                _ => {}
            }
            self.separator = matches!(letter, ',' | ';').then_some(letter);
        }
        None
    }

    fn finish(&mut self, complete: bool) -> char {
        if complete && (!self.past_header || self.has_content) && self.quote != Quote::Quoted {
            if self.quote == Quote::Closed {
                self.quoted_delimiter = self.quoted_delimiter.or(self.separator);
            }
            if let Some(found) = self.end_record() {
                return found;
            }
        }
        if let Some(found) = self.quoted_delimiter {
            return found;
        }
        if self.data_records > 0 || !self.past_header {
            return ',';
        }
        let (commas, semicolons) = self.header;
        let split = if complete {
            semicolons > commas
        } else {
            // A comma-free head is trusted unless the part of a record already rules it out.
            commas == 0 && self.semicolons <= semicolons
        };
        if split { ';' } else { ',' }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Number,
    Date,
    Text,
}

/// What the cells of each of `count` columns hold (`delimitedColumnKinds`).
#[must_use]
pub fn column_kinds(rows: &[Vec<String>], count: usize) -> Vec<Kind> {
    (0..count)
        .map(|column| {
            let mut kind = None;
            for row in rows {
                let cell = row.get(column).map_or("", |cell| cell.trim());
                if cell.is_empty() {
                    continue;
                }
                let found = cell_kind(cell);
                if found == Kind::Text || kind.is_some_and(|kind| kind != found) {
                    return Kind::Text;
                }
                kind = Some(found);
            }
            kind.unwrap_or(Kind::Text)
        })
        .collect()
}

fn cell_kind(cell: &str) -> Kind {
    if is_number(cell) {
        Kind::Number
    } else if is_date(cell) {
        Kind::Date
    } else {
        Kind::Text
    }
}

/// How many digits `text` starts with.
fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

/// `^[-+]?[$€£¥]?(?:\d{1,3}(?:,\d{3})+|\d+)?(?:\.\d+)?%?$`, with a digit somewhere.
fn is_number(cell: &str) -> bool {
    let mut rest = cell.strip_prefix(['-', '+']).unwrap_or(cell);
    rest = rest.strip_prefix(['$', '€', '£', '¥']).unwrap_or(rest);
    let whole = digits(rest);
    rest = &rest[whole..];
    if (1..=3).contains(&whole) {
        while let Some(group) = rest.strip_prefix(',').filter(|one| digits(one) == 3) {
            rest = &group[3..];
        }
    }
    if let Some(part) = rest.strip_prefix('.') {
        let after = digits(part);
        if after == 0 {
            return false;
        }
        rest = &part[after..];
    }
    matches!(rest, "" | "%") && cell.bytes().any(|byte| byte.is_ascii_digit())
}

/// `rest` without `count` digits and, if one is named, the sign after them.
fn number<'a>(rest: &'a str, count: usize, after: &str) -> Option<&'a str> {
    let head = rest.get(..count)?;
    (digits(head) == count).then_some(())?;
    rest[count..].strip_prefix(after)
}

/// `^\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?$`
fn is_date(cell: &str) -> bool {
    let day = number(cell, 4, "-")
        .and_then(|rest| number(rest, 2, "-"))
        .and_then(|rest| number(rest, 2, ""));
    let Some(rest) = day else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let time = rest
        .strip_prefix(['T', ' '])
        .and_then(|rest| number(rest, 2, ":"))
        .and_then(|rest| number(rest, 2, ""));
    let Some(mut rest) = time else {
        return false;
    };
    if let Some(seconds) = rest.strip_prefix(':').and_then(|rest| number(rest, 2, "")) {
        rest = seconds;
        if let Some(part) = rest.strip_prefix('.') {
            let after = digits(part);
            if after == 0 {
                return false;
            }
            rest = &part[after..];
        }
    }
    if rest.is_empty() || rest == "Z" {
        return true;
    }
    let zone = rest
        .strip_prefix(['+', '-'])
        .and_then(|rest| number(rest, 2, ""));
    zone.is_some_and(|rest| {
        let rest = rest.strip_prefix(':').unwrap_or(rest);
        number(rest, 2, "") == Some("")
    })
}

/// The letters over a column that has no name: A to Z, then AA.
#[must_use]
pub fn column_label(index: usize) -> String {
    let mut letters = Vec::new();
    let mut value = index + 1;
    while value > 0 {
        let digit = u8::try_from((value - 1) % 26).unwrap_or_default();
        letters.push(char::from(b'A' + digit));
        value = (value - 1) / 26;
    }
    letters.iter().rev().collect()
}

/// A file as the table shows it.
#[derive(Debug)]
pub struct Table {
    /// The first record.
    pub head: Vec<String>,
    /// Those after it.
    pub rows: Vec<Vec<String>>,
    /// As many as the widest record has.
    pub columns: usize,
    pub columns_left_out: bool,
    pub kinds: Vec<Kind>,
    /// What stands between its cells.
    pub delimiter: char,
}

impl Table {
    /// The table of a file of which `text` is all that was read, or only the start when not
    /// `complete`. None when it holds no record.
    #[must_use]
    pub fn read(path: &str, text: &str, complete: bool) -> Option<Self> {
        let delimiter = delimiter(path)?;
        if text.contains('\0') {
            return None;
        }
        let delimiter = if delimiter == ',' {
            csv_delimiter(text, complete)
        } else {
            delimiter
        };
        // One column more than is shown, to say when some are left out.
        let mut rows = parse(text, delimiter, MAX_COLUMNS + 1, complete).rows;
        // A file that was cut off can end inside a record.
        if !complete {
            rows.pop();
        }
        if rows.is_empty() {
            return None;
        }
        let widest = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let columns = widest.min(MAX_COLUMNS);
        let head = rows.remove(0);
        let sample = &rows[..rows.len().min(KINDS_FROM)];
        Some(Self {
            kinds: column_kinds(sample, columns),
            head,
            rows,
            columns,
            columns_left_out: widest > MAX_COLUMNS,
            delimiter,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn upstream() -> Value {
        let text = include_str!("../../tests/upstream/expected/file_tables.json");
        serde_json::from_str(text).expect("recorded answers")
    }

    fn of(value: &Value) -> impl Iterator<Item = &Value> {
        value.as_array().expect("a list").iter()
    }

    fn string(value: &Value) -> &str {
        value.as_str().expect("a string")
    }

    fn letter(value: &Value) -> char {
        string(value).chars().next().expect("a letter")
    }

    #[test]
    fn tables_are_split_as_upstream_does() {
        for one in of(&upstream()["parsed"]) {
            let columns = usize::try_from(one["maxColumns"].as_u64().expect("columns")).unwrap();
            let got = parse(
                string(&one["text"]),
                letter(&one["delimiter"]),
                columns,
                one["inputComplete"] == true,
            );
            let rows = serde_json::to_value(&got.rows).expect("rows");
            assert_eq!(rows, one["rows"], "{one}");
            assert_eq!(got.truncated, one["truncated"] == true, "{one}");
        }
    }

    #[test]
    fn files_and_columns_are_named_as_upstream_does() {
        let answers = upstream();
        for one in of(&answers["names"]) {
            let theirs = one["delimiter"].as_str().and_then(|one| one.chars().next());
            assert_eq!(delimiter(string(&one["name"])), theirs, "{one}");
        }
        for one in of(&answers["kinds"]) {
            let rows: Vec<Vec<String>> = of(&one["cells"])
                .map(|cell| vec![string(cell).to_owned()])
                .collect();
            let kind = match string(&one["kind"]) {
                "number" => Kind::Number,
                "date" => Kind::Date,
                _ => Kind::Text,
            };
            assert_eq!(column_kinds(&rows, 1), [kind], "{one}");
        }
        for one in of(&answers["labels"]) {
            let index = usize::try_from(one["index"].as_u64().expect("an index")).unwrap();
            assert_eq!(column_label(index), string(&one["label"]));
        }
    }

    #[test]
    fn a_table_has_a_head_and_the_widest_record_counts() {
        let table = Table::read("a.csv", "n,when\n1,2024-01-02,extra\n2,\n", true).unwrap();
        assert_eq!(table.head, ["n", "when"]);
        assert_eq!((table.rows.len(), table.columns), (2, 3));
        assert_eq!(table.kinds, [Kind::Number, Kind::Date, Kind::Text]);
        assert!(Table::read("a.csv", "", true).is_none());
        // Of a file that was cut off, the last record is left out.
        let cut = Table::read("a.csv", "a,b\n1,2\n3,", false).unwrap();
        assert_eq!(cut.rows.len(), 1);
    }
}
