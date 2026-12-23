//! What of a terminal's output its history keeps: queries a replay would answer
//! again are left out, and a sequence cut by a read waits for its end.
//! A port of `sanitizeTerminalHistoryChunk` in upstream's `Manager.ts`.
//!
//! Limits count UTF-16 units, as upstream's strings do.

use talia_prims::js::utf16_len;

use crate::sequence::{self, GROUND, top_shift};

const ESC: u8 = 0x1b;
/// Clients keep this much output and drop a sequence their trim cuts through,
/// so none could replay a longer string or CSI whole.
const MAX_HELD_SEQUENCE: usize = 512 * 1024;
/// ESC and four intermediates: a terminal ignores every one past the fourth.
const MAX_HELD_ESCAPE: usize = 5;
/// Leads the held text of a sequence that outgrew its limit and stays out of
/// history: only its introducer and a possible start of its end are held.
const OVERSIZED: char = '\u{18}';
/// Stands in for the ESC of an oversized sequence, which ended any string the
/// history left open.
const STRING_TERMINATOR: &str = "\u{1b}\\";
/// An unfinished sequence in a snapshot may not push history out of a client's
/// budget.
const MAX_SNAPSHOT_SEQUENCE: usize = 4096;

/// The sequence the output is inside of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pending {
    text: String,
    units: usize,
}

impl Pending {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn clear(&mut self) {
        self.set(String::new());
    }

    pub fn set(&mut self, text: String) {
        self.units = utf16_len(&text);
        self.text = text;
    }
}

/// Holds `data` when an unfinished OSC, DCS, PM or APC string goes on past it,
/// without reading the held text again.
fn append_to_string(pending: &mut Pending, data: &str) -> bool {
    let held = pending.text.as_bytes();
    let string =
        held.first() == Some(&ESC) && matches!(held.get(1), Some(b']' | b'P' | b'^' | b'_'));
    let units = utf16_len(data);
    if !string || pending.units + units > MAX_HELD_SEQUENCE {
        return false;
    }
    // Only a final ESC of the held text can begin an end.
    let is_osc = held.get(1) == Some(&b']');
    let ends = if held.ends_with(&[ESC]) {
        find_string_end(&format!("\u{1b}{data}"), 0, is_osc).is_some()
    } else {
        find_string_end(data, 0, is_osc).is_some()
    };
    if ends {
        return false;
    }
    pending.text.push_str(data);
    pending.units += units;
    true
}

/// Whether every sequence of a chunk is a whole CSI that history keeps, as is
/// true of most output.
fn passes_whole(data: &str) -> bool {
    let bytes = data.as_bytes();
    bytes.iter().enumerate().all(|(at, byte)| {
        if *byte != ESC {
            return true;
        }
        if bytes.get(at + 1) != Some(&b'[') {
            return false;
        }
        let rest = &bytes[at + 2..];
        let end = rest.iter().find(|b| !(0x20..=0x3f).contains(*b));
        end.is_some_and(|b| (0x40..=0x7e).contains(b) && !b"nRcpyqu".contains(b))
    })
}

struct C1Effect {
    /// The ESC form of the sequence the character starts, or "" when it
    /// returns to ground.
    next: String,
    /// Its 0x9A byte ran DECID, which replies with device attributes.
    query: bool,
    /// What replays its visible effect from ground.
    safe: String,
}

/// Outside ground and OSC the parser reads a character's UTF-8 bytes one at a
/// time: 0x80-0x9F act as C1 controls, the rest are dropped.
fn c1_effect(c: char) -> Option<C1Effect> {
    let code = u32::from(c);
    let mut next: Option<String> = None;
    let mut query = false;
    let mut safe = String::new();
    let mut shift = top_shift(code);
    loop {
        // Six bits and the high bit fit a byte.
        let byte = 0x80 | ((code >> shift) & 0x3f) as u8;
        match &mut next {
            // Bytes left over after a return to ground print U+FFFD.
            Some(next) if next.is_empty() => safe.push('\u{fffd}'),
            Some(next) if next.starts_with("\u{1b}]") => next.push('\u{fffd}'),
            _ => match byte {
                0x9b => next = Some("\u{1b}[".into()),
                0x9d => next = Some("\u{1b}]".into()),
                0x90 => next = Some("\u{1b}P".into()),
                0x98 | 0x9e | 0x9f => next = Some("\u{1b}_".into()),
                0xa0.. => {}
                _ => {
                    next = Some(String::new());
                    query = byte == 0x9a;
                    // Any other C1 control but ST runs as ESC and the byte less 0x40.
                    safe = if query || byte == 0x9c {
                        String::new()
                    } else {
                        format!("\u{1b}{}", char::from(byte - 0x40))
                    };
                }
            },
        }
        if shift == 0 {
            break;
        }
        shift -= 6;
    }
    next.map(|next| C1Effect { next, query, safe })
}

struct StringEnd {
    end: usize,
    /// A character whose bytes ended the string, and where it starts.
    c1: Option<(C1Effect, usize)>,
}

fn char_at(input: &str, at: usize) -> char {
    input[at..].chars().next().unwrap_or('\0')
}

fn is_cancel(byte: u8) -> bool {
    byte == 0x18 || byte == 0x1a
}

/// BEL ends only OSC; inside DCS, PM and APC it is payload. Characters that are
/// not ASCII are the reverse: an OSC keeps them, their C1 bytes end the others.
fn find_string_end(input: &str, start: usize, is_osc: bool) -> Option<StringEnd> {
    let bytes = input.as_bytes();
    let mut at = start;
    while at < bytes.len() {
        let byte = bytes[at];
        if (is_osc && byte == 0x07) || is_cancel(byte) {
            return Some(StringEnd {
                end: at + 1,
                c1: None,
            });
        }
        // An ESC that does not start ST ends the string and begins the next
        // sequence.
        if byte == ESC {
            let next = bytes.get(at + 1)?;
            let end = if *next == b'\\' { at + 2 } else { at };
            return Some(StringEnd { end, c1: None });
        }
        if byte >= 0x80 && !is_osc && input.is_char_boundary(at) {
            let c = char_at(input, at);
            if let Some(effect) = c1_effect(c) {
                return Some(StringEnd {
                    end: at + c.len_utf8(),
                    c1: Some((effect, at)),
                });
            }
        }
        at += 1;
    }
    None
}

/// Where an escape sequence whose first byte after ESC is at `start` ends, or
/// `None` when it is unfinished.
fn escape_end(input: &str, start: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut at = start;
    while bytes.get(at).is_some_and(|b| (0x20..=0x2f).contains(b)) {
        at += 1;
    }
    match *bytes.get(at)? {
        // A second ESC restarts the sequence.
        ESC => Some(at),
        0x30..=0x7e => Some(at + 1),
        _ => Some(start + char_at(input, start).len_utf8()),
    }
}

fn all_of(body: &str, allowed: &str) -> bool {
    body.chars().all(|c| allowed.contains(c))
}

/// Queries and replies of a CSI, which a replay would answer or echo again.
fn strips_csi(body: &str, last: u8) -> bool {
    const PARAMETERS: &str = "0123456789;?";
    match last {
        b'n' => true,
        b'R' => all_of(body, PARAMETERS),
        b'c' => all_of(body, ">=0123456789;?"),
        // DECRQM and DECRPM; the `$` keeps the setters.
        b'p' | b'y' => body
            .strip_suffix('$')
            .is_some_and(|body| all_of(body, PARAMETERS)),
        // XTVERSION. DECSCUSR, with a space, stays.
        b'q' => body
            .strip_prefix('>')
            .is_some_and(|body| all_of(body, "0123456789;")),
        // The Kitty keyboard protocol. A bare `u` restores the cursor.
        b'u' => body.starts_with('?'),
        _ => false,
    }
}

/// DECRQSS and XTGETTCAP queries.
fn strips_dcs(content: &str) -> bool {
    let content = content.strip_prefix(['0', '1']).unwrap_or(content);
    let mut bytes = content.bytes();
    matches!(bytes.next(), Some(b'$' | b'+')) && matches!(bytes.next(), Some(b'q' | b'r'))
}

/// A lone short `rgb:` value only sets a colour; terminals report four digits.
fn lone_short_rgb(content: &str) -> bool {
    let Some((number, rest)) = content.split_once(';') else {
        return false;
    };
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    let Some(colour) = rest
        .get(..4)
        .filter(|head| head.eq_ignore_ascii_case("rgb:"))
        .and_then(|_| rest.get(4..))
    else {
        return false;
    };
    let parts: Vec<&str> = colour.split('/').collect();
    let hex =
        |part: &&str| (1..=4).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_hexdigit());
    digits && parts.len() == 3 && parts.iter().all(hex) && !parts.iter().all(|p| p.len() == 4)
}

fn strips_osc(content: &str) -> bool {
    let colour = ["10;", "11;", "12;"]
        .iter()
        .find_map(|prefix| content.strip_prefix(prefix))
        .is_some_and(|value| value.starts_with('?') || value.starts_with("rgb:"));
    colour && !lone_short_rgb(content)
}

/// An OSC 4 whose every colour is `?` reports palette entries and sets none.
fn is_palette_query(content: &str) -> bool {
    let control = |c: char| c < '\u{20}';
    if !content.trim_start_matches(control).starts_with('4') || !content.contains('?') {
        return false;
    }
    let plain: String = content.chars().filter(|c| !control(*c)).collect();
    let mut fields = plain.split(';').filter(|field| !field.is_empty());
    let code = fields.next();
    let pairs: Vec<&str> = fields.collect();
    code == Some("4")
        && pairs.len() > 1
        && pairs
            .iter()
            .enumerate()
            .all(|(at, field)| at % 2 == 0 || *field == "?")
}

fn without_terminator(value: &str) -> &str {
    value
        .strip_suffix(STRING_TERMINATOR)
        .or_else(|| value.strip_suffix(['\u{7}', '\u{9c}']))
        .unwrap_or(value)
}

fn terminated(sequence: &str) -> bool {
    sequence.ends_with(['\u{7}', '\u{18}', '\u{1a}']) || sequence.ends_with(STRING_TERMINATOR)
}

/// The controls a terminal ran inside a CSI, which outlive its removal.
fn executed_controls(body: &str) -> String {
    body.chars().filter(|c| *c <= '\u{f}').collect()
}

struct Scan<'a> {
    input: &'a str,
    visible: String,
    kept_from: usize,
}

impl Scan<'_> {
    fn keep_until(&mut self, end: usize) {
        if end > self.kept_from {
            self.visible.push_str(&self.input[self.kept_from..end]);
        }
    }

    fn replace(&mut self, start: usize, next: usize, value: &str) {
        self.keep_until(start);
        self.visible.push_str(value);
        self.kept_from = next;
    }
}

/// The exit code of a shell integration's "command finished" mark
/// (`readCommandFinishedExitCode`): `None` for any other command string,
/// `Some(None)` for a mark without a code.
fn command_finished(content: &str) -> Option<Option<i64>> {
    let rest = ["133;D", "633;D"]
        .iter()
        .find_map(|mark| content.strip_prefix(mark))?;
    if rest.is_empty() {
        return Some(None);
    }
    let code = rest
        .strip_prefix(';')?
        .split(';')
        .next()
        .unwrap_or_default();
    let digits = code.strip_prefix('-').unwrap_or(code);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Some(None);
    }
    // JavaScript's safe integers end at 2^53.
    let code = code.parse().ok();
    Some(code.filter(|code: &i64| code.unsigned_abs() < 1 << 53))
}

/// Takes the next chunk of output and gives what history keeps of it.
/// `omitted` collects the whole sequences left out, such as queries, and
/// `finished` the last command the shell said it finished in this chunk.
pub fn sanitize(
    pending: &mut Pending,
    data: &str,
    mut omitted: Option<&mut Vec<String>>,
    finished: &mut Option<Option<i64>>,
) -> String {
    if pending.is_empty() && passes_whole(data) {
        return data.to_owned();
    }
    if append_to_string(pending, data) {
        return String::new();
    }

    let resumes_oversized = pending.text.starts_with(OVERSIZED);
    let held = &pending.text[usize::from(resumes_oversized)..];
    let joined = format!("{held}{data}");
    // Only the last character of the held text can begin an end split between
    // chunks.
    let scanned = held.len() - held.chars().next_back().map_or(0, char::len_utf8);
    let input = joined.as_str();
    let bytes = input.as_bytes();
    let length = input.len();
    let mut scan = Scan {
        input,
        visible: String::new(),
        kept_from: 0,
    };
    let mut at = 0;
    // Set when a C1 character began the sequence at `at`: the ESC form that
    // stands in for it.
    let mut introducer = String::new();

    while at < length {
        if introducer.is_empty() && bytes[at] != ESC {
            at = bytes[at + 1..]
                .iter()
                .position(|b| *b == ESC)
                .map_or(length, |found| at + 1 + found);
            continue;
        }
        let prefix = std::mem::take(&mut introducer);
        let oversized = resumes_oversized && at == 0;
        let content = if prefix.is_empty() { at + 2 } else { at };
        let kind = if prefix.is_empty() {
            bytes.get(at + 1).copied()
        } else {
            prefix.as_bytes().get(1).copied()
        };
        let Some(kind) = kind else {
            scan.keep_until(at);
            let rest = input[at..].to_owned();
            pending.set(rest);
            return scan.visible;
        };

        if kind == b'[' {
            // A held CSI has not ended, so only its last character is read
            // again.
            let mut cursor = if at == 0 {
                content.max(scanned)
            } else {
                content
            };
            while cursor < length {
                let byte = bytes[cursor];
                let cancelled = is_cancel(byte);
                if cancelled || (0x40..=0x7e).contains(&byte) {
                    let body: String = input[content..cursor]
                        .chars()
                        .filter(|c| (' '..='~').contains(c))
                        .collect();
                    let strip = oversized || (!cancelled && strips_csi(&body, byte));
                    let end = cursor + 1;
                    if strip {
                        if let Some(omitted) = omitted.as_deref_mut().filter(|_| !oversized) {
                            // History keeps the executed controls, so the copy
                            // must not run them again.
                            let query: String =
                                input[at..end].chars().filter(|c| *c > '\u{f}').collect();
                            omitted.push(format!("{prefix}{query}"));
                        }
                        scan.replace(at, end, &executed_controls(&input[content..cursor]));
                    } else if !prefix.is_empty() {
                        scan.replace(at, end, &format!("{prefix}{}", &input[at..end]));
                    }
                    at = end;
                    break;
                }
                if byte >= 0x80 {
                    let c = char_at(input, cursor);
                    let end = cursor + c.len_utf8();
                    if let Some(c1) = c1_effect(c) {
                        // The CSI ends here undispatched, so it is kept only
                        // back in ground with nothing to answer.
                        if !oversized && c1.next.is_empty() && !c1.query {
                            if !prefix.is_empty() {
                                scan.replace(at, end, &format!("{prefix}{}", &input[at..end]));
                            }
                        } else {
                            let controls = executed_controls(&input[content..cursor]);
                            scan.replace(at, end, &(controls + &c1.safe));
                        }
                        introducer = c1.next;
                        at = end;
                        break;
                    }
                    cursor = end;
                    continue;
                }
                // An ESC abandons the CSI and starts the next sequence.
                if byte == ESC {
                    scan.replace(at, cursor, &executed_controls(&input[content..cursor]));
                    at = cursor;
                    break;
                }
                cursor += 1;
            }
            if cursor >= length {
                let unfinished = format!("{prefix}{}", &input[at..]);
                if oversized || utf16_len(&unfinished) > MAX_HELD_SEQUENCE {
                    // The terminal has run these controls already, so history
                    // takes them as they come.
                    let terminator = if oversized { "" } else { STRING_TERMINATOR };
                    let controls = executed_controls(&input[content.min(length)..]);
                    scan.replace(at, length, &format!("{terminator}{controls}"));
                    pending.set(format!("{OVERSIZED}\u{1b}["));
                    return scan.visible;
                }
                scan.keep_until(at);
                pending.set(unfinished);
                return scan.visible;
            }
            continue;
        }

        if matches!(kind, b']' | b'P' | b'^' | b'_') {
            let start = content.max(scanned).min(length);
            let Some(StringEnd { end, c1 }) = find_string_end(input, start, kind == b']') else {
                let unfinished = format!("{prefix}{}", &input[at..]);
                if oversized || utf16_len(&unfinished) > MAX_HELD_SEQUENCE {
                    let terminator = if oversized { "" } else { STRING_TERMINATOR };
                    scan.replace(at, length, terminator);
                    let head: String = unfinished.chars().take(2).collect();
                    let end_start = if unfinished.ends_with('\u{1b}') {
                        "\u{1b}"
                    } else {
                        ""
                    };
                    pending.set(format!("{OVERSIZED}{head}{end_start}"));
                    return scan.visible;
                }
                scan.keep_until(at);
                pending.set(unfinished);
                return scan.visible;
            };
            let body_end = c1.as_ref().map_or(end, |(_, at)| *at);
            let body = format!(
                "{}{}",
                prefix.get(2..).unwrap_or_default(),
                input.get(content..body_end).unwrap_or_default()
            );
            let body = without_terminator(&body);
            let sequence = &input[at..end];
            if !oversized
                && kind == b']'
                && let Some(code) = command_finished(body)
            {
                *finished = Some(code);
            }
            // ST ends what the query's ESC cut short, as the query does with a
            // terminator of its own.
            if !oversized && kind == b']' && is_palette_query(body) && terminated(sequence) {
                if let Some(omitted) = omitted.as_deref_mut() {
                    omitted.push(format!("{prefix}{sequence}"));
                }
                scan.replace(at, end, STRING_TERMINATOR);
                at = end;
                continue;
            }
            let strip = oversized
                || (kind == b']' && strips_osc(body))
                || (kind == b'P' && strips_dcs(body));
            match c1 {
                Some((effect, c1_at)) if strip || !effect.next.is_empty() || effect.query => {
                    // ST stands in for a character that cannot be replayed.
                    let closed = if strip {
                        String::new()
                    } else {
                        format!("{prefix}{}\u{9c}", &input[at..c1_at])
                    };
                    scan.replace(at, end, &(closed + &effect.safe));
                    introducer = effect.next;
                }
                _ => {
                    if !strip {
                        if !prefix.is_empty() {
                            scan.replace(at, end, &format!("{prefix}{sequence}"));
                        }
                    } else {
                        // Only dispatched queries: a colour setter would repaint
                        // the viewer.
                        let query = kind == b'P' || body.contains('?');
                        if let Some(omitted) = omitted.as_deref_mut()
                            && !oversized
                            && query
                            && terminated(sequence)
                        {
                            omitted.push(format!("{prefix}{sequence}"));
                        }
                        scan.replace(at, end, "");
                    }
                }
            }
            at = end;
            continue;
        }

        let Some(end) = escape_end(input, at + 1) else {
            scan.keep_until(at);
            let held = input[at..length.min(at + MAX_HELD_ESCAPE)].to_owned();
            pending.set(held);
            return scan.visible;
        };
        // ESC Z (DECID) is the old device attributes query.
        if kind == b'Z' {
            if let Some(omitted) = omitted.as_deref_mut() {
                omitted.push(input[at..end].to_owned());
            }
            scan.replace(at, end, "");
        }
        at = end;
    }

    scan.keep_until(length);
    pending.set(introducer);
    scan.visible
}

/// What a client must be sent for the sequence the output is inside of, or it
/// would print the rest of it as text.
#[must_use]
pub fn unfinished_replay(pending: &Pending) -> String {
    let held = pending.as_str();
    if let Some(introducer) = held.strip_prefix(OVERSIZED) {
        return introducer.to_owned();
    }
    if pending.units <= MAX_SNAPSHOT_SEQUENCE {
        return held.to_owned();
    }
    let introducer: String = held.chars().take(2).collect();
    let tail = if held.ends_with('\u{1b}') {
        "\u{1b}"
    } else {
        ""
    };
    if introducer != "\u{1b}[" {
        return introducer + tail;
    }
    // Only intermediates, parameters and executed controls bear on a CSI.
    let parameter = |c: &char| (' '..='?').contains(c);
    let control = |c: &char| ('\u{1}'..='\u{f}').contains(c);
    let mut body = String::new();
    for c in held[2..held.len() - tail.len()].chars() {
        let repeated = c == '\r' && body.ends_with('\r');
        if (parameter(&c) || control(&c)) && !repeated {
            body.push(c);
        }
    }
    let budget = MAX_SNAPSHOT_SEQUENCE - introducer.len() - tail.len();
    if body.len() <= budget {
        return introducer + &body + tail;
    }
    // Controls run as they arrive, apart from the parameters the end dispatches.
    let mut parameters: String = body.chars().filter(parameter).collect();
    if parameters.len() > budget {
        parameters.clear();
    }
    let controls: String = body.chars().filter(control).collect();
    let skip = controls.len().saturating_sub(budget - parameters.len());
    introducer + &parameters + &controls[skip..] + tail
}

/// The history of a snapshot, with the sequence the output is inside of, and
/// the state a client that can take it starts in instead.
#[must_use]
pub fn snapshot_history(
    history: &str,
    pending: &Pending,
    supports_sequence_state: bool,
) -> (String, Option<u32>) {
    let held = pending.as_str();
    let oversized = held.starts_with(OVERSIZED);
    // A long CSI compacts into a faithful replay; only strings and oversized
    // prefixes are left out.
    if !supports_sequence_state
        || (!oversized && (pending.units <= MAX_SNAPSHOT_SEQUENCE || held.starts_with("\u{1b}[")))
    {
        return (format!("{history}{}", unfinished_replay(pending)), None);
    }
    let state = sequence::state_after(GROUND, &held[usize::from(oversized)..]);
    let mut closed = history.to_owned();
    // The omitted prefix's ESC may also have ended a string in history.
    if sequence::state_after(GROUND, history) != GROUND {
        closed.push_str(STRING_TERMINATOR);
    }
    (closed, Some(state).filter(|state| *state != GROUND))
}
