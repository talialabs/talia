//! A group's icon (`ProjectIconOverride`) and what the web app's picker for one does
//! (`ProjectIconPickerDialog.tsx`, `projectIconOptions.ts`): an icon by name in a colour, an emoji,
//! or one or two letters in a colour. `lucide.tsv` and `picker.json` are made from the web app's
//! commit by `tests/upstream/group_icons.mjs`.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

/// How many names a search finds (`ICON_SEARCH_LIMIT`).
const FOUND_MAX: usize = 60;

/// The icon a draft starts with.
const FIRST: &str = "folder-code";

#[derive(Clone, Debug, Deserialize)]
pub struct Section {
    pub label: String,
    pub icons: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Emoji {
    pub emoji: String,
    pub label: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Emojis {
    pub label: String,
    pub emojis: Vec<Emoji>,
}

/// What the picker offers.
#[derive(Debug, Deserialize)]
pub struct Picker {
    /// Each colour's name on the wire and in words, and its middle shade, in the web app's order.
    pub colors: Vec<(String, String, String)>,
    pub sections: Vec<Section>,
    pub emojis: Vec<Emojis>,
}

#[must_use]
pub fn picker() -> &'static Picker {
    static PICKER: LazyLock<Picker> = LazyLock::new(|| {
        serde_json::from_str(include_str!("picker.json")).unwrap_or_else(|_| Picker {
            colors: Vec::new(),
            sections: Vec::new(),
            emojis: Vec::new(),
        })
    });
    &PICKER
}

/// Where a colour stands among the eighteen; blue for a name that is none of them.
#[must_use]
pub fn color_index(color: &str) -> usize {
    let at = |name: &str| picker().colors.iter().position(|it| it.0 == name);
    at(color).or_else(|| at("blue")).unwrap_or(0)
}

struct Drawings {
    names: Vec<&'static str>,
    bodies: HashMap<&'static str, (&'static str, &'static str)>,
    old: HashMap<&'static str, &'static str>,
}

static DRAWINGS: LazyLock<Drawings> = LazyLock::new(|| {
    let mut drawings = Drawings {
        names: Vec::new(),
        bodies: HashMap::new(),
        old: HashMap::new(),
    };
    for line in include_str!("lucide.tsv").lines() {
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        match name.strip_prefix('=') {
            Some(old) => {
                drawings.old.insert(old, rest);
            }
            None => {
                drawings.names.push(name);
                drawings.bodies.insert(name, (name, rest));
            }
        }
    }
    drawings
});

/// `toPascalName`.
fn pascal(name: &str) -> String {
    name.split('-')
        .flat_map(|part| {
            let mut letters = part.chars();
            let first = letters.next().map(|c| c.to_ascii_uppercase());
            first.into_iter().chain(letters)
        })
        .collect()
}

/// The drawing of an icon on a square of 24, with the name it goes by. A name the web app would not
/// draw gives none.
#[must_use]
pub fn drawing(name: &str) -> Option<(&'static str, &'static str)> {
    let drawings = &*DRAWINGS;
    if let Some(&found) = drawings.bodies.get(name) {
        return Some(found);
    }
    let is = drawings.old.get(pascal(name).as_str())?;
    drawings.bodies.get(is).copied()
}

/// `searchIconNames` over every icon: the exact name first, then the names that hold it. None for
/// an empty search.
#[must_use]
pub fn search(query: &str) -> Option<Vec<&'static str>> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let filter = words.join("-");
    if filter.is_empty() {
        return None;
    }
    let names = &DRAWINGS.names;
    let mut found: Vec<&str> = names.iter().copied().filter(|&it| it == filter).collect();
    let more = names.iter().copied();
    let more = more.filter(|it| *it != filter && it.contains(&filter));
    found.extend(more.take(FOUND_MAX.saturating_sub(found.len())));
    Some(found)
}

/// The first emoji of what was typed (`firstEmoji`), if it starts with one.
#[must_use]
pub fn first_emoji(typed: &str) -> Option<&str> {
    static EMOJI: LazyLock<Option<Regex>> = LazyLock::new(|| {
        let one = r"\p{Extended_Pictographic}[\x{fe0f}\x{fe0e}\p{Emoji_Modifier}\p{M}\x{e0020}-\x{e007f}]*";
        let flag = r"\p{Regional_Indicator}{2}";
        let keycap = r"[#*0-9]\x{fe0f}?\x{20e3}";
        Regex::new(&format!(r"^(?:{flag}|{keycap}|{one}(?:\x{{200d}}{one})*)")).ok()
    });
    let found = EMOJI.as_ref()?.find(typed.trim())?;
    Some(found.as_str())
}

/// Typed letters as a monogram keeps them: one or two letters or numbers, in capitals. Marks and
/// joiners ride on the letter before them.
#[must_use]
pub fn letters(typed: &str) -> Option<String> {
    static LETTERS: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}][\p{L}\p{N}\p{M}\x{200c}\x{200d}]*$").ok());
    static BASES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]").ok());
    let text = icu_normalizer::ComposingNormalizerBorrowed::new_nfkc()
        .normalize(typed)
        .trim()
        .to_uppercase();
    let fits = text.encode_utf16().count() <= 32
        && LETTERS.as_ref()?.is_match(&text)
        && BASES.as_ref()?.find_iter(&text).count() <= 2;
    fits.then_some(text)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Lucide,
    Emoji,
    Monogram,
}

/// An icon as a thread's group carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Icon<'a> {
    Lucide { name: &'a str, color: &'a str },
    Emoji(&'a str),
    Monogram { text: &'a str, color: &'a str },
}

impl<'a> Icon<'a> {
    #[must_use]
    pub fn of(value: &'a Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str();
        match text("kind")? {
            "lucide" => Some(Self::Lucide {
                name: text("name")?,
                color: text("color")?,
            }),
            "emoji" => Some(Self::Emoji(text("emoji")?)),
            "monogram" => Some(Self::Monogram {
                text: text("text")?,
                color: text("color")?,
            }),
            _ => None,
        }
    }

    /// The colour behind the group (`groupIconColor`): an emoji has none.
    #[must_use]
    pub fn color(&self) -> Option<&'a str> {
        match self {
            Self::Lucide { color, .. } | Self::Monogram { color, .. } => Some(color),
            Self::Emoji(_) => None,
        }
    }
}

/// What the picker holds while it is open (`ProjectIconDraft`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub kind: Kind,
    pub name: String,
    pub color: String,
    pub letters: String,
    pub emoji: String,
}

impl Draft {
    /// `initialProjectIconDraft`. `color` and `letters` are what the group's name gives
    /// (`deriveProjectIdentity`).
    #[must_use]
    pub fn new(current: Option<&Value>, color: usize, letters: String) -> Self {
        let colors = &picker().colors;
        let mut draft = Self {
            kind: Kind::Lucide,
            name: FIRST.to_owned(),
            color: colors
                .get(color)
                .map_or_else(String::new, |it| it.0.clone()),
            letters,
            emoji: "💻".to_owned(),
        };
        match current.and_then(Icon::of) {
            Some(Icon::Lucide { name, color }) => {
                draft.name = name.to_owned();
                draft.color = color.to_owned();
            }
            Some(Icon::Emoji(emoji)) => {
                draft.kind = Kind::Emoji;
                draft.emoji = emoji.to_owned();
            }
            Some(Icon::Monogram { text, color }) => {
                draft.kind = Kind::Monogram;
                draft.letters = text.to_owned();
                draft.color = color.to_owned();
            }
            None => {}
        }
        draft
    }

    /// `projectIconFromDraft`: none while the letters or the emoji are not right yet.
    #[must_use]
    pub fn icon(&self) -> Option<Value> {
        match self.kind {
            Kind::Lucide => Some(json!({"kind": "lucide", "name": self.name, "color": self.color})),
            Kind::Emoji => {
                first_emoji(&self.emoji).map(|emoji| json!({"kind": "emoji", "emoji": emoji}))
            }
            Kind::Monogram => letters(&self.letters)
                .map(|text| json!({"kind": "monogram", "text": text, "color": self.color})),
        }
    }
}
