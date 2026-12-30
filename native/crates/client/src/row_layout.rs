//! How a thread's row is arranged (`sidebarRowLayout`; `packages/client-runtime/src/threadRowLayout.ts`
//! of the web app): which item stands on which line, in which form, and which lines fold away.
//! The web app keeps the layout in the browser; so does talia, on this device.

use serde_json::{Map, Value, json};

use crate::threads::snooze::written;
use crate::time::Millis;

/// The key of the setting, and of when it last changed here.
pub const KEPT: &str = "sidebarRowLayout";
pub const KEPT_AT: &str = "sidebarRowLayoutSetAt";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Line {
    Top,
    Middle,
    Bottom,
    Hidden,
}

impl Line {
    pub const ALL: [Self; 4] = [Self::Top, Self::Middle, Self::Bottom, Self::Hidden];
    /// The lines of a card.
    pub const SHOWN: [Self; 3] = [Self::Top, Self::Middle, Self::Bottom];

    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Middle => "middle",
            Self::Bottom => "bottom",
            Self::Hidden => "hidden",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Title,
    ProjectIcon,
    ProjectName,
    Environment,
    Branch,
    Terminals,
    PullRequest,
    Issues,
    /// Stored as "agents"; it is the provider that runs the thread.
    Agents,
    Subagents,
    Time,
    Spacer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Form {
    /// The icon and the name.
    Wide,
    /// The icon alone.
    Compact,
    /// The title on one line.
    Truncate,
    /// The title may take a second.
    Wrap,
}

impl Form {
    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Wide => "wide",
            Self::Compact => "compact",
            Self::Truncate => "truncate",
            Self::Wrap => "wrap",
        }
    }
}

const ITEMS: [(Item, &str, &str); 12] = [
    (Item::Title, "title", "Thread title"),
    (Item::ProjectIcon, "projectIcon", "Project icon"),
    (Item::ProjectName, "projectName", "Project name"),
    (Item::Environment, "environment", "Environment"),
    (Item::Branch, "branch", "Branch and worktree"),
    (Item::Terminals, "terminals", "Running terminals"),
    (Item::PullRequest, "pullRequest", "Pull request"),
    (Item::Issues, "issues", "Linked issues"),
    (Item::Agents, "agents", "Provider"),
    (Item::Subagents, "subagents", "Running subagents"),
    (Item::Time, "time", "Time and status"),
    (Item::Spacer, "spacer", "Spacer"),
];

impl Item {
    #[must_use]
    pub fn wire(self) -> &'static str {
        ITEMS[self as usize].1
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        ITEMS[self as usize].2
    }

    /// The looks it can take, the default first; none for an item with one look.
    #[must_use]
    pub fn forms(self) -> &'static [Form] {
        match self {
            Self::Environment | Self::Branch => &[Form::Wide, Form::Compact],
            Self::Title => &[Form::Truncate, Form::Wrap],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Token {
    pub item: Item,
    pub form: Option<Form>,
    /// Which spacer this is; 0 for every other item.
    pub spacer: usize,
}

impl Token {
    /// Unique within a layout, as the web app's key.
    #[must_use]
    pub fn key(self) -> String {
        match self.item {
            Item::Spacer => format!("spacer-{}", self.spacer),
            item => item.wire().to_owned(),
        }
    }

    /// As it is stored: `id` or `id:form`.
    fn wire(self) -> String {
        match self.form {
            Some(form) => format!("{}:{}", self.item.wire(), form.wire()),
            None => self.item.wire().to_owned(),
        }
    }

    fn parse(stored: &str) -> Option<Self> {
        let mut parts = stored.split(':');
        let id = parts.next()?;
        let form = parts.next();
        let (item, _, _) = ITEMS.iter().find(|(_, wire, _)| *wire == id)?;
        let forms = item.forms();
        let found = forms.iter().find(|one| Some(one.wire()) == form);
        Some(Self {
            item: *item,
            form: found.or_else(|| forms.first()).copied(),
            spacer: 0,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Layout {
    lines: [Vec<Token>; 4],
    /// The middle and the bottom line stay though empty, so that every card is as tall.
    pub keep: [bool; 2],
}

/// `DEFAULT_STORED_SIDEBAR_ROW_LAYOUT`.
const DEFAULT: [(Line, &[&str]); 4] = [
    (Line::Top, &["projectIcon", "projectName", "spacer", "time"]),
    (Line::Middle, &["title"]),
    (
        Line::Bottom,
        &[
            "environment:wide",
            "spacer",
            "terminals",
            "subagents",
            "pullRequest",
            "issues",
            "agents",
        ],
    ),
    (Line::Hidden, &["branch:wide"]),
];

/// The place of a middle or bottom line in [`Layout::keep`].
fn kept_at(line: Line) -> Option<usize> {
    match line {
        Line::Middle => Some(0),
        Line::Bottom => Some(1),
        Line::Top | Line::Hidden => None,
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self::resolve(&Value::Null)
    }
}

impl Layout {
    #[must_use]
    pub fn line(&self, line: Line) -> &[Token] {
        &self.lines[line as usize]
    }

    /// `resolveSidebarRowLayout`: what is kept, read tolerantly.
    #[must_use]
    pub fn resolve(stored: &Value) -> Self {
        let mut layout = Self {
            lines: Default::default(),
            keep: [false; 2],
        };
        let mut placed: Vec<Item> = Vec::new();
        let mut spacers = 0;
        let has_stored = Line::ALL.iter().any(|line| {
            stored[line.wire()]
                .as_array()
                .is_some_and(|values| !values.is_empty())
        });
        let kept = has_stored && {
            let keep = stored["keep"].as_array();
            keep.is_some_and(|keep| keep.iter().any(|one| one == "middle" || one == "bottom"))
        };
        // Height is all or nothing: an older layout that kept one line keeps both.
        layout.keep = [kept; 2];
        let mut place = |layout: &mut Self, line: Line, mut token: Token| {
            if token.item == Item::Spacer {
                if line != Line::Hidden {
                    token.spacer = spacers;
                    spacers += 1;
                    layout.lines[line as usize].push(token);
                }
                return;
            }
            if placed.contains(&token.item) {
                return;
            }
            placed.push(token.item);
            // Every row needs its title.
            let line = if token.item == Item::Title && line == Line::Hidden {
                Line::Middle
            } else {
                line
            };
            layout.lines[line as usize].push(token);
        };
        for (line, defaults) in DEFAULT {
            if has_stored {
                let values = stored[line.wire()].as_array();
                for value in values.into_iter().flatten().filter_map(Value::as_str) {
                    if let Some(token) = Token::parse(value) {
                        place(&mut layout, line, token);
                    }
                }
            } else {
                for token in defaults.iter().filter_map(|value| Token::parse(value)) {
                    place(&mut layout, line, token);
                }
            }
        }
        // Items a saved layout never mentions take their default line.
        for (line, defaults) in DEFAULT {
            for token in defaults.iter().filter_map(|value| Token::parse(value)) {
                if token.item != Item::Spacer {
                    place(&mut layout, line, token);
                }
            }
        }
        layout
    }

    fn lines_stored(&self) -> Map<String, Value> {
        let mut stored: Map<String, Value> = Line::ALL
            .iter()
            .map(|line| {
                let tokens: Vec<String> = self.line(*line).iter().map(|one| one.wire()).collect();
                (line.wire().to_owned(), json!(tokens))
            })
            .collect();
        let keep: Vec<&str> = [Line::Middle, Line::Bottom]
            .into_iter()
            .filter(|line| kept_at(*line).is_some_and(|at| self.keep[at]))
            .map(Line::wire)
            .collect();
        stored.insert("keep".into(), json!(keep));
        stored
    }

    #[must_use]
    pub fn is_default(&self) -> bool {
        // As it is kept, which does not say which spacer one is.
        let as_kept = |token: &Token| (token.item, token.form);
        let default = Self::default();
        self.keep == default.keep
            && Line::ALL.iter().all(|line| {
                let (own, plain) = (self.line(*line), default.line(*line));
                own.iter().map(as_kept).eq(plain.iter().map(as_kept))
            })
    }

    /// What is kept: a layout equal to the default is `{}`, so later default changes still reach it.
    #[must_use]
    pub fn stored(&self) -> Value {
        if self.is_default() {
            json!({})
        } else {
            Value::Object(self.lines_stored())
        }
    }

    #[must_use]
    pub fn find(&self, key: &str) -> Option<(Line, usize, Token)> {
        Line::ALL.iter().find_map(|line| {
            let tokens = self.line(*line).iter().enumerate();
            tokens
                .into_iter()
                .find(|(_, token)| token.key() == key)
                .map(|(at, token)| (*line, at, *token))
        })
    }

    fn without(&self, key: &str) -> Self {
        let mut next = self.clone();
        for tokens in &mut next.lines {
            tokens.retain(|token| token.key() != key);
        }
        next
    }

    /// `moveSidebarRowToken`: a spacer that is hidden is taken away, and the title cannot be.
    #[must_use]
    pub fn moved(&self, key: &str, line: Line, at: usize) -> Self {
        let Some((_, _, token)) = self.find(key) else {
            return self.clone();
        };
        if token.item == Item::Title && line == Line::Hidden {
            return self.clone();
        }
        let mut next = self.without(key);
        if token.item == Item::Spacer && line == Line::Hidden {
            return next;
        }
        let tokens = &mut next.lines[line as usize];
        tokens.insert(at.min(tokens.len()), token);
        next
    }

    #[must_use]
    pub fn with_form(&self, key: &str, form: Form) -> Self {
        let mut next = self.clone();
        for token in next.lines.iter_mut().flatten() {
            if token.key() == key && token.item.forms().contains(&form) {
                token.form = Some(form);
            }
        }
        next
    }

    /// "Same height for every card": the middle and the bottom line stay though empty.
    #[must_use]
    pub fn with_kept(&self, kept: bool) -> Self {
        let mut next = self.clone();
        next.keep = [kept; 2];
        next
    }

    /// `insertSidebarRowSpacer`.
    #[must_use]
    pub fn with_spacer(&self, line: Line, at: usize) -> Self {
        if line == Line::Hidden {
            return self.clone();
        }
        let used: Vec<String> = self.lines.iter().flatten().map(|one| one.key()).collect();
        let mut spacer = 0;
        while used.contains(&format!("spacer-{spacer}")) {
            spacer += 1;
        }
        let mut next = self.clone();
        let tokens = &mut next.lines[line as usize];
        let token = Token {
            item: Item::Spacer,
            form: None,
            spacer,
        };
        tokens.insert(at.min(tokens.len()), token);
        next
    }

    /// The line the title stands on.
    #[must_use]
    pub fn title_line(&self) -> Line {
        let found = Line::SHOWN
            .into_iter()
            .find(|line| self.line(*line).iter().any(|one| one.item == Item::Title));
        found.unwrap_or(Line::Middle)
    }

    /// A spacer on the title's line takes the free space, so the title keeps its own width.
    #[must_use]
    pub fn title_stretches(&self) -> bool {
        let line = self.line(self.title_line());
        !line.iter().any(|one| one.item == Item::Spacer)
    }

    #[must_use]
    pub fn title_wraps(&self) -> bool {
        Line::SHOWN.iter().any(|line| {
            let mut tokens = self.line(*line).iter();
            tokens.any(|one| one.form == Some(Form::Wrap))
        })
    }

    /// The time ends the top line, so that it stands in the corner with the status.
    #[must_use]
    pub fn time_in_corner(&self) -> bool {
        self.line(Line::Top)
            .last()
            .is_some_and(|one| one.item == Item::Time)
    }

    #[must_use]
    pub fn hides(&self, item: Item) -> bool {
        self.line(Line::Hidden).iter().any(|one| one.item == item)
    }

    /// `resolveSidebarRowLines` of a card: what the top, middle and bottom line hold, or none
    /// where one folds away. `has` says whether a thread has something for an item.
    #[must_use]
    pub fn card_lines(&self, has: impl Fn(Token) -> bool) -> [Option<Vec<Token>>; 3] {
        let lines = Line::SHOWN.map(|line| self.line(line).to_vec());
        self.folded(lines, has)
    }

    /// The lines of a draft's card, whose Draft mark is placed as the time is (`draftCardLines`,
    /// then `resolveSidebarRowLines`): a time in the corner, or a hidden one, ends the bottom
    /// line where that line shows, else takes the place of the environment's name that the draft
    /// cannot tell, else the corner, which the bool says. `has` says whether the draft has
    /// something for an item; the mark it always has.
    #[must_use]
    pub fn draft_lines(&self, has: impl Fn(Token) -> bool) -> ([Option<Vec<Token>>; 3], bool) {
        let has = |token: Token| token.item == Item::Time || has(token);
        let mut lines = Line::SHOWN.map(|line| self.line(line).to_vec());
        let last = self.line(Line::Top).last();
        let time = last
            .filter(|one| one.item == Item::Time)
            .or_else(|| {
                let hidden = self.line(Line::Hidden);
                hidden.iter().find(|one| one.item == Item::Time)
            })
            .copied();
        let mut in_corner = false;
        if let Some(time) = time {
            let [top, _, bottom] = &mut lines;
            top.retain(|one| one.item != Item::Time);
            let shows = (self.keep[1] && !bottom.is_empty()) || { bottom.iter() }
                .any(|one| one.item != Item::Spacer && has(*one));
            if shows {
                bottom.push(time);
            } else if let Some(unnamed) =
                bottom.iter_mut().find(|one| one.item == Item::Environment)
            {
                *unnamed = time;
            } else {
                in_corner = true;
            }
        }
        (self.folded(lines, has), in_corner)
    }

    fn folded(
        &self,
        lines: [Vec<Token>; 3],
        has: impl Fn(Token) -> bool,
    ) -> [Option<Vec<Token>>; 3] {
        let title_line = self.title_line();
        let folds = |line: Line, tokens: &[Token]| {
            let kept = kept_at(line).is_some_and(|at| self.keep[at]) && !tokens.is_empty();
            line != Line::Top
                && line != title_line
                && !kept
                && !tokens
                    .iter()
                    .any(|one| one.item != Item::Agents && one.item != Item::Spacer && has(*one))
        };
        let folded: Vec<Line> = { Line::SHOWN.iter().zip(&lines) }
            .filter(|(line, tokens)| folds(**line, tokens))
            .map(|(line, _)| *line)
            .collect();
        // The provider of a folded line joins the title's.
        let agents: Vec<Token> = { Line::SHOWN.iter().zip(&lines) }
            .filter(|(line, _)| folded.contains(line))
            .flat_map(|(_, tokens)| tokens)
            .filter(|one| one.item == Item::Agents)
            .copied()
            .collect();
        let mut lines = lines.into_iter();
        Line::SHOWN.map(|line| {
            let mut tokens = lines.next().unwrap_or_default();
            if folded.contains(&line) {
                return None;
            }
            if line == title_line {
                tokens.extend(agents.iter().copied());
            }
            Some(tokens)
        })
    }
}

/// The newest layout an agent set on any server after `set_at`, when this device's last changed
/// (`newestAgentSidebarRowLayout`). `settings` is each server's settings.
#[must_use]
pub fn newest_agent<'a>(
    settings: impl IntoIterator<Item = &'a Value>,
    set_at: &str,
) -> Option<(Value, String)> {
    let mut newest: Option<(Value, String)> = None;
    for one in settings {
        let at = one["defaultSidebarRowLayoutSetAt"].as_str().unwrap_or("");
        if at > newest.as_ref().map_or(set_at, |(_, at)| at) {
            newest = Some((one["defaultSidebarRowLayout"].clone(), at.to_owned()));
        }
    }
    newest
}

/// When an edit of now happened: never before the last time set, so that an agent's layout
/// already applied cannot replay over it (`sidebarRowLayoutEditedAt`).
#[must_use]
pub fn edited_at(set_at: &str, now: Millis) -> String {
    let now = written(now);
    if set_at > now.as_str() {
        set_at.to_owned()
    } else {
        now
    }
}

#[cfg(test)]
mod tests;
