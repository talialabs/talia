//! The rules of `keybindings.json` against the defaults: what a start adds
//! (`syncDefaultKeybindingsOnStartup`), what a client's change makes of the
//! file, and what is in effect (`shared/keybindings.ts`). No file is touched
//! here.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde_json::{Value, json};

use super::syntax::{Resolved, encode_shortcut, encode_when, parse_shortcut, parse_when};
use crate::take_in::Sorted;

/// `MAX_KEYBINDINGS_COUNT`.
pub(crate) const MAX_RULES: usize = 256;

/// `KeybindingRule`, as it decodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rule {
    pub key: String,
    pub command: String,
    pub when: Option<String>,
}

impl Rule {
    /// From a decoded rule.
    pub(crate) fn from_decoded(rule: &Value) -> Option<Self> {
        let text = |name: &str| rule.get(name).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            key: text("key")?,
            command: text("command")?,
            when: text("when"),
        })
    }

    /// As it is written to the file.
    pub(crate) fn wire(&self) -> Value {
        let mut wire = json!({ "key": self.key, "command": self.command });
        if let (Some(when), Some(fields)) = (&self.when, wire.as_object_mut()) {
            fields.insert("when".to_owned(), Value::String(when.clone()));
        }
        wire
    }

    /// `compileResolvedKeybindingRule`.
    pub(crate) fn compile(&self) -> Option<Resolved> {
        let shortcut = parse_shortcut(&self.key)?;
        let when = match &self.when {
            Some(when) => Some(parse_when(when)?),
            None => None,
        };
        Some(Resolved {
            command: self.command.clone(),
            shortcut,
            when,
        })
    }

    /// The `key` and `when` in their one spelling, or as written where they do
    /// not parse.
    fn spelled(&self) -> (String, Option<String>) {
        let key = parse_shortcut(&self.key)
            .and_then(|shortcut| encode_shortcut(&shortcut))
            .unwrap_or_else(|| self.key.clone());
        let when = self
            .when
            .as_ref()
            .map(|when| parse_when(when).map_or_else(|| when.clone(), |node| encode_when(&node)));
        (key, when)
    }

    /// `isSameKeybindingRule`: the same command, shortcut and condition,
    /// however they are written.
    fn same(&self, other: &Self) -> bool {
        self.command == other.command && self.spelled() == other.spelled()
    }

    /// `hasSameShortcutContext`: the same keys under the same condition.
    fn clashes(&self, other: &Self) -> bool {
        let parses = |rule: &Self| {
            parse_shortcut(&rule.key)
                .and_then(|shortcut| encode_shortcut(&shortcut))
                .is_some()
        };
        parses(self) && parses(other) && self.spelled() == other.spelled()
    }
}

/// `DEFAULT_KEYBINDINGS`: the file upstream writes on a first start, taken from
/// it by `tests/upstream/record.sh`.
pub(crate) const DEFAULT_FILE: &str = include_str!("../default-keybindings.json");

pub(crate) static DEFAULTS: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rules = talia_json::parse(DEFAULT_FILE).unwrap_or_default();
    let rules = rules.as_array().map(Vec::as_slice).unwrap_or_default();
    rules.iter().filter_map(Rule::from_decoded).collect()
});

/// `DEFAULT_RESOLVED_KEYBINDINGS`.
pub(crate) static DEFAULT_RESOLVED: LazyLock<Vec<Resolved>> =
    LazyLock::new(|| compile(DEFAULTS.iter()));

/// `compileResolvedKeybindingsConfig`: the last [`MAX_RULES`] that parse.
pub(crate) fn compile<'a>(rules: impl IntoIterator<Item = &'a Rule>) -> Vec<Resolved> {
    let resolved = rules.into_iter().filter_map(Rule::compile).collect();
    last(resolved)
}

fn last<T>(mut list: Vec<T>) -> Vec<T> {
    list.drain(..list.len().saturating_sub(MAX_RULES));
    list
}

/// `mergeWithDefaultKeybindings`: a command with rules of its own loses all its
/// defaults.
pub(crate) fn with_defaults(custom: Vec<Resolved>) -> Vec<Resolved> {
    let mut merged: Vec<Resolved> = DEFAULT_RESOLVED
        .iter()
        .filter(|default| !custom.iter().any(|rule| rule.command == default.command))
        .cloned()
        .collect();
    merged.extend(custom);
    last(merged)
}

fn grouped<K: Ord>(
    rules: &[Resolved],
    key: impl Fn(&Resolved) -> K,
) -> BTreeMap<K, Vec<&Resolved>> {
    let mut groups: BTreeMap<K, Vec<&Resolved>> = BTreeMap::new();
    for rule in rules {
        groups.entry(key(rule)).or_default().push(rule);
    }
    groups
}

/// The modifiers a rule is pressed with on one platform, with one setting of
/// "send with a modifier" (`resolveShortcutForComposerModifier`).
fn modifiers(rule: &Resolved, mac: bool, composer_needs_one: bool) -> (bool, bool, bool, bool) {
    let shortcut = &rule.shortcut;
    let sends = matches!(
        rule.command.as_str(),
        "composer.sendAlternate" | "composer.sendBackground" | "composer.sendAndNextThread"
    );
    let shifted = composer_needs_one
        && sends
        && shortcut.key == "enter"
        && shortcut.primary
        && !(shortcut.meta || shortcut.ctrl || shortcut.alt || shortcut.shift);
    (
        shortcut.meta || (mac && shortcut.primary),
        shortcut.ctrl || (!mac && shortcut.primary),
        shortcut.shift || shifted,
        shortcut.alt,
    )
}

/// `extractKeybindingOverrides`: what a client that has the defaults needs to
/// rebuild `resolved`, or `None` when only the whole list will do.
pub(crate) fn overrides(resolved: &[Resolved]) -> Option<Vec<Resolved>> {
    let command = |rule: &Resolved| rule.command.clone();
    let by_command = grouped(resolved, command);
    let defaults = grouped(&DEFAULT_RESOLVED, command);
    let changed: Vec<&String> = by_command
        .iter()
        .filter(|(command, rules)| defaults.get(*command) != Some(rules))
        .map(|(command, _)| command)
        .collect();
    if changed.is_empty() && resolved == DEFAULT_RESOLVED.as_slice() {
        return Some(Vec::new());
    }
    let overrides: Vec<Resolved> = resolved
        .iter()
        .filter(|rule| changed.contains(&&rule.command))
        .cloned()
        .collect();
    if overrides.len() >= resolved.len() {
        return None;
    }
    // Merged again, every command and every set of modifiers has to have the
    // same rules in the same order, or a shortcut could win over another.
    let merged = with_defaults(overrides.clone());
    let same_order = [(true, false), (true, true), (false, false), (false, true)]
        .into_iter()
        .all(|(mac, composer)| {
            let key = |rule: &Resolved| modifiers(rule, mac, composer);
            grouped(&merged, key) == grouped(resolved, key)
        });
    (merged.len() == resolved.len() && grouped(&merged, command) == by_command && same_order)
        .then_some(overrides)
}

/// A default added after the first release (`LATE_DEFAULT_KEYBINDINGS`). A
/// file written before has to be given it once.
struct Late {
    id: &'static str,
    /// The saved rule that asks for it.
    when_saved: Saved,
    /// A default to add beside it, by command and key.
    add: Option<(&'static str, &'static str)>,
    /// A default to put in its place.
    replace_with: Option<(&'static str, &'static str)>,
}

enum Saved {
    Default(&'static str, &'static str),
    /// A default of an earlier release.
    Former {
        command: &'static str,
        key: &'static str,
        when: &'static str,
    },
}

impl Saved {
    fn rule(&self) -> Option<Rule> {
        match *self {
            Self::Default(command, key) => default_rule((command, key)).cloned(),
            Self::Former { command, key, when } => Some(Rule {
                key: key.to_owned(),
                command: command.to_owned(),
                when: Some(when.to_owned()),
            }),
        }
    }
}

const fn former(command: &'static str, key: &'static str, when: &'static str) -> Saved {
    Saved::Former { command, key, when }
}

const LATE: [Late; 6] = [
    Late {
        id: "thread.next:ctrl+tab",
        when_saved: former("thread.recent.next", "ctrl+tab", "isDesktop"),
        add: None,
        replace_with: Some(("thread.next", "ctrl+tab")),
    },
    Late {
        id: "thread.previous:ctrl+shift+tab",
        when_saved: former("thread.recent.previous", "ctrl+shift+tab", "isDesktop"),
        add: None,
        replace_with: Some(("thread.previous", "ctrl+shift+tab")),
    },
    Late {
        id: "composer.sendBackground:mod+enter",
        when_saved: Saved::Default("composer.sendBackground", "mod+alt+enter"),
        add: Some(("composer.sendBackground", "mod+enter")),
        replace_with: None,
    },
    Late {
        id: "thread.steerQueuedMessage:ctrl+enter",
        when_saved: Saved::Default("thread.steerQueuedMessage", "mod+shift+enter"),
        add: Some(("thread.steerQueuedMessage", "ctrl+enter")),
        replace_with: None,
    },
    Late {
        id: "usage.period.month:mod+alt+3",
        when_saved: former("usage.period.month", "mod+shift+3", "usagePageOpen"),
        add: Some(("usage.period.month", "mod+alt+3")),
        replace_with: Some(("usage.period.month", "mod+shift+3")),
    },
    Late {
        id: "usage.period.quarter:mod+alt+4",
        when_saved: former("usage.period.quarter", "mod+shift+4", "usagePageOpen"),
        add: Some(("usage.period.quarter", "mod+alt+4")),
        replace_with: Some(("usage.period.quarter", "mod+shift+4")),
    },
];

fn default_rule((command, key): (&str, &str)) -> Option<&'static Rule> {
    DEFAULTS
        .iter()
        .find(|rule| rule.command == command && rule.key == key)
}

/// The ids of every late default.
pub(crate) fn late_ids() -> impl Iterator<Item = &'static str> {
    LATE.iter().map(|late| late.id)
}

/// What a start does to a file that decodes.
pub(crate) struct Backfill {
    /// The entries to write, when the file changes.
    pub file: Option<Vec<Value>>,
    /// The late defaults that need no second look.
    pub settled: Vec<&'static str>,
}

/// `rules` and `entries` are the file's, one for one; `applied` the ids already
/// recorded.
pub(crate) fn backfill(rules: &[Rule], entries: &[Value], applied: &[&str]) -> Backfill {
    let pending: Vec<&Late> = LATE
        .iter()
        .filter(|late| !applied.contains(&late.id))
        .collect();
    // Defaults for commands the file says nothing about, unless their keys are
    // taken.
    let mut missing: Vec<&Rule> = DEFAULTS
        .iter()
        .filter(|default| {
            !rules.iter().any(|rule| rule.command == default.command)
                && !rules.iter().any(|rule| rule.clashes(default))
        })
        .collect();
    let asked: Vec<(&Late, Rule)> = pending
        .iter()
        .filter_map(|late| {
            let saved = late.when_saved.rule()?;
            rules
                .iter()
                .any(|rule| rule.same(&saved))
                .then_some((*late, saved))
        })
        .collect();
    for (late, _) in &asked {
        let Some(add) = late.add.and_then(default_rule) else {
            continue;
        };
        // A rule switched off with `when: "false"` says the user refused it.
        let refused = Rule {
            when: Some("false".to_owned()),
            ..add.clone()
        };
        if !rules
            .iter()
            .any(|rule| rule.clashes(add) || rule.same(&refused))
        {
            missing.push(add);
        }
    }

    let room = MAX_RULES.saturating_sub(rules.len());
    let skipped = missing.split_off(room.min(missing.len()));
    let among = |list: &[&Rule], wanted: Option<(&str, &str)>| {
        wanted
            .and_then(default_rule)
            .is_some_and(|wanted| list.iter().any(|rule| std::ptr::eq(*rule, wanted)))
    };
    let replacements: Vec<(&Rule, &Rule)> = asked
        .iter()
        .filter(|(late, _)| late.add.is_none() || among(&missing, late.add))
        .filter_map(|(late, saved)| Some((saved, late.replace_with.and_then(default_rule)?)))
        .collect();

    let file = (!missing.is_empty() || !replacements.is_empty()).then(|| {
        let kept = rules.iter().zip(entries).map(|(rule, entry)| {
            replacements
                .iter()
                .find(|(saved, _)| rule.same(saved))
                .map_or_else(|| entry.clone(), |(_, replacement)| replacement.wire())
        });
        missing.iter().map(|rule| rule.wire()).chain(kept).collect()
    });
    let settled = pending
        .iter()
        .filter(|late| !among(&skipped, late.add))
        .map(|late| late.id)
        .collect();
    Backfill { file, settled }
}

/// An entry of the file as it is kept when the file is rewritten. `rule` is
/// `None` for one this build cannot read, which stays as it is.
pub(crate) struct Entry {
    pub value: Value,
    pub rule: Option<Rule>,
}

/// The rules of a command that had none do not fit beside the new one.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NoRoom;

/// The entries `upsertKeybindingRule` writes.
pub(crate) fn upsert(
    file: Vec<Entry>,
    rule: &Rule,
    replace: Option<&Rule>,
) -> Result<Vec<Value>, NoRoom> {
    let replaced = |other: &Rule| replace.is_some_and(|replace| other.same(replace));
    // A saved rule overrides every default of its command, so the others in
    // effect are saved with it.
    let mut siblings: Vec<&Rule> = Vec::new();
    let saved = file
        .iter()
        .filter_map(|entry| entry.rule.as_ref())
        .any(|entry| entry.command == rule.command);
    if !saved && rule.compile().is_some() {
        let visible = with_defaults(compile(file.iter().filter_map(|entry| entry.rule.as_ref())));
        siblings = DEFAULTS
            .iter()
            .filter(|default| {
                default.command == rule.command
                    && !replaced(default)
                    && !default.same(rule)
                    && default
                        .compile()
                        .is_some_and(|resolved| visible.contains(&resolved))
            })
            .collect();
    }
    let mut kept: Vec<Value> = file
        .into_iter()
        .filter(|entry| {
            entry
                .rule
                .as_ref()
                .is_none_or(|entry| !replaced(entry) && !entry.same(rule))
        })
        .map(|entry| entry.value)
        .collect();
    let room = MAX_RULES - 1;
    if !siblings.is_empty() && kept.len() + siblings.len() > room {
        return Err(NoRoom);
    }
    kept.drain(..kept.len().saturating_sub(room));
    let mut next: Vec<Value> = siblings.iter().map(|rule| rule.wire()).collect();
    next.append(&mut kept);
    next.push(rule.wire());
    Ok(next)
}

/// The entries of the file with those of `theirs` that are no defaults, and what
/// became of these: a command, or keys, that somebody gave a shortcut here keep
/// it.
pub(crate) fn take_in(
    file: Vec<Entry>,
    theirs: &[Rule],
    came_before: impl Fn(&Rule) -> bool,
) -> (Vec<Value>, Sorted<Rule>) {
    let is_default = |rule: &Rule| DEFAULTS.iter().any(|default| default.same(rule));
    let own: Vec<Rule> = { file.iter() }
        .filter_map(|entry| entry.rule.clone())
        .filter(|rule| !is_default(rule))
        .collect();
    let mut entries = file;
    let mut sorted = Sorted::default();
    for rule in theirs.iter().filter(|rule| !is_default(rule)) {
        if own.iter().any(|own| own.same(rule)) {
            sorted.same.push(rule.clone());
            continue;
        }
        let is_taken = |own: &Rule| own.command == rule.command || own.clashes(rule);
        if own.iter().any(is_taken) || came_before(rule) {
            sorted.kept.push(rule.clone());
            continue;
        }
        // The default they gave up for it.
        let given_up = DEFAULTS.iter().find(|default| {
            default.command == rule.command && !theirs.iter().any(|their| their.same(default))
        });
        let before = { entries.iter() }
            .map(|entry| Entry {
                value: entry.value.clone(),
                rule: entry.rule.clone(),
            })
            .collect();
        let Ok(next) = upsert(before, rule, given_up) else {
            sorted.kept.push(rule.clone());
            continue;
        };
        entries = { next.into_iter() }
            .map(|value| Entry {
                rule: Rule::from_decoded(&value).filter(|rule| rule.compile().is_some()),
                value,
            })
            .collect();
        sorted.taken.push(rule.clone());
    }
    let entries = entries.into_iter().map(|entry| entry.value).collect();
    (entries, sorted)
}

/// The entries `removeKeybindingRule` writes.
pub(crate) fn remove(file: Vec<Entry>, target: &Rule) -> Vec<Value> {
    file.into_iter()
        .filter(|entry| entry.rule.as_ref().is_none_or(|rule| !rule.same(target)))
        .map(|entry| entry.value)
        .collect()
}
