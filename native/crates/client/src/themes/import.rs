//! Themes brought from files and from what was pasted (`ThemeImportDialog.tsx`,
//! `vscodeThemeImport.ts`): the text of one, and what becomes of several chosen at once.

use std::sync::OnceLock;

use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};
use regex::Regex;
use serde_json::{Map, Value, json};

use super::{
    LARGEST_FILE, Mode, Refused, Theme, id_from_name, is_reserved, parse_value, refused, vscode,
};

/// The longest name of a theme, as a browser counts.
const LONGEST_NAME: usize = 48;

/// The text of a theme, pasted or read from a file: one of the web app's or one of VS Code.
///
/// # Errors
/// In the web app's words, where the text is too long, is not JSON or is no theme. JSON nested
/// deeper than `serde_json` follows is not JSON.
pub fn parse_import(text: &str) -> Result<Theme, Refused> {
    let length = u64::try_from(text.len()).unwrap_or(u64::MAX);
    if let Some(words) = oversized(length) {
        return refused(words);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let not_json = || refused("That theme file is not valid JSON.");
    let loose = vscode::plain_json(text).and_then(|plain| serde_json::from_str(&plain).ok());
    let Some(value) = loose else {
        return not_json();
    };
    if vscode::is_theme(&value) {
        return vscode::parse(&value);
    }
    // A theme of the web app's own has no comments.
    match serde_json::from_str::<Value>(text) {
        Ok(value) => parse_value(&value),
        Err(_) => not_json(),
    }
}

/// Why a file of this many bytes is not read, where it is too long.
#[must_use]
pub fn oversized(bytes: u64) -> Option<String> {
    let most = u64::try_from(LARGEST_FILE).unwrap_or(u64::MAX);
    (bytes > most).then(|| {
        format!(
            "That file is {}. Theme files are only a few KB, so this one was not read (limit {}).",
            crate::attached::bytes(bytes),
            crate::attached::bytes(most),
        )
    })
}

fn pattern(cell: &'static OnceLock<Option<Regex>>, pattern: &str) -> Option<&'static Regex> {
    cell.get_or_init(|| Regex::new(pattern).ok()).as_ref()
}

fn replaced(cell: &'static OnceLock<Option<Regex>>, of: &str, text: &str, with: &str) -> String {
    match pattern(cell, of) {
        Some(regex) => regex.replace_all(text, with).into_owned(),
        None => text.to_owned(),
    }
}

/// A file's name as a theme's: `solar-light` is `Solar Light`.
#[must_use]
pub fn humanized(raw: &str) -> String {
    let trimmed = raw.trim();
    let separated = |one: char| matches!(one, '-' | '_' | '.');
    if trimmed.chars().any(char::is_whitespace) || !trimmed.contains(separated) {
        return trimmed.to_owned();
    }
    let words = trimmed.split(separated).filter(|word| !word.is_empty());
    let words: Vec<String> = words
        .map(|word| {
            let mut letters = word.chars();
            let first = letters.next().map(|one| one.to_uppercase().to_string());
            first.unwrap_or_default() + letters.as_str()
        })
        .collect();
    words.join(" ")
}

/// Whether a letter as a person sees it can end before `next`: not in front of a mark that sits on
/// the letter before it, nor inside a joined sign.
fn ends_before(before: char, next: char) -> bool {
    let kinds = CodePointMapData::<GeneralCategory>::new();
    let joiner = '\u{200d}';
    let region = |one: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&one);
    !(GeneralCategoryGroup::Mark.contains(kinds.get(next))
        || next == joiner
        || before == joiner
        || ('\u{1f3fb}'..='\u{1f3ff}').contains(&next)
        || region(before) && region(next))
}

/// Where the letters of a text end, as byte offsets.
fn letters(text: &str) -> Vec<usize> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut ends: Vec<usize> = (chars.windows(2))
        .filter(|pair| ends_before(pair[0].1, pair[1].1))
        .map(|pair| pair[1].0)
        .collect();
    if !text.is_empty() {
        ends.push(text.len());
    }
    ends
}

/// `truncateThemeName`: as many whole letters as a name holds.
#[must_use]
pub fn truncated_name(value: &str) -> &str {
    let fits = |end: &usize| value[..*end].encode_utf16().count() <= LONGEST_NAME;
    let end = letters(value).into_iter().take_while(fits).last();
    &value[..end.unwrap_or(0)]
}

/// `numberedThemeName`: the label with the suffix, shortened until both fit and the id ends in the
/// suffix's.
#[must_use]
pub fn numbered_name(label: &str, suffix: &str) -> String {
    let suffix_id = id_from_name(suffix);
    let ends = letters(label);
    for end in ends.into_iter().rev() {
        let stem = label[..end].trim_end();
        let name = format!("{stem}{suffix}");
        let id = id_from_name(&name);
        if name.encode_utf16().count() <= LONGEST_NAME
            && id.split('-').next_back() == Some(suffix_id.as_str())
            && id != id_from_name(stem)
        {
            return name;
        }
    }
    suffix.trim_start().to_owned()
}

/// `renameTheme`: a copy under a name and the id that makes. The package stays behind.
fn renamed(theme: &Theme, name: &str) -> Option<Theme> {
    let mut value = theme.value();
    let object = value.as_object_mut()?;
    object.shift_remove("id");
    object.shift_remove("collection");
    object.insert("name".to_owned(), json!(name));
    parse_value(&value).ok()
}

/// The copy that is kept beside an installed theme (`versionedCopy`): under its file's name where
/// that says something else, else under the first free number. None where there are too many.
#[must_use]
pub fn versioned_copy(theme: &Theme, file: Option<&str>, installed: &[Theme]) -> Option<Theme> {
    let free = |copy: &Theme| installed.iter().all(|one| one.id != copy.id);
    let from_file = file.map(|file| {
        let dot = file.rfind('.').filter(|at| at + 1 < file.len());
        humanized(&file[..dot.unwrap_or(file.len())])
    });
    let named = from_file.as_deref().and_then(|name| {
        let name = truncated_name(name).trim_end();
        let other = !name.is_empty() && name.to_lowercase() != theme.label.to_lowercase();
        let other = other && !is_reserved(&id_from_name(name));
        other.then(|| renamed(theme, name)).flatten().filter(free)
    });
    named.or_else(|| {
        (1..100).find_map(|copy| {
            let name = numbered_name(&theme.label, &format!(" ({copy})"));
            renamed(theme, &name).filter(free)
        })
    })
}

/// `resolveThemeLabelCollisions`: themes chosen together that would have one id are told apart, by
/// their file's name where that says more, else by a number.
#[must_use]
pub fn unclashed(themes: Vec<(Theme, Option<String>)>) -> Vec<Theme> {
    let count = |id: &str| themes.iter().filter(|(one, _)| one.id == id).count();
    let relabelled: Vec<Theme> = (themes.iter())
        .map(|(theme, source)| {
            if count(&theme.id) < 2 {
                return theme.clone();
            }
            let stem = source.as_deref().map(|source| {
                let dot = source.rfind('.').filter(|at| at + 1 < source.len());
                &source[..dot.unwrap_or(source.len())]
            });
            let from_file = stem.filter(|stem| !stem.is_empty()).map(humanized);
            from_file
                .filter(|name| name.to_lowercase() != theme.label.to_lowercase())
                .and_then(|name| renamed(theme, truncated_name(&name)))
                .unwrap_or_else(|| theme.clone())
        })
        .collect();
    let given: Vec<String> = relabelled.iter().map(|one| one.id.clone()).collect();
    let mut seen: Vec<String> = Vec::new();
    relabelled
        .into_iter()
        .map(|theme| {
            if !seen.contains(&theme.id) {
                seen.push(theme.id.clone());
                return theme;
            }
            let numbered = (2..100).find_map(|suffix| {
                let name = numbered_name(&theme.label, &format!(" {suffix}"));
                renamed(&theme, truncated_name(&name))
                    .filter(|one| !given.contains(&one.id) && !seen.contains(&one.id))
            });
            match numbered {
                Some(numbered) => {
                    seen.push(numbered.id.clone());
                    numbered
                }
                None => theme,
            }
        })
        .collect()
}

/// A label without the words "light" and "dark".
fn without_appearance(label: &str) -> String {
    static WORDS: OnceLock<Option<Regex>> = OnceLock::new();
    static EMPTY: OnceLock<Option<Regex>> = OnceLock::new();
    static OPENED: OnceLock<Option<Regex>> = OnceLock::new();
    static CLOSED: OnceLock<Option<Regex>> = OnceLock::new();
    static SPACES: OnceLock<Option<Regex>> = OnceLock::new();
    static ENDS: OnceLock<Option<Regex>> = OnceLock::new();
    let stripped = replaced(&WORDS, r"(?-u:\b)(?i-u:light|dark)(?-u:\b)", label, " ");
    if stripped == label {
        return stripped;
    }
    let stripped = replaced(&EMPTY, r"\(\s*\)|\[\s*\]", &stripped, " ");
    let stripped = replaced(&OPENED, r"([(\[])\s+", &stripped, "$1");
    let stripped = replaced(&CLOSED, r"\s+([)\]])", &stripped, "$1");
    let stripped = replaced(&SPACES, r"\s+", &stripped, " ");
    let ends = r"^[\s\-–—:/|·•]+|[\s\-–—:/|·•]+$";
    replaced(&ENDS, ends, &stripped, "")
}

/// The id a pair is given, from its light and its dark theme.
pub(super) type PairedId<'a> = Option<&'a dyn Fn(&Theme, &Theme) -> String>;

/// The one theme of a light and a dark one.
fn joined(name: &str, light: &Theme, dark: &Theme, id: PairedId<'_>) -> Option<Theme> {
    let generated = id_from_name(name);
    let mut syntax = Map::new();
    for theme in [light, dark] {
        if let Some(styles) = theme.syntax.as_ref().and_then(Value::as_object) {
            syntax.extend(styles.clone());
        }
    }
    let mut file = json!({
        "version": 1,
        "name": name,
        "appearance": "light",
        "colors": light.value()["colors"],
        "variants": {"dark": dark.value()["colors"]},
        "syntax": syntax,
    });
    let object = file.as_object_mut()?;
    if let Some(id) = id {
        object.insert("id".to_owned(), json!(id(light, dark)));
    } else if is_reserved(&generated) {
        object.insert("id".to_owned(), json!(format!("{generated}-vscode")));
    }
    if let Some(css) = light.css.as_ref().or(dark.css.as_ref()) {
        object.insert("css".to_owned(), json!(css));
    }
    parse_value(&file).ok()
}

/// `pairVsCodeThemes`: a light and a dark theme whose names differ in that word only are one.
#[must_use]
pub fn paired(themes: Vec<Theme>) -> Vec<Theme> {
    paired_with(themes, None)
}

pub(super) fn paired_with(themes: Vec<Theme>, id: PairedId<'_>) -> Vec<Theme> {
    static LETTERS: OnceLock<Option<Regex>> = OnceLock::new();
    let named =
        |key: &str| pattern(&LETTERS, r"[\p{L}\p{N}]").is_some_and(|regex| regex.is_match(key));
    let mut groups: Vec<(String, Vec<(usize, Theme)>)> = Vec::new();
    let mut result: Vec<(usize, Theme)> = Vec::new();
    for (order, theme) in themes.into_iter().enumerate() {
        let key = without_appearance(&theme.label);
        if theme.variant.is_some() || key == theme.label || !named(&key) {
            result.push((order, theme));
            continue;
        }
        match groups.iter_mut().find(|(one, _)| *one == key) {
            Some((_, group)) => group.push((order, theme)),
            None => groups.push((key, vec![(order, theme)])),
        }
    }

    // Two left alone share a group across letter case where no third folds to the same name.
    let lone: Vec<String> = (groups.iter())
        .filter(|(_, group)| group.len() == 1)
        .map(|(key, _)| key.clone())
        .collect();
    let folded = |key: &str| key.to_lowercase();
    for (at, first) in lone.iter().enumerate() {
        let same: Vec<&String> = (lone.iter())
            .filter(|one| folded(one) == folded(first))
            .collect();
        if same.len() != 2 || lone[..at].iter().any(|one| folded(one) == folded(first)) {
            continue;
        }
        let second = same[1].clone();
        if let Some(from) = groups.iter().position(|(key, _)| *key == second) {
            let (_, moved) = groups.remove(from);
            if let Some((_, group)) = groups.iter_mut().find(|(key, _)| key == first) {
                group.extend(moved);
            }
        }
    }

    for (key, group) in groups {
        let of = |mode: Mode| {
            let found = group.iter().find(|(_, theme)| theme.appearance == mode);
            found.map(|(_, theme)| theme)
        };
        let pair = match (of(Mode::Light), of(Mode::Dark)) {
            // One style sheet serves both, so two that differ keep their themes apart.
            (Some(light), Some(dark))
                if group.len() == 2
                    && (light.css.is_none() || dark.css.is_none() || light.css == dark.css) =>
            {
                joined(&key, light, dark, id)
            }
            _ => None,
        };
        let first = group.iter().map(|(order, _)| *order).min().unwrap_or(0);
        match pair {
            Some(theme) => result.push((first, theme)),
            None => result.extend(group),
        }
    }
    result.sort_by_key(|(order, _)| *order);
    result.into_iter().map(|(_, theme)| theme).collect()
}
