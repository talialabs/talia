//! The themes of an extension's package (`openVsxThemes.ts`): a zip that somebody else made. Its
//! directory is checked before anything is unpacked, nothing is written to the disk, and only the
//! files its own manifest and its themes name are read.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;

use flate2::read::DeflateDecoder;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::super::import::{numbered_name, paired_with, truncated_name, unclashed};
use super::super::{Refused, Theme, id_from_name, refused, vscode};
use super::{Extension, contributions, license_matches, plist};

const LARGEST_FILE: usize = 256 * 1024;
/// What one import may read of the package, a file that is read again counted again: a file can be
/// packed so that it costs far more time than its size says.
const MOST_READ: u64 = 4 * 1024 * 1024;
/// Data that cannot be packed grows by a few bytes.
const LARGEST_PACKED: u64 = LARGEST_FILE as u64 + 4 * 1024;
const MOST_ENTRIES: usize = 5_000;
const MOST_UNPACKED: u64 = 100 * 1024 * 1024;
const MOST_RATIO: u64 = 200;
pub(super) const MOST_THEMES: usize = 40;
const DEEPEST_INCLUDE: usize = 8;
const LONGEST_PATH: usize = 1_024;
const LONGEST_COLOR: usize = 128;
const MOST_RULES: usize = 2_000;
const MOST_FILES: usize = MOST_THEMES * DEEPEST_INCLUDE;

struct Entry {
    method: u64,
    packed: u64,
    size: u64,
    at: u64,
}

fn number(bytes: &[u8], at: usize, length: usize) -> Option<u64> {
    let bytes = bytes.get(at..at.checked_add(length)?)?;
    Some(
        bytes
            .iter()
            .rev()
            .fold(0, |all, byte| all << 8 | u64::from(*byte)),
    )
}

fn invalid<T>() -> Result<T, Refused> {
    refused("That extension package has an invalid ZIP directory.")
}

/// The files of the zip by their names, after `inspectZipDirectory`'s limits.
fn directory(bytes: &[u8]) -> Result<HashMap<String, Entry>, Refused> {
    let least = bytes.len().saturating_sub(65_557);
    let end = bytes.len().checked_sub(22).and_then(|last| {
        (least..=last).rev().find(|&at| {
            number(bytes, at, 4) == Some(0x0605_4b50)
                && number(bytes, at + 20, 2)
                    .is_some_and(|comment| at as u64 + 22 + comment == bytes.len() as u64)
        })
    });
    let Some(end) = end else {
        return refused("That extension package has no ZIP directory.");
    };
    let field = |offset, length| number(bytes, end + offset, length).unwrap_or(0);
    let (size, start) = (field(12, 4), field(16, 4));
    if start + size != end as u64 {
        return invalid();
    }
    let mut entries = HashMap::new();
    let (mut count, mut unpacked) = (0, 0_u64);
    let mut at = usize::try_from(start).unwrap_or(usize::MAX);
    while at < end {
        if at + 46 > end || number(bytes, at, 4) != Some(0x0201_4b50) {
            return invalid();
        }
        count += 1;
        if count > MOST_ENTRIES {
            return refused("That extension package has too many files.");
        }
        let field = |offset, length| number(bytes, at + offset, length).unwrap_or(0);
        let (packed, full) = (field(20, 4), field(24, 4));
        if packed == 0xffff_ffff || full == 0xffff_ffff {
            return refused("That extension package has unsupported ZIP64 metadata.");
        }
        unpacked += full;
        if unpacked > MOST_UNPACKED {
            return refused("That extension package expands beyond the safe import limit.");
        }
        if full > 0 && (packed == 0 || full > packed.saturating_mul(MOST_RATIO)) {
            return refused("That extension package has an unsafe compression ratio.");
        }
        let [name, extra, comment] = [28, 30, 32].map(|offset| field(offset, 2) as usize);
        let Some(held) = bytes.get(at + 46..at + 46 + name) else {
            return invalid();
        };
        let held = String::from_utf8_lossy(held).into_owned();
        // A name that leaves the package is refused, though nothing is written.
        if held.split(['/', '\\']).any(|part| part == "..") || held.starts_with('/') {
            normalized(&held, "extension/")?;
        }
        let entry = Entry {
            method: field(10, 2),
            packed,
            size: full,
            at: field(42, 4),
        };
        entries.insert(held, entry);
        at += 46 + name + extra + comment;
    }
    if at != end {
        return invalid();
    }
    Ok(entries)
}

struct Package<'a> {
    bytes: &'a [u8],
    entries: HashMap<String, Entry>,
}

impl Package<'_> {
    /// The text of a file of the package, read only as far as a theme's file may be long.
    fn text(&self, path: &str, described: &str) -> Result<String, Refused> {
        let Some(entry) = self.entries.get(path) else {
            return refused(format!(
                "{described} is missing from the extension package."
            ));
        };
        let too_large = || refused(format!("{described} is too large."));
        // No packer makes a file longer than it was; empty blocks would only cost time.
        if entry.size > LARGEST_FILE as u64 || entry.packed > LARGEST_PACKED {
            return too_large();
        }
        let unopened =
            || Refused("That Open VSX extension package could not be opened.".to_owned());
        let at = usize::try_from(entry.at).map_err(|_| unopened())?;
        if number(self.bytes, at, 4) != Some(0x0403_4b50) {
            return Err(unopened());
        }
        let skip = number(self.bytes, at + 26, 2).zip(number(self.bytes, at + 28, 2));
        let (name, extra) = skip.ok_or_else(unopened)?;
        let from = at + 30 + (name + extra) as usize;
        let to = from.checked_add(usize::try_from(entry.packed).map_err(|_| unopened())?);
        let packed = to.and_then(|to| self.bytes.get(from..to));
        let packed = packed.ok_or_else(unopened)?;
        let mut held = Vec::new();
        match entry.method {
            0 => held.extend_from_slice(&packed[..packed.len().min(LARGEST_FILE + 1)]),
            8 => {
                DeflateDecoder::new(packed)
                    .take(LARGEST_FILE as u64 + 1)
                    .read_to_end(&mut held)
                    .map_err(|_| unopened())?;
            }
            _ => return Err(unopened()),
        }
        if held.len() > LARGEST_FILE {
            return too_large();
        }
        let text = String::from_utf8_lossy(&held);
        Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
    }
}

/// `normalizePackagePath`: where `path`, written in the file `relative_to`, leads inside the
/// package.
fn normalized(path: &str, relative_to: &str) -> Result<String, Refused> {
    let drive = path.as_bytes();
    if path.len() > LONGEST_PATH
        || path.contains('\0')
        || path.starts_with('/')
        || drive.first().is_some_and(u8::is_ascii_alphabetic) && drive.get(1) == Some(&b':')
    {
        return refused("Theme path is not a safe relative package path.");
    }
    let path = path.replace('\\', "/");
    let mut segments: Vec<&str> = relative_to.split('/').collect();
    segments.pop();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.len() <= 1 {
                    return refused("Theme path escapes the extension package.");
                }
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }
    if segments.first() != Some(&"extension") {
        segments.insert(0, "extension");
    }
    Ok(segments.join("/"))
}

/// The workbench colours a theme is built from.
const USED: [&str; 43] = [
    "activityBar.background",
    "activityBarBadge.background",
    "badge.background",
    "button.background",
    "button.foreground",
    "contrastBorder",
    "descriptionForeground",
    "disabledForeground",
    "dropdown.background",
    "dropdown.border",
    "editor.background",
    "editor.foreground",
    "editor.findMatchBackground",
    "editor.findMatchForeground",
    "editor.findMatchHighlightBackground",
    "editor.findMatchHighlightForeground",
    "editor.selectionBackground",
    "editorCursor.foreground",
    "editorError.foreground",
    "editorGroup.border",
    "editorPane.background",
    "editorWarning.foreground",
    "editorWidget.background",
    "errorForeground",
    "focusBorder",
    "foreground",
    "input.background",
    "input.border",
    "input.placeholderForeground",
    "list.activeSelectionBackground",
    "list.hoverBackground",
    "list.inactiveSelectionBackground",
    "menu.background",
    "panel.background",
    "panel.border",
    "progressBar.background",
    "quickInput.background",
    "scrollbarSlider.background",
    "sideBar.background",
    "sideBar.border",
    "sideBar.foreground",
    "terminal.background",
    "terminal.foreground",
];

/// The rest of [`USED`].
const ALSO_USED: [&str; 3] = [
    "terminal.selectionBackground",
    "terminalCursor.foreground",
    "textCodeBlock.background",
];

const LINK: &str = "textLink.foreground";

/// What a theme takes of a token rule: a rule may hold anything, of any size.
pub(super) fn rule(value: &Value) -> Option<Value> {
    let settings = value.get("settings")?.as_object()?;
    let mut kept = Map::new();
    for key in ["foreground", "fontStyle"] {
        if let Some(one) = settings.get(key).filter(|one| one.is_string()) {
            kept.insert(key.to_owned(), one.clone());
        } else if settings.contains_key(key) {
            // It still wins over the rules before it.
            kept.insert(key.to_owned(), Value::Null);
        }
    }
    let scope = match value.get("scope") {
        Some(Value::Array(all)) => {
            Value::Array(all.iter().filter(|one| one.is_string()).cloned().collect())
        }
        Some(scope @ Value::String(_)) => scope.clone(),
        None => return Some(json!({"settings": kept})),
        Some(_) => Value::Null,
    };
    Some(json!({"scope": scope, "settings": kept}))
}

/// `sanitizeThemeObject`: what of a theme's file is looked at.
fn sanitized(value: &Map<String, Value>) -> Map<String, Value> {
    let mut kept = Map::new();
    if let Some(include) = value.get("include").filter(|one| one.is_string()) {
        kept.insert("include".to_owned(), include.clone());
    }
    let mut colors = Map::new();
    if let Some(all) = value.get("colors").and_then(Value::as_object) {
        for (key, color) in all {
            let used =
                USED.contains(&key.as_str()) || ALSO_USED.contains(&key.as_str()) || key == LINK;
            let short = color
                .as_str()
                .is_some_and(|color| color.encode_utf16().count() <= LONGEST_COLOR);
            if used && short {
                colors.insert(key.clone(), color.clone());
            }
        }
    }
    kept.insert("colors".to_owned(), Value::Object(colors));
    match value.get("tokenColors") {
        Some(Value::Array(rules)) => {
            let rules = rules.iter().take(MOST_RULES).filter_map(rule).collect();
            kept.insert("tokenColors".to_owned(), Value::Array(rules));
        }
        Some(Value::String(path)) if !path.trim().is_empty() => {
            kept.insert("tokenColors".to_owned(), json!(path));
        }
        _ => {}
    }
    kept
}

/// An object of a text with comments, as `parseJsoncObject` reads it.
pub(super) fn object(source: &str, described: &str) -> Result<Map<String, Value>, Refused> {
    let value = vscode::plain_json(source).and_then(|plain| serde_json::from_str(&plain).ok());
    match value {
        Some(Value::Object(object)) => Ok(object),
        _ => refused(format!("{described} is not valid JSON.")),
    }
}

/// The files read so far. Only their names are kept: a chain of includes is read again for every
/// theme, so that memory holds one chain and never one for each file of the package.
#[derive(Default)]
struct Loaded {
    names: HashSet<String>,
    read: u64,
}

impl Loaded {
    fn count(&mut self, package: &Package<'_>, path: &str) -> Result<(), Refused> {
        self.names.insert(path.to_owned());
        self.read += package.entries.get(path).map_or(0, |entry| entry.packed);
        if self.names.len() > MOST_FILES || self.read > MOST_READ {
            return refused("That extension references too many theme files.");
        }
        Ok(())
    }
}

/// `loadThemeObject`: a theme's file with what it includes. The web app keeps what it read, and a
/// chain that starts at a kept file may be longer than [`DEEPEST_INCLUDE`]; here it may not.
fn load(
    package: &Package<'_>,
    path: &str,
    loaded: &mut Loaded,
    ancestors: &mut Vec<String>,
) -> Result<Map<String, Value>, Refused> {
    if ancestors.len() >= DEEPEST_INCLUDE {
        return refused("Theme includes are nested too deeply.");
    }
    if ancestors.iter().any(|one| one == path) {
        return refused("Theme includes contain a cycle.");
    }
    loaded.count(package, path)?;
    let mut value = sanitized(&object(&package.text(path, path)?, path)?);
    if let Some(Value::String(named)) = value.get("tokenColors") {
        let at = normalized(named, path)?;
        loaded.count(package, &at)?;
        let rules = plist::token_rules(&package.text(&at, &at)?);
        let mut rules = rules.ok_or_else(|| Refused("not a TextMate theme".to_owned()))?;
        rules.truncate(MOST_RULES);
        // VS Code takes the rule without a scope for the editor's colour of words.
        let unscoped = rules.iter().rev().find(|rule| {
            let scope = rule.get("scope");
            let none = scope.is_none_or(|one| one.as_str() == Some(""));
            none && rule.get("settings").is_some_and(Value::is_object)
        });
        let foreground = unscoped.and_then(|rule| rule["settings"]["foreground"].as_str());
        if let Some(color) = foreground.filter(|one| one.encode_utf16().count() <= LONGEST_COLOR)
            && let Some(colors) = value.get_mut("colors").and_then(Value::as_object_mut)
        {
            colors.insert("editor.foreground".to_owned(), json!(color));
        }
        let rules = rules.iter().filter_map(rule).collect();
        value.insert("tokenColors".to_owned(), Value::Array(rules));
    }
    let Some(include) = value.get("include").and_then(Value::as_str) else {
        return Ok(value);
    };
    let at = normalized(include, path)?;
    ancestors.push(path.to_owned());
    let base = load(package, &at, loaded, ancestors);
    ancestors.pop();
    let mut base = base?;
    let mut colors = Map::new();
    // Later rules win ties, so the including theme's follow its base's.
    let mut rules = Vec::new();
    for from in [&mut base, &mut value] {
        if let Some(Value::Object(more)) = from.remove("colors") {
            colors.extend(more);
        }
        if let Some(Value::Array(more)) = from.remove("tokenColors") {
            rules.extend(more);
        }
    }
    value.insert("colors".to_owned(), Value::Object(colors));
    value.insert("tokenColors".to_owned(), Value::Array(rules));
    Ok(value)
}

fn short_hash(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    digest
        .iter()
        .take(6)
        .map(|one| format!("{one:02x}"))
        .collect()
}

fn theme_id(extension: &str, source: &str) -> String {
    format!("ovx-theme-{}", short_hash(&format!("{extension}:{source}")))
}

/// The id of the collection an extension's themes are installed as (`openVsxCollectionId`).
pub(super) fn collection_id(extension: &str) -> String {
    let normal = format!("open-vsx:{}", extension.to_lowercase());
    let plain = |one: u8| one.is_ascii_lowercase() || one.is_ascii_digit();
    let fits = normal.len() <= 128
        && normal
            .bytes()
            .all(|one| plain(one) || b".:-".contains(&one));
    if fits {
        normal
    } else {
        format!("open-vsx:{}", short_hash(extension))
    }
}

/// Whether `bytes` are what `checksum`, the text the registry gives, says.
pub(super) fn checked(bytes: &[u8], checksum: &str) -> Result<(), Refused> {
    let expected = checksum.split_whitespace().next().unwrap_or_default();
    if expected.len() != 64 || !expected.bytes().all(|one| one.is_ascii_hexdigit()) {
        return refused("That Open VSX theme has an invalid checksum.");
    }
    let actual: String = Sha256::digest(bytes)
        .iter()
        .map(|one| format!("{one:02x}"))
        .collect();
    if actual != expected.to_ascii_lowercase() {
        return refused("That Open VSX theme failed its integrity check.");
    }
    Ok(())
}

fn no_themes<T>() -> Result<T, Refused> {
    refused("That extension does not contain color themes.")
}

/// The manifest names themes, and not too many.
pub(super) fn counted(manifest: &Map<String, Value>) -> Result<Vec<&Map<String, Value>>, Refused> {
    let all = contributions(manifest);
    if all.is_empty() {
        return no_themes();
    }
    if all.len() > MOST_THEMES {
        return refused("That extension contains too many color themes to import safely.");
    }
    Ok(all)
}

/// The themes of the downloaded package of `extension` (`importOpenVsxThemeExtension`).
pub(super) fn themes(bytes: &[u8], extension: &Extension) -> Result<Vec<Theme>, Refused> {
    let package = Package {
        bytes,
        entries: directory(bytes)?,
    };
    let described = "Extension manifest";
    let manifest = object(
        &package.text("extension/package.json", described)?,
        described,
    )?;
    let text = |key: &str| manifest.get(key).and_then(Value::as_str);
    let same = text("publisher")
        .zip(text("name"))
        .is_some_and(|(by, name)| {
            by.to_lowercase() == extension.publisher.to_lowercase()
                && format!("{by}.{name}").to_lowercase() == extension.id.to_lowercase()
        });
    if !same || text("version") != Some(extension.version.as_str()) {
        return refused("That extension package does not match the selected Open VSX theme.");
    }
    if !license_matches(&manifest, &extension.license) {
        return refused("That extension package does not match its advertised license.");
    }

    let mut parsed: Vec<(Theme, String)> = Vec::new();
    let mut failed = false;
    let mut loaded = Loaded::default();
    for contribution in counted(&manifest)? {
        let mut read = || -> Result<(Theme, String), Refused> {
            let Some(path) = contribution.get("path").and_then(Value::as_str) else {
                return refused("theme path is missing");
            };
            let path = normalized(path, "extension/")?;
            let mut value = load(&package, &path, &mut loaded, &mut Vec::new())?;
            let label = contribution.get("label").and_then(Value::as_str);
            let label = label.map(str::trim).filter(|label| !label.is_empty());
            let label = label.unwrap_or(&extension.name);
            value.insert("displayName".to_owned(), json!(label));
            let kind = match contribution.get("uiTheme").and_then(Value::as_str) {
                Some("vs") => Some("light"),
                Some("vs-dark") => Some("dark"),
                Some(high @ ("hc-black" | "hc-light")) => Some(high),
                _ => None,
            };
            if let Some(kind) = kind {
                value.insert("type".to_owned(), json!(kind));
            }
            let value = Value::Object(value);
            if !vscode::is_theme(&value) {
                return refused("not a VS Code color theme");
            }
            Ok((vscode::parse(&value)?, path))
        };
        match read() {
            Ok(one) => parsed.push(one),
            Err(_) => failed = true,
        }
    }
    if failed {
        return refused("One or more color themes in that extension could not be imported safely.");
    }
    if parsed.is_empty() {
        return refused("That extension has no compatible color themes.");
    }

    let extension_id = extension.id.to_lowercase();
    let mut paths: BTreeMap<String, usize> = BTreeMap::new();
    for (_, path) in &parsed {
        *paths.entry(path.clone()).or_default() += 1;
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let identities: Vec<String> = parsed
        .iter()
        .map(|(_, path)| {
            if paths.get(path) == Some(&1) {
                return path.clone();
            }
            let at = seen.entry(path.clone()).or_default();
            *at += 1;
            match *at - 1 {
                0 => path.clone(),
                again => format!("{path}\0{again}"),
            }
        })
        .collect();
    let named = parsed
        .into_iter()
        .map(|(theme, path)| {
            let file = path.rsplit('/').next().unwrap_or_default().to_owned();
            (theme, Some(file))
        })
        .collect();
    let resolved = unclashed(named)
        .into_iter()
        .zip(identities)
        .map(|(theme, identity)| Theme {
            id: theme_id(&extension_id, &identity),
            ..theme
        })
        .collect();
    let paired = paired_with(
        resolved,
        Some(&|light: &Theme, dark: &Theme| {
            let mut ids = [light.id.as_str(), dark.id.as_str()];
            ids.sort_unstable();
            theme_id(&extension_id, &ids.join(":"))
        }),
    );

    // The ids are hashes, so two of one name are told apart by their labels.
    let given: Vec<String> = paired.iter().map(|one| id_from_name(&one.label)).collect();
    let mut taken: Vec<String> = Vec::new();
    let label = truncated_name(&extension.name).trim().to_owned();
    let label = if label.is_empty() {
        extension.collection_id.chars().take(48).collect()
    } else {
        label
    };
    let themes = paired.into_iter().map(|mut theme| {
        let named = id_from_name(&theme.label);
        if taken.contains(&named) {
            let free = (2..100).find_map(|suffix| {
                let label = numbered_name(&theme.label, &format!(" {suffix}"));
                let id = id_from_name(&label);
                (!given.contains(&id) && !taken.contains(&id)).then_some((label, id))
            });
            if let Some((label, id)) = free {
                taken.push(id);
                theme.label = label;
            }
        } else {
            taken.push(named);
        }
        theme.collection = Some((extension.collection_id.clone(), label.clone()));
        theme
    });
    Ok(themes.collect())
}
