//! A card of the thread list, its items placed as the row layout says (`SidebarThreadRow`,
//! `threadRowLayout`).

use rune::{El, Key, KeyEvent, Mods, PayloadHover, PointerEvent, Tx, col, el, icon, row, text};
use talia_native_client::row_layout::{Form, Item, Layout, Line, Token};
use talia_native_client::shell::ThreadRow;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::group::Group;
use talia_native_parts::list::{self, Pointed};

use crate::app::glance::Marks;
use crate::app::row_layout::{Edit, NEW_SPACER, RowItem, line_name};
use crate::app::short_list;
use crate::app::{App, Main};
use crate::appearance_view::back;
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::preferences_view::around;
use crate::row_samples_view;
use crate::settings_page::{card, setting, switch};

/// So far a press may go before it is a drag, as in the web app's editor.
const SLOP: f32 = 4.0;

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
    /// The buttons that end the first line then, instead of how the thread is doing.
    pub pointed: Option<(El, Pointed)>,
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

/// What stands at the end of the first line.
enum End {
    /// How the thread is doing, or the draft's mark.
    Status,
    Nothing,
    Room(El),
}

/// The lines of the card, and the card's height.
pub(crate) fn thread_card(
    look: &Look,
    layout: &Layout,
    marks: &Marks,
    it: Pieces<'_>,
) -> (El, f32) {
    let shown = lines(layout, it.thread, it.environment, marks);
    // A time that ends the top line stands in the corner; a hidden one leaves the status there.
    let end = if layout.time_in_corner() || layout.hides(Item::Time) {
        End::Status
    } else {
        End::Nothing
    };
    place(look, layout, shown, end, it)
}

/// What a draft's card has something for (`sidebarCardSharedItem`).
fn drafted(thread: &ThreadRow, environment: &str, token: Token) -> bool {
    match token.item {
        Item::Title | Item::ProjectIcon | Item::Time => true,
        Item::ProjectName => !thread.project.is_empty(),
        Item::Environment => !environment.is_empty(),
        _ => false,
    }
}

/// The lines of a draft's card, and its height: a thread's card with what a draft has, and the
/// Draft mark, given as its status, where the time would be (`SidebarDraftBlock`). `cornered`
/// is done to the mark where it takes the corner, which what comes over the row also takes.
pub(crate) fn draft_card(
    look: &Look,
    layout: &Layout,
    mut it: Pieces<'_>,
    cornered: impl FnOnce(El) -> El,
) -> (El, f32) {
    let has = |token| drafted(it.thread, it.environment, token);
    let (mut shown, in_corner) = layout.draft_lines(has);
    for tokens in shown.iter_mut().flatten() {
        tokens.retain(|one| one.item == Item::Spacer || has(*one));
    }
    // The corner is where "Discard draft" comes, so it is kept free without the mark too.
    let end = if in_corner {
        it.status = cornered(std::mem::replace(&mut it.status, el()));
        End::Status
    } else {
        End::Room(el().size(20.0, 20.0))
    };
    place(look, layout, shown, end, it)
}

fn place(look: &Look, layout: &Layout, shown: Shown, end: End, mut it: Pieces<'_>) -> (El, f32) {
    let height = of_lines(layout, &shown);
    let title_line = layout.title_line();
    let wraps = layout.title_wraps();
    let [top, middle, bottom] = shown;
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
    let slot = slot.or_else(|| match end {
        End::Status => Some(std::mem::replace(&mut it.status, el())),
        End::Nothing => None,
        End::Room(room) => Some(room),
    });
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
        .child(el().grow(0.001));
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
    let top = match it.pointed.take() {
        Some((buttons, when)) => {
            // Keyed: a pin or a sign that comes before them would else move them in the tree.
            let buttons = buttons.key("row-buttons");
            let pointed = taller(Line::Top, top.clone().child(buttons));
            list::either(taller(Line::Top, top.children(slot)), pointed, when)
        }
        None => {
            let top = taller(Line::Top, top.children(slot));
            list::alone(top).children(it.buttons.take())
        }
    };
    // A middle line that comes or goes leaves the buttons of the last one their place in the tree.
    let middle = middle.unwrap_or_else(el);
    let lines = col().child(top).child(middle).children(bottom);
    (lines, height)
}

/// A row of two lines in a project folder (`folder-multiline`) or under a group's heading
/// (`outline`): what stands beside the title, as the card's title line has it, and under it the
/// card's other lines as one. The folder or the row's icon names the project, and the time has no
/// place in the lines. Under a group the pull request and the agent end the second line.
pub(crate) fn folder_lines(
    look: &Look,
    layout: &Layout,
    marks: &Marks,
    outline: bool,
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
    let ends = |one: &Token| outline && matches!(one.item, Item::PullRequest | Item::Agents);
    let mut end: Vec<Token> = (beside.iter().chain(&under))
        .filter(|one| ends(one))
        .copied()
        .collect();
    end.sort_by_key(|one| one.item != Item::PullRequest);
    beside.retain(|one| !ends(one));
    under.retain(|one| !ends(one));
    // At the right where the layout has it there, also after the line that lost its spacers.
    let right = end.last().is_some_and(|one| sits_right(layout, *one));
    // A spacer with nothing before it would take the line off the title's column.
    let lead = under.iter().take_while(|one| one.item == Item::Spacer);
    let lead = lead.count();
    under.drain(..lead);
    let spaced = under.iter().any(|one| one.item == Item::Spacer);
    let mut draw = |tokens: Vec<Token>| -> Vec<El> {
        let drawn = tokens.into_iter();
        drawn
            .filter_map(|token| item(look, layout, token, &mut it))
            .collect()
    };
    let beside = draw(beside);
    let mut under = draw(under);
    if right && !spaced {
        under.push(el().key("outline-end").grow(1.0));
    }
    under.extend(draw(end));
    (beside, under)
}

/// Whether an item stands at the right of its line in the row layout: after a spacer, or after a
/// title that stretches on a line without one.
fn sits_right(layout: &Layout, token: Token) -> bool {
    let line = Line::SHOWN.iter().map(|line| layout.line(*line));
    let line = { line }.find(|line| line.iter().any(|one| one.item == token.item));
    let line = line.unwrap_or_default();
    let before = line.iter().take_while(|one| one.item != token.item);
    let after = |item| before.clone().any(|one| one.item == item);
    let spaced = line.iter().any(|one| one.item == Item::Spacer);
    after(Item::Spacer) || (after(Item::Title) && !spaced)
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
            // Rune shrinks only what is told to; a long name gives way to the marks.
            let line = row()
                .gap(6.0)
                .items_center()
                .shrink_by(1.0)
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
                    .shrink_by(1.0)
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
                    .shrink_by(1.0)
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

/// What is dragged to another place, and pressed.
fn piece(look: &Look, key: &str, words: &str) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(words)
        .h(24.0)
        .px(8.0)
        .items_center()
        .radius(6.0)
        .border(1.0, look.line)
        .hover_fill(look.hover)
        .child(text(words.to_owned()).font(TINY).color(look.title))
}

fn does(look: &Look, key: &str, words: &str, (on, off): (bool, bool), edit: Edit) -> El {
    Button::new(words)
        .variant(Variant::Outline)
        .size(Size::Xs)
        .on(on)
        .disabled(off)
        .build(look.paint())
        .key(key.to_owned())
        .on_press(move |app: &mut App| app.edit_rows(&edit))
}

/// What can be chosen for the picked item (`ItemOptions`): its looks, and to hide it.
fn options(look: &Look, token: Token) -> El {
    let key = token.key();
    let said = token.item.label();
    let forms = token.item.forms().iter().map(|form| {
        let words = match form {
            Form::Wide => "Icon and name",
            Form::Compact => "Icon only",
            Form::Truncate => "One line",
            Form::Wrap => "Wrap to two lines",
        };
        let on = token.form == Some(*form);
        let edit = Edit::Form(key.clone(), *form);
        let id = format!("row-form-{}", form.wire());
        does(look, &id, words, (on, false), edit).checked(on)
    });
    let caption = match token.item {
        Item::Time => Some("A status such as Working or Done shows in place of the time."),
        Item::Title => Some("The title always shows"),
        _ => None,
    };
    // The title always shows.
    let hide = (token.item != Item::Title).then(|| {
        let words = if token.item == Item::Spacer {
            "Remove"
        } else {
            "Hide"
        };
        let edit = Edit::Move(key.clone(), Line::Hidden, usize::MAX);
        does(look, "row-hide", words, (false, false), edit)
    });
    row()
        .key("row-options")
        .role("group")
        .label(said)
        .gap(6.0)
        .flex_wrap()
        .items_center()
        .child(text(said).font(TINY_MEDIUM).color(look.muted))
        .children(forms)
        .children(caption.map(|words| text(words).font(TINY).color(look.muted)))
        .children(hide)
}

/// The bar where the dragged item would land. It takes no room, so nothing moves.
fn mark_bar(look: &Look, at: f32) -> El {
    el().key("row-drop-mark")
        .role("img")
        .label("Drop here")
        .absolute(at, 0.0)
        .w(2.0)
        .h(24.0)
        .radius(1.0)
        .fill(look.link)
}

/// Lets an item of the editor be dragged, and heard by the keyboard.
fn carried(chip: El, key: &str, words: &str) -> El {
    let (lifted, keyed) = (key.to_owned(), key.to_owned());
    chip.drag_payload(RowItem)
        .drag_preview_label(words)
        .drag_threshold(SLOP)
        .click_slop(SLOP)
        .on_payload_drag_start(move |app: &mut App, _, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.lift_row_item(&lifted);
            }
        })
        .on_payload_drag_end(|app: &mut App, _, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.end_row_item();
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            if event.key == Key::Escape {
                let main = app.main_mut();
                return main.is_some_and(Main::close_row_options);
            }
            if event.mods != Mods::NONE {
                return false;
            }
            let Some(held) = app.key_row_item(&keyed, &event.key) else {
                return false;
            };
            if let Some(key) = held {
                hold(tx, &key);
            }
            true
        })
}

/// The keyboard goes with an item to where it went.
fn hold(tx: &mut Tx, key: &str) {
    tx.focus_when_shown(format!("row-item:{key}"), true);
}

/// What a place of the editor hears of a drag: `at` says where, from the pointer's place over it.
fn takes(place: El, at: impl Fn(PointerEvent) -> (Line, usize) + Clone + 'static) -> El {
    let over = at.clone();
    place
        .on_payload_hover(move |app: &mut App, hover: &PayloadHover, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.aim_row_item(hover.point().map(&over));
            }
        })
        .on_payload_drop_as(move |app: &mut App, _: &RowItem, point, _: &mut Tx| {
            let (line, index) = at(point);
            app.drop_row_item(line, index);
        })
}

fn chip_words(token: Token) -> String {
    let said = token.item.label();
    match token.form {
        Some(Form::Compact) => format!("{said}, icon only"),
        Some(Form::Wrap) => format!("{said}, two lines"),
        _ => said.to_owned(),
    }
}

/// The items of a line as chips, with the bar of a drop among them.
fn chips(look: &Look, main: &Main, layout: &Layout, line: Line) -> Vec<El> {
    let picked = main.row_editor_picked();
    let dragged = main.row_editor_carried();
    let mark = main.row_editor_mark().filter(|mark| mark.0 == line);
    let mark = mark.map(|mark| mark.1).filter(|_| line != Line::Hidden);
    let mut others = 0;
    let mut drawn: Vec<El> = Vec::new();
    for token in layout.line(line) {
        let key = token.key();
        let lifted = dragged == Some(key.as_str());
        let before = others;
        others += usize::from(!lifted);
        let on = picked == Some(key.as_str());
        let words = chip_words(*token);
        let verb = if line == Line::Hidden { "Add" } else { "Move" };
        let pressed = key.clone();
        let chip = piece(look, &format!("row-item:{key}"), &words)
            .label(format!("{verb} {}", token.item.label()))
            .border(1.0, if on { look.title } else { look.control });
        let chip = if line == Line::Hidden {
            chip.on_press(move |app: &mut App, tx: &mut Tx| {
                let held = app.place_row_item(&pressed, Line::Bottom, usize::MAX);
                if let Some(key) = held {
                    hold(tx, &key);
                }
            })
        } else {
            chip.checked(on).on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.pick_row_item(&pressed);
                }
            })
        };
        let chip = carried(chip, &key, &words);
        let chip = if lifted { chip.opacity(0.4) } else { chip };
        // The shelf takes a drop as one place.
        let chip = if line == Line::Hidden {
            chip
        } else {
            takes(chip, move |point| {
                let after = !lifted && point.x > point.w / 2.0;
                (line, before + usize::from(after))
            })
        };
        let bar = (mark == Some(before) && !lifted).then(|| mark_bar(look, -4.0));
        drawn.push(
            el().key(format!("row-slot:{key}"))
                .children(bar)
                .child(chip),
        );
    }
    if mark == Some(others) {
        drawn.push(el().key("row-end").h(24.0).child(mark_bar(look, -2.0)));
    }
    drawn
}

/// One line of the card being arranged.
fn group(look: &Look, main: &Main, layout: &Layout, line: Line) -> El {
    let picked = main.row_editor_picked();
    let dragged = main.row_editor_carried();
    let open = layout
        .line(line)
        .iter()
        .find(|token| picked == Some(token.key().as_str()))
        .map(|token| options(look, *token));
    let aimed = main.row_editor_mark().is_some_and(|mark| mark.0 == line);
    let others = { layout.line(line).iter() }
        .filter(|token| dragged != Some(token.key().as_str()))
        .count();
    let group = col()
        .key(format!("row-line-{}", line.wire()))
        .role("group")
        .label(format!("{} line", line_name(line)))
        .px(8.0)
        .py(6.0)
        .gap(6.0)
        .radius(6.0)
        .border(1.0, if aimed { look.link } else { look.line })
        .child(text(line_name(line)).font(TINY_MEDIUM).color(look.muted))
        .child(
            row()
                .gap(6.0)
                .min_h(24.0)
                .flex_wrap()
                .children(chips(look, main, layout, line)),
        )
        .children(open);
    takes(group, move |_| (line, others))
}

/// The items the card does not show, and a spacer to drag in (`Shelf`).
fn shelf(look: &Look, main: &Main, layout: &Layout) -> El {
    let dragged = main.row_editor_carried();
    let aimed = main
        .row_editor_mark()
        .is_some_and(|mark| mark.0 == Line::Hidden);
    // What a release here would do.
    let release = dragged.filter(|_| aimed).and_then(|key| {
        if key == NEW_SPACER {
            return None;
        }
        match layout.find(key)? {
            (Line::Hidden, _, _) => None,
            (_, _, token) if token.item == Item::Title => Some("The title always shows"),
            (_, _, token) if token.item == Item::Spacer => Some("Release to remove"),
            _ => Some("Release to hide"),
        }
    });
    let spacer = piece(look, &format!("row-item:{NEW_SPACER}"), "Spacer")
        .label("Add Spacer")
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(key) = app.add_row_spacer(Line::Bottom, usize::MAX) {
                hold(tx, &key);
            }
        });
    let spacer = carried(spacer, NEW_SPACER, "Spacer");
    let caption = |words: &str| text(words.to_owned()).font(TINY).color(look.muted);
    col()
        .key("row-line-hidden")
        .role("group")
        .label("Hidden line")
        .px(8.0)
        .py(6.0)
        .gap(6.0)
        .radius(6.0)
        .border(
            1.0,
            if release.is_some() {
                look.link
            } else {
                look.line
            },
        )
        .child(text("Hidden").font(TINY_MEDIUM).color(look.muted))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .flex_wrap()
                .children(chips(look, main, layout, Line::Hidden))
                .child(spacer)
                .child(caption(release.unwrap_or("Drag off the card to hide"))),
        )
        .children(
            (layout.hides(Item::Time))
                .then(|| caption("Status stays at the end of the top line while time is hidden.")),
        )
}

/// "Multiple environments" of the samples, with "Randomize" beside it.
fn machines(look: &Look, app: &App, main: &Main) -> El {
    let several = main.row_samples_several(app.projects_span_machines(main));
    let toggle = switch(look, several)
        .key("row-several")
        .focusable(true)
        .label("Multiple environments")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_row_samples_several(!several);
            }
        });
    let shuffle = IconButton::new(&icons::SHUFFLE, "Randomize")
        .size(Square::Xs)
        .icon_size(14.0)
        .help("Randomize")
        .build(look.paint())
        .key("row-shuffle")
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.shuffle_row_samples();
            }
        });
    row()
        .key("row-machines")
        .gap(8.0)
        .items_center()
        .child(toggle)
        .child(text("Multiple environments").font(SMALL).color(look.title))
        .child(shuffle)
}

fn editor(look: &Look, app: &App, main: &Main, layout: &Layout) -> El {
    let kept = layout.keep[0];
    let same = switch(look, kept)
        .key("row-same-height")
        .focusable(true)
        .label("Same height for every card")
        .on_press(move |app: &mut App| app.edit_rows(&Edit::Keep(!kept)));
    let reset = does(
        look,
        "row-reset",
        "Reset",
        (false, layout.is_default()),
        Edit::Reset,
    );
    let said = main.row_editor_said();
    let said = el().key("row-said").role("status").label(said.to_owned());
    let lines = col()
        .key("row-card")
        .children(Line::SHOWN.map(|line| group(look, main, layout, line)));
    let [stage, samples] = row_samples_view::views(look, app, main, layout);
    let editor = col()
        .key("row-editor")
        .px(16.0)
        .py(10.0)
        .gap(10.0)
        .child(
            text("Drag items to move them. Click one for options.")
                .font(SMALL)
                .color(look.muted),
        )
        .child(stage)
        .child(lines)
        .child(shelf(look, main, layout))
        .child(samples)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .flex_wrap()
                .child(same)
                .child(
                    text("Same height for every card")
                        .font(SMALL)
                        .color(look.title),
                )
                .child(machines(look, app, main))
                .child(el().grow(1.0))
                .child(reset),
        )
        .child(said);
    // Off the card is where an item is hidden.
    takes(editor, |_| (Line::Hidden, usize::MAX))
}

/// "Sidebar thread rows" of the Appearance settings (`SidebarRowLayoutRow`).
pub(crate) fn settings(look: &Look, app: &App, main: &Main) -> El {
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
    let customize = Button::new(words)
        .variant(Variant::Outline)
        .build(look.paint())
        .key("row-customize")
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_row_editor();
            }
        });
    let about = if short_list::on(main) {
        "Choose what sidebar thread cards show, and where. The short thread list, which is on, \
         does not use this."
    } else {
        "Choose what sidebar thread cards show, and where."
    };
    let head = setting(look, "Sidebar thread rows", about, reset, vec![customize]);
    let editor = open.then(|| editor(look, app, main, &layout));
    let rows = [Some(around(look, main, "sidebar-row-layout", head)), editor];
    let rows = card(look, rows.into_iter().flatten().collect());
    Group::new("Sidebar", rows)
        .build(look.paint())
        .key("appearance-rows")
}
