//! A project's icon: what was chosen for it (`ProjectIconOverride`), what stands for a name
//! where nothing was (`deriveProjectIdentity`), and what the picker accepts.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use super::offered::COLORS;
use crate::Call;

/// What a project chose as its icon, without a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chosen {
    Lucide { name: String, color: String },
    Emoji(String),
    Monogram { text: String, color: String },
}

impl Chosen {
    /// The wire's value; none for what a newer server knows and this app does not.
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        let word = |key: &str| value[key].as_str().map(str::to_owned);
        match value["kind"].as_str()? {
            "lucide" => {
                let color = word("color")?;
                // Older lists kept a monogram beside the icon.
                let letters = word("monogramText").or_else(|| word("monogram"));
                match letters {
                    Some(text) => Some(Self::Monogram { text, color }),
                    None => Some(Self::Lucide {
                        name: word("name")?,
                        color,
                    }),
                }
            }
            "emoji" => word("emoji").map(Self::Emoji),
            "monogram" => Some(Self::Monogram {
                text: word("text")?,
                color: word("color")?,
            }),
            _ => None,
        }
    }

    #[must_use]
    pub fn value(&self) -> Value {
        match self {
            Self::Lucide { name, color } => {
                json!({"kind": "lucide", "name": name, "color": color})
            }
            Self::Emoji(emoji) => json!({"kind": "emoji", "emoji": emoji}),
            Self::Monogram { text, color } => {
                json!({"kind": "monogram", "text": text, "color": color})
            }
        }
    }
}

fn pattern(written: &str) -> Regex {
    #[expect(clippy::expect_used, reason = "the patterns are written here")]
    Regex::new(written).expect("a pattern")
}

static WORD: LazyLock<Regex> = LazyLock::new(|| pattern(r"[\p{L}\p{N}][\p{L}\p{N}\p{M}]*"));
static GLYPH: LazyLock<Regex> = LazyLock::new(|| pattern(r"\P{M}\p{M}*"));
/// One of these scripts' characters already reads as a mark of its own.
static SINGLE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}\p{scx=Hangul}]"));
static DIGIT: LazyLock<Regex> = LazyLock::new(|| pattern(r"\p{N}"));
static PICTURE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\p{Extended_Pictographic}"));
static FLAG: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\p{Regional_Indicator}{2}"));
static KEYCAP: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[#*0-9]\x{FE0F}?\x{20E3}"));
static LETTERS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[\p{L}\p{N}][\p{L}\p{N}\p{M}\x{200C}\x{200D}]*$"));

fn glyphs(word: &str) -> Vec<&str> {
    GLYPH.find_iter(word).map(|one| one.as_str()).collect()
}

/// `glyph` in capitals, one letter for a slot (`ß` is one `S`).
fn initial(glyph: &str) -> String {
    let capitals = glyph.to_uppercase();
    let first = glyphs(&capitals).first().copied();
    first.unwrap_or(glyph).to_owned()
}

/// The two letters that stand for a name (`projectMonogram`). Scripts that join consonants are
/// counted by their marks only, not by their conjuncts.
#[must_use]
pub fn monogram(name: &str) -> String {
    let words: Vec<&str> = WORD
        .find_iter(name.trim())
        .map(|one| one.as_str())
        .collect();
    let Some(first_word) = words.first() else {
        return "PR".to_owned();
    };
    let own = glyphs(first_word);
    let first = own.first().copied().unwrap_or("P");
    if SINGLE.is_match(first) {
        return first.to_owned();
    }
    let second = own
        .iter()
        .skip(1)
        .find(|glyph| DIGIT.is_match(glyph))
        .copied()
        .or_else(|| {
            if words.len() > 1 {
                words.last().and_then(|word| glyphs(word).first().copied())
            } else {
                own.last().copied()
            }
        })
        .unwrap_or(first);
    format!("{}{}", initial(first), initial(second))
}

/// The colour that stands for a name (`projectColor`).
#[must_use]
pub fn color(name: &str) -> &'static str {
    let lower = name.trim().to_lowercase();
    let seed = if lower.is_empty() { "project" } else { &lower };
    let index = seed.chars().fold(0, |index, glyph| {
        (index * 31 + glyph as usize) % COLORS.len()
    });
    COLORS[index].0
}

/// Whether `text` can be a monogram: one or two letters or numbers.
#[must_use]
pub fn valid_monogram(text: &str) -> bool {
    LETTERS.is_match(text) && text.len() <= 32 && glyphs(text).len() <= 2
}

/// The first emoji of what was pasted (`firstEmoji`).
#[must_use]
pub fn first_emoji(value: &str) -> Option<String> {
    let value = value.trim();
    if let Some(found) = FLAG.find(value).or_else(|| KEYCAP.find(value)) {
        return Some(found.as_str().to_owned());
    }
    let mut chars = value.chars().peekable();
    let first = chars.next()?;
    if !PICTURE.is_match(first.encode_utf8(&mut [0; 4])) {
        return None;
    }
    let mut emoji = first.to_string();
    while let Some(&next) = chars.peek() {
        match next {
            // Presentation, skin tone, and the tags of a flag.
            '\u{FE0F}' | '\u{FE0E}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}' => {
                emoji.push(next);
                chars.next();
            }
            // A joiner, and what it joins.
            '\u{200D}' => {
                chars.next();
                if let Some(joined) = chars.next() {
                    emoji.push(next);
                    emoji.push(joined);
                }
            }
            _ => break,
        }
    }
    Some(emoji)
}

/// The names a written filter finds among `names`, the exact one first (`searchIconNames`); none
/// for an empty filter.
#[must_use]
pub fn search<'a>(names: impl IntoIterator<Item = &'a str>, query: &str) -> Option<Vec<&'a str>> {
    const LIMIT: usize = 60;
    let lower = query.trim().to_lowercase();
    let filter = lower.split_whitespace().collect::<Vec<_>>().join("-");
    if filter.is_empty() {
        return None;
    }
    let names: Vec<&str> = names.into_iter().collect();
    let mut matches: Vec<&str> = names.iter().copied().filter(|one| *one == filter).collect();
    matches.truncate(1);
    for name in names {
        if matches.len() == LIMIT {
            break;
        }
        if name != filter && name.contains(&filter) {
            matches.push(name);
        }
    }
    Some(matches)
}

/// The icon a project has when nothing was chosen; a folder without a project has one of its own
/// (`defaultProjectIcon`).
#[must_use]
pub fn unchosen(scratch: bool) -> Option<Chosen> {
    scratch.then(|| Chosen::Lucide {
        name: "message-square-dashed".to_owned(),
        color: "gray".to_owned(),
    })
}

/// Gives a project an icon, a picture, or neither (`project.update`).
#[must_use]
pub fn update(command: &str, project: &str, picture: Option<&str>, icon: Option<&Value>) -> Call {
    let payload = json!({
        "type": "project.update", "commandId": command, "projectId": project,
        "faviconPath": picture, "projectIcon": icon,
    });
    Call::change("projects.mutate", payload)
}

/// Gives a project a picture that was uploaded to the server, which keeps it (`faviconUpload`,
/// talia's own).
#[must_use]
pub fn update_with_upload(command: &str, project: &str, upload: &str) -> Call {
    let payload = json!({
        "type": "project.update", "commandId": command, "projectId": project,
        "projectIcon": null, "faviconUpload": upload,
    });
    Call::change("projects.mutate", payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded() -> Value {
        let written = include_str!("../../tests/upstream/expected/project_icons.json");
        serde_json::from_str(written).expect("json")
    }

    #[test]
    fn a_name_has_the_letters_and_colour_the_web_app_gives_it() {
        for one in recorded()["identity"].as_array().expect("names") {
            let name = one["name"].as_str().expect("a name");
            assert_eq!(monogram(name), one["monogram"], "{name}");
            assert_eq!(color(name), one["color"], "{name}");
        }
    }

    #[test]
    fn the_search_finds_what_the_web_apps_does() {
        let recorded = recorded();
        let names: Vec<&str> = recorded["names"]
            .as_array()
            .expect("names")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for one in recorded["search"].as_array().expect("queries") {
            let query = one["query"].as_str().expect("a query");
            let found = search(names.iter().copied(), query);
            assert_eq!(json!(found), one["found"], "{query}");
        }
    }

    #[test]
    fn the_wire_is_read_and_written() {
        let written = json!({"kind": "monogram", "text": "LH", "color": "teal"});
        let read = Chosen::read(&written).expect("a monogram");
        assert_eq!(read.value(), written);
        let old = json!({"kind": "lucide", "name": "cog", "color": "red", "monogram": "A"});
        assert!(matches!(Chosen::read(&old), Some(Chosen::Monogram { .. })));
        assert_eq!(Chosen::read(&json!({"kind": "later"})), None);
        let call = update("c", "p", None, None);
        assert_eq!(call.payload["faviconPath"], Value::Null);
        assert_eq!(call.payload["projectIcon"], Value::Null);
    }

    #[test]
    fn one_emoji_and_two_letters_are_taken() {
        assert_eq!(first_emoji("  🚀 go").as_deref(), Some("🚀"));
        assert_eq!(first_emoji("👩🏽‍💻x").as_deref(), Some("👩🏽‍💻"));
        assert_eq!(first_emoji("🇳🇴").as_deref(), Some("🇳🇴"));
        assert_eq!(first_emoji("1️⃣").as_deref(), Some("1️⃣"));
        assert_eq!(first_emoji("lamp"), None);
        assert!(valid_monogram("AB") && valid_monogram("É2"));
        assert!(!valid_monogram("ABC") && !valid_monogram("") && !valid_monogram("-A"));
    }
}
