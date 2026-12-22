//! What a new project and a thread without one are named and start with
//! (`ManagedProjectFolders.ts`, `newProjectFolderName` in
//! `packages/shared/src/path.ts`).

use std::sync::LazyLock;

use regex::Regex;
use talia_git::fold_latin_diacritics;
use talia_prims::js;

fn pattern(source: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(source).unwrap()
}

static NOT_SLUG: LazyLock<Regex> = LazyLock::new(|| pattern("[^a-z0-9]+"));
static NOT_WORD: LazyLock<Regex> = LazyLock::new(|| pattern(r"[^\p{L}\p{N}]+"));
static WINDOWS_RESERVED: LazyLock<Regex> =
    LazyLock::new(|| pattern("^(con|prn|aux|nul|com[1-9]|lpt[1-9])$"));
static NO_IDENTITY: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)identity unknown|tell me who you are|no (name|email) was given")
});

const ICON_BACKGROUNDS: [&str; 15] = [
    "#dc2626", "#ea580c", "#d97706", "#16a34a", "#059669", "#0d9488", "#0891b2", "#0284c7",
    "#2563eb", "#4f46e5", "#7c3aed", "#9333ea", "#c026d3", "#db2777", "#e11d48",
];

fn lower(text: &str) -> String {
    fold_latin_diacritics(text).to_lowercase()
}

/// At most `length` of the ASCII `slug`, without a dash at the end.
fn cut(slug: &str, length: usize) -> &str {
    slug[..slug.len().min(length)].trim_end_matches('-')
}

/// The folder of a new project.
pub(crate) fn project_folder(name: &str) -> String {
    let lowered = lower(name);
    let slug = NOT_SLUG.replace_all(&lowered, "-");
    let slug = cut(slug.trim_start_matches('-'), 64);
    if slug.is_empty() {
        "project".to_owned()
    } else if WINDOWS_RESERVED.is_match(slug) {
        format!("{slug}-project")
    } else {
        slug.to_owned()
    }
}

/// The words a thread's folder is named after.
pub(crate) fn folder_words(text: &str) -> String {
    let lowered = lower(text);
    let words: Vec<&str> = NOT_SLUG
        .split(&lowered)
        .filter(|word| !word.is_empty())
        .take(5)
        .collect();
    cut(&words.join("-"), 48).to_owned()
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The icon of a new project: its initials on a colour of its name.
pub(crate) fn icon_svg(name: &str) -> String {
    let initials: String = NOT_WORD
        .split(name)
        .filter(|word| !word.is_empty())
        .take(2)
        .filter_map(|word| word.chars().next())
        .collect();
    let initials = js::to_upper_case(&initials);
    let initials = if initials.is_empty() {
        js::trim(name)
            .chars()
            .next()
            .map_or_else(|| "?".to_owned(), String::from)
    } else {
        initials
    };
    let hash = name.chars().fold(0_u32, |hash, letter| {
        hash.wrapping_mul(31).wrapping_add(u32::from(letter))
    });
    let background = ICON_BACKGROUNDS[hash as usize % ICON_BACKGROUNDS.len()];
    let size = if initials.encode_utf16().count() > 1 {
        26
    } else {
        32
    };
    let initials = escape_xml(&initials);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 64\">\n  \
         <rect width=\"64\" height=\"64\" rx=\"14\" fill=\"{background}\"/>\n  \
         <text x=\"32\" y=\"32\" dy=\"0.35em\" text-anchor=\"middle\" \
         font-family=\"ui-sans-serif, system-ui, -apple-system, sans-serif\" \
         font-size=\"{size}\" font-weight=\"600\" fill=\"#ffffff\">{initials}</text>\n</svg>\n"
    )
}

/// The README of a new project.
pub(crate) fn readme(name: &str) -> String {
    format!(
        "<img src=\"assets/icon.svg\" width=\"64\" height=\"64\" alt=\"\">\n\n# {name}\n\n\
         Created in [T3 Code](https://t3.codes).\n"
    )
}

/// Why the first commit was not made, from what git wrote.
pub(crate) fn commit_failure(stderr: &str) -> String {
    if NO_IDENTITY.is_match(stderr) {
        return "Git has no name or email on this machine. Set user.name and user.email, then \
                commit."
            .to_owned();
    }
    stderr
        .split('\n')
        .map(js::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("Git could not make the first commit.")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::commit_failure;

    #[test]
    fn a_refused_first_commit_is_explained_as_upstream_does() -> anyhow::Result<()> {
        let recorded: Value = serde_json::from_str(include_str!("../tests/fixtures/managed.json"))?;
        let cases: Vec<&Value> = recorded["named"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|case| case["world"]["commit"].is_string())
            .collect();
        assert_eq!(cases.len(), 4);
        for case in cases {
            let stderr = case["world"]["commit"].as_str().unwrap_or_default();
            let expected = &case["value"]["success"]["commitError"];
            assert_eq!(Value::from(commit_failure(stderr)), *expected, "{stderr:?}");
        }
        Ok(())
    }
}
