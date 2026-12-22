//! Where a terminal's parser stands in a control sequence, and how a history is
//! cut without cutting one, as upstream's `packages/contracts/src/terminal.ts`.
//!
//! Upstream counts in UTF-16 units; output here is whole characters, so a
//! surrogate is never held between two calls and states are below 7.

/// Not inside any sequence.
pub const GROUND: u32 = 0;
const ESCAPE: u32 = 1;
const ESCAPE_INTERMEDIATE: u32 = 2;
const CSI: u32 = 3;
const DCS: u32 = 4;
const SOS_PM_APC: u32 = 5;
const OSC: u32 = 6;

/// The bytes a code point has beyond its last six bits: where reading its
/// continuation bytes one at a time starts.
pub(crate) fn top_shift(code: u32) -> u32 {
    match code {
        0x1_0000.. => 12,
        0x800.. => 6,
        _ => 0,
    }
}

/// `on_c1` hears a C1 control that ends a sequence: the byte, and how many
/// bytes of its character are left.
fn next(state: u32, c: char, mut on_c1: impl FnMut(u8, u32)) -> u32 {
    if c == '\u{1b}' {
        return ESCAPE;
    }
    if state == GROUND || c == '\u{18}' || c == '\u{1a}' {
        return GROUND;
    }
    let mut mode = state & 7;
    if c.is_ascii() {
        let unit = u32::from(c);
        return match mode {
            ESCAPE => match c {
                _ if unit < 0x20 || unit == 0x7f => mode,
                _ if unit < 0x30 => ESCAPE_INTERMEDIATE,
                '[' => CSI,
                ']' => OSC,
                'P' => DCS,
                'X' | '^' | '_' => SOS_PM_APC,
                _ => GROUND,
            },
            ESCAPE_INTERMEDIATE if unit >= 0x30 && unit != 0x7f => GROUND,
            CSI if unit >= 0x40 && unit != 0x7f => GROUND,
            OSC if c == '\u{7}' => GROUND,
            _ => mode,
        };
    }
    if mode == OSC {
        return mode;
    }
    // Outside ground and OSC the parser reads UTF-8 bytes one at a time, so a
    // continuation byte in 0x80-0x9F acts as a C1 control.
    let code = u32::from(c);
    let mut shift = top_shift(code);
    loop {
        // Six bits and the high bit fit a byte.
        let byte = 0x80 | ((code >> shift) & 0x3f) as u8;
        match byte {
            0xa0.. => {}
            0x9d => return OSC,
            0x90 => mode = DCS,
            0x9b => mode = CSI,
            0x98 | 0x9e.. => mode = SOS_PM_APC,
            _ => {
                on_c1(byte, shift / 6);
                return GROUND;
            }
        }
        if shift == 0 {
            return mode;
        }
        shift -= 6;
    }
}

/// The state after `text`, for a terminal that entered it in `state`.
#[must_use]
pub fn state_after(mut state: u32, mut text: &str) -> u32 {
    if text.is_empty() {
        return state;
    }
    // ESC enters the escape state from every state, so only what follows the
    // last one matters.
    if let Some(escape) = text.rfind('\u{1b}') {
        state = ESCAPE;
        text = &text[escape + 1..];
    }
    for c in text.chars() {
        if state == GROUND {
            break;
        }
        state = next(state, c, |_, _| {});
    }
    state
}

/// The first byte of `text` at which a terminal that entered it in `state` is
/// back in ground state, or its length.
#[must_use]
pub fn sequence_end(mut state: u32, text: &str) -> usize {
    for (at, c) in text.char_indices() {
        if state == GROUND {
            return at;
        }
        state = next(state, c, |_, _| {});
    }
    text.len()
}

struct Continuation {
    state: u32,
    end: usize,
    /// What a replay from ground must still run for the part it drops.
    control: String,
    replacements: usize,
}

fn scan_continuation(mut state: u32, data: &str) -> Continuation {
    let mut control = String::new();
    let mut replacements = 0;
    // Inside a CSI the terminal executes 0x00-0x0F as they arrive, so a dropped
    // CSI keeps them.
    let mut executed = String::new();
    let mut end = 0;
    for c in data.chars() {
        if state == GROUND {
            break;
        }
        if (state & 7) == CSI && u32::from(c) < 0x10 {
            executed.push(c);
        }
        state = next(state, c, |byte, remaining| {
            // IND, NEL, HTS and RI replay from ground; bytes after them are
            // stray continuation bytes.
            if matches!(byte, 0x84 | 0x85 | 0x88 | 0x8d) {
                control = format!("\u{1b}{}", char::from(byte - 0x40));
            }
            replacements = remaining as usize;
        });
        end += c.len_utf8();
    }
    executed.push_str(&control);
    Continuation {
        state,
        end,
        control: executed,
        replacements,
    }
}

/// The last `max_bytes` of a history a client keeps, from a character boundary
/// and outside any sequence the cut went through.
#[must_use]
pub fn retained_history(history: &str, max_bytes: usize) -> String {
    if max_bytes == 0 {
        return String::new();
    }
    if history.len() <= max_bytes {
        return history.to_owned();
    }
    let mut start = history.len() - max_bytes;
    while !history.is_char_boundary(start) {
        start += 1;
    }
    let retained = &history[start..];
    let state = state_after(GROUND, &history[..start]);
    if state == GROUND {
        return retained.to_owned();
    }
    let limit = retained.find('\u{1b}').unwrap_or(retained.len());
    let Continuation {
        state: next_state,
        end,
        mut control,
        replacements,
    } = scan_continuation(state, &retained[..limit]);
    // An ST that would end the dropped string goes with it.
    let terminator = next_state != GROUND && retained.as_bytes().get(end + 1) == Some(&b'\\');
    let tail = &retained[if terminator { end + 2 } else { end }..];
    if replacements > 0 {
        // Each replacement takes three bytes: keep as many as still fit.
        let available = max_bytes.saturating_sub(tail.len() + control.len());
        control.extend(std::iter::repeat_n(
            '\u{fffd}',
            replacements.min(available / 3),
        ));
    }
    control.push_str(tail);
    control
}

/// [`retained_history`], and the state a client must assume at its start when
/// the whole unfinished sequence at its end did not fit.
#[must_use]
pub fn retain_snapshot_history(history: &str, max_bytes: usize) -> (String, Option<u32>) {
    let retained = retained_history(history, max_bytes);
    let Some(start) = history.rfind('\u{1b}') else {
        return (retained, None);
    };
    if retained.contains('\u{1b}') {
        return (retained, None);
    }
    let state = state_after(GROUND, &history[start..]);
    (retained, Some(state).filter(|state| *state != GROUND))
}
