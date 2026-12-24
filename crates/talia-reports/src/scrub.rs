//! `scrubFeedback.ts`: takes out of a report what looks like a secret, an
//! address or a path, and what the server knows is private to the caller.
//! `regress` runs upstream's own patterns as JavaScript does.

use regress::Regex;

pub(crate) const REDACTED: &str = "[redacted]";
pub(crate) const TOKEN_PREFIX: &str = r"\b(?:sk-|sk_live_|pk_live_|rk_live_|gh[pousr]_|github_pat_|glpat-|xox[abprs]-|xapp-|npm_|hf_|AIza|AKIA|ASIA)[A-Za-z0-9_-]{8,}";
pub(crate) const JWT: &str = r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+";
pub(crate) const CREDENTIAL_URL: &str = r"\b[a-z][a-z0-9+.-]*:\/\/[^\s/@]+@\S+";
pub(crate) const EMAIL: &str =
    r"[A-Za-z0-9.!#$%&'*+=?^_`{|}~-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}";
const LONG_RUN: &str = r"(?:[A-Za-z0-9_+=-]|\[redacted\])+";

/// A path inside quotes, spaces included, up to the quote that opened it.
fn quoted_path() -> String {
    ['"', '\'', '`']
        .map(|quote| {
            let start = format!(
                r"(?:\/[^{quote}\n\/]*\/|~[\\/]|file:\/\/|[A-Za-z]:[\\/]|\\\\|\[redacted\][\\/])"
            );
            format!(r"{quote}{start}[^{quote}\n]*{quote}")
        })
        .join("|")
}

pub(crate) fn without_quoted_paths(text: &str) -> Option<String> {
    replace(text, &quoted_path(), |found| {
        let quote = found.chars().next()?;
        Some(format!("{quote}{REDACTED}{quote}"))
    })
}

/// A path without quotes; the rest of its line goes with it.
pub(crate) fn path() -> String {
    let start = [
        r"\[redacted\](?=:\/\/|[\\/])(?::\/\/)?",
        r#"(?<![\w.:\/~-])\/[^\s\/\\"'\x60<>(){},;:|]+\/(?=\S)"#,
        r"(?<![\w~-])~[\\/]",
        r"\bfile:\/\/",
        r"\b[A-Za-z]:[\\/]",
        r"(?<![\w\\])\\\\[^\s\\/]+\\",
    ]
    .join("|");
    format!(r"(?:{start})[^\n]*")
}

fn entropy(value: &str) -> f64 {
    let mut counts = std::collections::BTreeMap::new();
    for found in value.chars() {
        *counts.entry(found).or_insert(0_u32) += 1;
    }
    let length = f64::from(u32::try_from(value.len()).unwrap_or(u32::MAX));
    counts
        .values()
        .map(|count| {
            let probability = f64::from(*count) / length;
            -probability * probability.log2()
        })
        .sum()
}

/// Long names of tools have few digits; keys, hashes and ids have many.
fn looks_random(value: &str) -> bool {
    value.chars().filter(char::is_ascii_digit).count() >= 2
        && value.chars().any(|c| c.is_ascii_alphabetic())
        && entropy(value) >= 3.5
}

/// `replaceAll` with what each match becomes.
fn replace(text: &str, pattern: &str, with: impl Fn(&str) -> Option<String>) -> Option<String> {
    let regex = Regex::with_flags(pattern, "u").ok()?;
    let mut result = String::new();
    let mut at = 0;
    for found in regex.find_iter(text) {
        let range = found.range();
        if let Some(new) = with(&text[range.clone()]) {
            result.push_str(&text[at..range.start]);
            result.push_str(&new);
            at = range.end;
        }
    }
    result.push_str(&text[at..]);
    Some(result)
}

/// Replaces the union of what the patterns match, so that overlaps go whole.
pub(crate) fn redact_all<'a>(
    text: &str,
    patterns: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<String> {
    let mut spans = Vec::new();
    for (pattern, flags) in patterns {
        let regex = Regex::with_flags(pattern, flags).ok()?;
        spans.extend(regex.find_iter(text).map(|found| found.range()));
    }
    spans.sort_by_key(|span| span.start);
    let mut result = String::new();
    let mut at = 0;
    for span in spans {
        if span.start < at {
            at = at.max(span.end);
            continue;
        }
        result.push_str(&text[at..span.start]);
        result.push_str(REDACTED);
        at = span.end;
    }
    result.push_str(&text[at..]);
    Some(result)
}

fn escape(value: &str) -> String {
    let mut escaped = String::new();
    for found in value.chars() {
        if r".*+?^${}()|[]\".contains(found) {
            escaped.push('\\');
        }
        escaped.push(found);
    }
    escaped
}

/// What is left of `text` in at most `most` characters, and whether any was cut.
pub fn scrub(text: &str, sensitive: &[String], most: usize) -> (String, bool) {
    // Bounds the work; the margin keeps a secret that crosses the cap whole.
    let mut characters = text.chars();
    let mut scrubbed: String = characters.by_ref().take(most * 4).collect();
    let next = characters.next();
    // No pattern saw the rest of the line the window cut, so none of it is kept.
    if next.is_some_and(|next| next != '\n') {
        let kept = scrubbed.rfind('\n').map_or(0, |at| at + 1);
        scrubbed.truncate(kept);
        scrubbed.push_str(REDACTED);
    }
    let mut patterns = vec![
        (CREDENTIAL_URL.to_owned(), "iu"),
        (TOKEN_PREFIX.to_owned(), "u"),
        (JWT.to_owned(), "u"),
        (EMAIL.to_owned(), "u"),
    ];
    let mut known: Vec<&str> = Vec::new();
    let values = sensitive.iter().map(|value| talia_prims::js::trim(value));
    let lines = values.filter(|value| value.encode_utf16().count() >= 3);
    for line in lines.flat_map(|value| value.split('\n')) {
        let line = talia_prims::js::trim(line);
        if !line.is_empty() && !known.contains(&line) {
            known.push(line);
        }
    }
    patterns.extend(known.into_iter().map(|value| {
        let pattern = format!("(?<![A-Za-z0-9_]){}(?![A-Za-z0-9_])", escape(value));
        (pattern, "u")
    }));
    // A pattern that does not compile must not let its text through.
    let patterns = patterns.iter().map(|(it, flags)| (it.as_str(), *flags));
    let done = redact_all(&scrubbed, patterns)
        .and_then(|text| without_quoted_paths(&text))
        .and_then(|text| replace(&text, &path(), |_| Some(REDACTED.to_owned())))
        .and_then(|text| {
            replace(&text, LONG_RUN, |run| {
                let secret = run.len() >= 32 && (run.contains(REDACTED) || looks_random(run));
                secret.then(|| REDACTED.to_owned())
            })
        });
    let Some(done) = done else {
        return (REDACTED.to_owned(), true);
    };
    let cut = next.is_some() || done.chars().count() > most;
    (done.chars().take(most).collect(), cut)
}

/// What the machine itself says of its user, which no report may hold.
pub fn machine() -> [String; 3] {
    let home = std::env::home_dir().unwrap_or_default();
    let home = home.to_string_lossy().into_owned();
    let user = std::env::var("USER").unwrap_or_default();
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname");
    #[cfg(target_os = "macos")]
    let host = host.or_else(|_| talia_mac::host_name());
    let host = host.unwrap_or_default();
    [home, user, host.trim().to_owned()]
}
