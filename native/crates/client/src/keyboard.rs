//! The keys for threads: next, previous, by number, search. Which command a key press means, by the
//! web app's bindings (`packages/shared/src/keybindings.ts`, `apps/web/src/keybindings.ts`) and the
//! ones the server sends for this user (`config.keybindings`).
//!
//! Only the defaults that these commands need are written here, with the rules that take their keys
//! away from them (a terminal that has the keyboard, a list of models that is open).

use serde_json::Value;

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

/// What is true at the moment of the press. Anything not named is false.
#[derive(Clone, Copy, Debug, Default)]
pub struct Context {
    pub mac: bool,
    pub terminal_focus: bool,
    pub editable_focus: bool,
    pub composer_focus: bool,
    pub model_picker_open: bool,
    pub assistant_selection: bool,
}

impl Context {
    fn is(self, name: &str) -> bool {
        match name {
            "true" | "isDesktop" => true,
            "isMac" => self.mac,
            "terminalFocus" => self.terminal_focus,
            "editableFocus" => self.editable_focus,
            "composerFocus" => self.composer_focus,
            "modelPickerOpen" => self.model_picker_open,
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

/// A key that went down.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pressed<'a> {
    /// As the bindings write it: `n`, `[`, `1`, `tab`, `arrowup`.
    pub key: &'a str,
    pub meta: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Pressed<'_> {
    fn is(&self, shortcut: &Shortcut, mac: bool) -> bool {
        // Shift and a bracket type a brace (`shiftedBracketKey`).
        let key = match self.key {
            "{" if self.shift => "[",
            "}" if self.shift => "]",
            key => key,
        };
        (key == shortcut.key || self.key == shortcut.key)
            && self.meta == (shortcut.meta || shortcut.primary && mac)
            && self.ctrl == (shortcut.ctrl || shortcut.primary && !mac)
            && self.shift == shortcut.shift
            && self.alt == shortcut.alt
    }
}

/// The command of a press: of the rules that hold, the last one wins.
#[must_use]
pub fn command<'a>(rules: &'a [Rule], pressed: Pressed, context: Context) -> Option<&'a str> {
    rules
        .iter()
        .rev()
        .find(|rule| {
            pressed.is(&rule.shortcut, context.mac)
                && rule.when.as_ref().is_none_or(|when| when.holds(context))
        })
        .map(|rule| rule.command.as_str())
}

/// The rules in effect: what the server sent, over the defaults of the commands it says nothing of
/// (`mergeWithDefaultKeybindings`).
#[must_use]
pub fn rules(sent: &Value) -> Vec<Rule> {
    let custom: Vec<Rule> = sent
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(read)
        .collect();
    let mut rules: Vec<Rule> = defaults()
        .into_iter()
        .filter(|rule| !custom.iter().any(|other| other.command == rule.command))
        .collect();
    rules.extend(custom);
    rules
}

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

/// `mod+shift+[` and the like.
fn shortcut(words: &str) -> Shortcut {
    let mut shortcut = Shortcut::default();
    for word in words.split('+') {
        match word {
            "mod" => shortcut.primary = true,
            "cmd" => shortcut.meta = true,
            "ctrl" => shortcut.ctrl = true,
            "shift" => shortcut.shift = true,
            "alt" => shortcut.alt = true,
            key => key.clone_into(&mut shortcut.key),
        }
    }
    shortcut
}

/// The part of `DEFAULT_KEYBINDINGS` that concerns these keys, in its order.
fn defaults() -> Vec<Rule> {
    let is = |name: &str| When::Is(name.to_owned());
    let not = |name: &str| When::Not(Box::new(is(name)));
    let both = |one: When, other: When| When::And(Box::new(one), Box::new(other));
    let rule = |keys: &str, command: &str, when: Option<When>| Rule {
        command: command.to_owned(),
        shortcut: shortcut(keys),
        when,
    };
    let mut rules = vec![
        rule("mod+alt+w", "tab.close", None),
        rule("mod+n", "terminal.new", Some(is("terminalFocus"))),
        rule("mod+w", "terminal.close", Some(is("terminalFocus"))),
        rule("mod+w", "tab.close", Some(not("terminalFocus"))),
        rule("mod+shift+t", "view.reopenClosed", None),
        rule("mod+k", "commandPalette.toggle", Some(not("terminalFocus"))),
        rule("mod+n", "chat.new", Some(not("terminalFocus"))),
        rule("mod+shift+o", "chat.new", Some(not("terminalFocus"))),
        rule("mod+t", "tab.new", Some(not("terminalFocus"))),
        rule("ctrl+tab", "tab.next", None),
        rule("ctrl+shift+tab", "tab.previous", None),
        rule("mod+shift+[", "thread.previous", None),
        rule("mod+shift+]", "thread.next", None),
        rule(
            "cmd+shift+[",
            "terminal.previous",
            Some(both(is("terminalFocus"), is("isMac"))),
        ),
        rule(
            "cmd+shift+]",
            "terminal.next",
            Some(both(is("terminalFocus"), is("isMac"))),
        ),
        rule("ctrl+tab", "thread.next", Some(is("isDesktop"))),
        rule("ctrl+shift+tab", "thread.previous", Some(is("isDesktop"))),
        rule("mod+shift+s", "thread.settle", Some(not("terminalFocus"))),
        rule("mod+shift+p", "thread.pin", Some(not("terminalFocus"))),
        rule(
            "mod+shift+l",
            "chat.citeSelection",
            Some(is("assistantSelection")),
        ),
    ];
    let jumps = both(not("modelPickerOpen"), is("isDesktop"));
    rules.extend((1..=9).map(|number| {
        rule(
            &format!("mod+{number}"),
            &format!("thread.jump.{number}"),
            Some(jumps.clone()),
        )
    }));
    let models = both(is("modelPickerOpen"), is("isDesktop"));
    rules.extend((1..=9).map(|number| {
        rule(
            &format!("mod+{number}"),
            &format!("modelPicker.jump.{number}"),
            Some(models.clone()),
        )
    }));
    rules
}

/// The thread after or before `current` in the list, going round (`resolveAdjacentThreadId`). With
/// none of them open, the first or the last.
#[must_use]
pub fn adjacent<'a>(ids: &'a [String], current: Option<&str>, back: bool) -> Option<&'a str> {
    let at = current.and_then(|current| ids.iter().position(|id| id == current));
    let Some(at) = at else {
        return if back { ids.last() } else { ids.first() }.map(String::as_str);
    };
    if ids.len() == 1 {
        return None;
    }
    let step = if back { ids.len() - 1 } else { 1 };
    ids.get((at + step) % ids.len()).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const MAC: Context = Context {
        mac: true,
        terminal_focus: false,
        editable_focus: false,
        composer_focus: false,
        model_picker_open: false,
        assistant_selection: false,
    };

    fn cmd(key: &str) -> Pressed<'_> {
        Pressed {
            key,
            meta: true,
            ..Pressed::default()
        }
    }

    #[test]
    fn the_web_apps_keys_for_threads() {
        let rules = rules(&Value::Null);
        let of = |pressed, context| command(&rules, pressed, context);
        let shift = |key| Pressed {
            shift: true,
            ..cmd(key)
        };
        assert_eq!(of(shift("["), MAC), Some("thread.previous"));
        assert_eq!(of(shift("{"), MAC), Some("thread.previous"));
        assert_eq!(of(shift("]"), MAC), Some("thread.next"));
        let tab = Pressed {
            key: "tab",
            ctrl: true,
            ..Pressed::default()
        };
        // On the desktop the thread wins over the tab of the same keys.
        assert_eq!(of(tab, MAC), Some("thread.next"));
        assert_eq!(
            of(Pressed { shift: true, ..tab }, MAC),
            Some("thread.previous")
        );
        assert_eq!(of(cmd("1"), MAC), Some("thread.jump.1"));
        assert_eq!(of(cmd("9"), MAC), Some("thread.jump.9"));
        assert_eq!(of(cmd("0"), MAC), None);
        assert_eq!(of(cmd("k"), MAC), Some("commandPalette.toggle"));
        assert_eq!(of(cmd("n"), MAC), Some("chat.new"));
        assert_eq!(of(shift("o"), MAC), Some("chat.new"));
        // Off macOS the Control key is the primary one, and ⌘ means nothing.
        let other = Context { mac: false, ..MAC };
        assert_eq!(of(cmd("1"), other), None);
        let ctrl = Pressed {
            key: "1",
            ctrl: true,
            ..Pressed::default()
        };
        assert_eq!(of(ctrl, other), Some("thread.jump.1"));
    }

    #[test]
    fn what_has_the_keyboard_takes_the_keys_away() {
        let rules = rules(&Value::Null);
        let terminal = Context {
            terminal_focus: true,
            ..MAC
        };
        assert_eq!(command(&rules, cmd("n"), terminal), Some("terminal.new"));
        assert_eq!(command(&rules, cmd("k"), terminal), None);
        let previous = Pressed {
            shift: true,
            ..cmd("[")
        };
        assert_eq!(
            command(&rules, previous, terminal),
            Some("terminal.previous")
        );
        let picking = Context {
            model_picker_open: true,
            ..MAC
        };
        assert_eq!(
            command(&rules, cmd("2"), picking),
            Some("modelPicker.jump.2")
        );
    }

    #[test]
    fn the_users_own_bindings_replace_the_defaults_of_their_command() {
        let shortcut = |key: &str| {
            json!({"key": key, "metaKey": false, "ctrlKey": false, "shiftKey": false,
                "altKey": true, "modKey": true})
        };
        let rules = rules(&json!([
            {"command": "thread.next", "shortcut": shortcut("j")},
            {"command": "thread.previous", "shortcut": shortcut("k"),
                "whenAst": {"type": "not", "node": {"type": "identifier", "name": "editableFocus"}}},
            {"command": "diff.toggle", "shortcut": {"key": "1", "modKey": true}},
            {"command": "chat.new", "shortcut": shortcut("x"), "whenAst": {"type": "maybe"}},
        ]));
        let alt = |key| Pressed {
            alt: true,
            ..cmd(key)
        };
        assert_eq!(command(&rules, alt("j"), MAC), Some("thread.next"));
        let next = Pressed {
            shift: true,
            ..cmd("]")
        };
        assert_eq!(command(&rules, next, MAC), None);
        assert_eq!(command(&rules, alt("k"), MAC), Some("thread.previous"));
        let typing = Context {
            editable_focus: true,
            ..MAC
        };
        assert_eq!(command(&rules, alt("k"), typing), None);
        // Another command on a number takes it from the jump.
        assert_eq!(command(&rules, cmd("1"), MAC), Some("diff.toggle"));
        // A rule that cannot be read leaves the default.
        assert_eq!(command(&rules, cmd("n"), MAC), Some("chat.new"));
    }

    #[test]
    fn next_and_previous_go_round_the_list() {
        let ids: Vec<String> = ["a", "b", "c"].map(str::to_owned).to_vec();
        assert_eq!(adjacent(&ids, Some("a"), false), Some("b"));
        assert_eq!(adjacent(&ids, Some("c"), false), Some("a"));
        assert_eq!(adjacent(&ids, Some("a"), true), Some("c"));
        assert_eq!(adjacent(&ids, Some("gone"), false), Some("a"));
        assert_eq!(adjacent(&ids, None, true), Some("c"));
        assert_eq!(adjacent(&ids[..1], Some("a"), false), None);
        assert_eq!(adjacent(&[], None, false), None);
    }
}
