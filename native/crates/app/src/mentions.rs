//! The list over the message field for `@`, `#`, `/` and `$`: rows under their headings, the one the
//! keys are on, and which keys there are.

use rune::{El, Icon, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::places::{self, Kind, Sign, State};

use crate::agent_sign;
use crate::app::places::Suggestions;
use crate::app::{App, Main};
use crate::floats::Floats as _;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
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

/// What the list is, for a screen reader and over an empty one.
fn name(kind: Kind) -> &'static str {
    match kind {
        Kind::Path => "Files and folders",
        Kind::Pull => "Pull requests and threads",
        Kind::Slash => "Commands",
        Kind::Skill => "Skills",
    }
}

fn waits(kind: Kind) -> &'static str {
    match kind {
        Kind::Path => "Searching workspace files...",
        Kind::Pull => "Loading pull requests...",
        Kind::Slash | Kind::Skill => "Searching workspace skills...",
    }
}

fn heading(look: &Look, words: &str) -> El {
    row()
        .key(format!("group:{words}"))
        .h(24.0)
        .px(8.0)
        .items_center()
        .child(text(words.to_owned()).font(TINY).color(look.muted))
}

/// What the end of a pull request's row says, and whether it can still be merged.
fn state(state: State) -> (&'static str, bool) {
    match state {
        State::Open => ("Open", true),
        State::Draft => ("Draft", false),
        State::Closed => ("Closed", false),
        State::Merged => ("Merged", false),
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

/// The list's width where there is room for it.
const WIDEST: f32 = 520.0;

/// The list, over the element with the key `over`: the card of the field it is for.
pub fn view(look: &Look, main: &Main, shown: &Suggestions<'_>, over: String) -> El {
    let mut rows = Vec::new();
    let mut group = None;
    // `#` lists threads at once, but the forge can take seconds: the pull requests' place is held.
    let pull = |one: &places::Row| matches!(one.sign, Sign::Pull(_));
    if shown.kind == Kind::Pull
        && shown.loading
        && !shown.rows.is_empty()
        && !shown.rows.iter().any(pull)
    {
        rows.push(heading(look, "Pull requests"));
        rows.push(
            row()
                .key("suggestions-loading")
                .role("status")
                .h(32.0)
                .px(8.0)
                .gap(8.0)
                .items_center()
                .child(icon(&icons::PULL_REQUEST, 15.0).color(look.muted))
                .child(text(waits(Kind::Pull)).font(TINY).color(look.muted)),
        );
    }
    for (index, one) in shown.rows.iter().enumerate() {
        if group != Some(&one.group) {
            group = Some(&one.group);
            rows.push(heading(look, &one.group));
        }
        let active = index == shown.active;
        let pressed = one.id.clone();
        let label = format!("{}{}", one.prefix, one.label);
        // The names of commands are set in the code font; those of skills are not.
        let stands = match one.sign {
            Sign::Pull(at) => Some(state(at)),
            _ => None,
        };
        let code = shown.kind == Kind::Slash && one.prefix.is_empty();
        let font = if code || stands.is_some() {
            SMALL.mono()
        } else {
            SMALL_MEDIUM
        };
        let words = col().grow(1.0).min_w(0.0).gap(2.0).child(
            row()
                .children(
                    (!one.prefix.is_empty())
                        .then(|| text(one.prefix).font(SMALL_MEDIUM).color(look.muted)),
                )
                .child(
                    text(one.label.clone())
                        .font(font)
                        .color(look.text)
                        .truncate(),
                ),
        );
        let words = words.children((!one.description.is_empty()).then(|| {
            text(one.description.clone())
                .font(TINY)
                .color(look.muted)
                .truncate()
        }));
        let ink = match one.sign {
            Sign::Claude => look.claude,
            _ if active => look.text,
            _ => look.muted,
        };
        // A model of an agent of the registry has that agent's icon.
        let own = one.id.strip_prefix("model:").and_then(|rest| {
            let (instance, _) = rest.split_once(':')?;
            agent_sign::of(look, main, instance, 15.0, ink)
        });
        let own = own.or_else(|| {
            let claude = one.sign == Sign::Claude;
            claude.then(|| agent_sign::logo(look, "claudeAgent", 15.0).color(ink))
        });
        let line = row()
            .key(row_key(&one.id))
            .role("option")
            .label(match stands {
                Some((words, _)) => format!("{label} {} {words}", one.description),
                None => label,
            })
            .a11y_selected(active)
            .px(8.0)
            .py(5.0)
            .gap(10.0)
            .radius(8.0)
            .items_center()
            .hover_fill(look.hover)
            .children(own.or_else(|| Some(icon(sign(one.sign)?, 15.0).color(ink))))
            .child(words)
            .children(
                (!one.metadata.is_empty())
                    .then(|| text(one.metadata.clone()).font(TINY).color(look.muted)),
            )
            .children(stands.map(|(words, open)| {
                let color = if open { look.added } else { look.muted };
                text(words).font(TINY_MEDIUM).color(color)
            }))
            .children((active && stands.is_none()).then(|| kbd(look, "↵")))
            // A press keeps the keyboard in the field.
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.choose_suggestion(&pressed, tx);
                }
            });
        let line = if active {
            let (key, list) = (row_key(&one.id), list_key(main));
            // What Return takes is always in sight: another line, or other lines round it, mount
            // this anew. Over the first line stands its heading.
            let shows = el()
                .key(format!("suggestion-reveal:{}:{index}", shown.version))
                .absolute(0.0, 0.0)
                .on_mount(move |_: &mut App, tx: &mut Tx| match index {
                    0 => tx.scroll_to_y(list.clone(), 0.0),
                    _ => tx.scroll_into_view_in(list.clone(), key.clone()),
                });
            line.fill(look.hover).child(shows)
        } else {
            line
        };
        rows.push(line);
    }
    let empty = shown.rows.is_empty();
    let body = if empty {
        let words = if shown.loading {
            waits(shown.kind)
        } else {
            shown.empty.as_str()
        };
        col()
            .px(8.0)
            .py(6.0)
            .gap(4.0)
            .child(text(name(shown.kind)).font(TINY).color(look.muted))
            .child(
                row()
                    .key("suggestions-empty")
                    .role("status")
                    .h(28.0)
                    .gap(8.0)
                    .items_center()
                    .child(icon(&icons::SEARCH, 15.0).color(look.muted))
                    .child(text(words.to_owned()).font(TINY_MEDIUM).color(look.muted)),
            )
    } else {
        col()
            .key(list_key(main))
            .max_h(336.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .px(6.0)
            .py(6.0)
            .children(rows)
    };
    // No wider than the field's box, as on the web page: a narrow pane would cut the rest off. The
    // box is measured, so it has to have been drawn once.
    let box_width = rune::memo::layout_with(&over, |rect| rect[2].to_bits()).map(f32::from_bits);
    let width = box_width
        .filter(|width| *width > 0.0)
        .map_or(WIDEST, |width| width.min(WIDEST));
    col()
        .key("suggestions")
        .label(name(shown.kind))
        .anchored_fit(over, rune::Side::Top, rune::Align::Start, 8.0)
        .w(width)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .hit()
        // A press anywhere in the list keeps the caret in the field. Without it the field
        // loses it, the list goes with it, and the release hits nothing.
        .surface("listbox")
        .child(body)
        .child(footer(look, empty))
}

fn kbd(look: &Look, keys: &'static str) -> El {
    row()
        .px(4.0)
        .h(16.0)
        .items_center()
        .radius(4.0)
        .fill(look.code)
        .child(text(keys).font(TINY).color(look.muted))
}

fn footer(look: &Look, empty: bool) -> El {
    let hint = |keys: &'static str, words: &'static str| {
        row()
            .gap(5.0)
            .items_center()
            .child(kbd(look, keys))
            .child(text(words).font(TINY).color(look.muted))
    };
    let all = !empty;
    row()
        .mx(6.0)
        .mb(6.0)
        .px(10.0)
        .pt(8.0)
        .pb(4.0)
        .gap(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .children(all.then(|| hint("↑↓", "Navigate")))
        .children(all.then(|| hint("↵", "Select")))
        .child(hint("esc", "Close"))
}
