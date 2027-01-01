//! The web app's themes: the built-in ones, a theme file in its format (`themeFile.ts`), and those
//! this device installed.
//!
//! A theme file is a stranger's: its size and depth are bounded and its form is checked. Nothing in
//! it is followed: no path and no address. A style sheet is text the app keeps and writes back, as
//! the web app would, and never applies.

pub mod color;
mod derive;
mod import;
pub mod open_vsx;
mod published;
mod vscode;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use icu_normalizer::ComposingNormalizerBorrowed;
use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup, Script};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::preferences::Device;

pub use derive::{changed, contrast, seen};
pub use import::{
    humanized, numbered_name, oversized, paired, parse_import, truncated_name, unclashed,
    versioned_copy,
};
pub use published::{Defaults, PUBLISHED, published, to_keep};

/// Where this device keeps the themes it installed, and which one each appearance has.
pub const LIBRARY: &str = "themes";
pub const LIGHT: &str = "themeLight";
pub const DARK: &str = "themeDark";

/// A theme file is a few KB; a longer one is not read.
pub const LARGEST_FILE: usize = 256 * 1024;
/// No device keeps more.
pub const MOST_THEMES: usize = 100;
const LONGEST_CSS: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

impl Mode {
    pub const BOTH: [Self; 2] = [Self::Light, Self::Dark];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    fn read(value: &str) -> Option<Self> {
        Self::BOTH.into_iter().find(|one| one.name() == value)
    }
}

/// What the app ships, generated from the web app's source (`tests/upstream/themes.mjs`).
#[derive(Deserialize)]
struct Shipped {
    roles: Vec<String>,
    reserved: Vec<String>,
    themes: Vec<ShippedTheme>,
    stock: ShippedStock,
}

#[derive(Deserialize)]
struct ShippedTheme {
    id: String,
    label: String,
    appearance: String,
    colors: Vec<String>,
    #[serde(default)]
    variants: std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct ShippedStock {
    light: Vec<String>,
    dark: Vec<String>,
}

fn shipped() -> &'static Shipped {
    static SHIPPED: OnceLock<Shipped> = OnceLock::new();
    SHIPPED.get_or_init(|| {
        // The file is this crate's own; a test reads all of it.
        let mut shipped: Shipped = serde_json::from_str(include_str!("builtin.json"))
            .unwrap_or_else(|_| Shipped {
                roles: Vec::new(),
                reserved: Vec::new(),
                themes: Vec::new(),
                stock: ShippedStock {
                    light: Vec::new(),
                    dark: Vec::new(),
                },
            });
        // The web app's name for itself is not said here.
        for theme in &mut shipped.themes {
            theme.label = theme.label.replace("T3 Code", "talia");
        }
        shipped
    })
}

/// The names of a theme's colours, in the web app's order.
#[must_use]
pub fn roles() -> &'static [String] {
    &shipped().roles
}

fn role_at(role: &str) -> Option<usize> {
    roles().iter().position(|one| one == role)
}

/// A colour for every role.
#[derive(Clone, Debug, PartialEq)]
pub struct Colors(Vec<String>);

impl Colors {
    #[must_use]
    pub fn get(&self, role: &str) -> &str {
        let found = role_at(role).and_then(|at| self.0.get(at));
        found.map_or("", String::as_str)
    }

    pub fn set(&mut self, role: &str, value: String) {
        if let Some(one) = role_at(role).and_then(|at| self.0.get_mut(at)) {
            *one = value;
        }
    }

    fn object(&self) -> Value {
        let pairs = roles().iter().zip(&self.0);
        Value::Object(pairs.map(|(r, c)| (r.clone(), json!(c))).collect())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub id: String,
    pub label: String,
    pub appearance: Mode,
    pub colors: Colors,
    /// The colours of the other appearance.
    pub variant: Option<Colors>,
    /// Made from two colours, so the editor opens on those two.
    pub managed: bool,
    /// The id and the name of the package it came in.
    pub collection: Option<(String, String)>,
    pub css: Option<String>,
    /// The colours of code, as a theme file has them (`syntax`).
    pub syntax: Option<Value>,
}

impl Theme {
    #[must_use]
    pub fn colors(&self, mode: Mode) -> Option<&Colors> {
        if mode == self.appearance {
            Some(&self.colors)
        } else {
            self.variant.as_ref()
        }
    }

    /// The object of a theme file.
    #[must_use]
    pub fn value(&self) -> Value {
        let mut value = json!({
            "version": 1,
            "id": self.id,
            "name": self.label,
            "appearance": self.appearance.name(),
            "colors": self.colors.object(),
        });
        if let Some(variant) = &self.variant
            && let Some(object) = value.as_object_mut()
        {
            let mut variants = Map::new();
            let name = self.appearance.other().name();
            variants.insert(name.to_owned(), variant.object());
            object.insert("variants".to_owned(), Value::Object(variants));
        }
        if let Some(object) = value.as_object_mut() {
            if let Some((id, label)) = &self.collection {
                let collection = json!({"id": id, "label": label});
                object.insert("collection".to_owned(), collection);
            }
            if self.managed {
                object.insert("managed".to_owned(), Value::Bool(true));
            }
            if let Some(css) = &self.css {
                object.insert("css".to_owned(), json!(css));
            }
            if let Some(syntax) = &self.syntax {
                object.insert("syntax".to_owned(), syntax.clone());
            }
        }
        value
    }

    /// The theme file as the web app writes it (`serializeThemeFile`).
    #[must_use]
    pub fn file(&self) -> String {
        format!("{}\n", talia_json::stringify_pretty(&self.value()))
    }
}

#[must_use]
pub fn built_in() -> &'static [Theme] {
    static BUILT: OnceLock<Vec<Theme>> = OnceLock::new();
    BUILT.get_or_init(|| {
        let all = shipped().themes.iter().filter_map(|one| {
            let appearance = Mode::read(&one.appearance)?;
            let variant = one.variants.get(appearance.other().name());
            Some(Theme {
                id: one.id.clone(),
                label: one.label.clone(),
                appearance,
                colors: Colors(one.colors.clone()),
                variant: variant.map(|colors| Colors(colors.clone())),
                managed: false,
                collection: None,
                css: None,
                syntax: None,
            })
        });
        all.collect()
    })
}

/// The colours of the app with no theme (`getStockThemeColors`): what a new theme starts from.
#[must_use]
pub fn stock(mode: Mode) -> Colors {
    let stock = &shipped().stock;
    Colors(match mode {
        Mode::Light => stock.light.clone(),
        Mode::Dark => stock.dark.clone(),
    })
}

/// The least contrast of what shows a control on a theme that is not the app's own: that of the app
/// without a theme, which no one would call loud. `BOX` is an empty box and the track of a switch
/// that is off, `EDGE` the edge of a field and of a card that is not chosen.
pub const BOX: f64 = 1.35;
pub const EDGE: f64 = 1.18;

/// The colours of a theme the app ships, or an exact copy of them: they stay as they are.
#[must_use]
pub fn is_shipped(colors: &Colors) -> bool {
    let all = built_in().iter();
    all.flat_map(|theme| std::iter::once(&theme.colors).chain(&theme.variant))
        .any(|one| one == colors)
}

/// What fills the colours a theme file leaves out (`getDefaultThemeColors`): T3 Chat's.
fn defaults(mode: Mode) -> Colors {
    let chat = built_in().iter().find(|one| one.id == "t3-chat");
    let colors = chat.and_then(|one| one.colors(mode));
    colors.cloned().unwrap_or_else(|| stock(mode))
}

/// The whole of a theme from its background and its accent (`createVividThemeColors`).
#[must_use]
pub fn vivid(mode: Mode, background: &str, accent: &str) -> Colors {
    derive::vivid(&defaults(mode), mode, background, accent)
}

/// Why a theme was not taken, in the web app's words.
#[derive(Debug, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct Refused(pub String);

fn refused<T>(words: impl Into<String>) -> Result<T, Refused> {
    Err(Refused(words.into()))
}

#[must_use]
pub fn is_reserved(id: &str) -> bool {
    shipped().reserved.iter().any(|one| one == id)
}

fn is_id(id: &str) -> bool {
    let plain = |one: u8| one.is_ascii_lowercase() || one.is_ascii_digit();
    let bytes = id.as_bytes();
    bytes.first().is_some_and(|&one| plain(one))
        && bytes.len() <= 48
        && bytes.iter().all(|&one| plain(one) || one == b'-')
}

/// A name of 48 characters at most, as a browser counts them.
#[must_use]
pub fn is_label(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name.encode_utf16().count() <= 48
}

/// `themeIdFromName`: the name in small letters and hyphens, or a hash of it where that would drop
/// letters of another script.
#[must_use]
pub fn id_from_name(name: &str) -> String {
    let composed = ComposingNormalizerBorrowed::new_nfc().normalize(name.trim());
    let label = composed.to_lowercase();
    if label.is_empty() {
        return "custom-theme".to_owned();
    }
    let mut slug = String::new();
    for one in label.chars() {
        if one.is_ascii_lowercase() || one.is_ascii_digit() {
            slug.push(one);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    let scripts = CodePointMapData::<Script>::new();
    let kinds = CodePointMapData::<GeneralCategory>::new();
    let letters = GeneralCategoryGroup::Letter.union(GeneralCategoryGroup::Number);
    let foreign = label.chars().any(|one| {
        !one.is_ascii_digit()
            && scripts.get(one) != Script::Latin
            && letters.contains(kinds.get(one))
    });
    if !slug.is_empty() && !foreign {
        return slug.chars().take(48).collect();
    }
    let mut hash: u32 = 2_166_136_261;
    for unit in label.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(16_777_619);
    }
    let hashed = format!("theme-{}", base36(hash));
    // The end of the slug stays, as numbered copies are told apart by it.
    let room = 48 - hashed.len() - 1;
    let tail = &slug[slug.len().saturating_sub(room)..];
    let tail = tail.trim_start_matches('-');
    if tail.is_empty() {
        hashed
    } else {
        format!("{hashed}-{tail}")
    }
}

fn base36(mut value: u32) -> String {
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit(value % 36, 36).unwrap_or('0'));
        value /= 36;
        if value == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

fn overrides(value: &Value, into: &mut Colors) -> Result<(), Refused> {
    let Some(colors) = value.as_object() else {
        return refused("Theme colors must be objects.");
    };
    for (role, value) in colors {
        if role_at(role).is_none() {
            let role: String = role.chars().take(64).collect();
            return refused(format!("\"{role}\" is not a supported theme color role."));
        }
        let Some(normal) = value.as_str().and_then(color::canonical) else {
            return refused(format!(
                "The color for \"{role}\" must be a literal CSS color such as oklch(0.62 0.2 280)."
            ));
        };
        into.set(role, normal);
    }
    if colors.is_empty() {
        return refused("Add at least one color role to the theme file.");
    }
    Ok(())
}

/// `parseThemeCollection`.
fn collection_of(value: &Value) -> Option<(String, String)> {
    let id = value.get("id").and_then(Value::as_str);
    let id = id.filter(|id| {
        let bytes = id.as_bytes();
        bytes.first().is_some_and(u8::is_ascii_alphanumeric)
            && bytes.len() <= 128
            && bytes
                .iter()
                .all(|one| one.is_ascii_alphanumeric() || b".:-".contains(one))
    });
    let label = value.get("label").and_then(Value::as_str);
    let label = label.filter(|label| is_label(label));
    Some((id?.to_owned(), label?.trim().to_owned()))
}

/// `parseThemeSyntax`: the styles of a token it knows the form of; the rest is left out.
fn syntax_of(value: &Value) -> Option<Value> {
    let hex = |color: &str| {
        color.strip_prefix('#').is_some_and(|digits| {
            matches!(digits.len(), 6 | 8) && digits.bytes().all(|one| one.is_ascii_hexdigit())
        })
    };
    let mut syntax = Map::new();
    for mode in Mode::BOTH {
        let Some(styles) = value.get(mode.name()).and_then(Value::as_object) else {
            continue;
        };
        let mut parsed = Map::new();
        for (token, style) in styles {
            let mut kept = Map::new();
            if let Some(color) = style["color"].as_str().filter(|color| hex(color)) {
                kept.insert("color".to_owned(), json!(color));
            }
            if let Some(slant @ ("italic" | "normal")) = style["font_style"].as_str() {
                kept.insert("font_style".to_owned(), json!(slant));
            }
            let weight = style["font_weight"].as_f64();
            if let Some(weight) = [400_u16, 700]
                .into_iter()
                .find(|one| weight == Some(f64::from(*one)))
            {
                kept.insert("font_weight".to_owned(), json!(weight));
            }
            if !kept.is_empty() {
                parsed.insert(token.clone(), Value::Object(kept));
            }
        }
        if !parsed.is_empty() {
            syntax.insert(mode.name().to_owned(), Value::Object(parsed));
        }
    }
    (!syntax.is_empty()).then_some(Value::Object(syntax))
}

/// `parseThemeFile`.
pub fn parse_value(value: &Value) -> Result<Theme, Refused> {
    let Some(file) = value.as_object() else {
        return refused("Theme files must contain a JSON object.");
    };
    if file.get("version").and_then(Value::as_f64) != Some(1.0) {
        return refused("This theme file uses an unsupported version. Expected 1.");
    }
    let name = file.get("name").and_then(Value::as_str);
    let Some(name) = name.filter(|name| is_label(name)) else {
        return refused("Theme files need a name (48 characters or fewer).");
    };
    let appearance = file.get("appearance").and_then(Value::as_str);
    let Some(appearance) = appearance.and_then(Mode::read) else {
        return refused("Theme files need an appearance of \"light\" or \"dark\".");
    };
    let Some(raw) = file.get("colors").filter(|colors| colors.is_object()) else {
        return refused("Theme files need a colors object.");
    };
    let id = match file.get("id") {
        None => id_from_name(name),
        Some(id) => id.as_str().unwrap_or_default().to_owned(),
    };
    if !is_id(&id) {
        return refused("Theme ids may only contain lowercase letters, numbers, and hyphens.");
    }
    if is_reserved(&id) {
        return refused(format!("The theme id \"{id}\" is reserved."));
    }
    // Checked before the seeds, as upstream does; filled in after them.
    let mut given = stock(appearance);
    overrides(raw, &mut given)?;
    let collection = file.get("collection").map(collection_of);
    if collection == Some(None) {
        return refused("Theme collections need a valid id and label.");
    }
    let css_is_valid = |css: &Value| {
        css.as_str()
            .is_some_and(|css| css.encode_utf16().count() <= LONGEST_CSS)
    };
    if file.get("css").is_some_and(|css| !css_is_valid(css)) {
        return refused("Theme CSS must be text of 100000 characters or fewer.");
    }
    let seed = |name: &str, value: &Value| match value.as_str() {
        Some(text) if color::canonical(text).is_some() => Ok(text.to_owned()),
        _ => refused(format!(
            "The theme's \"{name}\" must be a literal CSS color."
        )),
    };
    let mut colors = match (file.get("canvas"), file.get("accent")) {
        (Some(canvas), Some(accent)) => vivid(
            appearance,
            &seed("canvas", canvas)?,
            &seed("accent", accent)?,
        ),
        _ => defaults(appearance),
    };
    overrides(raw, &mut colors)?;
    let mut variant = None;
    if let Some(variants) = file.get("variants") {
        let Some(variants) = variants.as_object() else {
            return refused("Theme variants must be an object.");
        };
        for (name, raw) in variants {
            let Some(mode) = Mode::read(name) else {
                return refused("Theme variants may only be named \"light\" or \"dark\".");
            };
            if mode == appearance {
                let base = mode.name();
                return refused(format!(
                    "Theme variants must not repeat the base appearance \"{base}\"."
                ));
            }
            let mut colors = defaults(mode);
            overrides(raw, &mut colors)?;
            variant = Some(colors);
        }
    }
    Ok(Theme {
        id,
        label: name.trim().to_owned(),
        appearance,
        colors,
        variant,
        managed: file.get("managed") == Some(&Value::Bool(true)),
        collection: collection.flatten(),
        css: file
            .get("css")
            .and_then(Value::as_str)
            .filter(|css| !css.is_empty())
            .map(str::to_owned),
        syntax: file.get("syntax").and_then(syntax_of),
    })
}

type Read = Option<(Value, Rc<[Theme]>)>;

thread_local! {
    /// The library as it was last read: one drawing asks for it many times, and reading a theme
    /// costs some milliseconds.
    static READ: RefCell<Read> = const { RefCell::new(None) };
    static READS: Cell<u64> = const { Cell::new(0) };
}

/// How often a library was read on this thread, for a test.
#[must_use]
pub fn reads() -> u64 {
    READS.get()
}

fn library(device: &Device) -> Rc<[Theme]> {
    let Some(held) = device.kept(LIBRARY) else {
        return Rc::default();
    };
    READ.with_borrow_mut(|read| {
        if let Some((of, themes)) = read
            && of == held
        {
            return Rc::clone(themes);
        }
        READS.set(READS.get() + 1);
        let mut themes: Vec<Theme> = Vec::new();
        let all = held.as_array().into_iter().flatten();
        for theme in all.filter_map(|one| parse_value(one).ok()) {
            if themes.len() < MOST_THEMES && themes.iter().all(|one| one.id != theme.id) {
                themes.push(theme);
            }
        }
        let themes: Rc<[Theme]> = themes.into();
        *read = Some((held.clone(), Rc::clone(&themes)));
        themes
    })
}

/// The themes this device installed; what of them does not read is left out.
#[must_use]
pub fn installed(device: &Device) -> Vec<Theme> {
    library(device).to_vec()
}

#[must_use]
pub fn find(device: &Device, id: &str) -> Option<Theme> {
    let built = built_in().iter().find(|one| one.id == id).cloned();
    built
        .or_else(|| library(device).iter().find(|one| one.id == id).cloned())
        .or_else(|| published::one(device, id))
}

/// Where the choice for an appearance is kept.
#[must_use]
pub fn half(mode: Mode) -> &'static str {
    match mode {
        Mode::Light => LIGHT,
        Mode::Dark => DARK,
    }
}

/// The theme of an appearance; none is the app's own look.
#[must_use]
pub fn chosen(device: &Device, mode: Mode) -> Option<Theme> {
    let id = device.value(half(mode));
    let theme = find(device, id.as_str().filter(|id| !id.is_empty())?)?;
    theme.colors(mode).is_some().then_some(theme)
}

/// A name no installed theme has: "Name (1)", "Name (2)".
#[must_use]
pub fn copy_name(label: &str, taken: &[Theme]) -> Option<String> {
    (1..100).find_map(|copy| {
        let name = numbered_name(label, &format!(" ({copy})"));
        let id = id_from_name(&name);
        (!is_reserved(&id) && taken.iter().all(|one| one.id != id)).then_some(name)
    })
}

#[cfg(test)]
mod tests;
