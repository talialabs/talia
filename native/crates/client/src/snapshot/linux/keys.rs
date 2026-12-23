//! The keys of a shortcut as each desktop writes them (`portalShortcutTrigger`,
//! `captureConfigKeys`, `captureConfigBinding`, `niriCaptureBinding`).

use super::{CAPTURE_INTERFACE, CAPTURE_NAME, CAPTURE_PATH, HYPRLAND_CAPTURE_ACTION};

/// Why keys or a config are not taken; the words are the web app's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Unfit(pub String);

pub(super) fn unfit<T>(words: impl Into<String>) -> Result<T, Unfit> {
    Err(Unfit(words.into()))
}

/// A chord as the web app keeps it (`KeybindingShortcut`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "as the contract has them")]
pub struct Chord {
    pub key: String,
    pub meta: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// The system's main modifier: Ctrl here.
    pub primary: bool,
}

/// What `String.prototype.trim` and `\s` take for a space.
pub(super) fn js_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}')
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
        )
}

/// `parseKeybindingShortcut`.
#[must_use]
pub fn parse(value: &str) -> Option<Chord> {
    let lower = value.to_lowercase();
    let mut tokens: Vec<&str> = lower.split('+').map(|t| t.trim_matches(js_space)).collect();
    let mut trailing = 0;
    while tokens.last() == Some(&"") {
        trailing += 1;
        tokens.pop();
    }
    match trailing {
        0 => {}
        2 => tokens.push("+"),
        _ => return None,
    }
    if tokens.is_empty() || tokens.iter().any(|token| token.is_empty()) {
        return None;
    }
    let mut chord = Chord::default();
    let mut key = None;
    for token in tokens {
        match token {
            "cmd" | "meta" => chord.meta = true,
            "ctrl" | "control" => chord.ctrl = true,
            "shift" => chord.shift = true,
            "alt" | "option" => chord.alt = true,
            "mod" => chord.primary = true,
            _ => {
                if key.is_some() || token.contains(js_space) {
                    return None;
                }
                key = Some(match token {
                    "space" => " ",
                    "esc" => "escape",
                    other => other,
                });
            }
        }
    }
    chord.key = key?.to_owned();
    Some(chord)
}

fn function_key(key: &str) -> bool {
    key.strip_prefix('f').is_some_and(|number| {
        !number.starts_with('0')
            && number.bytes().all(|b| b.is_ascii_digit())
            && number.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n))
    })
}

fn letter_or_digit(key: &str) -> bool {
    key.len() == 1
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// The name of a key that is no letter, digit or function key.
fn keysym(key: &str) -> Option<&'static str> {
    Some(match key {
        " " => "space",
        "escape" | "esc" => "Escape",
        "enter" => "Return",
        "tab" => "Tab",
        "backspace" => "BackSpace",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        "arrowup" | "up" => "Up",
        "arrowdown" | "down" => "Down",
        "arrowleft" | "left" => "Left",
        "arrowright" | "right" => "Right",
        "+" => "plus",
        "-" => "minus",
        "=" => "equal",
        "," => "comma",
        "." => "period",
        "/" => "slash",
        ";" => "semicolon",
        "'" => "apostrophe",
        "[" => "bracketleft",
        "]" => "bracketright",
        "\\" => "backslash",
        "`" => "grave",
        "!" => "exclam",
        "@" => "at",
        "#" => "numbersign",
        "$" => "dollar",
        "%" => "percent",
        "^" => "asciicircum",
        "&" => "ampersand",
        "*" => "asterisk",
        "(" => "parenleft",
        ")" => "parenright",
        "_" => "underscore",
        ":" => "colon",
        "\"" => "quotedbl",
        "{" => "braceleft",
        "}" => "braceright",
        "|" => "bar",
        "<" => "less",
        ">" => "greater",
        "?" => "question",
        "~" => "asciitilde",
        _ => return None,
    })
}

/// The chord as the portal is asked for it (`portalShortcutTrigger`).
///
/// # Errors
/// A key the portal has no name for.
pub fn portal_trigger(chord: &Chord) -> Result<String, Unfit> {
    let key = chord.key.to_lowercase();
    let name = match keysym(&key) {
        Some(name) => name.to_owned(),
        None if letter_or_digit(&key) || function_key(&key) => key.to_uppercase(),
        None => {
            return unfit(
                "This key isn't supported as a Wayland capture shortcut. Choose another key.",
            );
        }
    };
    let parts = [
        (chord.ctrl || chord.primary).then_some("CTRL"),
        chord.alt.then_some("ALT"),
        chord.shift.then_some("SHIFT"),
        chord.meta.then_some("LOGO"),
        Some(name.as_str()),
    ];
    Ok(parts.into_iter().flatten().collect::<Vec<_>>().join("+"))
}

/// The keys of a binding in a compositor's config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigKeys {
    /// `Ctrl+Shift+2`.
    pub label: String,
    /// `CTRL SHIFT`, as `bind =` has them.
    pub modifiers: String,
    pub key: String,
    /// Hyprland's `modmask`.
    pub mask: u32,
}

/// What a config is given when nothing was chosen.
pub const DEFAULT_KEYS: &str = "Ctrl+Shift+2";

/// `/super/gi` to `meta`.
fn without_super(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut done = 0;
    for (at, found) in lower.match_indices("super") {
        out.push_str(&input[done..at]);
        out.push_str("meta");
        done = at + found.len();
    }
    out.push_str(&input[done..]);
    out
}

/// `captureConfigKeys`.
///
/// # Errors
/// Keys a config is not given.
pub fn config_keys(input: &str) -> Result<ConfigKeys, Unfit> {
    let chord = parse(&without_super(input)).filter(|chord| {
        !chord.primary
            && (letter_or_digit(&chord.key) || function_key(&chord.key))
            && (chord.ctrl || chord.alt || chord.meta)
    });
    let Some(chord) = chord else {
        return unfit("Choose a letter, number, or function key with Ctrl, Alt, or Super.");
    };
    let modifiers: Vec<&str> = [
        chord.ctrl.then_some("Ctrl"),
        chord.alt.then_some("Alt"),
        chord.shift.then_some("Shift"),
        chord.meta.then_some("Super"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let key = chord.key.to_uppercase();
    let mut label = modifiers.join("+");
    label.push('+');
    label.push_str(&key);
    Ok(ConfigKeys {
        label,
        modifiers: modifiers.join(" ").to_uppercase(),
        key,
        mask: u32::from(chord.shift)
            | (u32::from(chord.ctrl) << 2)
            | (u32::from(chord.alt) << 3)
            | (u32::from(chord.meta) << 6),
    })
}

fn niri_line(app_id: &str, label: &str) -> String {
    format!(
        "{label} repeat=false {{ spawn \"gdbus\" \"call\" \"--session\" \"--dest\" \"{app_id}.SnapShot\" \"--object-path\" \"{CAPTURE_PATH}\" \"--method\" \"{CAPTURE_INTERFACE}.Capture\"; }}"
    )
}

/// The binding that goes inside `binds { … }` of a Niri config, with the default keys.
#[must_use]
pub fn niri_binding(app_id: &str) -> String {
    debug_assert!(CAPTURE_NAME.starts_with(app_id));
    niri_line(app_id, DEFAULT_KEYS)
}

/// The kind of a compositor's config file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Niri,
    Hyprland,
    HyprlandLua,
}

/// `captureConfigBinding`.
///
/// # Errors
/// Keys a config is not given, or an id that is not one.
pub fn binding(format: Format, app_id: &str, keys: &str) -> Result<String, Unfit> {
    let fine = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-');
    if app_id.is_empty() || !app_id.bytes().all(fine) {
        return unfit("Invalid capture application ID.");
    }
    let chord = config_keys(keys)?;
    let action = format!("{app_id}:{HYPRLAND_CAPTURE_ACTION}");
    Ok(match format {
        Format::Niri => niri_line(app_id, &chord.label),
        Format::HyprlandLua => format!(
            "hl.bind(\"{}\", hl.dsp.global(\"{action}\"))",
            chord.label.to_uppercase().replace('+', " + ")
        ),
        Format::Hyprland => {
            format!(
                "bind = {}, {}, global, {action}",
                chord.modifiers, chord.key
            )
        }
    })
}
