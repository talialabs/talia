//! Which command a key press means, as the web app decides it (`packages/shared/src/keybindings.ts`,
//! `keybindingMatching.ts`, `apps/web/src/keybindings.ts`): the server's bindings over the defaults,
//! the conditions they hold under, and how a key is matched on other layouts. The answers are
//! recorded from the web app's own code (`tests/upstream/keys.mjs`), as are the defaults.

pub mod page;
pub mod sheet;
pub mod when;

use std::borrow::Cow;
use std::sync::OnceLock;

use serde_json::Value;

/// How many rules are in effect at most (`MAX_KEYBINDINGS_COUNT`); the last ones stay.
const MOST: usize = 256;

/// The keys of one rule (`KeybindingShortcut`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shortcut {
    pub key: String,
    pub meta: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// ⌘ on macOS, Control elsewhere (`modKey`).
    pub primary: bool,
}

/// When a rule holds (`KeybindingWhenNode`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    Is(String),
    Not(Box<When>),
    And(Box<When>, Box<When>),
    Or(Box<When>, Box<When>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub command: String,
    pub shortcut: Shortcut,
    pub when: Option<When>,
}

/// What is true at the moment of the press, under the names the conditions use. This is a desktop
/// app (`isDesktop`, not `isWeb`); what is not named here is false.
#[derive(Clone, Copy, Debug, Default)]
pub struct Context {
    pub mac: bool,
    pub terminal_focus: bool,
    pub preview_focus: bool,
    pub editable_focus: bool,
    pub composer_focus: bool,
    pub composer_empty: bool,
    pub turn_running: bool,
    pub draft_thread_route: bool,
    pub model_picker_open: bool,
    pub usage_page_open: bool,
    pub assistant_selection: bool,
    /// The message field sends with a modified Return, so the other ways of sending take Shift
    /// too (`composerRequiresModifier`).
    pub composer_requires_modifier: bool,
}

impl Context {
    fn is(self, name: &str) -> bool {
        match name {
            "true" | "isDesktop" => true,
            "isMac" => self.mac,
            "terminalFocus" => self.terminal_focus,
            "previewFocus" => self.preview_focus,
            "editableFocus" => self.editable_focus,
            "composerFocus" => self.composer_focus,
            "composerEmpty" => self.composer_empty,
            "turnRunning" => self.turn_running,
            "draftThreadRoute" => self.draft_thread_route,
            "modelPickerOpen" => self.model_picker_open,
            "usagePageOpen" => self.usage_page_open,
            "assistantSelection" => self.assistant_selection,
            _ => false,
        }
    }
}

impl When {
    fn holds(&self, context: Context) -> bool {
        match self {
            Self::Is(name) => context.is(name),
            Self::Not(node) => !node.holds(context),
            Self::And(left, right) => left.holds(context) && right.holds(context),
            Self::Or(left, right) => left.holds(context) || right.holds(context),
        }
    }

    fn read(node: &Value) -> Option<Self> {
        let child = |name: &str| Self::read(&node[name]).map(Box::new);
        Some(match node["type"].as_str()? {
            "identifier" => Self::Is(node["name"].as_str()?.to_owned()),
            "not" => Self::Not(child("node")?),
            "and" => Self::And(child("left")?, child("right")?),
            "or" => Self::Or(child("left")?, child("right")?),
            _ => return None,
        })
    }
}

/// The modifiers that are held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub meta: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// The keys a command answers to where `context` holds (`effectiveShortcutsByCommand`, the first
/// of them): a rule further down takes its chord from those above it.
fn effective<'a>(rules: &'a [Rule], command: &str, context: Context) -> Option<&'a Shortcut> {
    let mut taken = Vec::new();
    for rule in rules.iter().rev() {
        if rule.when.as_ref().is_some_and(|when| !when.holds(context)) {
            continue;
        }
        let chord = page::chord(&rule.shortcut, context.mac);
        if taken.contains(&chord) {
            continue;
        }
        if rule.command == command {
            return Some(&rule.shortcut);
        }
        taken.push(chord);
    }
    None
}

/// What opens the first nine threads, as it is written, while the modifiers held are those of one
/// of these commands (`shouldShowThreadJumpHintsForModifiers`). A command without keys has none.
/// Nothing over a terminal, where held modifiers are the shell's.
#[must_use]
pub fn jump_hints(rules: &[Rule], context: Context, held: Held) -> Option<Vec<Option<String>>> {
    if context.terminal_focus {
        return None;
    }
    let keys: Vec<_> = (1..=9)
        .map(|number| effective(rules, &format!("thread.jump.{number}"), context))
        .collect();
    let mac = context.mac;
    let is_held = |shortcut: &Shortcut| {
        held.meta == (shortcut.meta || shortcut.primary && mac)
            && held.ctrl == (shortcut.ctrl || shortcut.primary && !mac)
            && held.shift == shortcut.shift
            && held.alt == shortcut.alt
    };
    keys.iter().flatten().any(|keys| is_held(keys)).then(|| {
        (keys.iter())
            .map(|keys| keys.map(|keys| page::shown(keys, mac)))
            .collect()
    })
}

/// A key that went down, in the words of a browser's event.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stroke<'a> {
    /// What the key typed, or its name: `a`, `{`, `Tab`, `ArrowUp`, `F6`.
    pub key: &'a str,
    /// Where the key sits (`KeyA`, `Digit1`, `BracketLeft`), when the window says so.
    pub code: Option<&'a str>,
    /// What the key types with no modifier held, when the window says so. Only a Mac's Option
    /// needs it.
    pub base: Option<char>,
    pub meta: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// `AltGr` is held.
    pub alt_graph: bool,
}

/// The keys to show beside `command`: of the rules that hold on this platform while nothing in
/// particular has the keyboard, the last one's (`shortcutLabelForCommand`).
#[must_use]
pub fn shown<'a>(rules: &'a [Rule], command: &str, mac: bool) -> Option<Cow<'a, Shortcut>> {
    let context = Context {
        mac,
        ..Context::default()
    };
    shown_while(rules, command, context)
}

/// The same where `context` holds, with the keys as they are pressed there.
#[must_use]
pub fn shown_while<'a>(
    rules: &'a [Rule],
    command: &str,
    context: Context,
) -> Option<Cow<'a, Shortcut>> {
    let holds = |rule: &&Rule| rule.when.as_ref().is_none_or(|when| when.holds(context));
    let mut of = { rules.iter().rev() }.filter(|rule| rule.command == command);
    let rule = of.find(holds)?;
    let moved = with_modifier(rule).filter(|_| context.composer_requires_modifier);
    Some(moved.map_or(Cow::Borrowed(&rule.shortcut), Cow::Owned))
}

/// The command of a press: of the rules that hold, the last one wins, but a key that was typed
/// as a symbol goes to the rules of that symbol first.
#[must_use]
pub fn command<'a>(rules: &'a [Rule], stroke: Stroke, context: Context) -> Option<&'a str> {
    let dotted = stroke.key.to_lowercase() == "i\u{307}";
    find(rules, stroke, context, false)
        .or_else(|| dotted.then(|| find(rules, stroke, context, true)).flatten())
}

fn find<'a>(rules: &'a [Rule], stroke: Stroke, context: Context, dotted: bool) -> Option<&'a str> {
    let mac = context.mac;
    let keys = keys(stroke, mac, dotted);
    let mut candidates: Vec<&Rule> = rules
        .iter()
        .rev()
        .filter(|rule| keys.contains(&rule.shortcut.key))
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let typed = normal(stroke.key);
    let bracket = shifted_bracket(stroke);
    let symbol = (SYMBOLS.iter().any(|(_, key)| *key == typed) || bracket.is_some())
        .then_some(typed.as_str());
    // Stable: among equals the later rule stays first.
    candidates.sort_by_key(|rule| {
        let key = rule.shortcut.key.as_str();
        std::cmp::Reverse(if Some(key) == symbol {
            2
        } else {
            u8::from(Some(key) == bracket)
        })
    });
    let matches = |shortcut: &Shortcut| {
        keys.contains(&shortcut.key)
            && stroke.meta == (shortcut.meta || shortcut.primary && mac)
            && stroke.ctrl == (shortcut.ctrl || shortcut.primary && !mac)
            && stroke.shift == shortcut.shift
            && stroke.alt == shortcut.alt
    };
    candidates
        .into_iter()
        .find(|rule| {
            let other = with_modifier(rule);
            if !(matches(&rule.shortcut) || other.as_ref().is_some_and(matches)) {
                return false;
            }
            if let Some(other) = &other {
                let asked = if context.composer_requires_modifier {
                    other
                } else {
                    &rule.shortcut
                };
                if !matches(asked) {
                    return false;
                }
            }
            rule.when.as_ref().is_none_or(|when| when.holds(context))
        })
        .map(|rule| rule.command.as_str())
}

/// The keys of a rule where the message field sends with a modified Return: the other ways of
/// sending on plain Mod+Return take Shift too (`resolveShortcutForComposerModifier`). None where
/// they are the same.
fn with_modifier(rule: &Rule) -> Option<Shortcut> {
    let shortcut = &rule.shortcut;
    let sends = matches!(
        rule.command.as_str(),
        "composer.sendAlternate" | "composer.sendBackground" | "composer.sendAndNextThread"
    );
    let plain = shortcut.key == "enter"
        && shortcut.primary
        && !(shortcut.meta || shortcut.ctrl || shortcut.alt || shortcut.shift);
    (sends && plain).then(|| Shortcut {
        shift: true,
        ..shortcut.clone()
    })
}

/// `EVENT_CODE_SHORTCUT_KEYS`: the symbol keys, by where they sit on a US keyboard.
const SYMBOLS: &[(&str, &str)] = &[
    ("Backquote", "`"),
    ("Backslash", "\\"),
    ("BracketLeft", "["),
    ("BracketRight", "]"),
    ("Comma", ","),
    ("Digit0", "0"),
    ("Digit1", "1"),
    ("Digit2", "2"),
    ("Digit3", "3"),
    ("Digit4", "4"),
    ("Digit5", "5"),
    ("Digit6", "6"),
    ("Digit7", "7"),
    ("Digit8", "8"),
    ("Digit9", "9"),
    ("Equal", "="),
    ("Minus", "-"),
    ("Period", "."),
    ("Quote", "'"),
    ("Semicolon", ";"),
    ("Slash", "/"),
];

/// What Option and a letter type on a Mac with a US layout, without and with Shift.
const OPTION: &[(char, char)] = &[
    ('å', 'a'),
    ('´', 'e'),
    ('ˆ', 'i'),
    ('˜', 'n'),
    ('¨', 'u'),
    ('∫', 'b'),
    ('ç', 'c'),
    ('∂', 'd'),
    ('ƒ', 'f'),
    ('©', 'g'),
    ('˙', 'h'),
    ('∆', 'j'),
    ('˚', 'k'),
    ('¬', 'l'),
    ('µ', 'm'),
    ('ø', 'o'),
    ('π', 'p'),
    ('œ', 'q'),
    ('®', 'r'),
    ('ß', 's'),
    ('†', 't'),
    ('√', 'v'),
    ('∑', 'w'),
    ('≈', 'x'),
    ('¥', 'y'),
    ('Ω', 'z'),
    ('Å', 'a'),
    ('ı', 'b'),
    ('Ç', 'c'),
    ('Î', 'd'),
    ('Ï', 'f'),
    ('˝', 'g'),
    ('Ó', 'h'),
    ('Ô', 'j'),
    ('\u{f8ff}', 'k'),
    ('Ò', 'l'),
    ('Â', 'm'),
    ('Ø', 'o'),
    ('∏', 'p'),
    ('Œ', 'q'),
    ('‰', 'r'),
    ('Í', 's'),
    ('ˇ', 't'),
    ('◊', 'v'),
    ('„', 'w'),
    ('˛', 'x'),
    ('Á', 'y'),
    ('¸', 'z'),
];

fn normal(key: &str) -> String {
    let key = key.to_lowercase();
    if key == "esc" { "escape".into() } else { key }
}

/// Shift and a bracket type a brace (`shiftedBracketKey`).
fn shifted_bracket(stroke: Stroke) -> Option<&'static str> {
    match stroke.key {
        "{" if stroke.shift && !stroke.alt => Some("["),
        "}" if stroke.shift && !stroke.alt => Some("]"),
        _ => None,
    }
}

fn letter_of(key: &str) -> bool {
    key.len() == 1 && key.bytes().all(|b| b.is_ascii_lowercase())
}

fn code_letter(code: &str) -> Option<char> {
    let mut letter = code.strip_prefix("Key")?.chars();
    let first = letter.next()?;
    (letter.next().is_none() && first.is_ascii_uppercase()).then(|| first.to_ascii_lowercase())
}

/// The one key a press stands for (`shortcutKeyFromEvent`). With `layout`, the key's own letter
/// counts, as a Mac's Option needs.
fn shortcut_key(stroke: Stroke, layout: bool) -> String {
    let typed = normal(stroke.key);
    if letter_of(&typed) {
        return typed;
    }
    if layout
        && let Some(base) = stroke.base.map(|base| base.to_lowercase().to_string())
        && letter_of(&base)
    {
        return base;
    }
    if stroke.alt {
        let mut chars = stroke.key.chars();
        if let (Some(glyph), None) = (chars.next(), chars.next())
            && let Some((_, letter)) = OPTION.iter().find(|(of, _)| *of == glyph)
            && stroke.code.and_then(code_letter) == Some(*letter)
        {
            return letter.to_string();
        }
    }
    let digit_key = stroke.code.is_some_and(|code| code.starts_with("Digit"));
    if typed == "+" && !stroke.shift && !stroke.alt && !digit_key {
        return typed;
    }
    if stroke.key == "Unidentified"
        && let Some(digit) = stroke.code.and_then(|code| code.strip_prefix("Numpad"))
        && digit.len() == 1
        && digit.bytes().all(|b| b.is_ascii_digit())
    {
        return digit.to_owned();
    }
    let physical = SYMBOLS.iter().find(|(code, _)| Some(*code) == stroke.code);
    physical.map_or(typed, |(_, key)| (*key).to_owned())
}

/// Every key a rule may name to match this press (`resolveEventKeys`).
fn keys(stroke: Stroke, mac: bool, dotted: bool) -> Vec<String> {
    let alphanumeric = {
        let mut chars = stroke.key.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) && chars.next().is_none()
    };
    if !mac && stroke.alt_graph && (!stroke.ctrl && !stroke.alt || !alphanumeric) {
        return Vec::new();
    }
    // Some layouts type "." or "<" where a US keyboard has "," and ".".
    if stroke.ctrl && stroke.shift && !stroke.alt && !stroke.meta {
        let comma = stroke.code == Some("Comma") && stroke.key == ".";
        let letter = stroke.code.is_some_and(|code| code.starts_with("Key"));
        let punctuation = match stroke.key {
            _ if comma => Some(","),
            "<" if letter => Some(","),
            ">" if letter => Some("."),
            _ => None,
        };
        if let Some(punctuation) = punctuation {
            let mut keys = vec![punctuation.to_owned()];
            if stroke.key != "." {
                keys.push(stroke.key.to_owned());
            }
            return keys;
        }
    }
    let typed = normal(stroke.key);
    let mut keys = vec![typed.clone()];
    if dotted && typed == "i\u{307}" {
        keys.push("i".into());
    }
    keys.extend(shifted_bracket(stroke).map(str::to_owned));
    // A letter key that types a symbol of a Latin layout is that symbol, not its US letter.
    let latin = match stroke.code {
        Some("KeyQ") => Some("'"),
        Some("KeyW" | "KeyM") => Some(","),
        Some("KeyE") => Some("."),
        Some("KeyZ") => Some(";"),
        _ => None,
    };
    let characters = stroke.key.encode_utf16().count() == 1 && latin != Some(typed.as_str())
        || stroke.key == "Dead";
    let letter = stroke.code.and_then(code_letter).filter(|_| characters);
    let main = shortcut_key(stroke, mac && stroke.alt);
    if let Some(letter) = letter
        && !letter_of(&main)
    {
        keys.push(letter.to_string());
    }
    keys.push(main);
    // Layout letters add to the physical punctuation keys, they do not replace them.
    keys.push(shortcut_key(stroke, false));
    keys
}

/// One rule as the server sends it (`ResolvedKeybindingRule`). None where it cannot be read.
fn read(rule: &Value) -> Option<Rule> {
    let shortcut = &rule["shortcut"];
    let held = |name: &str| shortcut[name].as_bool().unwrap_or(false);
    Some(Rule {
        command: rule["command"].as_str()?.to_owned(),
        shortcut: Shortcut {
            key: shortcut["key"].as_str()?.to_owned(),
            meta: held("metaKey"),
            ctrl: held("ctrlKey"),
            shift: held("shiftKey"),
            alt: held("altKey"),
            primary: held("modKey"),
        },
        when: match rule.get("whenAst") {
            // A condition that cannot be read must not turn into none.
            Some(node) => Some(When::read(node)?),
            None => None,
        },
    })
}

/// The web app's default bindings, in its order (`DEFAULT_KEYBINDINGS`).
#[must_use]
pub fn defaults() -> &'static [Rule] {
    static DEFAULTS: OnceLock<Vec<Rule>> = OnceLock::new();
    DEFAULTS.get_or_init(|| {
        let recorded: Value =
            serde_json::from_str(include_str!("shortcuts_defaults.json")).unwrap_or_default();
        recorded
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(read)
            .collect()
    })
}

/// Former defaults that a newer one took over: an older server still sends the saved copy, which
/// would stand over its replacement (`RETIRED_DEFAULT_KEYBINDINGS`).
fn retired(rule: &Rule) -> bool {
    let is = |name: &str| When::Is(name.to_owned());
    let not = |name: &str| When::Not(Box::new(is(name)));
    let keys = |key: &str, shift: bool| Shortcut {
        key: key.to_owned(),
        shift,
        primary: true,
        ..Shortcut::default()
    };
    let idle = not("terminalFocus");
    let open = When::And(Box::new(is("rightPanelOpen")), Box::new(idle.clone()));
    [
        ("composer.previousWorktree", keys("l", true), &idle),
        ("layout.splitRight", keys("d", false), &idle),
        ("rightPanel.close", keys("w", false), &idle),
        ("rightPanel.new", keys("t", false), &open),
    ]
    .into_iter()
    .any(|(command, shortcut, when)| {
        rule.command == command && rule.shortcut == shortcut && rule.when.as_ref() == Some(when)
    })
}

/// The commands of the web app that this app does not have. Their keys, also those that the server
/// sends, are free here.
const LEFT_OUT: [&str; 2] = ["navigation.back", "navigation.forward"];

/// Whether this app does without the command and its keys.
#[must_use]
pub fn left_out(command: &str) -> bool {
    LEFT_OUT.contains(&command)
}

/// The rules in effect here.
#[must_use]
pub fn rules(sent: &Value) -> Vec<Rule> {
    let mut rules = merged(sent);
    rules.retain(|rule| !left_out(&rule.command));
    rules
}

/// The rules in effect in the web app: what the server sent, over the defaults of the commands it
/// says nothing of (`mergeWithDefaultKeybindings`).
fn merged(sent: &Value) -> Vec<Rule> {
    let custom: Vec<Rule> = sent
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(read)
        .filter(|rule| !retired(rule))
        .collect();
    let mut rules: Vec<Rule> = defaults()
        .iter()
        .filter(|rule| !custom.iter().any(|other| other.command == rule.command))
        .cloned()
        .collect();
    rules.extend(custom);
    rules.split_off(rules.len().saturating_sub(MOST))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_web_apps_choice_for_every_recorded_press() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/shortcuts.json"))
                .expect("the recording");
        let list = |value: &Value| value.as_array().expect("a list").clone();
        let events = list(&recorded["events"]);
        let contexts = list(&recorded["contexts"]);
        let mut wrong = Vec::new();
        let mut asked = 0;
        for (set, one) in list(&recorded["sets"]).iter().enumerate() {
            let rules = merged(&one["custom"]);
            for (mac, of_platform) in [false, true].into_iter().zip(list(&one["answers"])) {
                for (context, answers) in contexts.iter().zip(list(&of_platform)) {
                    for (event, answer) in events.iter().zip(list(&answers)) {
                        let held = |name: &str| event[name].as_bool().unwrap_or(false);
                        let is = |name: &str| context[name].as_bool().unwrap_or(false);
                        let code = event["code"].as_str().filter(|code| !code.is_empty());
                        let stroke = Stroke {
                            key: event["key"].as_str().expect("a key"),
                            code,
                            meta: held("metaKey"),
                            ctrl: held("ctrlKey"),
                            shift: held("shiftKey"),
                            alt: held("altKey"),
                            ..Stroke::default()
                        };
                        let now = Context {
                            mac,
                            terminal_focus: is("terminalFocus"),
                            editable_focus: is("editableFocus"),
                            composer_focus: is("composerFocus"),
                            composer_empty: is("composerEmpty"),
                            turn_running: is("turnRunning"),
                            draft_thread_route: is("draftThreadRoute"),
                            model_picker_open: is("modelPickerOpen"),
                            usage_page_open: is("usagePageOpen"),
                            composer_requires_modifier: is("composerRequiresModifier"),
                            ..Context::default()
                        };
                        asked += 1;
                        let chosen = command(&rules, stroke, now);
                        if chosen != answer.as_str() {
                            wrong.push(format!(
                                "set {set} mac {mac} {context} {event}: {chosen:?}, web {answer}"
                            ));
                        }
                    }
                }
            }
        }
        assert!(asked > 20_000, "{asked}");
        assert!(
            wrong.is_empty(),
            "{} of {asked}: {:#?}",
            wrong.len(),
            &wrong[..wrong.len().min(12)]
        );
    }

    #[test]
    fn a_rule_that_cannot_be_read_leaves_the_default_and_a_retired_one_is_dropped() {
        let shortcut = |key: &str, shift: bool| {
            json!({"key": key, "metaKey": false, "ctrlKey": false, "shiftKey": shift,
                "altKey": false, "modKey": true})
        };
        let rules = merged(&json!([
            {"command": "chat.new", "shortcut": shortcut("x", false), "whenAst": {"type": "maybe"}},
            {"command": "composer.previousWorktree", "shortcut": shortcut("l", true),
                "whenAst": {"type": "not", "node": {"type": "identifier", "name": "terminalFocus"}}},
        ]));
        assert_eq!(rules, defaults());
    }

    #[test]
    fn back_and_forward_have_no_keys_and_leave_theirs_to_others() {
        let bound = |command: &str, key: &str| {
            json!({"command": command, "shortcut": {"key": key, "metaKey": false,
                "ctrlKey": false, "shiftKey": false, "altKey": false, "modKey": true}})
        };
        let press = Stroke {
            key: "[",
            code: Some("BracketLeft"),
            meta: true,
            ..Stroke::default()
        };
        let context = Context {
            mac: true,
            ..Context::default()
        };
        let sent = json!([bound("diff.toggle", "["), bound("navigation.back", "[")]);
        assert_eq!(
            command(&merged(&sent), press, context),
            Some("navigation.back")
        );
        assert_eq!(command(&rules(&sent), press, context), Some("diff.toggle"));
        assert_eq!(command(&rules(&Value::Null), press, context), None);
        let rules = rules(&sent);
        assert!(rules.iter().all(|rule| !left_out(&rule.command)));
        let offered = page::options(&rules);
        assert!(offered.iter().all(|command| !left_out(command)));
    }

    #[test]
    fn the_modifiers_of_the_jump_keys_show_them() {
        let context = Context {
            mac: true,
            ..Context::default()
        };
        let held = |meta, shift| Held {
            meta,
            shift,
            ..Held::default()
        };
        let hints = jump_hints(defaults(), context, held(true, false)).expect("⌘ is theirs");
        assert_eq!(hints[0].as_deref(), Some("⌘1"));
        assert_eq!(hints.len(), 9);
        assert_eq!(jump_hints(defaults(), context, held(true, true)), None);
        assert_eq!(jump_hints(defaults(), context, held(false, false)), None);
        let in_a_terminal = Context {
            terminal_focus: true,
            ..context
        };
        assert_eq!(
            jump_hints(defaults(), in_a_terminal, held(true, false)),
            None
        );
        // One whose keys another command took has none.
        let sent = serde_json::json!([{
            "command": "diff.toggle",
            "shortcut": {"key": "1", "modKey": true, "metaKey": false, "ctrlKey": false,
                         "shiftKey": false, "altKey": false},
        }]);
        let rules = rules(&sent);
        let hints = jump_hints(&rules, context, held(true, false)).expect("the others are");
        assert_eq!(hints[0], None);
        assert_eq!(hints[1].as_deref(), Some("⌘2"));
    }

    #[test]
    fn the_defaults_are_all_read() {
        let recorded: Value =
            serde_json::from_str(include_str!("shortcuts_defaults.json")).expect("json");
        assert_eq!(defaults().len(), recorded.as_array().map_or(0, Vec::len));
    }
}
