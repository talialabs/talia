//! A PDF in the file view, as far as it needs no drawing: where its pages are at a zoom, and what a
//! search finds in their text. The web app's rules (`components/files/pdfLayout.ts`).

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::LazyLock;

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use regex::Regex;
use serde_json::json;

use crate::client::Call;

/// Between pages, above the first and below the last.
pub const PAGE_GAP: f64 = 16.0;
pub const MIN_ZOOM: f64 = 0.25;
pub const MAX_ZOOM: f64 = 3.0;
const ZOOM_STEP: f64 = 0.25;

/// A document with more shows only these.
pub const MAX_PAGES: usize = 2000;
/// A document with more text is not searched.
pub const MAX_FIND_TEXT: usize = 4 * 1024 * 1024;
/// A larger file is not opened: the app reads no larger answer of a server.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

#[must_use]
pub fn is_pdf(path: &str) -> bool {
    path.len() >= 4 && path.as_bytes()[path.len() - 4..].eq_ignore_ascii_case(b".pdf")
}

/// Asks where the file's bytes can be got: `path` is the whole path on the server's machine.
#[must_use]
pub fn address(thread: &str, path: &str) -> Call {
    let resource = json!({"_tag": "media-file", "threadId": thread, "path": path});
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// The scale and the width a page of the width `natural` is shown with. Without a zoom it fills
/// the `viewport` but for the gaps.
#[must_use]
pub fn page_width(viewport: f64, natural: f64, zoom: Option<f64>) -> (f64, f64) {
    let fit = (viewport - 2.0 * PAGE_GAP).max(1.0);
    match zoom {
        Some(zoom) => (zoom, natural * zoom),
        None => (fit / natural, fit),
    }
}

/// The next zoom up (`larger`) or down from the scale that is shown.
#[must_use]
pub fn step_zoom(scale: f64, larger: bool) -> f64 {
    let step = if larger { ZOOM_STEP } else { -ZOOM_STEP };
    (scale + step).clamp(MIN_ZOOM, MAX_ZOOM)
}

/// The top of each page and the end of the last; a ratio is a page's height to its width. `below` is
/// the room that is taken under a page, and empty where there is none under any.
#[must_use]
pub fn page_offsets(ratios: &[f64], below: &[f64], width: f64) -> Vec<f64> {
    let mut offsets = Vec::with_capacity(ratios.len() + 1);
    let mut top = PAGE_GAP;
    offsets.push(top);
    for (page, ratio) in ratios.iter().enumerate() {
        let below = below.get(page).copied().unwrap_or_default();
        top += width * ratio + below + PAGE_GAP;
        offsets.push(top);
    }
    offsets
}

/// The page that is at the top, counted from 0.
#[must_use]
pub fn current_page(offsets: &[f64], scroll_top: f64) -> usize {
    let pages = offsets.len().saturating_sub(1);
    let at = offsets[1..].partition_point(|end| *end <= scroll_top + PAGE_GAP + 1.0);
    at.min(pages.saturating_sub(1))
}

/// The pages within one view above the visible one and two below: the only ones drawn.
#[must_use]
pub fn visible_pages(offsets: &[f64], scroll_top: f64, height: f64) -> Range<usize> {
    let pages = offsets.len().saturating_sub(1);
    let start = offsets[1..].partition_point(|end| *end < scroll_top - height);
    let after = offsets[..pages].partition_point(|top| *top <= scroll_top + height * 3.0);
    start..after.max(start)
}

/// Where to scroll to for the page to be at the top.
#[must_use]
pub fn page_scroll_top(offsets: &[f64], page: usize) -> f64 {
    (offsets.get(page).copied().unwrap_or(PAGE_GAP) - PAGE_GAP).max(0.0)
}

/// Where the place at `top`, seen with pages `from` wide, is once they are `width` wide.
#[must_use]
pub fn resized_scroll_top(ratios: &[f64], below: &[f64], top: f64, from: f64, width: f64) -> f64 {
    if ratios.is_empty() {
        return 0.0;
    }
    let before = page_offsets(ratios, below, from);
    let page = current_page(&before, top);
    let offset = top - (before[page] - PAGE_GAP);
    let after = page_offsets(ratios, below, width);
    let within = (width * ratios[page] - 1.0).max(0.0);
    after[page] - PAGE_GAP + (offset * width / from).min(within)
}

/// The white space of JavaScript's `\s`.
fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\x0b' | '\x0c' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// One character of a class, written as the inside of a character class.
struct Class(LazyLock<Option<Regex>>);

impl Class {
    fn has(&self, c: char) -> bool {
        let mut bytes = [0; 4];
        (self.0.as_ref()).is_some_and(|class| class.is_match(c.encode_utf8(&mut bytes)))
    }
}

static LETTER: Class = Class(LazyLock::new(|| Regex::new(r"\p{L}").ok()));
/// Chinese and Japanese text has no spaces between words.
static CJK: Class = Class(LazyLock::new(|| {
    Regex::new(
        r"[\p{Ideographic}\x{3005}\x{303b}\x{3040}-\x{30ff}\x{31f0}-\x{31ff}\x{ff66}-\x{ff9f}]",
    )
    .ok()
}));
/// All that composing can join to the character before.
static JOINS_BACKWARD: Class = Class(LazyLock::new(|| {
    Regex::new(r"[\p{M}\x{1160}-\x{11ff}\x{16d67}]").ok()
}));

fn nfc(text: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(text)
        .into_owned()
}

fn nfd(c: char) -> Vec<char> {
    let mut bytes = [0; 4];
    DecomposingNormalizerBorrowed::new_nfd()
        .normalize(c.encode_utf8(&mut bytes))
        .chars()
        .collect()
}

/// Typeset hyphens, quotes and fractions as they are typed, and no upper case.
fn fold(text: &str, drop_turkish_dot: bool) -> String {
    let lower = text.to_lowercase();
    // Fullwidth letters and digits and Latin ligatures only: 10² is not 102.
    let nfkc = ComposingNormalizerBorrowed::new_nfkc();
    let mut wide = String::with_capacity(lower.len());
    for c in lower.chars() {
        match c {
            '\u{ff10}'..='\u{ff19}' | '\u{ff41}'..='\u{ff5a}' | '\u{fb00}'..='\u{fb06}' => {
                let mut bytes = [0; 4];
                wide.push_str(&nfkc.normalize(c.encode_utf8(&mut bytes)));
            }
            _ => wide.push(c),
        }
    }
    let mut composed = nfc(&wide);
    if drop_turkish_dot {
        composed = nfc(&composed.replace("i\u{307}", "i"));
    }
    let mut folded = String::with_capacity(composed.len());
    for c in composed.chars() {
        match c {
            'ς' => folded.push('σ'),
            '\u{2010}' | '\u{2011}' => folded.push('-'),
            '\u{2018}'..='\u{201b}' => folded.push('\''),
            '\u{201c}'..='\u{201f}' => folded.push('"'),
            '¼' => folded.push_str("1/4"),
            '½' => folded.push_str("1/2"),
            '¾' => folded.push_str("3/4"),
            _ => folded.push(c),
        }
    }
    folded
}

/// Each run of white space as one space.
fn one_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut spaced = false;
    for c in text.chars() {
        if !is_space(c) {
            out.push(c);
            spaced = false;
        } else if !spaced {
            out.push(' ');
            spaced = true;
        }
    }
    out
}

/// What is looked for, folded as the text is. None: nothing to look for.
fn needle(query: &str) -> Option<String> {
    let needle = one_spaces(&fold(query, true));
    (!needle.chars().all(is_space)).then_some(needle)
}

/// Whether a page's text holds the query. A run that ends a line ends with "\n".
#[must_use]
pub fn includes(text: &str, query: &str) -> bool {
    let Some(needle) = needle(query) else {
        return false;
    };
    if !needle.contains(' ') && text.is_ascii() && !text.contains("-\n") {
        return text.to_ascii_lowercase().contains(&needle);
    }
    let chars: Vec<char> = fold(text, true).chars().collect();
    // A hyphen between letters that ends a line goes, with the line end.
    let mut joined = Vec::with_capacity(chars.len());
    let mut at = 0;
    while at < chars.len() {
        let hyphenated = LETTER.has(chars[at])
            && chars.get(at + 1) == Some(&'-')
            && chars.get(at + 2) == Some(&'\n')
            && chars.get(at + 3).is_some_and(|c| LETTER.has(*c));
        joined.push(chars[at]);
        at += if hyphenated { 3 } else { 1 };
    }
    // A line end between ideographs or kana goes.
    let mut text = Vec::with_capacity(joined.len());
    for (at, c) in joined.iter().enumerate() {
        let wrapped = *c == '\n'
            && at > 0
            && CJK.has(joined[at - 1])
            && joined.get(at + 1).is_some_and(|next| CJK.has(*next));
        if !wrapped {
            text.push(*c);
        }
    }
    // Any other hyphen after a non-space keeps the hyphen and loses the line end.
    let mut kept = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let c = text[at];
        kept.push(c);
        at += 1;
        if is_space(c) || text.get(at) != Some(&'-') || text.get(at + 1) != Some(&'\n') {
            continue;
        }
        kept.push('-');
        at += 2;
        while text.get(at) == Some(&'-') && text.get(at + 1) == Some(&'\n') {
            kept.push('-');
            at += 2;
        }
    }
    one_spaces(&kept).contains(&needle)
}

/// A piece of a run that folds on its own.
struct Part {
    text: String,
    run: usize,
}

/// The runs cut into pieces that fold to what the whole page folds to: a PDF can keep an accent in
/// another run than its letter, so it goes into a piece with the character before it.
fn pieces(runs: &[&str]) -> Vec<Vec<Part>> {
    let mut pieces: Vec<Vec<Part>> = Vec::new();
    for (index, run) in runs.iter().enumerate() {
        let lead = if pieces.is_empty() {
            0
        } else {
            run.find(|c| !JOINS_BACKWARD.has(c)).unwrap_or(run.len())
        };
        if lead > 0
            && let Some(previous) = pieces.last_mut()
        {
            let joined = Part {
                text: run[..lead].to_owned(),
                run: index,
            };
            if previous.len() > 1 {
                previous.push(joined);
            } else {
                let whole = &mut previous[0];
                let start = whole
                    .text
                    .char_indices()
                    .rev()
                    .find(|(_, c)| !JOINS_BACKWARD.has(*c))
                    .map_or(0, |(at, _)| at);
                let cluster = Part {
                    text: whole.text.split_off(start),
                    run: whole.run,
                };
                pieces.push(vec![cluster, joined]);
            }
        }
        if lead < run.len() {
            pieces.push(vec![Part {
                text: run[lead..].to_owned(),
                run: index,
            }]);
        }
    }
    pieces
}

/// A folded character and the runs it came from.
type Folded = (char, Vec<usize>);

/// A letter and its accents from several runs. Composing can reorder accents it does not join, so
/// a character is traced by its parts.
fn fold_group(parts: &[Part], out: &mut Vec<Folded>) {
    let mut sources: HashMap<char, VecDeque<usize>> = HashMap::new();
    for part in parts {
        for c in part.text.chars() {
            let mut bytes = [0; 4];
            for unit in fold(c.encode_utf8(&mut bytes), false).chars().flat_map(nfd) {
                sources.entry(unit).or_default().push_back(part.run);
            }
        }
    }
    let whole: String = parts.iter().map(|part| part.text.as_str()).collect();
    let unfolded: Vec<char> = fold(&whole, false).chars().collect();
    // The Turkish dot is dropped only after tracing, so an i that loses it still claims its run.
    let mut dotted = VecDeque::new();
    for (at, c) in unfolded.iter().enumerate() {
        for unit in nfd(*c) {
            if unit == 'i' {
                dotted.push_back(*c == 'i' && unfolded.get(at + 1) == Some(&'\u{307}'));
            }
        }
    }
    let unfolded: String = unfolded.into_iter().collect();
    for c in nfc(&unfolded.replace("i\u{307}", "i")).chars() {
        let mut runs = Vec::new();
        for unit in nfd(c) {
            let dot = unit == 'i' && dotted.pop_front() == Some(true);
            for claimed in std::iter::once(unit).chain(dot.then_some('\u{307}')) {
                if let Some(run) = sources.get_mut(&claimed).and_then(VecDeque::pop_front)
                    && !runs.contains(&run)
                {
                    runs.push(run);
                }
            }
        }
        if runs.is_empty() {
            runs.push(parts[0].run);
        }
        out.push((c, runs));
    }
}

/// The text a search looks in, and for each character the runs it came from.
fn searched(runs: &[&str]) -> (Vec<char>, Vec<Vec<usize>>) {
    let mut chars: Vec<Folded> = Vec::new();
    for parts in pieces(runs) {
        match parts.as_slice() {
            [part] => chars.extend(fold(&part.text, true).chars().map(|c| (c, vec![part.run]))),
            _ => fold_group(&parts, &mut chars),
        }
    }
    let at = |index: usize| chars.get(index).map(|(c, _)| *c);
    let mut text: Vec<char> = Vec::new();
    let mut owners = Vec::new();
    let mut last = None;
    let mut index = 0;
    while let Some((c, from)) = chars.get(index) {
        let c = *c;
        index += 1;
        if c == '\n' {
            let wrapped = last.is_some_and(|c| CJK.has(c)) && at(index).is_some_and(|c| CJK.has(c));
            let after_hyphen = index >= 2
                && at(index - 2) == Some('-')
                && text.len() >= 2
                && !is_space(text[text.len() - 2]);
            if wrapped || after_hyphen {
                continue;
            }
        }
        if is_space(c) {
            if text.last() != Some(&' ') {
                text.push(' ');
                owners.push(from.clone());
                last = Some(' ');
            }
        } else if c == '-'
            && at(index) == Some('\n')
            && last.is_some_and(|c| LETTER.has(c))
            && at(index + 1).is_some_and(|c| LETTER.has(c))
        {
            index += 1;
        } else {
            text.push(c);
            owners.push(from.clone());
            last = Some(c);
        }
    }
    (text, owners)
}

/// Which runs of a page hold part of a match.
#[must_use]
pub fn match_runs(runs: &[&str], query: &str) -> Vec<bool> {
    let mut hits = vec![false; runs.len()];
    let Some(needle) = needle(query) else {
        return hits;
    };
    let needle: Vec<char> = needle.chars().collect();
    let (text, owners) = searched(runs);
    let mut at = 0;
    while at + needle.len() <= text.len() {
        if text[at..at + needle.len()] == needle[..] {
            for owner in &owners[at..at + needle.len()] {
                for run in owner {
                    hits[*run] = true;
                }
            }
            at += needle.len();
        } else {
            at += 1;
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn expected() -> Value {
        serde_json::from_str(include_str!("../tests/upstream/expected/pdf.json"))
            .unwrap_or_default()
    }

    fn numbers(value: &Value) -> Vec<f64> {
        let list = value.as_array().map(Vec::as_slice).unwrap_or_default();
        list.iter().filter_map(Value::as_f64).collect()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn pages_are_where_the_web_app_puts_them() {
        let expected = expected();
        let cases = expected["layout"].as_array().map(Vec::as_slice);
        let cases = cases.unwrap_or_default();
        assert_eq!(cases.len(), 36);
        for case in cases {
            let ratios = numbers(&case["ratios"]);
            let number = |value: &Value| value.as_f64().unwrap_or(f64::NAN);
            let (scale, width) = page_width(
                number(&case["viewport"]),
                number(&case["natural"]),
                case["zoom"].as_f64(),
            );
            assert!(close(scale, number(&case["scale"])));
            assert!(close(width, number(&case["width"])));
            let offsets = page_offsets(&ratios, &[], width);
            assert!(
                offsets
                    .iter()
                    .zip(numbers(&case["offsets"]))
                    .all(|(a, b)| close(*a, b))
            );
            for at in case["at"].as_array().map(Vec::as_slice).unwrap_or_default() {
                let top = number(&at["top"]);
                assert_eq!(at["current"], current_page(&offsets, top) as u64, "{top}");
                let shown: Vec<u64> = visible_pages(&offsets, top, 700.0)
                    .map(|page| page as u64)
                    .collect();
                assert_eq!(at["shown"], json!(shown), "{top}");
                let resized = resized_scroll_top(&ratios, &[], top, width, width * 1.5);
                assert!(close(resized, number(&at["resized"])), "{top}");
            }
            for (page, top) in numbers(&case["scrollTops"]).into_iter().enumerate() {
                assert!(close(page_scroll_top(&offsets, page), top));
            }
        }
        for zoom in expected["zooms"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let scale = zoom["scale"].as_f64().unwrap_or(f64::NAN);
            assert!(close(
                step_zoom(scale, false),
                zoom["out"].as_f64().unwrap_or(0.0)
            ));
            assert!(close(
                step_zoom(scale, true),
                zoom["in"].as_f64().unwrap_or(0.0)
            ));
        }
    }

    #[test]
    fn a_search_finds_what_the_web_apps_finds() {
        let expected = expected();
        let queries: Vec<&str> = (expected["queries"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(queries.len(), 41);
        let pages = expected["find"].as_array().map(Vec::as_slice);
        let mut found = 0;
        for page in pages.unwrap_or_default() {
            let runs: Vec<&str> = (page["runs"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect();
            let text = runs.concat();
            assert_eq!(page["text"], text.as_str());
            let cases = page["queries"].as_array().map(Vec::as_slice);
            let cases = cases.unwrap_or_default();
            for query in &queries {
                let case = cases.iter().find(|case| case["query"] == *query);
                let holds = case.is_some_and(|case| case["includes"] == true);
                assert_eq!(includes(&text, query), holds, "{query:?} in {text:?}");
                let hits: Vec<u64> = (match_runs(&runs, query).iter().enumerate())
                    .filter_map(|(at, hit)| hit.then_some(at as u64))
                    .collect();
                let wanted = case.map_or(json!([]), |case| case["runs"].clone());
                assert_eq!(json!(hits), wanted, "runs of {query:?} in {runs:?}");
                found += usize::from(holds);
            }
        }
        // Every search agreed, and enough of them found something for that to mean anything.
        assert!(found > 30, "{found}");
    }
}
