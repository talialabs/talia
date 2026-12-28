//! A saved Jupyter notebook as cells and their saved outputs (`openNotebook`,
//! `packages/shared/src/notebookOutput.ts`). Nothing in it is run.
//!
//! Not as the web app: its HTML outputs are drawn in a frame, which the native app has not. Here
//! such an output is its plain text, or [`Output::Html`] where it has none. Of a terminal's
//! drawing only colours, `\r` and backspaces are followed.

use base64::Engine as _;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use serde_json::Value;

/// A larger notebook is not read (`officePreviewByteLimit`).
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
/// The cells shown at first, and added by each "Show more cells".
pub const STEP: usize = 20;
const MAX_CELLS: usize = 500;
const MAX_OUTPUTS: usize = 100;
/// Counted as JavaScript counts a string's length.
const MAX_TEXT: usize = 256_000;
const MAX_IMAGE_TEXT: usize = 4 * 1024 * 1024;
/// With or without its padding, as the web app takes it.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notebook {
    pub language: String,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Code,
    Markdown,
    Raw,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub kind: Kind,
    pub source: String,
    pub outputs: Vec<Output>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    Text(String),
    /// The bytes of a picture file.
    Image(Vec<u8>),
    /// Only an HTML form of it was saved.
    Html,
}

/// Why a notebook is not shown, in the web app's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Unsupported,
    TooLarge,
    TooManyOutputs,
}

impl Refused {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Unsupported => "Preview supports version 4 notebooks with up to 500 cells.",
            Self::TooLarge => "A notebook cell is too large to preview.",
            Self::TooManyOutputs => "A notebook cell has too many outputs to preview.",
        }
    }
}

#[must_use]
pub fn is_notebook(path: &str) -> bool {
    path.to_lowercase().ends_with(".ipynb")
}

/// Reads the text of a notebook file.
pub fn read(text: &str) -> Result<Notebook, Refused> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let file: Value = serde_json::from_str(text).map_err(|_| Refused::Unsupported)?;
    let cells = file["cells"].as_array().ok_or(Refused::Unsupported)?;
    if file["nbformat"].as_f64() != Some(4.0) || cells.len() > MAX_CELLS {
        return Err(Refused::Unsupported);
    }
    let cells = cells.iter().map(cell).collect::<Result<_, _>>()?;
    Ok(Notebook {
        language: language(&file["metadata"]),
        cells,
    })
}

fn language(metadata: &Value) -> String {
    let kernel = &metadata["kernelspec"];
    let written = [&metadata["language_info"]["name"], &kernel["language"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|name| !name.is_empty());
    let name = kernel["name"].as_str().unwrap_or("").to_lowercase();
    let found = written.unwrap_or(match name.as_str() {
        "python3" => "python",
        "julia" => "julia",
        other if other.starts_with("julia-") => "julia",
        _ => "",
    });
    let kept: String = found
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '#' | '-'))
        .take(40)
        .collect();
    if kept.is_empty() {
        "text".to_owned()
    } else {
        kept
    }
}

/// A string, or the strings of a list joined; nothing for anything else.
fn words(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

fn within(value: &Value, limit: usize) -> Result<String, Refused> {
    let text = words(value);
    if text.len() > limit && text.encode_utf16().count() > limit {
        return Err(Refused::TooLarge);
    }
    Ok(text)
}

fn cell(cell: &Value) -> Result<Cell, Refused> {
    let kind = match cell["cell_type"].as_str() {
        Some("markdown") => Kind::Markdown,
        Some("code") => Kind::Code,
        _ => Kind::Raw,
    };
    Ok(Cell {
        kind,
        source: within(&cell["source"], MAX_TEXT)?,
        outputs: outputs(cell["outputs"].as_array().map_or(&[][..], Vec::as_slice))?,
    })
}

/// The name of the stream a record is a plain part of.
fn stream_of(output: &Value) -> Option<&str> {
    let name = output["name"].as_str()?;
    let plain = output["output_type"] == "stream"
        && matches!(name, "stdout" | "stderr")
        && (output["text"].is_string() || output["text"].is_array())
        && output.get("data").is_none();
    plain.then_some(name)
}

/// Consecutive records of one stream are one block (`notebookOutputGroups`).
fn outputs(records: &[Value]) -> Result<Vec<Output>, Refused> {
    let mut groups: Vec<Result<(&str, String), &Value>> = Vec::new();
    for record in records {
        match (stream_of(record), groups.last_mut()) {
            (Some(name), Some(Ok((last, text)))) if *last == name => {
                text.push_str(&within(&record["text"], MAX_TEXT)?);
            }
            (Some(name), _) => groups.push(Ok((name, within(&record["text"], MAX_TEXT)?))),
            (None, _) => groups.push(Err(record)),
        }
    }
    if groups.len() > MAX_OUTPUTS {
        return Err(Refused::TooManyOutputs);
    }
    let mut shown = Vec::new();
    for group in groups {
        let output = match group {
            Ok((_, text)) => Output::Text(plain(&text)),
            Err(record) => output(record)?,
        };
        if !matches!(&output, Output::Text(text) if text.trim().is_empty()) {
            shown.push(output);
        }
    }
    Ok(shown)
}

fn output(record: &Value) -> Result<Output, Refused> {
    let data = &record["data"];
    for mime in ["image/png", "image/jpeg", "image/gif", "image/webp"] {
        if !data[mime].is_null() {
            let mut base64 = within(&data[mime], MAX_IMAGE_TEXT)?;
            base64.retain(|c| !c.is_whitespace());
            if let Ok(bytes) = BASE64.decode(&base64)
                && !bytes.is_empty()
            {
                return Ok(Output::Image(bytes));
            }
        }
    }
    let html = within(&data["text/html"], MAX_TEXT)?;
    let shown = plain(&within(&data["text/plain"], MAX_TEXT)?);
    let blank = shown.trim().is_empty();
    let stream = record["output_type"] == "stream";
    if !html.trim().is_empty() && blank {
        return Ok(Output::Html);
    }
    if !blank && record.get("text").is_none_or(Value::is_null) && !stream {
        if shown.trim() == "<IPython.core.display.Markdown object>" {
            // This Markdown is optional: too large, the label stays.
            let raw = words(&data["text/markdown"]);
            if raw.len() <= MAX_TEXT {
                let markdown = plain(&raw);
                if !markdown.trim().is_empty() {
                    return Ok(Output::Text(markdown));
                }
            }
        }
        return Ok(Output::Text(shown));
    }
    let traceback = traceback(&record["traceback"]);
    let raw = [
        &record["text"],
        if blank {
            &Value::Null
        } else {
            &data["text/plain"]
        },
        &data["text/markdown"],
        &traceback,
    ]
    .into_iter()
    .find(|value| !value.is_null())
    .map_or(Ok(String::new()), |value| within(value, MAX_TEXT))?;
    let text = plain(&raw);
    if !text.trim().is_empty() || record["output_type"] != "error" {
        return Ok(Output::Text(text));
    }
    let mut summary = Vec::new();
    for part in [&record["ename"], &record["evalue"]] {
        if part.is_string() {
            summary.push(plain(&within(part, MAX_TEXT)?));
        }
    }
    summary.retain(|part| !part.trim().is_empty());
    Ok(Output::Text(summary.join(": ")))
}

/// Frames of a traceback may miss their final newline (`tracebackLines`).
fn traceback(value: &Value) -> Value {
    let Value::Array(frames) = value else {
        return value.clone();
    };
    let mut lines: Vec<Value> = Vec::new();
    let mut open = false;
    for frame in frames.iter().filter_map(Value::as_str) {
        let frame = plain(frame);
        let next = if open {
            format!("\n{frame}")
        } else {
            frame.clone()
        };
        open = !frame.ends_with('\n');
        lines.push(Value::String(next));
    }
    Value::Array(lines)
}

/// What a terminal would leave to be read: without escape sequences, a line drawn again over
/// itself once.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut line: Vec<char> = Vec::new();
    let mut at = 0_usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // A control sequence ends with a letter or a sign from `@` to `~`.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // A string ends with BEL, or with ESC and a backslash.
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' {
                            chars.next_if_eq(&'\\');
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' => {
                out.extend(line.drain(..));
                out.push('\n');
                at = 0;
            }
            '\r' => at = 0,
            '\u{8}' => at = at.saturating_sub(1),
            '\t' => put(&mut line, &mut at, c),
            c if c.is_control() => {}
            c => put(&mut line, &mut at, c),
        }
    }
    out.extend(line);
    out
}

fn put(line: &mut Vec<char>, at: &mut usize, c: char) {
    match line.get_mut(*at) {
        Some(there) => *there = c,
        None => line.push(c),
    }
    *at += 1;
}
