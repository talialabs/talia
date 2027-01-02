//! What a command or a tool printed. The server leaves it out of a thread; a row asks for it when it
//! is opened (upstream's `useTurnItemDetail` and `CommandOutputPanel`).

use std::ops::Range;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use crate::file_read::{self, Excerpt};
use crate::other_tools;
use crate::pictures;
use crate::rpc::Refusal;
use crate::term::{Screen, normalize};
use crate::unloaded::Unloaded;
use crate::wire::TurnItem;

/// The most pieces of one style; what comes after them is plain (upstream's `maxSpans`).
const MOST_RUNS: usize = 2_000;
/// A row shows this much of a text that is not a command's output, which has a limit of its own.
const LONGEST_TEXT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// One of the sixteen of the terminal's palette.
    Palette(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub color: Option<Color>,
    pub background: Option<Color>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

/// Text without escape sequences, and where it is styled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Styled {
    pub text: String,
    /// Byte ranges of `text`, in order; only those that are not plain.
    pub runs: Vec<(Range<usize>, Style)>,
}

impl Styled {
    /// Without escapes of its own, such as a diff.
    fn plain(mut text: String) -> Self {
        if text.len() > LONGEST_TEXT {
            text.truncate(text.floor_char_boundary(LONGEST_TEXT));
            text.push_str("\n…");
        }
        Self {
            text,
            runs: Vec::new(),
        }
    }

    /// Reads what [`Screen::format`] writes: text with `ESC [ … m` in it.
    fn read(normalized: &str) -> Self {
        let mut styled = Self::default();
        let mut style = Style::default();
        let mut rest = normalized;
        loop {
            let escape = rest.find("\x1b[");
            let (text, after) = rest.split_at(escape.unwrap_or(rest.len()));
            styled.push(text, style);
            let Some((params, after)) = after.get(2..).and_then(|after| after.split_once('m'))
            else {
                return styled;
            };
            style = Style::read(params);
            rest = after;
        }
    }

    fn push(&mut self, text: &str, style: Style) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        if style != Style::default() && self.runs.len() < MOST_RUNS {
            self.runs.push((start..self.text.len(), style));
        }
    }
}

impl Style {
    /// The parameters of one `SGR`, which always starts from nothing.
    fn read(params: &str) -> Self {
        let codes: Vec<u16> = params
            .split(';')
            .map(|code| code.parse().unwrap_or(0))
            .collect();
        let mut style = Self::default();
        let mut index = 0;
        while let Some(&code) = codes.get(index) {
            index += 1;
            match code {
                0 => style = Self::default(),
                1 => style.bold = true,
                2 => style.dim = true,
                3 => style.italic = true,
                4 => style.underline = true,
                7 => style.inverse = true,
                30..=37 => style.color = Some(Color::Palette(code as u8 - 30)),
                90..=97 => style.color = Some(Color::Palette(code as u8 - 82)),
                40..=47 => style.background = Some(Color::Palette(code as u8 - 40)),
                100..=107 => style.background = Some(Color::Palette(code as u8 - 92)),
                38 | 48 => {
                    let (color, used) = extended(&codes[index..]);
                    index += used;
                    if code == 38 {
                        style.color = color;
                    } else {
                        style.background = color;
                    }
                }
                _ => {}
            }
        }
        style
    }
}

/// `5;n` or `2;r;g;b`: the colour and how many codes it took.
fn extended(codes: &[u16]) -> (Option<Color>, usize) {
    let byte = |index: usize| codes.get(index).map(|code| (code & 255) as u8);
    match codes.first() {
        Some(5) => (byte(1).map(xterm), 2),
        Some(2) => {
            let rgb = (|| Some(Color::Rgb(byte(1)?, byte(2)?, byte(3)?)))();
            (rgb, 4)
        }
        _ => (None, 1),
    }
}

/// One of the 256 colours.
fn xterm(index: u8) -> Color {
    match index {
        0..=15 => Color::Palette(index),
        232.. => {
            let level = 8 + (index - 232) * 10;
            Color::Rgb(level, level, level)
        }
        _ => {
            let cube = index - 16;
            let channel = |value: u8| if value == 0 { 0 } else { 55 + value * 40 };
            Color::Rgb(channel(cube / 36), channel(cube / 6 % 6), channel(cube % 6))
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Fetch {
    #[default]
    Loading,
    Ready,
    /// The server has it no more.
    Gone,
    Failed(Unloaded),
}

/// What an open row has of its item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    pub fetch: Fetch,
    /// It failed and is asked for once more: what is said of the failure stays until the answer.
    pub again: bool,
    /// A command that still prints.
    pub running: bool,
    /// The start of the output is not there.
    pub truncated: bool,
    pub output: Styled,
    /// All of a diff of which `output` holds only the beginning; empty where it holds all.
    pub whole: String,
    /// What a tool was called with, as `name value` lines.
    pub args: Vec<(String, String)>,
    /// How many pictures a tool's answer holds.
    pub pictures: usize,
    /// The lines of a file that a tool read, where its answer is that.
    pub read: Option<Excerpt>,
}

impl Detail {
    #[must_use]
    pub fn loading() -> Self {
        Self {
            running: true,
            ..Self::default()
        }
    }

    /// Of an answer of `orchestration.getTurnItem`, for a thread that is not the open one.
    #[must_use]
    pub fn answered(answer: serde_json::Value) -> Self {
        #[derive(serde::Deserialize)]
        struct Answered {
            item: Option<TurnItem>,
        }
        match serde_json::from_value::<Answered>(answer) {
            Ok(answered) => Self::of(answered.item),
            Err(error) => Self::failed(error.to_string()),
        }
    }

    /// A change's diff to its last line, for who is asked to approve it.
    #[must_use]
    pub fn diff(&self) -> &str {
        if self.whole.is_empty() {
            &self.output.text
        } else {
            &self.whole
        }
    }

    #[must_use]
    pub fn failed(reason: String) -> Self {
        Self::unloaded(Unloaded {
            why: reason,
            again: true,
        })
    }

    /// The same, where it is known whether a second try can help.
    #[must_use]
    pub fn unloaded(why: Unloaded) -> Self {
        Self {
            fetch: Fetch::Failed(why),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn refused(refusal: &Refusal) -> Self {
        Self::unloaded(Unloaded::of(refusal))
    }

    #[must_use]
    pub fn has_failed(&self) -> bool {
        matches!(self.fetch, Fetch::Failed(_))
    }

    /// It failed, and a second try can have another answer: "Retry" is offered, and the next
    /// connection asks by itself.
    #[must_use]
    pub fn may_come(&self) -> bool {
        matches!(&self.fetch, Fetch::Failed(why) if why.again)
    }

    /// Of a command whose output came to its end: what was printed, if anything was.
    #[must_use]
    pub fn ended(&self) -> Self {
        Self {
            fetch: match self.has_failed() {
                true => Fetch::Ready,
                false => self.fetch.clone(),
            },
            again: false,
            running: false,
            ..self.clone()
        }
    }

    /// While it is asked for, after `before`: what was there stays, also why it failed.
    #[must_use]
    pub fn asking(before: Option<&Arc<Self>>) -> Arc<Self> {
        match before {
            Some(before) if before.has_failed() => Arc::new(Self {
                again: true,
                ..(**before).clone()
            }),
            Some(before) => Arc::clone(before),
            None => Arc::new(Self::loading()),
        }
    }

    /// A whole item, as `orchestration.getTurnItem` answers it.
    pub(crate) fn of(item: Option<TurnItem>) -> Self {
        let Some(mut item) = item else {
            return Self {
                fetch: Fetch::Gone,
                ..Self::default()
            };
        };
        let mut detail = Self {
            fetch: Fetch::Ready,
            ..Self::default()
        };
        match item.kind.as_str() {
            "command_execution" => {
                let printed = item.output.as_str().unwrap_or_default();
                let (text, truncated) = normalize(printed);
                detail.output = Styled::read(&text);
                detail.truncated = truncated;
            }
            "file_change" => {
                let diff = item.diff_str.take().unwrap_or_default();
                if diff.len() > LONGEST_TEXT {
                    detail.whole.clone_from(&diff);
                }
                detail.output = Styled::plain(diff);
            }
            "subagent" => {
                detail.output = Styled::plain(item.result.take().unwrap_or_default());
            }
            "reasoning" => detail.output = Styled::plain(item.text.take().unwrap_or_default()),
            _ => {
                detail.read = file_read::excerpt(&item);
                detail.args = called_with(item.tool_name.as_deref(), &item.input);
                // A file that was looked at is shown itself.
                if item
                    .viewed_image_path
                    .as_deref()
                    .and_then(pictures::viewed_path)
                    .is_none()
                {
                    detail.pictures = pictures::output_images(&item.output);
                }
                let rest = pictures::without_images(&item.output);
                detail.output = Styled::plain(readable(if detail.pictures > 0 {
                    &rest
                } else {
                    &item.output
                }));
            }
        }
        detail
    }
}

/// [`arguments`], or for a skill only the words it was given, which have no name.
#[must_use]
pub(crate) fn called_with(tool: Option<&str>, input: &Value) -> Vec<(String, String)> {
    match other_tools::skill(tool.unwrap_or_default(), input) {
        Some((_, given)) => given
            .map(|given| (String::new(), given))
            .into_iter()
            .collect(),
        None => arguments(input),
    }
}

/// The names and values a tool was called with (upstream's `toolCallLines`).
#[must_use]
pub(crate) fn arguments(input: &Value) -> Vec<(String, String)> {
    let Some(fields) = input.as_object() else {
        return Vec::new();
    };
    // A summary of an input that was too long to send.
    if fields.contains_key("truncated") && fields.contains_key("summary") {
        return Vec::new();
    }
    let value = |value: &Value| match value.as_str() {
        Some(text) if !text.is_empty() => text.to_owned(),
        _ => talia_json::stringify(value),
    };
    fields
        .iter()
        .map(|(name, it)| (name.clone(), Styled::plain(value(it)).text))
        .collect()
}

/// An answer of a tool as one reads it: its text blocks, or the value laid out.
#[must_use]
pub(crate) fn readable(value: &Value) -> String {
    let laid_out = |value: &Value| {
        let empty = value.as_object().is_some_and(serde_json::Map::is_empty)
            || value.as_array().is_some_and(Vec::is_empty);
        match value {
            Value::Null => String::new(),
            _ if empty => String::new(),
            value => serde_json::to_string_pretty(value).unwrap_or_default(),
        }
    };
    let text = |text: &str| {
        let trimmed = text.trim_start();
        let parsed = (trimmed.starts_with('{') || trimmed.starts_with('['))
            .then(|| serde_json::from_str::<Value>(text).ok())
            .flatten();
        parsed.map_or_else(|| text.to_owned(), |parsed| laid_out(&parsed))
    };
    if let Some(plain) = value.as_str() {
        return text(plain);
    }
    // Content blocks of an MCP tool, as the providers write them.
    let blocks = value.as_array().or_else(|| value["content"].as_array());
    let texts: Vec<&str> = blocks
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
        .collect();
    if texts.is_empty() {
        laid_out(value)
    } else {
        text(&texts.join("\n"))
    }
}

/// One frame of `orchestration.subscribeCommandOutput`.
#[derive(Deserialize)]
pub(crate) struct Frame {
    pub(crate) kind: String,
    pub(crate) text: String,
    pub(crate) truncated: bool,
    pub(crate) running: bool,
}

/// The output of one command as its frames build it.
#[derive(Default)]
pub(crate) struct Tail {
    screen: Screen,
    truncated: bool,
}

impl Tail {
    pub(crate) fn apply(&mut self, frame: &Frame) -> Detail {
        if frame.kind == "replace" {
            *self = Self::default();
        }
        self.truncated |= frame.truncated;
        self.screen.append(&frame.text);
        let (text, cut) = self.screen.format();
        Detail {
            fetch: Fetch::Ready,
            again: false,
            running: frame.running,
            truncated: self.truncated || cut,
            output: Styled::read(&text),
            whole: String::new(),
            args: Vec::new(),
            pictures: 0,
            read: None,
        }
    }
}

/// The output of a command of a thread that the client does not follow itself, as a side chat's.
#[derive(Default)]
pub struct Printing(Tail);

impl Printing {
    /// What the values of `orchestration.subscribeCommandOutput` make of it, if any is a frame.
    pub fn add(&mut self, values: &[Value]) -> Option<Detail> {
        let frames = values
            .iter()
            .filter_map(|value| Frame::deserialize(value).ok());
        frames.map(|frame| self.0.apply(&frame)).last()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn frame(kind: &str, text: &str, running: bool) -> Frame {
        Frame {
            kind: kind.to_owned(),
            text: text.to_owned(),
            truncated: false,
            running,
        }
    }

    #[test]
    fn frames_build_what_a_terminal_would_show() {
        let mut tail = Tail::default();
        tail.apply(&frame("replace", "one\ntwo 10%", true));
        // A carriage return draws the line again; an append goes on where the last one ended.
        let detail = tail.apply(&frame("append", "\rtwo 100%\n\x1b[31mred", true));
        assert_eq!(detail.output.text, "one\ntwo 100%\nred");
        let red = Style {
            color: Some(Color::Palette(1)),
            ..Style::default()
        };
        assert_eq!(detail.output.runs, [(13..16, red)]);
        assert!(detail.running && !detail.truncated);

        let detail = tail.apply(&frame("replace", "all of it", false));
        assert_eq!(detail.output.text, "all of it");
        assert!(!detail.running);
    }

    #[test]
    fn the_colours_of_an_sgr_are_read() {
        let style = Style::read("1;4;38;5;196;48;2;1;2;3");
        assert_eq!(style.color, Some(Color::Rgb(255, 0, 0)));
        assert_eq!(style.background, Some(Color::Rgb(1, 2, 3)));
        assert!(style.bold && style.underline && !style.dim);
        assert_eq!(Style::read("97").color, Some(Color::Palette(15)));
        assert_eq!(Style::read("0"), Style::default());
    }

    #[test]
    fn a_long_output_loses_its_start() {
        let mut tail = Tail::default();
        let long = "a line of output\n".repeat(8_000);
        let detail = tail.apply(&frame("replace", &long, false));
        assert!(detail.truncated);
        assert!(detail.output.text.len() <= 64 * 1024);
        assert!(detail.output.text.ends_with("a line of output\n"));
    }

    #[test]
    fn a_tool_is_read_as_its_arguments_and_its_answer() {
        let item = json!({
            "id": "i", "type": "dynamic_tool",
            "input": {"query": "tides", "limit": 3, "note": ""},
            "output": [{"type": "text", "text": "{\"found\":1}"}],
        });
        let detail = Detail::of(serde_json::from_value(item).unwrap());
        assert_eq!(
            detail.args,
            [
                ("query".to_owned(), "tides".to_owned()),
                ("limit".to_owned(), "3".to_owned()),
                ("note".to_owned(), "\"\"".to_owned()),
            ]
        );
        assert_eq!(detail.output.text, "{\n  \"found\": 1\n}");
        assert_eq!(Detail::of(None).fetch, Fetch::Gone);
    }
}
