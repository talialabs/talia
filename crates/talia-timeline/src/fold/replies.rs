//! Which replies of a settled turn stay in sight when the rest of it folds
//! (`turnFoldReplies.ts`). The client folds by the same rules, so a reply that
//! one of them kept and the other did not would jump.
//!
//! The entry `wake`, a turn folded into another, exists for clients alone.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use talia_contracts::OrchestrationV2TurnItemAssistantMessagePhase as Phase;
use talia_prims::js::{is_js_whitespace, trim, utf16_len};

/// One settled turn in order, reduced to what the rules ask.
#[derive(Clone, Debug)]
pub enum Entry<'a> {
    Assistant {
        text: &'a str,
        phase: Option<Phase>,
        /// Sent while the turn went on.
        asynchronous: bool,
    },
    Steer,
    QuestionAnswer,
    InteractivePause,
    Reasoning,
    Work {
        tool: Option<&'a str>,
        /// Neither the tool's name was read, nor whether this row prepares the
        /// workspace and counts for nothing. The rules report the entry when
        /// either could change what they answer.
        unread: bool,
    },
}

impl Entry<'_> {
    fn is_async_reply(&self) -> bool {
        matches!(
            self,
            Self::Assistant {
                asynchronous: true,
                ..
            }
        )
    }
}

/// Longer texts are all alike to the rules (`TURN_FOLD_CLASSIFICATION_TEXT_MAX_CHARS`).
pub const TEXT_MAX_CHARS: usize = 400;

/// Tools by the end of their names, which stands alone or after a separator.
struct Tools {
    names: &'static [&'static str],
    /// Whether a blank separates too.
    blank: bool,
}

const QUESTION_TOOLS: Tools = Tools {
    names: &["askuserquestion", "ask_question"],
    blank: true,
};
const PAUSE_TOOLS: Tools = Tools {
    names: &["askuserquestion", "ask_question", "request_secret"],
    blank: true,
};
/// What an agent calls to wait or tidy up after it has answered.
const HOUSEKEEPING_TOOLS: Tools = Tools {
    names: &[
        "watch_pull_request",
        "unwatch_pull_request",
        "link_pull_request",
        "link_pull_requests",
        "link_issue",
        "t3_background_wait",
        "taskstop",
        "manage_task",
        "t3_preview_close",
        "preview_close",
        "device_close",
        "t3_thread_organize",
    ],
    blank: false,
};
const MAX_HOUSEKEEPING_TOOLS: usize = 4;
const MAX_WORK_AFTER_LONG_ANSWER: usize = 1;
const MIN_ANSWER_LENGTH: usize = 180;

static INTERIM: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:now )?(?:let me|i(?:['’]ll| will| am|['’]m) (?:now |going to )?(?:check|read|look|inspect|run|search|edit|update|fix|test|verify|start|open|create|write|build|investigate|fetch|pull|push|commit|wait|watch|review|compare|trace|find|grep|scan|query|continue|proceed|try|clean|kill|stop)|i(?:['’]m| am) (?:now |still |currently )?(?:checking|reading|looking|inspecting|running|searching|editing|updating|fixing|testing|verifying|starting|opening|creating|writing|building|investigating|fetching|pulling|pushing|committing|waiting|watching|reviewing|comparing|tracing|finding|grepping|scanning|querying|continuing|proceeding|trying|cleaning|killing|stopping))(?-u:\b)",
    )
    .ok()
});
static ANSWER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:now )?let me\s+(?:just |briefly )?(?:take a (?:moment|second) to )?(?:know|be (?:clear|honest|direct|upfront|explicit)|summari[sz]e|explain|clarify|recap|answer|restate|reiterate)(?-u:\b)",
    )
    .ok()
});

/// `looksLikeInterimNarration`.
fn is_interim(text: &str) -> bool {
    let text = trim(text);
    let matches = |pattern: &LazyLock<Option<Regex>>| {
        pattern
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(text))
    };
    matches(&INTERIM) && !matches(&ANSWER)
}

fn is_line_end(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Where JavaScript's `^` matches with the flag `m`.
fn line_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain(
        text.char_indices()
            .filter(|(_, ch)| is_line_end(*ch))
            .map(|(at, ch)| at + ch.len_utf8()),
    )
}

/// `/^#{1,6}\s+\S|^```|^\|.+\|\s*$/m`: a heading, a fence or a table's row.
fn has_rich_structure(text: &str) -> bool {
    line_starts(text).any(|at| {
        let rest = &text[at..];
        let after = rest.trim_start_matches('#');
        let hashes = rest.len() - after.len();
        let heading = (1..=6).contains(&hashes)
            && after.starts_with(is_js_whitespace)
            && !trim(after).is_empty();
        let line = &rest[..rest.find(is_line_end).unwrap_or(rest.len())];
        let row = line.trim_end_matches(is_js_whitespace);
        let table = row.len() > 2 && row.starts_with('|') && row.ends_with('|');
        heading || rest.starts_with("```") || table
    })
}

/// How often `/^\s*(?:[-*+]|\d+\.)\s+\S/gm` matches.
fn list_items(text: &str) -> usize {
    let mut found = 0;
    let mut taken = 0;
    for start in line_starts(text) {
        if start < taken {
            continue;
        }
        let rest = text[start..].trim_start_matches(is_js_whitespace);
        let digits = rest.trim_start_matches(|ch: char| ch.is_ascii_digit());
        let after = if digits.len() < rest.len() {
            digits.strip_prefix('.')
        } else {
            rest.strip_prefix(['-', '*', '+'])
        };
        let Some(after) = after.filter(|after| after.starts_with(is_js_whitespace)) else {
            continue;
        };
        let content = after.trim_start_matches(is_js_whitespace);
        if let Some(first) = content.chars().next() {
            found += 1;
            taken = text.len() - content.len() + first.len_utf8();
        }
    }
    found
}

fn is_short_interim(text: &str) -> bool {
    utf16_len(text) < 320
        && !text.contains("\n\n")
        && !has_rich_structure(text)
        && list_items(text) == 0
        && is_interim(text)
}

/// A short sign-off without headings, code, tables or a real list.
fn is_thin(text: &str) -> bool {
    utf16_len(text) <= 260 && !has_rich_structure(text) && list_items(text) < 2
}

/// Long enough to be an answer rather than talk between two tool calls.
fn is_substantive(text: &str) -> bool {
    let text = trim(text);
    utf16_len(text) >= 120 && !is_short_interim(text)
}

impl Tools {
    fn have(&self, tool: &str) -> bool {
        self.names.iter().any(|name| {
            let Some(at) = tool.len().checked_sub(name.len()) else {
                return false;
            };
            tool.is_char_boundary(at)
                && tool[at..].eq_ignore_ascii_case(name)
                && tool[..at].chars().next_back().is_none_or(|before| {
                    matches!(before, '.' | '_' | ':' | '/' | '-')
                        || (self.blank && is_js_whitespace(before))
                })
        })
    }
}

fn tool_matches(
    entries: &[Entry<'_>],
    at: usize,
    tools: &Tools,
    unread: &mut dyn FnMut(usize),
) -> bool {
    match &entries[at] {
        Entry::Work { unread: true, .. } => {
            unread(at);
            false
        }
        Entry::Work {
            tool: Some(tool), ..
        } => tools.have(tool),
        _ => false,
    }
}

/// The reply reached from `at` back over reasoning and what `skip` accepts.
fn reply_before(
    entries: &[Entry<'_>],
    at: usize,
    mut skip: impl FnMut(usize) -> bool,
) -> Option<usize> {
    for before in (0..at).rev() {
        if matches!(entries[before], Entry::Reasoning) || skip(before) {
            continue;
        }
        return matches!(entries[before], Entry::Assistant { .. }).then_some(before);
    }
    None
}

/// The turn's last reply, those sent on the way aside
/// (`findTerminalTurnFoldAssistantIndex`).
pub fn terminal(entries: &[Entry<'_>]) -> Option<usize> {
    entries.iter().rposition(|entry| {
        matches!(
            entry,
            Entry::Assistant {
                asynchronous: false,
                ..
            }
        )
    })
}

/// The replies that answered a steer and were followed by another one, and
/// that other one (`selectTurnFoldSteerAnswerIds`, with the confirming reply).
pub fn steer_answers(entries: &[Entry<'_>], unread: &mut dyn FnMut(usize)) -> HashSet<usize> {
    let mut kept = HashSet::new();
    let mut awaiting = false;
    let mut candidate: Option<usize> = None;
    for (at, entry) in entries.iter().enumerate() {
        if matches!(entry, Entry::Reasoning) || entry.is_async_reply() {
            continue;
        }
        let reply = matches!(entry, Entry::Assistant { .. });
        if let Some(candidate) = candidate {
            if matches!(entry, Entry::Work { unread: true, .. }) {
                unread(at);
            }
            if reply {
                kept.extend([candidate, at]);
            }
        }
        candidate = None;
        if matches!(entry, Entry::Steer) {
            awaiting = true;
        } else if reply && awaiting {
            candidate = Some(at);
            awaiting = false;
        }
    }
    kept
}

/// The replies that stay besides the last one: those sent on the way, the one
/// before an answered question, the one a steer responded to, and the answer
/// that only a short sign-off followed (`selectRetainedTurnFoldAssistantIds`).
pub fn retained(entries: &[Entry<'_>], unread: &mut dyn FnMut(usize)) -> HashSet<usize> {
    let mut kept = HashSet::new();
    let said = |at: usize| match &entries[at] {
        Entry::Assistant { text, phase, .. } => (*text, *phase),
        _ => ("", None),
    };
    for (at, entry) in entries.iter().enumerate() {
        match entry {
            entry if entry.is_async_reply() => {
                kept.insert(at);
            }
            Entry::QuestionAnswer => {
                let reply = reply_before(entries, at, |before| {
                    entries[before].is_async_reply()
                        || tool_matches(entries, before, &QUESTION_TOOLS, unread)
                });
                kept.extend(reply.filter(|reply| said(*reply).1 != Some(Phase::Commentary)));
            }
            Entry::Steer => {
                let mut crossed_pause = false;
                let reply = reply_before(entries, at, |before| {
                    if entries[before].is_async_reply() {
                        return true;
                    }
                    let pause = matches!(
                        entries[before],
                        Entry::InteractivePause | Entry::QuestionAnswer
                    ) || tool_matches(entries, before, &PAUSE_TOOLS, unread);
                    crossed_pause |= pause;
                    pause
                });
                kept.extend(reply.filter(|reply| {
                    let (text, phase) = said(*reply);
                    phase != Some(Phase::Commentary) && (crossed_pause || is_substantive(text))
                }));
            }
            _ => {}
        }
    }

    let Some(last) = terminal(entries) else {
        return kept;
    };
    let signed_off = trim(said(last).0);
    if !is_thin(signed_off) {
        return kept;
    }
    let mut housekeeping = 0;
    let mut work = 0;
    let reply = reply_before(entries, last, |before| {
        if let Entry::Assistant {
            text, asynchronous, ..
        } = &entries[before]
        {
            return *asynchronous || utf16_len(trim(text)) < MIN_ANSWER_LENGTH;
        }
        if tool_matches(entries, before, &HOUSEKEEPING_TOOLS, unread) {
            housekeeping += 1;
            return housekeeping <= MAX_HOUSEKEEPING_TOOLS;
        }
        if !matches!(entries[before], Entry::Work { .. }) {
            return false;
        }
        work += 1;
        work <= MAX_WORK_AFTER_LONG_ANSWER
    });
    let Some(reply) = reply.filter(|reply| said(*reply).1.is_none()) else {
        return kept;
    };
    let text = trim(said(reply).0);
    let length = utf16_len(text);
    if work > 0 && length < TEXT_MAX_CHARS {
        return kept;
    }
    // Half as long again as the sign-off.
    if length * 2 >= utf16_len(signed_off) * 3 && !is_short_interim(text) {
        kept.insert(reply);
    }
    kept
}
