//! A card of the thread list, its items placed as the row layout says (`SidebarThreadRow`,
//! `threadRowLayout`).

use rune::{El, col, el, icon, row, text};
use talia_native_client::row_layout::{Form, Item, Layout, Line, Token};
use talia_native_client::shell::ThreadRow;

use crate::app::glance::Marks;
use crate::app::row_layout::Edit;
use crate::app::{App, Main};
use crate::appearance_view::back;
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::settings_page::{card, heading, setting, switch};

/// What a card can show of a thread beside its layout: each is made once and placed where the
/// layout has it.
pub(crate) struct Pieces<'a> {
    pub thread: &'a ThreadRow,
    /// The server's name, empty where it has none.
    pub environment: &'a str,
    pub machine: El,
    pub project_icon: El,
    pub title: El,
    /// The pen of a thread that something is written in.
    pub pen: Option<El>,
    /// The pin that takes the pin off.
    pub pin: Option<El>,
    /// How the thread is doing, or how long ago it was active.
    pub status: El,
    pub terminal: Option<El>,
    pub subagents: Option<El>,
    pub pull: Option<El>,
    pub issues: Option<El>,
    pub agent: El,
    /// What stands over the first line while the row has the pointer or the keyboard.
    pub buttons: Option<El>,
}

/// Whether a thread has something for an item.
fn has(thread: &ThreadRow, environment: &str, marks: &Marks, token: Token) -> bool {
    match token.item {
        Item::Title | Item::ProjectIcon | Item::Agents | Item::Time => true,
        Item::ProjectName => !thread.project.is_empty(),
        Item::Environment => !environment.is_empty(),
        Item::Branch => thread.branch.is_some(),
        Item::Terminals => marks.terminals > 0,
        Item::Subagents => thread.glance.subagents > 0,
        Item::PullRequest => marks.pull.is_some(),
        Item::Issues => marks.issues.is_some(),
        Item::Spacer => false,
    }
}

type Shown = [Option<Vec<Token>>; 3];

fn lines(layout: &Layout, thread: &ThreadRow, environment: &str, marks: &Marks) -> Shown {
    layout.card_lines(|token| has(thread, environment, marks, token))
}

/// How tall a card is before a wrapped title takes more (`sidebarCardHeight`), in points.
pub(crate) fn height(layout: &Layout, thread: &ThreadRow, environment: &str, marks: &Marks) -> f32 {
    of_lines(layout, &lines(layout, thread, environment, marks))
}

fn of_lines(layout: &Layout, shown: &Shown) -> f32 {
    let title = layout.title_line();
    let middle = if shown[1].is_some() { 24.0 } else { 0.0 };
    let bottom = match &shown[2] {
        Some(_) if title == Line::Bottom => 22.0,
        Some(_) => 18.0,
        None => 0.0,
    };
    // With the same height for every card the second line of a title is kept free.
    let kept = layout.title_wraps() && (layout.keep[0] || title == Line::Top);
    let reserved = if kept { 20.0 } else { 0.0 };
    36.0 + middle + bottom + reserved
}

/// The lines of the card, and the card's height.
pub(crate) fn thread_card(
    look: &Look,
    layout: &Layout,
    marks: &Marks,
    mut it: Pieces<'_>,
) -> (El, f32) {
    let shown = lines(layout, it.thread, it.environment, marks);
    let height = of_lines(layout, &shown);
    let title_line = layout.title_line();
    let wraps = layout.title_wraps();
    let [top, middle, bottom] = shown.clone();
    // A time that ends the top line stands in the corner; a hidden one leaves the status there.
    let corner_taken = layout.time_in_corner() || layout.hides(Item::Time);
    let mut slot = None;
    let mut draw = |tokens: Vec<Token>, at: Line, it: &mut Pieces<'_>| -> Vec<El> {
        let mut drawn = Vec::new();
        let count = tokens.len();
        for (index, token) in tokens.into_iter().enumerate() {
            if token.item == Item::Time && at == Line::Top && index + 1 == count {
                slot = Some(std::mem::replace(&mut it.status, el()));
                continue;
            }
            let piece = item(look, layout, token, it);
            drawn.extend(piece);
            // The pin sits after a leading project icon.
            if at == Line::Top && index == 0 && token.item == Item::ProjectIcon {
                drawn.extend(it.pin.take());
            }
        }
        drawn
    };
    let mut first = draw(top.unwrap_or_default(), Line::Top, &mut it);
    if let Some(pin) = it.pin.take() {
        first.insert(0, pin);
    }
    let second = middle.map(|tokens| draw(tokens, Line::Middle, &mut it));
    let third = bottom.map(|tokens| draw(tokens, Line::Bottom, &mut it));
    let slot = slot.or_else(|| corner_taken.then(|| std::mem::replace(&mut it.status, el())));
    let taller = |line: Line, one: El| {
        if wraps && title_line == line {
            one.min_h(if line == Line::Top { 40.0 } else { 20.0 })
        } else {
            one.h(20.0)
        }
    };
    let top = row()
        .gap(6.0)
        .items_center()
        .children(first)
        // Keeps the corner at the end where nothing else stretches.
        .child(el().grow(0.001))
        .children(slot);
    let middle = second.map(|drawn| {
        let one = row().mt(4.0).gap(6.0).items_center().children(drawn);
        taller(Line::Middle, one)
    });
    let bottom = third.map(|drawn| {
        let one = row().mt(2.0).gap(6.0).items_center().children(drawn);
        if title_line == Line::Bottom {
            taller(Line::Bottom, one)
        } else {
            one.min_h(16.0)
        }
    });
    let top = taller(Line::Top, top);
    let top = el().child(top.w_full()).children(it.buttons.take());
    let lines = col().child(top).children(middle).children(bottom);
    (lines, height)
}

/// A row of two lines in a project folder (`folder-multiline`): what stands beside the title, as
/// the card's title line has it, and under it the card's other lines as one. The folder names the
/// project, and the time has the row's corner.
pub(crate) fn folder_lines(
    look: &Look,
    layout: &Layout,
    marks: &Marks,
    mut it: Pieces<'_>,
) -> (Vec<El>, Vec<El>) {
    let shown = lines(layout, it.thread, it.environment, marks);
    let title = match layout.title_line() {
        Line::Top => 0,
        Line::Bottom => 2,
        Line::Middle | Line::Hidden => 1,
    };
    let (mut beside, mut under) = (Vec::new(), Vec::new());
    for (at, tokens) in shown.into_iter().enumerate() {
        let line = if at == title { &mut beside } else { &mut under };
        line.extend(tokens.unwrap_or_default().into_iter().filter(|token| {
            !matches!(
                token.item,
                Item::ProjectIcon | Item::ProjectName | Item::Title | Item::Time
            )
        }));
    }
    // A spacer with nothing before it would take the line off the title's column.
    let lead = under.iter().take_while(|one| one.item == Item::Spacer);
    let lead = lead.count();
    under.drain(..lead);
    let mut draw = |tokens: Vec<Token>| {
        let drawn = tokens.into_iter();
        drawn
            .filter_map(|token| item(look, layout, token, &mut it))
            .collect()
    };
    (draw(beside), draw(under))
}

/// One item where the layout has it; None where the thread has nothing for it.
fn item(look: &Look, layout: &Layout, token: Token, it: &mut Pieces<'_>) -> Option<El> {
    let small = |words: &str| {
        text(words.to_owned())
            .font(TINY)
            .color(look.muted)
            .min_w(0.0)
            .truncate()
    };
    match token.item {
        Item::Title => {
            let title = std::mem::replace(&mut it.title, el());
            let title = if layout.title_stretches() {
                title.grow(1.0).min_w(0.0)
            } else {
                title.min_w(0.0)
            };
            let line = row()
                .gap(6.0)
                .items_center()
                .min_w(0.0)
                .children(it.pen.take())
                .child(title);
            Some(if layout.title_stretches() {
                line.grow(1.0)
            } else {
                line
            })
        }
        Item::ProjectIcon => Some(std::mem::replace(&mut it.project_icon, el())),
        Item::ProjectName => (!it.thread.project.is_empty()).then(|| small(&it.thread.project)),
        Item::Environment => (!it.environment.is_empty()).then(|| {
            let sign = std::mem::replace(&mut it.machine, el());
            if token.form == Some(Form::Compact) {
                sign.key("environment")
                    .role("img")
                    .label(it.environment.to_owned())
                    .help(it.environment.to_owned())
            } else {
                row()
                    .gap(6.0)
                    .items_center()
                    .min_w(0.0)
                    .child(sign)
                    .child(small(it.environment))
            }
        }),
        Item::Branch => it.thread.branch.as_deref().map(|branch| {
            let sign = if it.thread.worktree {
                &icons::FOLDER
            } else {
                &icons::BRANCH
            };
            let sign = icon(sign, 12.0).color(look.muted);
            if token.form == Some(Form::Compact) {
                el().key("branch")
                    .role("img")
                    .label(branch.to_owned())
                    .help(branch.to_owned())
                    .child(sign)
            } else {
                row()
                    .gap(6.0)
                    .items_center()
                    .min_w(0.0)
                    .child(sign)
                    .child(small(branch))
            }
        }),
        Item::Terminals => it.terminal.take(),
        Item::Subagents => it.subagents.take(),
        Item::PullRequest => it.pull.take(),
        Item::Issues => it.issues.take(),
        Item::Agents => Some(std::mem::replace(&mut it.agent, el())),
        Item::Time => Some(std::mem::replace(&mut it.status, el())),
        Item::Spacer => Some(el().key(token.key()).grow(1.0)),
    }
}

fn button(look: &Look, key: String, words: &str, edit: Edit) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(words)
        .h(22.0)
        .px(8.0)
        .items_center()
        .radius(5.0)
        .border(1.0, look.line)
        .hover_fill(look.hover)
        .child(text(words.to_owned()).font(TINY).color(look.title))
        .on_press(move |app: &mut App| app.edit_rows(&edit))
}

fn name(line: Line) -> &'static str {
    match line {
        Line::Top => "Top",
        Line::Middle => "Middle",
        Line::Bottom => "Bottom",
        Line::Hidden => "Hidden",
    }
}

/// What can be done with the picked item.
fn options(look: &Look, layout: &Layout, line: Line, index: usize, token: Token) -> El {
    let key = token.key();
    let moved = |to: Line, at: usize| Edit::Move(key.clone(), to, at);
    let mut choices = Vec::new();
    if line != Line::Hidden && index > 0 {
        let edit = moved(line, index - 1);
        choices.push(button(look, "row-left".into(), "Move left", edit));
    }
    if line != Line::Hidden && index + 1 < layout.line(line).len() {
        let edit = moved(line, index + 1);
        choices.push(button(look, "row-right".into(), "Move right", edit));
    }
    for to in Line::SHOWN.into_iter().filter(|to| *to != line) {
        let words = format!("Move to {} line", name(to).to_lowercase());
        let id = format!("row-to-{}", to.wire());
        choices.push(button(look, id, &words, moved(to, usize::MAX)));
    }
    let forms = token.item.forms();
    for form in forms.iter().filter(|form| token.form != Some(**form)) {
        let words = match form {
            Form::Wide => "Icon and name",
            Form::Compact => "Icon only",
            Form::Truncate => "One line",
            Form::Wrap => "Wrap to two lines",
        };
        let id = format!("row-form-{}", form.wire());
        choices.push(button(look, id, words, Edit::Form(key.clone(), *form)));
    }
    // The title always shows.
    if line != Line::Hidden && token.item != Item::Title {
        let words = if token.item == Item::Spacer {
            "Remove"
        } else {
            "Hide"
        };
        let edit = moved(Line::Hidden, usize::MAX);
        choices.push(button(look, "row-hide".into(), words, edit));
    }
    row()
        .key("row-options")
        .gap(6.0)
        .flex_wrap()
        .children(choices)
}

fn group(look: &Look, main: &Main, layout: &Layout, line: Line) -> El {
    let picked = main.row_editor_picked();
    let tokens = layout.line(line);
    let chips = tokens.iter().map(|token| {
        let key = token.key();
        let on = picked == Some(key.as_str());
        let said = token.item.label();
        let words = match token.form {
            Some(Form::Compact) => format!("{said}, icon only"),
            Some(Form::Wrap) => format!("{said}, two lines"),
            _ => said.to_owned(),
        };
        let pressed = key.clone();
        row()
            .key(format!("row-item:{key}"))
            .role("button")
            .focusable(true)
            .label(words.clone())
            .checked(on)
            .h(24.0)
            .px(8.0)
            .items_center()
            .radius(6.0)
            .border(1.0, if on { look.title } else { look.line })
            .hover_fill(look.hover)
            .child(text(words).font(TINY).color(look.title))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.pick_row_item(&pressed);
                }
            })
    });
    let open = tokens
        .iter()
        .enumerate()
        .find(|(_, token)| picked == Some(token.key().as_str()))
        .map(|(index, token)| options(look, layout, line, index, *token));
    let spacer = (line != Line::Hidden).then(|| {
        let words = format!("Add spacer to {} line", name(line).to_lowercase());
        let id = format!("row-spacer-{}", line.wire());
        button(look, id, "Add spacer", Edit::Spacer(line)).label(words)
    });
    col()
        .key(format!("row-line-{}", line.wire()))
        .role("group")
        .label(format!("{} line", name(line)))
        .gap(6.0)
        .child(text(name(line)).font(TINY_MEDIUM).color(look.muted))
        .child(row().gap(6.0).flex_wrap().children(chips).children(spacer))
        .children(open)
}

/// "Sidebar thread rows" of the Appearance settings (`SidebarRowLayoutRow`).
pub(crate) fn settings(look: &Look, main: &Main) -> El {
    let layout = main.row_layout();
    let open = main.row_editor_open();
    let reset = (!layout.is_default()).then(|| {
        back(
            look,
            "sidebar-row-layout",
            "Reset sidebar thread rows to default",
            |app: &mut App| app.edit_rows(&Edit::Reset),
        )
    });
    let words = if open { "Done" } else { "Customize" };
    let customize = row()
        .key("row-customize")
        .role("button")
        .focusable(true)
        .label(words)
        .h(28.0)
        .px(12.0)
        .items_center()
        .radius(6.0)
        .border(1.0, look.line)
        .hover_fill(look.hover)
        .child(text(words).font(SMALL).color(look.title))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_row_editor();
            }
        });
    let head = setting(
        look,
        "Sidebar thread rows",
        "Choose what sidebar thread cards show, and where.",
        reset,
        vec![customize],
    );
    let editor = open.then(|| {
        let kept = layout.keep[0];
        let same = switch(look, kept)
            .key("row-same-height")
            .focusable(true)
            .label("Same height for every card")
            .on_press(move |app: &mut App| app.edit_rows(&Edit::Keep(!kept)));
        col()
            .px(16.0)
            .py(10.0)
            .gap(14.0)
            .children(Line::ALL.map(|line| group(look, main, &layout, line)))
            .child(
                row().gap(8.0).items_center().child(same).child(
                    text("Same height for every card")
                        .font(SMALL)
                        .color(look.title),
                ),
            )
    });
    col()
        .key("appearance-rows")
        .gap(10.0)
        .child(heading(look, "Sidebar"))
        .child(card(
            look,
            [Some(head), editor].into_iter().flatten().collect(),
        ))
}
