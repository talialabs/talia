//! The list for `@`, `#`, `/` and `$`: the upper part of the message field's card, one line a row
//! (`ComposerCommandMenu.tsx` of refurnish).

use rune::{Color, El, Icon, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::places::{Kind, Row, Sign, State};

use crate::agent_sign;
use crate::app::places::Suggestions;
use crate::app::{App, Main};
use crate::floats::Floats as _;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::pane_view;

fn sign(sign: Sign) -> Option<&'static Icon> {
    Some(match sign {
        Sign::File => &icons::FILE,
        Sign::Folder => &icons::FOLDER,
        Sign::Thread => &icons::THREADS,
        Sign::Machine => &icons::SERVER,
        // A model has its provider's logo, which is drawn apart.
        Sign::Model | Sign::Claude => &icons::AGENT,
        Sign::None => return None,
        Sign::Pull(State::Merged) => &icons::MERGE,
        Sign::Pull(_) => &icons::PULL_REQUEST,
    })
}

/// What the list is, for a screen reader.
fn name(kind: Kind) -> &'static str {
    match kind {
        Kind::Path => "Files and folders",
        Kind::Pull => "Pull requests",
        Kind::Slash => "Commands",
        Kind::Skill => "Skills",
    }
}

fn waits(kind: Kind) -> &'static str {
    match kind {
        Kind::Path => "Searching workspace files...",
        Kind::Pull => "Finding pull request...",
        Kind::Slash | Kind::Skill => "Searching workspace skills...",
    }
}

/// The colour of a pull request's sign, and what it says.
fn state(look: &Look, state: State) -> (Color, &'static str) {
    match state {
        State::Open => (look.done, "Open"),
        State::Draft => (look.muted, "Draft"),
        State::Closed => (look.failed, "Closed"),
        State::Merged => (look.project(13), "Merged"),
    }
}

/// The key of the row with this id.
fn row_key(id: &str) -> String {
    format!("suggestion:{id}")
}

/// The key of what scrolls. With the pane: another can have a list of the same rows.
fn list_key(main: &Main) -> String {
    pane_view::way_back(main, "suggestions-list")
}

/// The list's width until the card's is known.
const WIDEST: f32 = 520.0;

/// How round the card is on its upper side, and so the list, which takes that side's place.
const ROUND: f32 = 18.0;

/// The corners of a card whose upper part is the list, if `listed`.
pub(crate) fn corners(listed: bool) -> [f32; 4] {
    let top = if listed { 0.0 } else { ROUND };
    [top, top, ROUND, ROUND]
}

/// The list, on the upper edge of the element with the key `over`: the card of the field it is for,
/// which has [`corners`] meanwhile. It stays inside `room`, which cuts what goes past it.
pub fn view(look: &Look, main: &Main, shown: &Suggestions<'_>, over: String, room: String) -> El {
    let body = if shown.rows.is_empty() {
        let words = if shown.loading {
            waits(shown.kind)
        } else {
            shown.empty.as_str()
        };
        col()
            .key("suggestions-empty")
            .role("status")
            .px(16.0)
            .py(12.0)
            .child(text(words.to_owned()).font(TINY).color(look.muted).wrap())
    } else {
        let rows = shown.rows.iter().enumerate();
        col()
            .key(list_key(main))
            .max_h(288.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .px(6.0)
            .pt(6.0)
            .pb(4.0)
            .children(rows.map(|(index, one)| line(look, main, shown, index, one)))
    };
    // As wide as the field's card, which is measured, so it has to have been drawn once.
    let width = rune::memo::layout_with(&over, |rect| rect[2].to_bits()).map(f32::from_bits);
    let width = width.filter(|width| *width > 0.0).unwrap_or(WIDEST);
    col()
        .key("suggestions")
        .label(name(shown.kind))
        .anchored_fit(over, rune::Side::Top, rune::Align::Start, 0.0)
        // Under the field it would be no part of the card.
        .anchored_flip(false)
        .anchored_in(room)
        .w(width)
        .corners([ROUND, ROUND, 0.0, 0.0])
        .fill(look.raised)
        .border_sides([1.0, 1.0, 0.0, 1.0], look.line)
        .hit()
        // A press anywhere in the list keeps the caret in the field. Without it the field
        // loses it, the list goes with it, and the release hits nothing.
        .surface("listbox")
        .child(body)
        .child(el().key("suggestions-seam").h(1.0).mx(14.0).fill(look.line))
}

fn line(look: &Look, main: &Main, shown: &Suggestions<'_>, index: usize, one: &Row) -> El {
    let active = index == shown.active;
    let stands = match one.sign {
        Sign::Pull(at) => Some(state(look, at)),
        _ => None,
    };
    let ink = match one.sign {
        Sign::Claude => look.claude,
        _ => stands.map_or(look.muted, |(color, _)| color),
    };
    // A model of an agent of the registry has that agent's icon.
    let own = one.id.strip_prefix("model:").and_then(|rest| {
        let (instance, _) = rest.split_once(':')?;
        agent_sign::of(look, main, instance, 16.0, ink)
    });
    let own = own.or_else(|| {
        let claude = one.sign == Sign::Claude;
        claude.then(|| agent_sign::logo(look, "claudeAgent", 16.0).color(ink))
    });
    let own = own.or_else(|| Some(icon(sign(one.sign)?, 16.0).color(ink)));
    let label = row()
        .children((!one.prefix.is_empty()).then(|| text(one.prefix).font(SMALL).color(look.muted)))
        .child(
            text(one.label.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate(),
        );
    let said = (!one.description.is_empty())
        .then(|| text(one.description.clone()).font(TINY).color(look.muted));
    let words = row().grow(1.0).min_w(0.0).items_center();
    let words = if active {
        // Words that do not fit beside the label go under it, on two lines at most.
        words
            .flex_wrap()
            .child(label.max_w_full().pr(10.0))
            .children(said.map(|said| said.max_lines(2).max_w_full()))
    } else {
        words
            .child(label.max_w_frac(0.45).pr(10.0))
            .children(said.map(|said| said.truncate().grow(1.0).min_w(0.0)))
    };
    let name = format!("{}{} {}", one.prefix, one.label, one.description);
    let name = match stands {
        Some((_, stands)) => format!("{name} {stands}"),
        None if active => format!("{} {}", name.trim_end(), one.source),
        None => name,
    };
    let pressed = one.id.clone();
    let line = row()
        .key(row_key(&one.id))
        .role("option")
        .label(name.trim_end().to_owned())
        .a11y_selected(active)
        .min_h(32.0)
        // Its lines are not squeezed where the list has little room: it scrolls.
        .shrink_by(0.0)
        .px(10.0)
        .py(6.0)
        .gap(10.0)
        .radius(12.0)
        .items_center()
        .hover_fill(look.hover)
        .children(own)
        .child(words)
        .children(
            (active && !one.source.is_empty())
                .then(|| text(one.source).font(TINY).color(look.muted)),
        )
        // A press keeps the keyboard in the field.
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.choose_suggestion(&pressed, tx);
            }
        });
    if !active {
        return line;
    }
    let (key, list) = (row_key(&one.id), list_key(main));
    // What Return takes is always in sight: another line, or other lines round it, mount this anew.
    let shows = el()
        .key(format!("suggestion-reveal:{}:{index}", shown.version))
        .absolute(0.0, 0.0)
        .on_mount(move |_: &mut App, tx: &mut Tx| match index {
            0 => tx.scroll_to_y(list.clone(), 0.0),
            _ => tx.scroll_into_view_in(list.clone(), key.clone()),
        });
    line.fill(look.hover).child(shows)
}
