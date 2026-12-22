//! The text as it is written: the budget, cells on one line, blank lines and
//! the space around picture descriptions (`extractDocumentText`).

use crate::js::{self, re};
use crate::stop::{Flow, Stop};
use crate::walk::Part;
use crate::{Error, Format, MAX_OUTPUT};

const TRUNCATED: &str = "\n\n[Extracted text truncated at document extraction limits.]";

/// The closing mark of an opening quote. Straight quotes and guillemets are
/// left out: depending on the language they also close.
fn closer(mark: char) -> Option<char> {
    match mark {
        '„' => Some('“'),
        '“' => Some('”'),
        '‚' => Some('‘'),
        '‘' => Some('’'),
        _ => None,
    }
}

/// `None` when the text holds only spaces and tabs.
fn ends_mid_line(text: &str) -> Option<bool> {
    text.trim_end_matches([' ', '\t'])
        .chars()
        .next_back()
        .map(|c| c != '\n')
}

pub(crate) struct Writer {
    format: Format,
    result: String,
    remaining: usize,
    cell_depth: u32,
    started: bool,
    space: bool,
    mid_line: bool,
    /// The byte ranges of an EPUB's code blocks.
    preformatted: Vec<(usize, usize)>,
    /// White space held back until a line's content arrives, with its length.
    pending_break: Option<(String, usize)>,
    rtf_note: Option<String>,
    ends_at_boundary: bool,
    quote_closers: Vec<char>,
    previous: Option<char>,
    after_description: bool,
}

impl Writer {
    pub fn new(format: Format) -> Self {
        Self {
            format,
            result: String::new(),
            remaining: MAX_OUTPUT,
            cell_depth: 0,
            started: false,
            space: false,
            mid_line: false,
            preformatted: Vec::new(),
            pending_break: None,
            rtf_note: None,
            ends_at_boundary: false,
            quote_closers: Vec::new(),
            previous: None,
            after_description: false,
        }
    }

    /// Takes from the budget, before spaces are normalized, so repeated
    /// white space also uses it up.
    fn take(&mut self, raw: &str) -> String {
        let head = js::head(raw, self.remaining);
        let used = if head.len() == raw.len() {
            js::len(raw)
        } else {
            self.remaining
        };
        let value = head.replace('\0', "");
        self.remaining -= used;
        value
    }

    /// A notebook's text is written as it stands, under the same budget.
    pub fn remaining(&self) -> usize {
        self.remaining
    }

    pub fn notebook_take(&mut self, raw: &str) -> String {
        self.take(&talia_json::utf16::to_well_formed(raw))
    }

    pub fn notebook_append(&mut self, value: &str) {
        self.result.push_str(value);
    }

    pub fn notebook(&mut self, raw: &str) -> Flow {
        let value = self.notebook_take(raw);
        self.notebook_append(&value);
        self.spent()
    }

    /// What is missing of `newlines` newlines at the end of the text.
    pub fn notebook_gap(&self, newlines: usize) -> &'static str {
        // Nothing written yet counts as a blank line.
        let start = self
            .result
            .char_indices()
            .rev()
            .nth(2)
            .map_or(0, |(at, _)| at);
        let tail = format!("\n\n{}", &self.result[start..]);
        let present = if tail.ends_with("\n\n") || tail.ends_with("\n\r\n") {
            2
        } else {
            usize::from(tail.ends_with('\n'))
        };
        &"\n\n"[..newlines.saturating_sub(present)]
    }

    pub fn spent(&self) -> Flow {
        if self.remaining == 0 {
            Err(Stop::Truncated)
        } else {
            Ok(())
        }
    }

    pub fn push(&mut self, part: Part<'_>) -> Flow {
        let mut is_image = false;
        let mut is_gap = false;
        let raw: std::borrow::Cow<'_, str> = match part {
            Part::MathBoundary | Part::MathmlSpace => return Ok(()),
            Part::RtfNoteStart => {
                self.rtf_note = Some(String::new());
                return Ok(());
            }
            Part::RtfNoteEnd => {
                let content = self.rtf_note.take().unwrap_or_default();
                let end = js::trim_end(&content).len().max(
                    content
                        .rfind('\u{feff}')
                        .map_or(0, |at| at + '\u{feff}'.len_utf8()),
                );
                if end == 0 {
                    return Ok(());
                }
                self.result.push_str(&content[..end]);
                "]".into()
            }
            Part::CellStart => {
                if self.cell_depth == 0 {
                    self.started = false;
                    self.space = false;
                    self.quote_closers.clear();
                    self.previous = None;
                } else if self.started {
                    self.space = true;
                }
                self.cell_depth += 1;
                return Ok(());
            }
            Part::CellEnd => {
                let pending = self.pending_break.take().map_or(0, |(_, len)| len);
                self.remaining = self.remaining.saturating_sub(pending);
                self.cell_depth = self.cell_depth.saturating_sub(1);
                if self.cell_depth > 0 && self.started {
                    self.space = true;
                }
                return Ok(());
            }
            Part::ThematicBreak => {
                if self.mid_line && self.pending_break.is_none() {
                    self.pending_break = Some((String::new(), 0));
                }
                return Ok(());
            }
            part @ (Part::LineStart | Part::PreStart | Part::PreEnd) => {
                if self.format == Format::Epub {
                    match part {
                        Part::PreStart => self.preformatted.push((self.result.len(), usize::MAX)),
                        Part::PreEnd => {
                            let end = self.result.len();
                            if let Some(range) = self.preformatted.last_mut() {
                                range.1 = end;
                            }
                        }
                        _ => {}
                    }
                }
                // A new line unless the text before already ended one.
                if !self.mid_line {
                    return Ok(());
                }
                "\n".into()
            }
            Part::Text(value) => value,
            Part::ColumnGap(gap) => {
                is_gap = true;
                "\t".repeat(gap).into()
            }
            Part::Image(description) => {
                is_image = true;
                std::borrow::Cow::Borrowed(&**description)
            }
            Part::Fallback(value) => {
                if self.started {
                    return Ok(());
                }
                value
            }
        };
        self.write(raw, is_image, is_gap)
    }

    fn write(&mut self, mut raw: std::borrow::Cow<'_, str>, is_image: bool, is_gap: bool) -> Flow {
        if let Some((mut pending, len)) = self.pending_break.take() {
            let has_content = raw.chars().any(|c| c != ' ' && c != '\t');
            // Markup can split significant indentation across chunks.
            if !has_content {
                let total = len + js::len(&raw);
                if total < self.remaining {
                    pending.push_str(&raw);
                    self.pending_break = Some((pending, total));
                    return Ok(());
                }
            }
            let own_line = !raw.trim_start_matches([' ', '\t']).starts_with('\n');
            if has_content && own_line {
                pending.insert(0, '\n');
            }
            pending.push_str(&raw);
            raw = pending.into();
        }
        // Image boundaries are settled here, with inline markup flattened.
        if (is_image || self.after_description)
            && self.ends_at_boundary
            && !(self.cell_depth > 0 && self.started && self.space)
        {
            let start = raw
                .trim_start_matches('\u{ad}')
                .chars()
                .next()
                .filter(|c| !js::space(*c));
            if let Some(start) = start
                && (is_image || Some(&start) != self.quote_closers.last())
                && (js::is(re!(r"[\p{L}\p{M}\p{N}_\p{Ps}]"), start) || closer(start).is_some())
            {
                raw = format!(" {raw}").into();
            }
        }
        if self.rtf_note.as_deref() == Some("")
            && raw
                .chars()
                .any(|c| c != '\0' && (!js::space(c) || c == '\u{feff}'))
        {
            let opening = self.take("[Note: ");
            self.result.push_str(&opening);
        }
        let mut value = self.take(&raw);
        if self.cell_depth > 0 {
            value = js::collapse(&value, " ");
            let trimmed = js::trim(&value);
            if trimmed.is_empty() {
                self.space = value.ends_with(' ') || (value.is_empty() && self.space);
                value.clear();
            } else {
                let separator = if self.started && (self.space || value.starts_with(' ')) {
                    " "
                } else {
                    ""
                };
                self.started = true;
                self.mid_line = true;
                self.space = value.ends_with(' ');
                value = format!("{separator}{trimmed}");
            }
        } else {
            // Leading space goes here, so leading column gaps survive.
            if self.result.is_empty() && !is_gap {
                value = js::trim_start(&value).to_owned();
            }
            self.mid_line = ends_mid_line(&value).unwrap_or(self.mid_line);
        }
        match &mut self.rtf_note {
            None => self.result.push_str(&value),
            Some(note) if note.is_empty() => {
                note.push_str(value.trim_start_matches(|c| js::space(c) && c != '\u{feff}'));
            }
            Some(note) => note.push_str(&value),
        }
        if matches!(
            self.format,
            Format::Epub | Format::Odt | Format::Ods | Format::Odp | Format::Docx
        ) {
            self.follow(&value, is_image);
        }
        self.spent()
    }

    /// Whether what was just written ends where a description may follow.
    fn follow(&mut self, value: &str, is_image: bool) {
        // Soft hyphens stay but do not decide where a visible word ends.
        let visible = value.trim_end_matches('\u{ad}');
        let Some(last) = visible.chars().next_back() else {
            return;
        };
        // Description quotes are independent of the surrounding prose.
        let mut own = Vec::new();
        let preceding = if is_image { None } else { self.previous };
        let closers = if is_image {
            &mut own
        } else {
            &mut self.quote_closers
        };
        let mut ends_with_opening = false;
        for (at, mark) in value.match_indices(['„', '“', '”', '‚', '‘', '’']) {
            let Some(mark_char) = mark.chars().next() else {
                continue;
            };
            if closers.last() == Some(&mark_char) {
                closers.pop();
            } else if let Some(closer) = closer(mark_char) {
                closers.push(closer);
                ends_with_opening = at + mark.len() == visible.len();
            }
        }
        let start = visible.char_indices().rev().nth(2).map_or(0, |(at, _)| at);
        let tail: String = preceding
            .into_iter()
            .chain(visible[start..].chars())
            .collect();
        let boundary = if self.format == Format::Epub {
            re!(r"[\p{L}\p{M}\p{N}_]$")
        } else {
            re!(r#"[\p{L}\p{M}\p{N}_\p{Sentence_Terminal}\p{Pe}\p{Pf},;:…]['"]?$"#)
        };
        self.ends_at_boundary = !ends_with_opening && boundary.is_match(&tail);
        self.after_description = is_image;
        // Half of a surrogate pair matches no class.
        self.previous = (last.len_utf16() == 1).then_some(last);
    }

    /// The text, with a notice when a limit stopped it.
    pub fn finish(mut self, truncated: bool) -> Result<String, Error> {
        if let Some(note) = self.rtf_note.take() {
            self.result.push_str(&note);
        }
        // Blank lines can be part of a notebook's string or a code block.
        let blank_lines = re!(r"\n(?:[ \t]*\n){2,}");
        let mut result = if !self.preformatted.is_empty() {
            let mut ranges = self.preformatted.iter();
            let mut range = ranges.next();
            let replaced = blank_lines.replace_all(&self.result, |found: &regex::Captures<'_>| {
                let (offset, end, lines) = found
                    .get(0)
                    .map_or((0, 0, ""), |it| (it.start(), it.end(), it.as_str()));
                while range.is_some_and(|range| range.1 <= offset) {
                    range = ranges.next();
                }
                // Only internal runs stay, not the gaps around a block.
                if range.is_some_and(|range| range.0 < offset && end < range.1) {
                    lines.to_owned()
                } else {
                    "\n\n".to_owned()
                }
            });
            js::trim_end(&replaced).to_owned()
        } else if self.format != Format::Ipynb {
            js::trim_end(&blank_lines.replace_all(&self.result, "\n\n")).to_owned()
        } else {
            std::mem::take(&mut self.result)
        };
        if result.is_empty() && !truncated {
            return Err(Error::NoText);
        }
        if truncated {
            if self.format != Format::Ipynb {
                result.truncate(js::trim_end(&result).len());
            }
            result.push_str(TRUNCATED);
        }
        Ok(result)
    }
}
