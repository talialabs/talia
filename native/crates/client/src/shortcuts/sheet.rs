//! The sheet of every shortcut (`LayoutShortcutSheet`, `LayoutShortcutsOverlay.tsx`): the layout's
//! keys first, then every other command that has one. The workspaces are a Labs feature that this
//! app does not have, so their group and "Center it" are left out, as the web app does with it off.

use super::page::{self, label};
use super::{Context, Rule, Shortcut};

/// The keys that are pressed with the same modifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chord {
    pub modifiers: String,
    pub keys: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub label: String,
    pub chords: Vec<Chord>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub label: &'static str,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sheet {
    pub layout: Vec<Group>,
    pub others: Vec<Group>,
    /// "Layout Mod": the modifiers of `layout.cycleColumnWidth`.
    pub modifier: Option<String>,
}

type Rows = &'static [(&'static str, &'static [&'static str])];

/// `SHEET_LAYOUT_GROUPS`.
const LAYOUT: &[(&str, Rows)] = &[
    (
        "Focus and move",
        &[
            (
                "Focus a pane",
                &[
                    "layout.focusLeft",
                    "layout.focusUp",
                    "layout.focusRight",
                    "layout.focusDown",
                ],
            ),
            (
                "Move the pane",
                &[
                    "layout.moveLeft",
                    "layout.moveUp",
                    "layout.moveRight",
                    "layout.moveDown",
                ],
            ),
            (
                "First / last column",
                &["layout.focusFirstColumn", "layout.focusLastColumn"],
            ),
        ],
    ),
    (
        "Columns",
        &[
            ("Cycle ⅓ ½ ⅔", &["layout.cycleColumnWidth"]),
            ("Fill the window", &["layout.fill"]),
            (
                "Pull in / push out",
                &["layout.pullLeft", "layout.pullRight"],
            ),
        ],
    ),
    (
        "Tabs and panes",
        &[
            ("New tab", &["tab.new"]),
            ("Close tab", &["tab.close"]),
            ("Next / previous tab", &["tab.next", "tab.previous"]),
            (
                "New pane right / below",
                &["layout.splitRight", "layout.splitDown"],
            ),
        ],
    ),
];

/// `SHEET_AREAS`: every other command, by how it begins.
const AREAS: &[(&str, &[&str])] = &[
    (
        "Chat and threads",
        &["chat.", "thread.", "navigation.", "sidebar."],
    ),
    ("Composer", &["composer.", "modelPicker."]),
    (
        "Panels",
        &[
            "terminal.",
            "rightPanel.",
            "threadPanel.",
            "diff.",
            "preview.",
        ],
    ),
    ("Everything else", &[""]),
];

/// What the sheet shows of `rules`. The commands of `without` have nothing to run them here.
#[must_use]
pub fn sheet(rules: &[Rule], mac: bool, without: &[&str]) -> Sheet {
    let context = Context {
        mac,
        ..Context::default()
    };
    let holds = |rule: &&Rule| rule.when.as_ref().is_none_or(|when| when.holds(context));
    let first = |command: &str| {
        let mut of = rules.iter().filter(|rule| rule.command == command);
        of.find(holds).map(|rule| &rule.shortcut)
    };

    let layout = { LAYOUT.iter() }
        .map(|(group, rows)| Group {
            label: group,
            lines: { rows.iter() }
                .filter_map(|(words, commands)| {
                    let keys = commands.iter().filter_map(|command| first(command));
                    let chords = chords(keys, mac);
                    (!chords.is_empty()).then(|| Line {
                        label: (*words).to_owned(),
                        chords,
                    })
                })
                .collect(),
        })
        .filter(|group| !group.lines.is_empty())
        .collect();

    let shown = |command: &str| {
        let mut rows = LAYOUT.iter().flat_map(|(_, rows)| rows.iter());
        rows.any(|(_, commands)| commands.contains(&command))
    };
    let mut others: Vec<&str> = Vec::new();
    for rule in rules {
        let command = rule.command.as_str();
        let jump = command.rsplit_once(".jump.").is_some_and(|(_, number)| {
            number.len() == 1 && number.bytes().all(|b| b.is_ascii_digit())
        });
        let left_out = shown(command)
            || command.starts_with("layout.")
            || without.contains(&command)
            || jump
            || others.contains(&command);
        if !left_out && first(command).is_some() {
            others.push(command);
        }
    }
    let area = |command: &str| {
        let begins = |prefixes: &&[&str]| prefixes.iter().any(|p| command.starts_with(p));
        AREAS.iter().position(|(_, prefixes)| begins(prefixes))
    };
    let others = { AREAS.iter().enumerate() }
        .map(|(index, (group, _))| Group {
            label: group,
            lines: { others.iter() }
                .filter(|command| area(command) == Some(index))
                .map(|command| Line {
                    label: label(command),
                    chords: chords(first(command).into_iter(), mac),
                })
                .collect(),
        })
        .filter(|group| !group.lines.is_empty())
        .collect();

    Sheet {
        layout,
        others,
        modifier: first("layout.cycleColumnWidth").map(|keys| modifiers(keys, mac)),
    }
}

/// The modifiers as the platform writes them ("⌥⌘", "Ctrl+Alt").
fn modifiers(shortcut: &Shortcut, mac: bool) -> String {
    let mut caps = page::caps(shortcut, mac);
    caps.pop();
    caps.join(if mac { "" } else { "+" })
}

/// One chord per set of modifiers, the keys after it (`chordsFor`).
fn chords<'a>(shortcuts: impl Iterator<Item = &'a Shortcut>, mac: bool) -> Vec<Chord> {
    let mut chords: Vec<Chord> = Vec::new();
    for shortcut in shortcuts {
        let modifiers = modifiers(shortcut, mac);
        let key = match shortcut.key.as_str() {
            "arrowleft" => "←".to_owned(),
            "arrowup" => "↑".to_owned(),
            "arrowright" => "→".to_owned(),
            "arrowdown" => "↓".to_owned(),
            _ => page::caps(shortcut, mac).pop().unwrap_or_default(),
        };
        match chords.iter_mut().find(|one| one.modifiers == modifiers) {
            Some(chord) => {
                if !chord.keys.contains(&key) {
                    chord.keys.push(key);
                }
            }
            None => chords.push(Chord {
                modifiers,
                keys: vec![key],
            }),
        }
    }
    chords
}

#[cfg(test)]
mod tests {
    use super::super::defaults;
    use super::*;

    fn line<'a>(groups: &'a [Group], label: &str) -> Option<&'a Line> {
        let mut lines = groups.iter().flat_map(|group| &group.lines);
        lines.find(|line| line.label == label)
    }

    #[test]
    fn the_default_keys_stand_in_their_groups() {
        let sheet = sheet(defaults(), true, &["theme.select"]);
        let names: Vec<_> = sheet.layout.iter().map(|group| group.label).collect();
        assert_eq!(names, ["Focus and move", "Columns", "Tabs and panes"]);
        assert_eq!(sheet.modifier.as_deref(), Some("⌥⌘"));
        let focus = line(&sheet.layout, "Focus a pane").expect("a line");
        assert_eq!(focus.chords[0].keys, ["←", "↑", "→", "↓"]);
        assert_eq!(focus.chords[0].modifiers, "⌥⌘");
        assert!(line(&sheet.layout, "Center it").is_none());
        // Every other command once, none without a function, none of the numbered jumps.
        let others: Vec<_> = sheet.others.iter().flat_map(|group| &group.lines).collect();
        assert!(line(&sheet.others, &label("theme.select")).is_none());
        assert!(line(&sheet.others, &label("thread.jump.1")).is_none());
        assert!(line(&sheet.others, &label("sidebar.toggle")).is_some());
        let mut names: Vec<_> = others.iter().map(|line| &line.label).collect();
        let all = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all);
    }
}
