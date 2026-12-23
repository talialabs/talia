//! Branch names, as `packages/shared/src/git.ts` makes them.

use std::collections::HashSet;

use icu_normalizer::DecomposingNormalizerBorrowed;

use talia_prims::js::{is_js_whitespace as is_js_space, trim as js_trim};

const WORKTREE_BRANCH_PREFIX: &str = "t3";
const FALLBACK_FRAGMENT: &str = "update";
const FRAGMENT_MAX_LENGTH: usize = 64;

/// How generated branch names are made (the `branchNamingMode` setting).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchNaming<'a> {
    Semantic,
    Static { prefix: &'a str },
    Custom,
}

/// Folds accented Latin letters to ASCII; other scripts pass through.
pub fn fold_latin_diacritics(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    // Letters NFKD leaves whole, or splits with a spacing mark.
    let mut folded = String::with_capacity(text.len());
    for letter in text.chars() {
        let replacement = match letter {
            'Ŀ' => "L",
            'ŀ' | 'ł' => "l",
            'ŉ' | 'ŋ' => "n",
            'Đ' | 'Ð' => "D",
            'đ' | 'ð' => "d",
            'ß' => "ss",
            'ẞ' => "SS",
            'Ł' => "L",
            'Ø' => "O",
            'ø' => "o",
            'Æ' => "AE",
            'æ' => "ae",
            'Œ' => "OE",
            'œ' => "oe",
            'Þ' => "TH",
            'þ' => "th",
            'Ħ' => "H",
            'ħ' => "h",
            'ı' => "i",
            'ĸ' => "q",
            'Ŋ' => "N",
            'Ŧ' => "T",
            'ŧ' => "t",
            other => {
                folded.push(other);
                continue;
            }
        };
        folded.push_str(replacement);
    }
    DecomposingNormalizerBorrowed::new_nfkd()
        .normalize(&folded)
        .chars()
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
        .collect()
}

/// Replaces each run of characters that `matches` with one `with`.
fn replace_runs(text: &str, matches: impl Fn(char) -> bool, with: char) -> String {
    let mut result = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        if !matches(c) {
            result.push(c);
            in_run = false;
        } else if !in_run {
            result.push(with);
            in_run = true;
        }
    }
    result
}

pub fn sanitize_branch_fragment(raw: &str) -> String {
    let folded = fold_latin_diacritics(raw);
    let mut lowered = js_trim(&folded).to_lowercase();
    lowered.retain(|c| !matches!(c, '\'' | '"' | '`'));
    let normalized = lowered.trim_matches(|c| matches!(c, '.' | '/' | '_' | '-') || is_js_space(c));

    let allowed = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '/' | '_' | '-');
    let fragment = replace_runs(normalized, |c| !allowed(c), '-');
    let fragment = replace_runs(&fragment, |c| c == '/', '/');
    let fragment = replace_runs(&fragment, |c| c == '-', '-');
    let punctuation = ['.', '/', '_', '-'];
    // Only ASCII is left, so bytes are characters.
    let fragment = fragment.trim_matches(punctuation);
    let fragment = &fragment[..fragment.len().min(FRAGMENT_MAX_LENGTH)];
    let fragment = fragment.trim_end_matches(punctuation);
    if fragment.is_empty() {
        FALLBACK_FRAGMENT.to_owned()
    } else {
        fragment.to_owned()
    }
}

/// The branch for a generated name.
pub fn format_generated_branch_name(raw: &str, naming: BranchNaming<'_>) -> String {
    let BranchNaming::Static { prefix } = naming else {
        return match naming {
            BranchNaming::Custom => js_trim(raw).to_owned(),
            _ => sanitize_branch_fragment(raw),
        };
    };
    let branch = sanitize_branch_fragment(raw);
    let prefix = prefix
        .split('/')
        .map(|part| {
            let part = replace_runs(
                part,
                |c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                '-',
            );
            replace_runs(&part, |c| c == '-', '-')
                .trim_matches('-')
                .to_owned()
        })
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    if prefix.is_empty() {
        branch
    } else {
        format!("{prefix}/{branch}")
    }
}

pub fn sanitize_feature_branch_name(raw: &str) -> String {
    let sanitized = sanitize_branch_fragment(raw);
    if sanitized.contains('/') {
        sanitized
    } else {
        format!("feature/{sanitized}")
    }
}

/// A feature branch no existing branch blocks, suffixing segment by segment.
pub fn resolve_auto_feature_branch_name(existing: &[String], preferred: Option<&str>) -> String {
    let preferred = preferred.map(js_trim).filter(|p| !p.is_empty());
    let wanted = sanitize_feature_branch_name(preferred.unwrap_or("feature/update"));
    let existing: HashSet<String> = existing.iter().map(|name| name.to_lowercase()).collect();
    let parts: Vec<&str> = wanted.split('/').collect();
    let mut resolved = String::new();
    for (index, part) in parts.iter().enumerate() {
        let base = if resolved.is_empty() {
            (*part).to_owned()
        } else {
            format!("{resolved}/{part}")
        };
        // Only the last segment is a ref itself, which refs under it block.
        let nested: HashSet<&str> = if index == parts.len() - 1 {
            existing
                .iter()
                .filter(|name| name.starts_with(&base))
                .filter_map(|name| {
                    let slash = name.get(base.len()..)?.find('/')?;
                    name.get(..base.len() + slash)
                })
                .collect()
        } else {
            HashSet::new()
        };
        let mut candidate = base.clone();
        let mut suffix = 2;
        while existing.contains(&candidate) || nested.contains(candidate.as_str()) {
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        resolved = candidate;
    }
    resolved
}

/// The local branch a remote ref such as `origin/main` would become.
pub fn local_branch_name_from_remote_ref(branch: &str, remote: Option<&str>) -> String {
    if let Some(rest) = remote
        .filter(|remote| !remote.is_empty())
        .and_then(|remote| branch.strip_prefix(remote)?.strip_prefix('/'))
    {
        return rest.to_owned();
    }
    match branch.split_once('/') {
        Some((first, rest)) if !first.is_empty() && !rest.is_empty() => rest.to_owned(),
        _ => branch.to_owned(),
    }
}

/// The name a new thread's worktree branch has until it is renamed, from
/// random hex.
pub fn temporary_worktree_branch_name(random_hex: &str) -> String {
    let token: String = random_hex
        .to_lowercase()
        .chars()
        .filter(|c| matches!(c, '0'..='9' | 'a'..='f'))
        .take(8)
        .collect();
    format!("{WORKTREE_BRANCH_PREFIX}/{token}")
}

fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn is_uuid_v4(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    let lengths = [8, 4, 4, 4, 12];
    groups.len() == lengths.len()
        && groups.iter().zip(lengths).all(|(g, n)| is_hex(g, n))
        && groups[2].starts_with('4')
        && groups[3].starts_with(['8', '9', 'a', 'b'])
}

/// Whether a branch still carries a temporary name, current or old.
pub fn is_temporary_worktree_branch(name: &str) -> bool {
    let name = js_trim(name).to_lowercase();
    let after = |prefix: &str| name.strip_prefix(prefix)?.strip_prefix(['-', '/']);
    after(WORKTREE_BRANCH_PREFIX).is_some_and(|token| is_hex(token, 8))
        || after("t3code").is_some_and(|token| is_hex(token, 8))
        || name.strip_prefix("t3code/").is_some_and(is_uuid_v4)
}

/// The flat form of a temporary name, for when a branch `t3` blocks `t3/…`.
pub fn flatten_temporary_worktree_branch_name(name: &str) -> String {
    let normalized = js_trim(name).to_lowercase();
    let start = normalized.find(['-', '/']).map_or(0, |i| i + 1);
    let token: String = normalized[start..].chars().take(8).collect();
    format!("{WORKTREE_BRANCH_PREFIX}-{token}")
}

/// Whether a worktree's lock reason is the one written while creating it.
pub(crate) fn is_creation_lock_reason(reason: &str) -> bool {
    reason.strip_prefix("t3-create-").is_some_and(is_uuid_v4)
}
