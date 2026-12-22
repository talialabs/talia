//! Notebooks (`notebook()` of the worker): each cell's source, and its outputs
//! as a reader of the notebook would see them.

use serde_json::Value;
use talia_json::utf16;

use crate::js;
use crate::output::Writer;
use crate::stop::{Cancel, Flow, Stop};

mod terminal;

const BAD: Stop = Stop::Invalid("Invalid notebook");
const MAX_CELLS: usize = 10_000;
/// Arrays, objects and their entries. Upstream's parser runs out of its heap
/// long before a document of this shape is done; ours holds each as a value.
const MAX_VALUES: usize = 1_000_000;

fn too_many_values(source: &str) -> bool {
    let (mut values, mut quoted, mut escaped) = (0, false, false);
    for byte in source.bytes() {
        if quoted {
            quoted = escaped || byte != b'"';
            escaped = !escaped && byte == b'\\';
        } else {
            match byte {
                b'"' => quoted = true,
                b'[' | b'{' | b',' => values += 1,
                _ => {}
            }
        }
    }
    values > MAX_VALUES
}

fn has_text(text: &str) -> bool {
    text.chars().any(|c| c != '\0' && !js::space(c))
}

/// A string, or the strings of an array, as one.
fn joined(value: Option<&Value>) -> String {
    let text = match value {
        Some(Value::String(line)) => line.clone(),
        Some(Value::Array(lines)) => lines.iter().filter_map(Value::as_str).collect(),
        _ => return String::new(),
    };
    // Fragments can split a surrogate pair.
    if text.chars().any(|c| utf16::lone_surrogate(c).is_some()) {
        let units: Vec<u16> = utf16::utf16_units(&text).collect();
        return utf16::string_from_utf16(&units);
    }
    text
}

fn output_text(value: Option<&Value>, stream: bool, cancel: &Cancel) -> Flow<String> {
    let text = joined(value);
    if stream {
        terminal::stream_text(&text, cancel)
    } else {
        Ok(terminal::strip_controls(&terminal::strip_esc_strings(
            &text, cancel,
        )?))
    }
}

/// The outputs of one cell as they are written, under a heading that only
/// readable output brings out.
struct Outputs<'w> {
    out: &'w mut Writer,
    heading: String,
    /// The white space before the first readable output.
    pending: Option<String>,
    needs_break: bool,
}

impl Outputs<'_> {
    fn emit(&mut self, output: &str) -> Flow {
        let remaining = self.out.remaining();
        if let Some(pending) = &self.pending
            && has_text(js::head(output, remaining))
        {
            let room = remaining.saturating_sub(js::len(&self.heading));
            if js::len(output) >= room && !has_text(js::head(output, room)) {
                return Err(Stop::Truncated);
            }
            let pending = pending.clone();
            self.out.notebook(&self.heading)?;
            self.out.notebook_append(&pending);
            self.pending = None;
        }
        let value = self.out.notebook_take(output);
        match &mut self.pending {
            Some(pending) => pending.push_str(&value),
            None => self.out.notebook_append(&value),
        }
        self.out.spent()
    }

    fn line(&mut self, text: &str, keep_empty: bool) -> Flow {
        if keep_empty || text.chars().any(|c| c != '\0') {
            if self.needs_break {
                self.emit("\n")?;
            }
            self.needs_break = !text.trim_end_matches('\0').ends_with('\n');
        }
        self.emit(text)
    }

    /// An output that is not one of a run of stream outputs.
    fn other(&mut self, output: &Value, cancel: &Cancel) -> Flow {
        let kind = output.get("output_type").and_then(Value::as_str);
        if let Some(text) = output.get("text") {
            let text = output_text(Some(text), kind == Some("stream"), cancel)?;
            return self.line(&text, false);
        }
        let shown = [
            "text/plain",
            "text/markdown",
            "text/latex",
            "application/json",
        ];
        if let Some(data) = output
            .get("data")
            .filter(|data| shown.iter().any(|kind| data.get(kind).is_some()))
        {
            let read = |key| data.get(key).map(|it| output_text(Some(it), false, cancel));
            let plain = read("text/plain").transpose()?.unwrap_or_default();
            let trimmed = js::trim(&plain);
            let mut text = plain.clone();
            let placeholder = trimmed == "<IPython.core.display.Markdown object>";
            if (placeholder || !has_text(&plain))
                && let Some(markdown) = read("text/markdown").transpose()?
                && (!placeholder || has_text(&markdown))
            {
                text = markdown;
            }
            if (!has_text(&text)
                || trimmed == "<IPython.core.display.Math object>"
                || trimmed == "<IPython.core.display.Latex object>")
                && let Some(latex) = read("text/latex").transpose()?
                && has_text(&latex)
            {
                text = latex;
            }
            if let Some(json) = data.get("application/json")
                && (!has_text(&text) || js::trim(&text) == "<IPython.core.display.JSON object>")
            {
                text = talia_json::stringify(json);
            }
            return self.line(&text, false);
        }
        if kind != Some("error") {
            return Ok(());
        }
        let name = output_text(output.get("ename"), false, cancel)?;
        let value = output_text(output.get("evalue"), false, cancel)?;
        let summary: Vec<&str> = [name.as_str(), value.as_str()]
            .into_iter()
            .filter(|part| has_text(part))
            .collect();
        if !summary.is_empty() {
            self.line(&summary.join(": "), false)?;
        }
        let frames: &[Value] = match output.get("traceback") {
            Some(Value::Array(frames)) => frames,
            Some(frame @ Value::String(_)) => std::slice::from_ref(frame),
            _ => &[],
        };
        for frame in frames.iter().filter_map(Value::as_str) {
            cancel.check()?;
            let frame = terminal::strip_esc_strings(frame, cancel)?;
            self.line(&terminal::strip_controls(&frame), true)?;
        }
        Ok(())
    }
}

/// The name and text of a plain `stdout` or `stderr` output.
fn stream_of(output: &Value) -> Option<(&str, &Value)> {
    if output.get("output_type")?.as_str()? != "stream" || output.get("data").is_some() {
        return None;
    }
    let name = output.get("name")?.as_str()?;
    let text = output.get("text")?;
    (matches!(name, "stdout" | "stderr") && (text.is_string() || text.is_array()))
        .then_some((name, text))
}

fn outputs(section: &mut Outputs<'_>, outputs: &[Value], cancel: &Cancel) -> Flow {
    // Stream outputs of one name that follow each other are one text.
    let mut run: Option<(&str, String)> = None;
    let flush = |section: &mut Outputs<'_>, run: Option<(&str, String)>| -> Flow {
        match run {
            Some((_, text)) => section.line(&terminal::stream_text(&text, cancel)?, false),
            None => Ok(()),
        }
    };
    for output in outputs {
        cancel.check()?;
        let stream = stream_of(output);
        if run.as_ref().map(|it| it.0) != stream.map(|it| it.0) {
            flush(section, run.take())?;
        }
        match stream {
            Some((name, text)) => run
                .get_or_insert_with(|| (name, String::new()))
                .1
                .push_str(&joined(Some(text))),
            None => section.other(output, cancel)?,
        }
    }
    flush(section, run)
}

pub(crate) fn read(data: &[u8], cancel: &Cancel, out: &mut Writer) -> Flow {
    let source = String::from_utf8_lossy(data);
    let source = source.strip_prefix('\u{feff}').unwrap_or(&source);
    if too_many_values(source) {
        return Err(Stop::Invalid("The notebook holds too many values"));
    }
    let book = talia_json::parse(source).map_err(|_| BAD)?;
    let cells = book.get("cells").and_then(Value::as_array).ok_or(BAD)?;
    for (index, cell) in cells.iter().enumerate() {
        cancel.check()?;
        if index >= MAX_CELLS {
            return Err(Stop::Truncated);
        }
        if !(cell.is_object() || cell.is_array()) {
            continue;
        }
        let kind = cell
            .get("cell_type")
            .and_then(Value::as_str)
            .filter(|kind| matches!(*kind, "code" | "markdown" | "raw"))
            .unwrap_or("markdown");
        let heading = format!("{}## Cell {} ({kind})", out.notebook_gap(2), index + 1);
        out.notebook(&heading)?;
        let lines: &[Value] = match cell.get("source") {
            Some(Value::Array(lines)) => lines,
            Some(line @ Value::String(_)) => std::slice::from_ref(line),
            _ => &[],
        };
        let mut first = true;
        for line in lines.iter().filter_map(Value::as_str) {
            if line.is_empty() {
                continue;
            }
            if first && line.chars().any(|c| c != '\0') {
                out.notebook("\n")?;
                first = false;
            }
            out.notebook(line)?;
        }
        let mut section = Outputs {
            heading: format!("{}Output:\n", out.notebook_gap(1)),
            out: &mut *out,
            pending: Some(String::new()),
            needs_break: false,
        };
        if let Some(list) = cell.get("outputs").and_then(Value::as_array) {
            outputs(&mut section, list, cancel)?;
        }
    }
    Ok(())
}
