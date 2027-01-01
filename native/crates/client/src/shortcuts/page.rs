//! What the Keybindings settings show and write (`KeybindingsSettings.logic.ts`): the rows of the
//! table with their source and conflicts, the search, conditions as words, the key a press is
//! recorded as, and the calls that change a binding. The answers are recorded from the web app's
//! own code (`tests/upstream/keys_page.mjs`).

use std::collections::{BTreeSet, HashMap};

use serde_json::{Value, json};

use super::{Context, Rule, Shortcut, Stroke, When, normal, shortcut_key, with_modifier};

/// `STATIC_KEYBINDING_COMMANDS`: every command the app knows without a project.
pub const COMMANDS: &[(&str, &str)] = &[
    ("workspace.focusNext", "Focus Next Workspace Area"),
    ("workspace.focusPrevious", "Focus Previous Workspace Area"),
    ("sidebar.toggle", "Sidebar: Toggle"),
    ("navigation.back", "Navigation: Back"),
    ("navigation.forward", "Navigation: Forward"),
    ("terminal.toggle", "Terminal: Toggle"),
    ("terminal.split", "Terminal: Split"),
    ("terminal.splitVertical", "Terminal: Split Vertical"),
    ("terminal.new", "Terminal: New"),
    ("terminal.close", "Terminal: Close"),
    ("terminal.previous", "Terminal: Previous"),
    ("terminal.next", "Terminal: Next"),
    ("rightPanel.toggle", "Right Panel: Toggle"),
    ("threadPanel.toggle", "Thread Panel: Toggle"),
    (
        "rightPanel.toggleMaximized",
        "Right Panel: Toggle Maximized",
    ),
    ("rightPanel.close", "Right Panel: Close"),
    ("view.reopenClosed", "Reopen Closed Tab"),
    ("pullRequest.copyNumber", "Pull Request: Copy Number"),
    ("diff.toggle", "Diff: Toggle"),
    ("pullRequests.toggle", "Pull Requests: Toggle"),
    ("preview.toggle", "Preview: Toggle"),
    ("preview.refresh", "Preview: Refresh"),
    ("preview.focusUrl", "Preview: Focus URL"),
    ("preview.zoomIn", "Preview: Zoom In"),
    ("preview.zoomOut", "Preview: Zoom Out"),
    ("preview.resetZoom", "Preview: Reset Zoom"),
    ("preview.find", "Preview: Find on Page"),
    ("commandPalette.toggle", "Command Palette: Toggle"),
    ("filePicker.toggle", "File Picker: Toggle"),
    ("projectSearch.toggle", "Project Search: Toggle"),
    ("usage.open", "Usage: Toggle"),
    ("theme.select", "Theme: Select"),
    ("appearance.cycle", "Appearance: Cycle"),
    ("themeEditor.toggle", "Theme Editor: Toggle"),
    ("composer.stash", "Composer: Stash"),
    (
        "composer.sendAlternate",
        "Composer: Opposite Queue or Steer Action",
    ),
    ("composer.sendBackground", "Composer: Start in Background"),
    (
        "composer.sendAndNewThread",
        "Composer: Send and Start New Thread",
    ),
    (
        "composer.sendAndNextThread",
        "Composer: Send and Go to Next Thread",
    ),
    ("composer.dictation", "Composer: Start or Finish Dictation"),
];

/// The names of the commands that the list above takes from elsewhere in the contract.
const MORE: &[(&str, &str)] = &[
    ("composer.host", "Composer: Host"),
    ("composer.cycleHost", "Composer: Cycle Host"),
    ("composer.effort", "Composer: Effort"),
    ("composer.mode", "Composer: Mode"),
    ("composer.workspace", "Composer: Workspace"),
    ("composer.previousWorktree", "Composer: Previous Worktree"),
    ("composer.branch", "Composer: Branch"),
    ("composer.increaseEffort", "Composer: Increase Effort"),
    ("composer.decreaseEffort", "Composer: Decrease Effort"),
    ("chat.new", "Chat: New"),
    ("chat.newLocal", "Chat: New Local"),
    ("chat.newWithoutProject", "Chat: New Without Project"),
    ("chat.citeSelection", "Chat: Cite Selection"),
    ("chat.find", "Chat: Find"),
    ("editor.openFavorite", "Editor: Open Favorite"),
    ("modelPicker.toggle", "Model Picker: Toggle"),
    (
        "modelPicker.previousProvider",
        "Model Picker: Previous Provider",
    ),
    ("modelPicker.nextProvider", "Model Picker: Next Provider"),
    ("thread.stop", "Thread: Stop"),
    (
        "thread.steerQueuedMessage",
        "Queue: Send First Queued Message",
    ),
    (
        "thread.editQueuedMessage",
        "Queue: Edit Last Queued Message",
    ),
    ("thread.previous", "Thread: Previous"),
    ("thread.next", "Thread: Next"),
    ("thread.previousTurn", "Thread: Previous Turn"),
    ("thread.nextTurn", "Thread: Next Turn"),
    ("thread.recent.next", "Recent Threads: Next"),
    ("thread.recent.previous", "Recent Threads: Previous"),
    ("thread.copyReference", "Copy Link: Right Panel or Thread"),
    ("thread.toggleRead", "Thread: Toggle Read/Unread"),
    ("thread.settle", "Thread: Settle"),
    ("thread.pin", "Thread: Pin"),
    ("thread.popout", "Thread: Pop Out into Window"),
    ("thread.regenerateTitle", "Thread: Regenerate Title"),
    ("thread.undo", "Thread: Undo"),
    ("git.commitPush", "Git: Commit Push"),
    ("tab.new", "Tab: New"),
    ("tab.close", "Tab: Close"),
    ("tab.next", "Tab: Next"),
    ("tab.previous", "Tab: Previous"),
    ("rightPanel.new", "Right Panel: New"),
    ("layout.splitRight", "Layout: Split Right"),
    ("layout.splitDown", "Layout: Split Down"),
    ("layout.fill", "Layout: Fill"),
    ("layout.focusLeft", "Layout: Focus Left"),
    ("layout.focusRight", "Layout: Focus Right"),
    ("layout.focusUp", "Layout: Focus Up"),
    ("layout.focusDown", "Layout: Focus Down"),
    ("layout.moveLeft", "Layout: Move Left"),
    ("layout.moveRight", "Layout: Move Right"),
    ("layout.moveUp", "Layout: Move Up"),
    ("layout.moveDown", "Layout: Move Down"),
    ("layout.focusFirstColumn", "Layout: Focus First Column"),
    ("layout.focusLastColumn", "Layout: Focus Last Column"),
    ("layout.cycleColumnWidth", "Layout: Cycle Column Width"),
    ("layout.centerColumn", "Layout: Center Column"),
    ("layout.pullLeft", "Layout: Pull Left"),
    ("layout.pullRight", "Layout: Pull Right"),
    ("layout.shortcutSheet", "Layout: Shortcut Sheet"),
    ("layout.focusWorkspaceDown", "Layout: Focus Workspace Down"),
    ("layout.focusWorkspaceUp", "Layout: Focus Workspace Up"),
    (
        "layout.moveToWorkspaceDown",
        "Layout: Move To Workspace Down",
    ),
    ("layout.moveToWorkspaceUp", "Layout: Move To Workspace Up"),
    ("layout.moveWorkspaceDown", "Layout: Move Workspace Down"),
    ("layout.moveWorkspaceUp", "Layout: Move Workspace Up"),
    ("layout.overview", "Layout: Overview"),
    ("usage.cost", "Usage: Cost"),
    ("usage.tokens", "Usage: Tokens"),
    ("usage.limits", "Usage: Limits"),
    ("usage.period.day", "Usage: Period: Past 24h"),
    ("usage.period.week", "Usage: Period: 7 days"),
    ("usage.period.month", "Usage: Period: 30 days"),
    ("usage.period.quarter", "Usage: Period: 90 days"),
];

/// Only the web app's scrolling workspaces answer these, which this app does not have
/// (`isScrollingWorkspaceCommand`).
const SCROLLING: &[&str] = &[
    "layout.focusWorkspaceDown",
    "layout.focusWorkspaceUp",
    "layout.moveToWorkspaceDown",
    "layout.moveToWorkspaceUp",
    "layout.moveWorkspaceDown",
    "layout.moveWorkspaceUp",
    "layout.overview",
    "layout.centerColumn",
];

/// The usage page's commands stand together, in this order (`usageCommandOrder`).
const USAGE: &[&str] = &[
    "usage.open",
    "usage.cost",
    "usage.tokens",
    "usage.limits",
    "usage.period.day",
    "usage.period.week",
    "usage.period.month",
    "usage.period.quarter",
];

/// The conditions that are always offered (`CORE_WHEN_VARIABLES`).
const CORE: &[&str] = &[
    "terminalFocus",
    "terminalOpen",
    "previewOpen",
    "composerEmpty",
    "isWeb",
    "isDesktop",
    "true",
    "false",
];

#[must_use]
pub fn label(command: &str) -> String {
    let known = COMMANDS.iter().chain(MORE);
    if let Some((_, words)) = known.into_iter().find(|(of, _)| *of == command) {
        return (*words).to_owned();
    }
    let jump = |prefix: &str| {
        let number = command.strip_prefix(prefix)?;
        (number.len() == 1 && number.bytes().all(|b| b.is_ascii_digit())).then_some(number)
    };
    if let Some(number) = jump("thread.jump.") {
        return format!("Thread: Jump: {number}");
    }
    if let Some(number) = jump("modelPicker.jump.") {
        return format!("Model Picker: Jump: {number}");
    }
    let script = command.strip_prefix("script.");
    if let Some(name) = script.and_then(|name| name.strip_suffix(".run")) {
        return format!("Run Script: {}", title(name));
    }
    let parts: Vec<String> = command.split('.').map(title).collect();
    parts.join(": ")
}

/// `titleCaseCommandSegment`.
fn title(segment: &str) -> String {
    let mut spaced = String::new();
    let mut before = None;
    for c in segment.chars() {
        let small = before.is_some_and(|b: char| b.is_ascii_lowercase() || b.is_ascii_digit());
        if small && c.is_ascii_uppercase() {
            spaced.push(' ');
        }
        spaced.push(c);
        before = Some(c);
    }
    let words = spaced.split(|c: char| c.is_whitespace() || c == '-' || c == '_');
    let words = words.filter(|word| !word.is_empty()).map(|word| {
        let mut chars = word.chars();
        let first = chars.next().map(|c| c.to_uppercase().to_string());
        format!("{}{}", first.unwrap_or_default(), chars.as_str())
    });
    words.collect::<Vec<_>>().join(" ")
}

/// How `localeCompare` orders the ASCII marks, which all come before digits and letters.
const MARKS: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

fn weight(c: char) -> u32 {
    let at = MARKS.chars().position(|mark| mark == c);
    match at {
        Some(at) => u32::try_from(at).unwrap_or(0),
        None if c.is_ascii_digit() => 100 + u32::from(c),
        None if c.is_ascii_alphabetic() => 1_000 + u32::from(c.to_ascii_lowercase()),
        None => 10_000 + u32::from(c),
    }
}

/// `localeCompare` for the words here: letters first without their case, then small before large.
pub(crate) fn collate(left: &str, right: &str) -> std::cmp::Ordering {
    let weights = |text: &str| text.chars().map(weight).collect::<Vec<_>>();
    let case = |text: &str| text.chars().map(char::is_uppercase).collect::<Vec<_>>();
    weights(left)
        .cmp(&weights(right))
        .then_with(|| case(left).cmp(&case(right)))
}

/// `compareCommands`.
fn compare(left: &str, right: &str, key: impl Fn(&str) -> String) -> std::cmp::Ordering {
    let rank = |command: &str| USAGE.iter().position(|one| *one == command);
    let (one, two) = (rank(left), rank(right));
    if let (Some(one), Some(two)) = (one, two) {
        return one.cmp(&two);
    }
    let first = "usage.cost";
    let left = key(if one.is_some() { first } else { left });
    let right = key(if two.is_some() { first } else { right });
    collate(&left, &right)
}

fn parts(shortcut: &Shortcut) -> Vec<&str> {
    let mut parts = Vec::new();
    let held = [
        (shortcut.primary, "mod"),
        (shortcut.meta, "meta"),
        (shortcut.ctrl, "ctrl"),
        (shortcut.alt, "alt"),
        (shortcut.shift, "shift"),
    ];
    parts.extend(held.iter().filter(|(on, _)| *on).map(|(_, name)| *name));
    parts.push(match shortcut.key.as_str() {
        " " => "space",
        "escape" => "esc",
        key => key,
    });
    parts
}

/// The keys as a binding is written (`shortcutToKeybindingInput`).
#[must_use]
pub fn input(shortcut: &Shortcut) -> String {
    parts(shortcut).join("+")
}

/// `formatShortcutKeyLabel`.
fn key_label(key: &str) -> String {
    match key {
        " " => "Space".into(),
        "escape" => "Esc".into(),
        "arrowup" => "Up".into(),
        "arrowdown" => "Down".into(),
        "arrowleft" => "Left".into(),
        "arrowright" => "Right".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        key if key.chars().count() == 1 => key.to_uppercase(),
        key => title_first(key),
    }
}

fn title_first(word: &str) -> String {
    let mut chars = word.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string());
    format!("{}{}", first.unwrap_or_default(), chars.as_str())
}

/// The keys to draw, one cap each (`formatShortcutKeyParts`).
#[must_use]
pub fn caps(shortcut: &Shortcut, mac: bool) -> Vec<String> {
    let held = [
        (
            shortcut.ctrl || shortcut.primary && !mac,
            if mac { "⌃" } else { "Ctrl" },
        ),
        (shortcut.alt, if mac { "⌥" } else { "Alt" }),
        (shortcut.shift, if mac { "⇧" } else { "Shift" }),
        (
            shortcut.meta || shortcut.primary && mac,
            if mac { "⌘" } else { "Meta" },
        ),
    ];
    let mut caps: Vec<String> = held
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, cap)| (*cap).to_owned())
        .collect();
    caps.push(key_label(&shortcut.key));
    caps
}

/// `formatShortcutLabel`.
#[must_use]
pub fn shown(shortcut: &Shortcut, mac: bool) -> String {
    caps(shortcut, mac).join(if mac { "" } else { "+" })
}

/// Two shortcuts with the same answer here are the same chord (`shortcutConflictKey`).
pub(super) fn chord(shortcut: &Shortcut, mac: bool) -> (String, [bool; 4]) {
    let meta = shortcut.meta || shortcut.primary && mac;
    let ctrl = shortcut.ctrl || shortcut.primary && !mac;
    (
        shortcut.key.clone(),
        [meta, ctrl, shortcut.shift, shortcut.alt],
    )
}

/// The keys an entry of a menu shows for a command, as [`input`] writes them: `usual` while it
/// still runs the command, else those of the latest rule that does. None when no key does.
#[must_use]
pub fn menu_keys(rules: &[Rule], command: &str, usual: &str, mac: bool) -> Option<String> {
    let context = Context {
        mac,
        ..Context::default()
    };
    // What the keys do while nothing has the keyboard.
    let runs = |keys: &Shortcut| {
        let chosen = chord(keys, mac);
        let rule = rules.iter().rev().find(|rule| {
            chord(&rule.shortcut, mac) == chosen
                && rule.when.as_ref().is_none_or(|when| when.holds(context))
        });
        rule.is_some_and(|rule| rule.command == command)
    };
    let found = parse_keys(usual).filter(&runs).or_else(|| {
        let own = rules.iter().rev().filter(|rule| rule.command == command);
        own.map(|rule| rule.shortcut.clone()).find(&runs)
    })?;
    Some(input(&found))
}

/// The keys a binding is written with (`parseKeybindingShortcut`).
#[must_use]
pub fn parse_keys(value: &str) -> Option<Shortcut> {
    let lower = value.to_lowercase();
    let mut tokens: Vec<&str> = lower.split('+').map(str::trim).collect();
    let mut empty = 0;
    while tokens.last() == Some(&"") {
        tokens.pop();
        empty += 1;
    }
    match empty {
        2 => tokens.push("+"),
        0 => {}
        _ => return None,
    }
    if tokens.iter().any(|token| token.is_empty()) {
        return None;
    }
    let mut shortcut = Shortcut::default();
    let mut key = None;
    for token in tokens {
        match token {
            "cmd" | "meta" => shortcut.meta = true,
            "ctrl" | "control" => shortcut.ctrl = true,
            "shift" => shortcut.shift = true,
            "alt" | "option" => shortcut.alt = true,
            "mod" => shortcut.primary = true,
            _ => {
                if key.is_some() || token.contains(char::is_whitespace) {
                    return None;
                }
                key = Some(match token {
                    "space" => " ".to_owned(),
                    "esc" => "escape".to_owned(),
                    token => token.to_owned(),
                });
            }
        }
    }
    shortcut.key = key?;
    Some(shortcut)
}

/// A condition as words (`whenAstToExpression`); empty for none.
#[must_use]
pub fn words(node: Option<&When>) -> String {
    let wrapped = |node: &When| match node {
        When::Is(_) | When::Not(_) => words(Some(node)),
        _ => format!("({})", words(Some(node))),
    };
    match node {
        None => String::new(),
        Some(When::Is(name)) => name.clone(),
        Some(When::Not(node)) => format!("!{}", wrapped(node)),
        Some(When::And(left, right)) => format!("{} && {}", wrapped(left), wrapped(right)),
        Some(When::Or(left, right)) => format!("{} || {}", wrapped(left), wrapped(right)),
    }
}

/// The same with no space and no bracket that changes nothing: never longer than what was typed for it.
fn short(node: &When) -> String {
    let held = |node: &When, bracketed: bool| match bracketed {
        true => format!("({})", short(node)),
        false => short(node),
    };
    let (and, or) = (
        |node: &When| matches!(node, When::And(..)),
        |node: &When| matches!(node, When::Or(..)),
    );
    match node {
        When::Is(name) => name.clone(),
        When::Not(node) => format!("!{}", held(node, and(node) || or(node))),
        When::And(left, right) => {
            let right_held = held(right, and(right) || or(right));
            format!("{}&&{right_held}", held(left, or(left)))
        }
        When::Or(left, right) => format!("{}||{}", short(left), held(right, or(right))),
    }
}

fn is_too_long(text: &str) -> bool {
    text.encode_utf16().count() > LONGEST
}

/// A condition as it is typed and sent: as [`words`], or as short as it can be where that is longer
/// than a server takes. With its spaces and brackets `a&&a&&a` becomes twice as long.
#[must_use]
pub fn kept(node: Option<&When>) -> String {
    let words = words(node);
    match node {
        Some(node) if is_too_long(&words) => short(node),
        _ => words,
    }
}

/// How deep a condition may be (`MAX_WHEN_EXPRESSION_DEPTH`).
const DEEPEST: usize = 64;

/// How long one may be, which every server checks (`MAX_KEYBINDING_WHEN_LENGTH`).
const LONGEST: usize = 256;

/// What is said under one that is longer. A chain of many thousand conditions is a tree as deep,
/// which nothing here could go through.
pub const LONG_WHEN: &str = "A condition has at most 256 characters.";

/// What is said under a condition that cannot be read.
pub const BAD_WHEN: &str = "Use variables with !, &&, ||, and parentheses.";

#[derive(PartialEq)]
enum Token {
    Name(String),
    And,
    Or,
    Not,
    Open,
    Close,
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let (token, length) = if c.is_whitespace() {
            (None, c.len_utf8())
        } else if rest.starts_with("&&") {
            (Some(Token::And), 2)
        } else if rest.starts_with("||") {
            (Some(Token::Or), 2)
        } else if c == '!' {
            (Some(Token::Not), 1)
        } else if c == '(' {
            (Some(Token::Open), 1)
        } else if c == ')' {
            (Some(Token::Close), 1)
        } else if c.is_ascii_alphabetic() || c == '_' {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || "_.-".contains(c)))
                .unwrap_or(rest.len());
            (Some(Token::Name(rest[..end].to_owned())), end)
        } else {
            return None;
        };
        tokens.extend(token);
        rest = &rest[length..];
    }
    Some(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn take(&mut self, token: &Token) -> bool {
        let there = self.tokens.get(self.at) == Some(token);
        self.at += usize::from(there);
        there
    }

    fn primary(&mut self, depth: usize) -> Option<When> {
        if depth > DEEPEST {
            return None;
        }
        if let Some(Token::Name(name)) = self.tokens.get(self.at) {
            let name = name.clone();
            self.at += 1;
            return Some(When::Is(name));
        }
        if self.take(&Token::Open) {
            let node = self.or(depth + 1)?;
            return self.take(&Token::Close).then_some(node);
        }
        None
    }

    fn unary(&mut self, depth: usize) -> Option<When> {
        let mut nots = 0;
        while self.take(&Token::Not) {
            nots += 1;
            if nots > DEEPEST {
                return None;
            }
        }
        let mut node = self.primary(depth)?;
        for _ in 0..nots {
            node = When::Not(Box::new(node));
        }
        Some(node)
    }

    fn and(&mut self, depth: usize) -> Option<When> {
        let mut left = self.unary(depth)?;
        while self.take(&Token::And) {
            left = When::And(Box::new(left), Box::new(self.unary(depth)?));
        }
        Some(left)
    }

    fn or(&mut self, depth: usize) -> Option<When> {
        let mut left = self.and(depth)?;
        while self.take(&Token::Or) {
            left = When::Or(Box::new(left), Box::new(self.and(depth)?));
        }
        Some(left)
    }
}

/// A typed condition (`parseWhenExpressionDraft`): none for an empty one.
///
/// # Errors
/// [`BAD_WHEN`] for one that cannot be read, [`LONG_WHEN`] for one that is too long to be kept.
pub fn parse_when(text: &str) -> Result<Option<When>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if is_too_long(text) {
        return Err(LONG_WHEN);
    }
    let parsed = tokens(text).and_then(|tokens| {
        let mut parser = Parser { tokens, at: 0 };
        let node = parser.or(0)?;
        (parser.at == parser.tokens.len()).then_some(node)
    });
    parsed.map(Some).ok_or(BAD_WHEN)
}

fn names(node: &When, into: &mut BTreeSet<String>) {
    match node {
        When::Is(name) => {
            into.insert(name.clone());
        }
        When::Not(node) => names(node, into),
        When::And(left, right) | When::Or(left, right) => {
            names(left, into);
            names(right, into);
        }
    }
}

/// The conditions that are offered: the common ones, then those the defaults use
/// (`buildWhenVariableOptions`).
#[must_use]
pub fn variables() -> Vec<String> {
    let mut used = BTreeSet::new();
    for rule in super::defaults() {
        if let Some(when) = &rule.when {
            names(when, &mut used);
        }
    }
    let mut all: Vec<String> = CORE.iter().map(|name| (*name).to_owned()).collect();
    let mut more: Vec<String> = used
        .into_iter()
        .filter(|name| !CORE.contains(&name.as_str()))
        .collect();
    more.sort_by(|left, right| collate(left, right));
    all.extend(more);
    all
}

/// The names in a condition that nothing answers (`unknownWhenVariables`).
#[must_use]
pub fn unknown(node: Option<&When>) -> Vec<String> {
    let mut used = BTreeSet::new();
    if let Some(node) = node {
        names(node, &mut used);
    }
    let known = variables();
    used.into_iter()
        .filter(|name| !known.contains(name))
        .collect()
}

/// `platformAllowsWhen`: none where the platform does not decide.
fn allows(node: &When, mac: bool) -> Option<bool> {
    match node {
        When::Is(name) => (name == "isMac").then_some(mac),
        When::Not(node) => allows(node, mac).map(|value| !value),
        When::And(left, right) => match (allows(left, mac), allows(right, mac)) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        },
        When::Or(left, right) => match (allows(left, mac), allows(right, mac)) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Default,
    Custom,
    Project,
}

impl Source {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Custom => "Custom",
            Self::Project => "Project",
        }
    }
}

/// One line of the table (`KeybindingRow`).
#[derive(Clone, Debug)]
pub struct Row {
    pub command: String,
    pub key: String,
    pub when: String,
    pub source: Source,
    pub unassigned: bool,
    pub default_key: Option<String>,
    pub default_when: String,
    /// None for a command that has no shortcut at all.
    pub binding: Option<Rule>,
    pub conflicts: Vec<String>,
    /// The chords that reach this rule past the later ones.
    pub previews: Vec<String>,
}

impl Row {
    /// The same for the same line.
    #[must_use]
    pub fn id(&self) -> String {
        format!("{} {} {}", self.command, self.key, self.when)
    }

    /// The condition as it is typed and sent ([`kept`]).
    #[must_use]
    pub fn kept_when(&self) -> String {
        let bound = self.binding.as_ref().and_then(|rule| rule.when.as_ref());
        match bound {
            Some(_) if is_too_long(&self.when) => kept(bound),
            _ => self.when.clone(),
        }
    }
}

/// `sourceForBinding`.
fn source(rule: &Rule, when: &str) -> Source {
    if rule.command.starts_with("script.") {
        return Source::Project;
    }
    let key = input(&rule.shortcut);
    let default = super::defaults().iter().any(|one| {
        one.command == rule.command
            && input(&one.shortcut) == key
            && words(one.when.as_ref()) == when
    });
    if default {
        Source::Default
    } else {
        Source::Custom
    }
}

/// The default that a rule stands for (`defaultBindingForBinding`).
fn default_of<'a>(rule: &Rule, rules: &[Rule]) -> Option<&'a Rule> {
    let defaults: &'static [Rule] = super::defaults();
    let key = input(&rule.shortcut);
    let when = words(rule.when.as_ref());
    let bound = |one: &Rule| {
        let (key, when) = (input(&one.shortcut), words(one.when.as_ref()));
        rules.iter().any(|other| {
            let other_when = words(other.when.as_ref());
            other.command == one.command
                && input(&other.shortcut) == key
                && (other_when == when || other_when == "false")
        })
    };
    let own = |one: &&Rule| one.command == rule.command;
    let same_key = |one: &&Rule| own(one) && input(&one.shortcut) == key;
    let same_when = |one: &&Rule| own(one) && words(one.when.as_ref()) == when;
    defaults
        .iter()
        .find(|one| same_key(one) && words(one.when.as_ref()) == when)
        .or_else(|| {
            (when == "false")
                .then(|| defaults.iter().find(same_key))
                .flatten()
        })
        .or_else(|| {
            defaults
                .iter()
                .find(|one| same_when(one) && !bound(one))
                .or_else(|| defaults.iter().find(same_when))
        })
        .or_else(|| defaults.iter().rev().find(|one| own(one) && !bound(one)))
        .or_else(|| defaults.iter().rev().find(own))
}

/// Conditions under which two bindings of one chord meet (`conflictsWithWhen`).
fn meet(left: &str, right: &str) -> bool {
    if left == "false" || right == "false" {
        return false;
    }
    let always = |when: &str| when.is_empty() || when == "true";
    always(left) || always(right) || left == right
}

/// The names of the commands whose keys and condition meet these (`keybindingConflictLabels`).
#[must_use]
pub fn conflicts(rows: &[Row], row: Option<&str>, key: &str, when: &str, mac: bool) -> Vec<String> {
    if key.trim().is_empty() {
        return Vec::new();
    }
    let Some(shortcut) = parse_keys(key) else {
        return Vec::new();
    };
    let chosen = chord(&shortcut, mac);
    let found: BTreeSet<String> = rows
        .iter()
        .filter(|other| Some(other.id().as_str()) != row)
        .filter(|other| {
            let binding = other.binding.as_ref();
            binding.is_some_and(|binding| chord(&binding.shortcut, mac) == chosen)
                && meet(&other.when, when)
        })
        .map(|other| label(&other.command))
        .collect();
    found.into_iter().collect()
}

/// The lines of the table (`buildKeybindingRows`), over the rules in effect. `send` is the
/// "Send shortcut" setting.
#[must_use]
pub fn rows(rules: &[Rule], mac: bool, send: &str) -> Vec<Row> {
    let modes: &[bool] = match send {
        "mod-enter-multiline" => &[false, true],
        "mod-enter" => &[true],
        _ => &[false],
    };
    let mut previews: Vec<Vec<String>> = vec![Vec::new(); rules.len()];
    for &modified in modes {
        let mut later = BTreeSet::new();
        for (index, rule) in rules.iter().enumerate().rev() {
            let when = words(rule.when.as_ref());
            if when == "false" {
                continue;
            }
            let other = with_modifier(rule).filter(|_| modified);
            let shortcut = other.as_ref().unwrap_or(&rule.shortcut);
            let key = chord(shortcut, mac);
            let condition = if when == "true" { "" } else { &when };
            let here = (key.clone(), condition.to_owned());
            if !later.contains(&(key, String::new())) && !later.contains(&here) {
                let shown = shown(shortcut, mac);
                if !previews[index].contains(&shown) {
                    previews[index].push(shown);
                }
            }
            later.insert(here);
        }
    }
    let mut rows: Vec<Row> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut put = |rows: &mut Vec<Row>, row: Row| match at.get(&row.id()) {
        Some(&index) => rows[index] = row,
        None => {
            at.insert(row.id(), rows.len());
            rows.push(row);
        }
    };
    for (rule, previews) in rules.iter().zip(previews) {
        if rule.when.as_ref().and_then(|when| allows(when, mac)) == Some(false) {
            continue;
        }
        let default = default_of(rule, rules);
        let key = input(&rule.shortcut);
        let when = words(rule.when.as_ref());
        let row = Row {
            command: rule.command.clone(),
            source: source(rule, &when),
            unassigned: when == "false" && default.is_some_and(|one| input(&one.shortcut) == key),
            default_key: default.map(|one| input(&one.shortcut)),
            default_when: words(default.and_then(|one| one.when.as_ref())),
            binding: Some(rule.clone()),
            conflicts: Vec::new(),
            previews,
            key,
            when,
        };
        put(&mut rows, row);
    }
    let bound: BTreeSet<&str> = rules.iter().map(|rule| rule.command.as_str()).collect();
    for command in all_commands().filter(|command| !bound.contains(command)) {
        let row = Row {
            command: command.to_owned(),
            key: String::new(),
            when: String::new(),
            source: Source::Default,
            unassigned: true,
            default_key: None,
            default_when: String::new(),
            binding: None,
            conflicts: Vec::new(),
            previews: Vec::new(),
        };
        put(&mut rows, row);
    }
    let found: Vec<Vec<String>> = rows
        .iter()
        .map(|row| conflicts(&rows, Some(&row.id()), &row.key, &row.when, mac))
        .collect();
    for (row, found) in rows.iter_mut().zip(found) {
        row.conflicts = found;
    }
    rows.sort_by(|left, right| {
        compare(&left.command, &right.command, str::to_owned)
            .then_with(|| collate(&left.key, &right.key))
    });
    rows
}

/// `STATIC_KEYBINDING_COMMANDS`, in the contract's order.
/// Every command of the web app's table, `thread.jump.1` and its like by number.
pub fn all_commands() -> impl Iterator<Item = &'static str> {
    let statics = COMMANDS.iter().chain(MORE).map(|(command, _)| *command);
    // `rightPanel.new` has a name and is not among them.
    let statics = statics.filter(|command| *command != "rightPanel.new");
    let jumps = JUMPS.iter().copied();
    statics.chain(jumps)
}

const JUMPS: &[&str] = &[
    "thread.jump.1",
    "thread.jump.2",
    "thread.jump.3",
    "thread.jump.4",
    "thread.jump.5",
    "thread.jump.6",
    "thread.jump.7",
    "thread.jump.8",
    "thread.jump.9",
    "modelPicker.jump.1",
    "modelPicker.jump.2",
    "modelPicker.jump.3",
    "modelPicker.jump.4",
    "modelPicker.jump.5",
    "modelPicker.jump.6",
    "modelPicker.jump.7",
    "modelPicker.jump.8",
    "modelPicker.jump.9",
];

/// Whether the page lists this command here. A thread's own window is the web app's alone too.
#[must_use]
pub fn listed(command: &str) -> bool {
    !SCROLLING.contains(&command) && command != "thread.popout" && !super::left_out(command)
}

/// The parts of the page (`KEYBINDING_GROUPS`): their names, and what the ids of their commands
/// begin with.
const PARTS: &[(&str, &[&str])] = &[
    (
        "Navigation",
        &[
            "navigation",
            "sidebar",
            "rightPanel",
            "commandPalette",
            "filePicker",
            "projectSearch",
            "editor",
        ],
    ),
    ("Threads", &["thread", "chat", "pullRequest"]),
    ("Composer", &["composer", "modelPicker"]),
    ("Terminal", &["terminal"]),
    ("Preview & diff", &["preview", "diff"]),
    ("Appearance", &["theme", "appearance", "themeEditor"]),
    ("Project scripts", &["script"]),
];

/// The lines by the parts of the page, without the empty ones (`groupKeybindingRows`).
#[must_use]
pub fn parted<'a>(rows: &[&'a Row]) -> Vec<(&'static str, Vec<&'a Row>)> {
    let part = |row: &Row| {
        let first = row.command.split('.').next().unwrap_or_default();
        let found = PARTS.iter().find(|(_, own)| own.contains(&first));
        found.map_or(OTHER, |(name, _)| *name)
    };
    let names = PARTS.iter().map(|(name, _)| *name).chain([OTHER]);
    names
        .map(|name| {
            let own = rows.iter().copied().filter(|row| part(row) == name);
            (name, own.collect::<Vec<_>>())
        })
        .filter(|(_, own)| !own.is_empty())
        .collect()
}

const OTHER: &str = "Other";

/// The commands a new binding can be for, by name (`buildKeybindingCommandOptions`).
#[must_use]
pub fn options(rules: &[Rule]) -> Vec<String> {
    let mut all: BTreeSet<&str> = all_commands().collect();
    all.extend(rules.iter().map(|rule| rule.command.as_str()));
    let mut all: Vec<&str> = all.into_iter().filter(|command| listed(command)).collect();
    all.sort_by(|left, right| compare(left, right, label));
    all.into_iter().map(str::to_owned).collect()
}

/// Small letters without their accents (`foldSearchText`, as far as a search here needs it).
fn fold(text: &str) -> String {
    let marks = '\u{300}'..='\u{36f}';
    let lower = text.to_lowercase();
    lower.chars().filter(|c| !marks.contains(c)).collect()
}

/// What the words for a key are called in a search (`shortcutSearchAliases`).
fn token(part: &str) -> String {
    let token = fold(part);
    match token.as_str() {
        "cmd" | "command" | "⌘" => "meta".into(),
        "control" | "⌃" => "ctrl".into(),
        "option" | "⌥" => "alt".into(),
        "⇧" => "shift".into(),
        "escape" => "esc".into(),
        _ => token,
    }
}

/// The lines that fit what is searched for (`filterKeybindingRows`).
#[must_use]
pub fn matching<'a>(rows: &'a [Row], query: &str, mac: bool) -> Vec<&'a Row> {
    let query = fold(query.trim());
    if query.is_empty() {
        return rows.iter().collect();
    }
    if query == "+" {
        let plus = |row: &&Row| row.binding.as_ref().is_some_and(|b| b.shortcut.key == "+");
        return rows.iter().filter(plus).collect();
    }
    let has = |text: &str| fold(text).contains(&query);
    let unassigned = has("Unassigned");
    let always = has("Always");
    let mut spaced = String::new();
    for c in query.chars() {
        if "⌘⌃⌥⇧".contains(c) {
            spaced.extend([' ', c, ' ']);
        } else {
            spaced.push(c);
        }
    }
    let mut tokens: Vec<String> = spaced
        .split(|c: char| c == '+' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(token)
        .collect();
    // A leading +, a doubled separator, or a + after a key's sign is the key itself.
    let solid: String = query.chars().filter(|c| !c.is_whitespace()).collect();
    let after_sign = ["⌘+", "⌃+", "⌥+", "⇧+"]
        .iter()
        .any(|end| solid.ends_with(end));
    if query.starts_with('+') || solid.contains("++") || after_sign {
        tokens.push("+".into());
    }
    let pressed = |shortcut: &Shortcut| {
        let caps = caps(shortcut, mac);
        let parts: Vec<String> = parts(shortcut)
            .into_iter()
            .chain(caps.iter().map(String::as_str))
            .map(token)
            .collect();
        !tokens.is_empty() && tokens.iter().all(|one| parts.contains(one))
    };
    let fits = |row: &&Row| {
        let binding = row.binding.as_ref();
        has(&row.command)
            || has(&label(&row.command))
            || has(&row.key)
            || ((row.unassigned || binding.is_none()) && unassigned)
            || binding.is_some_and(|binding| {
                has(&shown(&binding.shortcut, mac)) || pressed(&binding.shortcut)
            })
            || has(&row.when)
            || (!row.unassigned && row.when.is_empty() && always)
            || has(row.source.name())
    };
    rows.iter().filter(fits).collect()
}

/// `US_SHIFTED_TO_UNSHIFTED_KEYS`.
const SHIFTED: &[(&str, &str)] = &[
    ("!", "1"),
    ("@", "2"),
    ("#", "3"),
    ("$", "4"),
    ("%", "5"),
    ("^", "6"),
    ("&", "7"),
    ("*", "8"),
    ("(", "9"),
    (")", "0"),
    ("~", "`"),
    ("_", "-"),
    ("+", "="),
    ("{", "["),
    ("}", "]"),
    ("|", "\\"),
    (":", ";"),
    ("\"", "'"),
    ("<", ","),
    (">", "."),
    ("?", "/"),
];

fn latin(c: char) -> bool {
    matches!(c, 'A'..='Z' | 'a'..='z' | '\u{aa}' | '\u{ba}' | '\u{c0}'..='\u{24f}' | '\u{1e00}'..='\u{1eff}')
}

fn code_letter(code: Option<&str>) -> Option<String> {
    let letter = code?.strip_prefix("Key")?;
    (letter.len() == 1 && letter.bytes().all(|b| b.is_ascii_uppercase()))
        .then(|| letter.to_ascii_lowercase())
}

/// The binding a press is recorded as (`keybindingFromKeyboardEvent`): none for a modifier alone
/// or a key that no binding can name.
#[must_use]
pub fn recorded(stroke: Stroke, mac: bool) -> Option<String> {
    // AltGr text can look like a letter or a Ctrl+Alt chord that never matches again.
    if super::keys(stroke, mac, false).is_empty() {
        return None;
    }
    let physical = shortcut_key(stroke, mac && stroke.alt);
    let punctuation = (stroke.ctrl && stroke.shift && !stroke.alt && !stroke.meta)
        .then(|| {
            let letter = stroke.code.is_some_and(|code| code.starts_with("Key"));
            match stroke.key {
                "." if stroke.code == Some("Comma") => Some(","),
                "<" if letter => Some(","),
                ">" if letter => Some("."),
                _ => None,
            }
        })
        .flatten();
    let layout = punctuation.map_or_else(|| stroke.key.to_lowercase(), str::to_owned);
    let mut one = layout.chars();
    let key = match (one.next(), one.next()) {
        (Some(c), None) if !(stroke.alt && mac) => {
            if c.is_alphabetic() && !latin(c) {
                code_letter(stroke.code).unwrap_or(physical)
            } else if stroke.alt {
                physical
            } else {
                let unshifted = SHIFTED
                    .iter()
                    .find(|(of, _)| stroke.shift && *of == layout)
                    .map(|(_, key)| *key);
                if unshifted == Some(physical.as_str()) {
                    physical
                } else {
                    layout
                }
            }
        }
        _ => physical,
    };
    let dead = (key == "dead" && (stroke.alt || stroke.meta || stroke.ctrl))
        .then(|| code_letter(stroke.code))
        .flatten();
    let token = token_of(&dead.unwrap_or(key))?;
    let mut parts: Vec<&str> = Vec::new();
    let held = if mac {
        [(stroke.meta, "mod"), (stroke.ctrl, "ctrl")]
    } else {
        [(stroke.ctrl, "mod"), (stroke.meta, "meta")]
    };
    parts.extend(held.iter().filter(|(on, _)| *on).map(|(_, name)| *name));
    parts.extend(stroke.alt.then_some("alt"));
    parts.extend(stroke.shift.then_some("shift"));
    parts.push(&token);
    Some(parts.join("+"))
}

/// `normalizeShortcutKeyToken`.
fn token_of(key: &str) -> Option<String> {
    let key = normal(key);
    const NAMED: &[&str] = &[
        "arrowup",
        "arrowdown",
        "arrowleft",
        "arrowright",
        "enter",
        "tab",
        "backspace",
        "delete",
        "home",
        "end",
        "insert",
        "pageup",
        "pagedown",
    ];
    let function = key.strip_prefix('f').is_some_and(|number| {
        (1..=2).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit())
    });
    match key.as_str() {
        "meta" | "control" | "ctrl" | "shift" | "alt" | "option" => None,
        " " => Some("space".into()),
        "escape" => Some("esc".into()),
        one if one.chars().count() == 1 || function || NAMED.contains(&one) => Some(key),
        _ => None,
    }
}

/// `server.upsertKeybinding`; `replace` is the line it takes the place of.
#[must_use]
pub fn upsert(command: &str, key: &str, when: &str, replace: Option<&Row>) -> Value {
    let mut payload = json!({"command": command, "key": key.trim()});
    if !when.trim().is_empty() {
        payload["when"] = json!(when.trim());
    }
    if let Some(row) = replace {
        payload["replace"] = remove(row);
    }
    payload
}

/// `server.removeKeybinding` (`rowKeybindingTarget`).
#[must_use]
pub fn remove(row: &Row) -> Value {
    let mut payload = json!({"command": row.command, "key": row.key});
    if !row.when.trim().is_empty() {
        payload["when"] = json!(row.kept_when());
    }
    payload
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn recording() -> Value {
        serde_json::from_str(include_str!("../../tests/upstream/expected/keys_page.json"))
            .expect("the recording")
    }

    fn list(value: &Value) -> &Vec<Value> {
        value.as_array().expect("a list")
    }

    #[test]
    fn the_commands_and_their_names_are_the_web_apps() {
        let recorded = recording();
        let ours: BTreeSet<&str> = all_commands().collect();
        let theirs: BTreeSet<&str> = list(&recorded["commands"])
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(ours, theirs);
        for pair in list(&recorded["labels"]) {
            let command = pair[0].as_str().expect("a command");
            assert_eq!(
                label(command),
                pair[1].as_str().expect("a name"),
                "{command}"
            );
        }
        let named: Vec<Row> = list(&recorded["labels"])
            .iter()
            .map(|pair| Row {
                command: pair[0].as_str().expect("a command").to_owned(),
                key: String::new(),
                when: String::new(),
                source: Source::Default,
                unassigned: true,
                default_key: None,
                default_when: String::new(),
                binding: None,
                conflicts: Vec::new(),
                previews: Vec::new(),
            })
            .collect();
        let named: Vec<&Row> = named.iter().collect();
        let ours: Vec<Value> = parted(&named)
            .into_iter()
            .map(|(name, rows)| {
                let rows: Vec<&str> = rows.iter().map(|row| row.command.as_str()).collect();
                json!([name, rows])
            })
            .collect();
        assert_eq!(json!(ours), recorded["groups"]);
        let scrolling: Vec<&str> = list(&recorded["scrolling"])
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(scrolling.len(), SCROLLING.len());
        assert!(scrolling.iter().all(|command| !listed(command)));
        assert_eq!(json!(variables()), recorded["variables"]);
    }

    #[test]
    fn conditions_keys_and_presses_are_read_as_the_web_app_reads_them() {
        let recorded = recording();
        for one in list(&recorded["whens"]) {
            let text = one[0].as_str().expect("text");
            let answer = match parse_when(text) {
                Ok(node) => (true, words(node.as_ref())),
                Err(message) => (false, message.to_owned()),
            };
            assert_eq!(
                json!([answer.0, answer.1]),
                json!([one[1], one[2]]),
                "{text}"
            );
        }
        for one in list(&recorded["typed"]) {
            let text = one[0].as_str().expect("text");
            let answer = parse_keys(text).map(|shortcut| input(&shortcut));
            assert_eq!(json!(answer), one[1], "{text}");
        }
        let presses: Value =
            serde_json::from_str(include_str!("../../tests/upstream/expected/shortcuts.json"))
                .expect("the presses");
        let mut wrong = Vec::new();
        for (event, answers) in list(&presses["events"])
            .iter()
            .zip(list(&recorded["recorded"]))
        {
            let held = |name: &str| event[name].as_bool().unwrap_or(false);
            let stroke = Stroke {
                key: event["key"].as_str().expect("a key"),
                code: event["code"].as_str().filter(|code| !code.is_empty()),
                meta: held("metaKey"),
                ctrl: held("ctrlKey"),
                shift: held("shiftKey"),
                alt: held("altKey"),
                ..Stroke::default()
            };
            for (mac, answer) in [true, false].into_iter().zip(list(answers)) {
                let ours = recorded_of(stroke, mac);
                if ours.as_deref() != answer.as_str() {
                    wrong.push(format!("mac {mac} {event}: {ours:?}, web {answer}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(12)]);
    }

    #[test]
    fn a_condition_that_is_too_long_to_be_kept_is_refused() {
        // 256 characters, and 261.
        let chain = |count: usize| vec!["a"; count].join(" && ");
        assert!(parse_when(&chain(52)).is_ok_and(|node| node.is_some()));
        assert_eq!(parse_when(&chain(53)), Err(LONG_WHEN));
        assert_eq!(parse_when(&chain(100_000)), Err(LONG_WHEN));
    }

    #[test]
    fn a_condition_is_kept_as_short_as_it_was_typed_where_its_words_are_too_long() {
        for one in list(&recording()["whens"]) {
            let Ok(Some(node)) = parse_when(one[0].as_str().expect("text")) else {
                continue;
            };
            assert_eq!(parse_when(&short(&node)), Ok(Some(node.clone())), "{one}");
            assert_eq!(kept(Some(&node)), words(Some(&node)));
        }
        for text in [
            "a&&(b&&c)||!(d||e)&&!!f",
            "(a||b)&&c||(d||e&&f)",
            "a&&(b||c)",
        ] {
            let node = parse_when(text).expect("read").expect("there");
            assert_eq!(short(&node), text);
        }
        // 256 characters, whose words have 594.
        let typed = vec!["a"; 86].join("&&");
        let node = parse_when(&typed).expect("read");
        assert!(is_too_long(&words(node.as_ref())));
        assert_eq!(kept(node.as_ref()), typed);
        let rule = |when: &str| {
            let when = parse_when(when).expect("read");
            let shortcut = parse_keys("mod+j").expect("keys");
            let command = "terminal.toggle".to_owned();
            Rule {
                command,
                shortcut,
                when,
            }
        };
        let rows = rows(&[rule(&typed), rule("terminalFocus")], false, "");
        let row = { rows.iter() }.find(|row| row.when == words(node.as_ref()));
        let row = row.expect("it has its line");
        assert_eq!(remove(row)["when"], json!(typed));
        let other = upsert(&row.command, "mod+k", &row.kept_when(), Some(row));
        assert_eq!(other["when"], json!(typed));
        assert_eq!(other["replace"]["when"], json!(typed));
        assert!(rows.iter().any(|row| row.when == "terminalFocus"));
    }

    fn recorded_of(stroke: Stroke, mac: bool) -> Option<String> {
        super::recorded(stroke, mac)
    }

    #[test]
    fn the_table_and_its_search_are_the_web_apps() {
        for table in list(&recording()["tables"]) {
            let rules = super::super::merged(&table["custom"]);
            let mac = table["platform"] == "MacIntel";
            let send = table["send"].as_str().expect("a setting");
            let rows = rows(&rules, mac, send);
            let of = format!("{} mac {mac} {send}", table["custom"]);
            let ours: Vec<Value> = rows
                .iter()
                .map(|row| {
                    json!([
                        row.command,
                        row.key,
                        row.when,
                        row.source.name(),
                        row.unassigned,
                        row.default_key,
                        row.default_when,
                        row.conflicts,
                        row.previews
                    ])
                })
                .collect();
            for (ours, theirs) in ours.iter().zip(list(&table["rows"])) {
                assert_eq!(ours, theirs, "{of}");
            }
            assert_eq!(ours.len(), list(&table["rows"]).len(), "{of}");
            for one in list(&table["found"]) {
                let query = one[0].as_str().expect("a search");
                let found: Vec<usize> = matching(&rows, query, mac)
                    .into_iter()
                    .filter_map(|found| rows.iter().position(|row| std::ptr::eq(row, found)))
                    .collect();
                assert_eq!(json!(found), one[1], "{of} {query:?}");
            }
        }
    }

    #[test]
    fn a_change_names_the_line_it_replaces() {
        let rules = super::super::rules(&Value::Null);
        let table = rows(&rules, false, "enter");
        let row = table
            .iter()
            .find(|row| row.command == "diff.toggle")
            .expect("a line");
        assert_eq!(
            upsert("diff.toggle", " mod+e ", "", Some(row)),
            json!({"command": "diff.toggle", "key": "mod+e",
                "replace": {"command": "diff.toggle", "key": "mod+d", "when": "!terminalFocus"}})
        );
    }
}
