//! One row of the lists of issues and of pull requests (`PullRequestListRow.tsx`, whose
//! `PullRequestRowLines` both pages of upstream's `6deba9acf3` use): its sign, its title with the
//! number, who it is of with the labels, and when it was changed.

use rune::{El, col, el, row, text};
use talia_native_client::issues::Actor;
use talia_native_parts::badge::{self, Badge};

use crate::issues_view::avatar;
use crate::look::{Look, SMALL_MEDIUM, TINY};

/// Rows narrower than this have a line of their own for where a pull request stands
/// (`@max-2xl/pr-list`).
pub(crate) const THREE_LINES: f32 = 632.0;
/// Over the first line and under the last, and between two.
const PAD: f32 = 10.0;
const APART: f32 = 5.0;
/// How high the line of the title is, and each one under it.
const TITLE: f32 = 20.0;
const UNDER: f32 = 16.0;
/// The line between two rows.
pub(crate) const BETWEEN: f32 = 1.0;
/// The most of a login that is seen (`max-w-40`).
const LOGIN: f32 = 160.0;

/// The most label chips a row lays out (`LABEL_SLOTS`); the rest only count toward its "+N".
const MOST_LABELS: usize = 3;
/// Rows narrower than these have room for one chip, or for two.
const ONE_LABEL: f32 = 576.0;
const TWO_LABELS: f32 = 768.0;
/// What of a row's width its lines do not have: its edges, and the sign with the room after it.
const AROUND: f32 = 52.0;
/// Narrower lines leave the labels out (`@md/pr-row-meta`).
const LABELLED: f32 = 448.0;
/// The least that a chip keeps with the room after it, and the least for "+N".
const CHIP_LEAST: f32 = 20.0;
const MORE_LEAST: f32 = 28.0;
/// How much sooner than a short name the place and the labels give way.
const FIRST: f32 = 100.0;
/// What a row without the name of a repository has more for its labels.
const NO_PLACE: f32 = 220.0;

/// How high a row of two lines is.
pub(crate) const LOW: f32 = 2.0 * PAD + TITLE + APART + UNDER;
/// From the top of one row to that of the next, when the rows are this high.
pub(crate) const fn step(high: f32) -> f32 {
    high + BETWEEN
}

/// How high the row of a pull request is in a list whose rows are `across` points wide.
pub(crate) fn tall(across: f32) -> f32 {
    if across < THREE_LINES {
        LOW + APART + UNDER
    } else {
        LOW
    }
}

/// The name and the colour of a label.
pub(crate) type Label<'a> = (&'a str, Option<&'a str>);

/// What the lines of a row say.
pub(crate) struct Lines<'a> {
    pub title: &'a str,
    pub number: El,
    /// At the end of the first line.
    pub marks: Vec<El>,
    /// Who opened it; `None` is somebody who is gone.
    pub author: Option<&'a str>,
    /// The repository or project, where the list says it.
    pub place: Option<&'a str>,
    /// More that stands before the author.
    pub before: Option<El>,
    pub labels: Vec<Label<'a>>,
    /// Which row it is.
    pub key: String,
    /// How wide the row is.
    pub across: f32,
    /// What of that the buttons at its end take.
    pub beside: f32,
    /// Where it stands, before the time.
    pub state: Option<El>,
    /// When it was changed, or what is there instead.
    pub time: El,
    /// In a narrow list the last two have a line of their own.
    pub folds: bool,
}

/// A row's number, and the words for its time.
pub(crate) fn quiet(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).nowrap()
}

fn author(look: &Look, login: Option<&str>) -> El {
    let login = login.unwrap_or("ghost");
    let actor = Actor {
        login: login.to_owned(),
        name: None,
    };
    // Where there is little room the repository gives way first, before a short name.
    let long = login.chars().count() > 16;
    row()
        .gap(5.0)
        .items_center()
        .min_w(16.0)
        .max_w(LOGIN)
        .shrink_by(if long { FIRST } else { 1.0 })
        .child(avatar(look, &actor))
        .child(quiet(look, login).truncate().min_w(0.0))
}

/// A label somebody made, as both lists show it.
pub(crate) fn chip(look: &Look, (name, color): Label<'_>, size: badge::Size) -> El {
    let color = color.and_then(|color| rune::hex(&format!("#{}", color.trim_start_matches('#'))));
    Badge::new(name)
        .tone(badge::Tone::Label(color))
        .size(size)
        .build(look.paint())
}

/// Whole chips, and the rest folded into "+N" that says which.
fn labels(look: &Look, key: &str, labels: &[Label<'_>], across: f32) -> Option<El> {
    if labels.is_empty() {
        return None;
    }
    let room = match across {
        across if across < ONE_LABEL => 1,
        across if across < TWO_LABELS => 2,
        _ => MOST_LABELS,
    };
    let (seen, folded) = labels.split_at(room.min(labels.len()));
    let chips = seen
        .iter()
        .map(|label| chip(look, *label, badge::Size::Small));
    let least = CHIP_LEAST * seen.len() as f32;
    let least = if folded.is_empty() {
        least
    } else {
        least + MORE_LEAST
    };
    let more = (!folded.is_empty()).then(|| {
        let names: Vec<&str> = folded.iter().map(|(name, _)| *name).collect();
        let names = names.join(", ");
        Badge::new(format!("+{}", folded.len()))
            .size(badge::Size::Small)
            .help(names.clone())
            .build(look.paint())
            .key(format!("labels-more:{key}"))
            .label(match folded.len() {
                1 => format!("1 more label: {names}"),
                count => format!("{count} more labels: {names}"),
            })
    });
    Some(
        row()
            .gap(4.0)
            .min_w(least)
            .shrink_by(FIRST)
            .items_center()
            .children(chips)
            .children(more),
    )
}

pub(crate) fn lines(look: &Look, said: Lines<'_>) -> El {
    let first = row()
        .key("row-title")
        .h(TITLE)
        .gap(8.0)
        .items_center()
        .child(
            text(said.title.to_owned())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate()
                .min_w(0.0),
        )
        .child(said.number)
        .child(col().grow(1.0))
        .children(said.marks);
    let free = said.across - said.beside;
    let room = free + if said.place.is_some() { 0.0 } else { NO_PLACE };
    let labelled = free - AROUND >= LABELLED;
    let labels = labelled.then(|| labels(look, &said.key, &said.labels, room));
    let second = row()
        .key("row-who")
        .h(UNDER)
        .gap(8.0)
        .items_center()
        .children(said.before)
        .child(author(look, said.author))
        .children(
            said.place
                .map(|place| quiet(look, place).truncate().min_w(0.0).shrink_by(FIRST)),
        )
        .children(labels.flatten())
        .child(col().grow(1.0));
    let drawn = col().grow(1.0).min_w(0.0).gap(APART).child(first);
    if said.folds && said.across < THREE_LINES {
        let third = row()
            .key("row-state")
            .h(UNDER)
            .gap(8.0)
            .items_center()
            .children(said.state.map(El::shrink))
            .child(col().grow(1.0))
            .child(said.time);
        drawn.child(second).child(third)
    } else {
        drawn.child(second.children(said.state).child(said.time))
    }
}

/// The row around its sign and its lines, `high` points high. What it is and what a press does is
/// for its page to say.
pub(crate) fn frame(high: f32, sign: El, lines: El) -> El {
    row()
        .focusable(true)
        .w_full()
        .h(high)
        // As the heading over it (`list_page_view::heading`).
        .px(12.0)
        .py(PAD)
        .gap(12.0)
        .radius(8.0)
        // In the middle of the line of the title.
        .child(el().w(16.0).pt(2.0).child(sign))
        .child(lines)
}

/// What is between two rows: a line, or only its room, so that all rows are as far from each other.
pub(crate) fn between(look: &Look, line: bool) -> El {
    let between = el().w_full().h(BETWEEN);
    if line {
        between.fill(look.line.alpha(0.5))
    } else {
        between
    }
}
