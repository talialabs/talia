//! The rows: of a thread, of one that rests (one line), and of a new thread that something is
//! written in.

use std::sync::Arc;

use rune::{Anim, Curve, Easing, El, PointerPress, TextStyle, Tx, col, el, icon, row, text};
use talia_native_client::glance::{self, Link, Mark as Word};
use talia_native_client::shell::ThreadRow;
use talia_native_client::shell::inbox::{self, Clock, Kind, Line, Mark};
use talia_native_client::shell::short_drag::Verb;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::wake_label;
use talia_native_client::time::{age, working};

use super::heading::COUNT;
use super::values::{
    BADGES_FADE, BADGES_GAP, BADGES_INK, BADGES_PART, CHILD_GAP, CHILD_PART, CONTROL_GAP,
    CONTROL_ICON, CONTROL_IN, CONTROL_OUT, DISCARD_IN, HEADING_LINE, HEADING_SIZE, ICON, INSET,
    LIFTED_LINE, LIFTED_TINT, MACHINE_PART, MARK_GAP, PIN, PIN_GAP, PIN_INK, QUIET_INK, ROW,
    ROW_IN, ROW_TOP, SECOND_GAP, SECOND_LINE, SELECTED_PART, SLIM, SLIM_GAP, SLIM_ICON, SLIM_IN,
    SMALL_SIZE, TITLE_FADE, TITLE_GAP, TITLE_LINE, TITLE_SIZE, VERB_GAP, VERB_ICON, WAKE_GAP,
    WAKE_ICON,
};
use super::{CORNER, icons, mark};
use crate::app::glance::card::Part as CardPart;
use crate::app::one_list::{Listed, RowHints};
use crate::app::short_drag::Carried;
use crate::app::short_list::{Line as List, is_slim};
use crate::app::threads::drafts::DraftRow;
use crate::app::{App, Main};
use crate::keys::meant;
use crate::look::Look;
use crate::project_setup_view::icon as project_icon;
use crate::sidebar::{self, DELETING, counts, jump_hint, presses, title_field};
use crate::{composer, folders_view, glance_card_view, glance_view, tidy_view, title_light};

/// Tailwind's own curve, which a transition without another has.
fn even(time: f32) -> Curve {
    Curve::tween(time, Easing::cubic(0.4, 0.0, 0.2, 1.0))
}

const TITLE: TextStyle = TextStyle::new(TITLE_SIZE, 500.0).lh(TITLE_LINE);
const RESTING: TextStyle = TextStyle::new(TITLE_SIZE, 400.0).lh(TITLE_LINE);
const SMALL: TextStyle = TextStyle::new(SMALL_SIZE, 400.0).lh(SECOND_LINE);
/// The words of a button of a row.
const CONTROL: TextStyle = TextStyle::new(HEADING_SIZE, 400.0).lh(HEADING_LINE);
/// What letting go of a dragged row does.
const VERB: TextStyle = TextStyle::new(HEADING_SIZE, 500.0).lh(HEADING_LINE);
/// When one that rests wakes, or how old it is.
const AGE: TextStyle = CONTROL.features("'tnum' 1");

/// What a row of the list is drawn with.
struct It<'a> {
    app: &'a App,
    look: &'a Look,
    /// The screen of the row's server.
    main: &'a Main,
    server: &'a Arc<str>,
    thread: &'a ThreadRow,
    kind: Kind,
    /// It is the open thread's.
    chosen: bool,
    hint: Option<String>,
    /// Something of it is written and not sent.
    draft: bool,
    deleting: bool,
    /// The buttons stay without the pointer: the times of its clock are open.
    held: bool,
    /// The title as a field, while it is renamed.
    field: Option<El>,
    /// The button of a row is pulled over it: what letting go does to it.
    swept: Option<Verb>,
    /// It hangs on the pointer, and says what letting go does in the place of its time.
    carried: Option<Carried>,
}

/// The row on the pointer.
pub(crate) fn lifted(app: &App, server: &Arc<str>, thread: &str, dark: bool) -> El {
    let look = app.look(dark);
    let Some(main) = app.server_screen(server) else {
        return el();
    };
    let Some(shown) = app.main() else {
        return el();
    };
    let short = app.short_list(shown);
    let found = short.lines.iter().find_map(|line| match line {
        List::Thread { at, kind, inset } => { short.threads.get(*at) }
            .filter(|it| it.server == *server && it.row.id == thread)
            .map(|it| (it, *kind, *inset)),
        _ => None,
    });
    let Some((listed, kind, inset)) = found else {
        return el();
    };
    let carried = app.carried_in_short();
    let it = It {
        app,
        look,
        main,
        server,
        thread: &listed.row,
        kind,
        chosen: false,
        hint: None,
        draft: main.unsent_mark(thread, !listed.there),
        deleting: false,
        held: false,
        field: None,
        swept: None,
        carried: Some(carried),
    };
    let row = if !is_slim(kind) {
        it.two_lines(listed.group.is_some())
    } else if listed.group.is_some() {
        it.under_group()
    } else {
        it.slim()
    };
    let row = el()
        .radius(CORNER)
        .fill(look.raised)
        .box_shadow(look.raised_shadow)
        .child(
            row.w_full()
                .fill(look.title.alpha(LIFTED_TINT))
                .border(1.0, look.title.alpha(LIFTED_LINE)),
        );
    // On its way it stands in where the rows it joins do, and where it came from no more.
    let inset = if app.drags_in_short() {
        carried.inset
    } else {
        inset
    };
    col()
        .key("lifted")
        .w_full()
        .pl(if inset { INSET } else { 0.0 })
        .child(row)
}

/// What letting go does (`dropVerbBadge`).
pub(crate) fn verb_badge(look: &Look, verb: Option<Verb>) -> El {
    let Some(verb) = verb else { return el() };
    let sign = match verb {
        Verb::Pin => &icons::PIN,
        Verb::Unpin => &icons::PIN_OFF,
        Verb::Settle => &icons::CHECK,
        Verb::Unsettle => &icons::UNDO,
        Verb::Wake => &icons::ALARM_OFF,
    };
    row()
        .key("verb")
        .gap(VERB_GAP)
        .items_center()
        .child(icon(sign, VERB_ICON).color(look.muted))
        .child(text(verb.words()).font(VERB).color(look.muted))
}

/// None where the server is gone.
pub(super) fn thread(
    app: &App,
    look: &Look,
    shown: &Main,
    listed: &Listed,
    kind: Kind,
    inset: bool,
    hints: &RowHints,
) -> Option<El> {
    let main = app.server_screen(&listed.server)?;
    let thread: &ThreadRow = &listed.row;
    let renaming = { main.renaming() }.filter(|rename| rename.thread == thread.id);
    let it = It {
        app,
        look,
        main,
        server: &listed.server,
        thread,
        kind,
        chosen: !listed.there && shown.thread_id() == Some(thread.id.as_str()),
        // While rows are pulled over no keys are shown: they would take the button's place.
        hint: { hints.of(&listed.server, &thread.id) }.filter(|_| !app.is_sweeping()),
        draft: main.unsent_mark(&thread.id, !listed.there),
        deleting: main.is_deleting(&thread.id),
        held: { main.row_menu() }
            .is_some_and(|(row, _, menu)| menu.only_times && row.id == thread.id),
        field: renaming.map(|rename| title_field(look, &listed.server, &rename.text)),
        swept: app.swept(&listed.server, &thread.id),
        carried: None,
    };
    if is_slim(kind) {
        return Some(if listed.group.is_some() {
            it.under_group()
        } else {
            it.slim()
        });
    }
    let grouped = listed.group.is_some();
    let body = it.two_lines(grouped);
    // No wrapper: a row whose group is pinned keeps its place in the tree, and with it a press
    // that is held.
    Some(body.ml(if inset { INSET } else { 0.0 }))
}

/// The mark's column, and the two lines beside it (`SidebarInboxRowContent`).
fn content(mark: El, title: El, second: El) -> El {
    row()
        .h(ROW)
        .px(ROW_IN)
        .py(ROW_TOP)
        .gap(MARK_GAP)
        .child(mark)
        .child(col().grow(1.0).min_w(0.0).child(title).child(second))
}

/// When the line with the buttons is seen, and not the one without.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Over {
    /// Under the pointer.
    Pointer,
    Always,
    Never,
}

/// The title with what stands at its end, and the same under the pointer, one over the other.
fn title_line(rest: (El, El), hover: Option<(El, El)>, over: Over) -> El {
    let line = |(title, end): (El, El)| {
        row()
            .w_full()
            .h(TITLE_LINE)
            .gap(TITLE_GAP)
            .items_center()
            .child(title.grow(1.0).min_w(0.0))
            .child(end)
    };
    let Some(hover) = hover else {
        return line(rest);
    };
    let at_once = |line: El, rest: f32, hovered: f32| {
        line.group_opacity(rest, hovered)
            .group_motion(Anim::INSTANT, Anim::INSTANT)
    };
    let (rest, hover) = (line(rest).a11y_hidden(), line(hover).absolute(0.0, 0.0));
    let line = el().h(TITLE_LINE);
    match over {
        Over::Always => line.child(rest.opacity(0.0)).child(hover),
        Over::Never => line.child(rest).child(hover.opacity(0.0)),
        Over::Pointer => { line.child(at_once(rest, 1.0, 0.0)) }.child(at_once(hover, 0.0, 1.0)),
    }
}

/// The machine's name at the end of the second line, and the badges that take its place.
fn end_of_second(look: &Look, machine: Option<&str>, badges: Vec<El>) -> Option<El> {
    if machine.is_none() && badges.is_empty() {
        return None;
    }
    let part = if badges.is_empty() {
        MACHINE_PART
    } else {
        BADGES_PART
    };
    let alone = badges.is_empty();
    let name = machine.map(|name| {
        let name = row()
            .key("machine-name")
            .h(SECOND_LINE)
            .max_w_full()
            .child(text(name).font(SMALL).color(look.muted).truncate().shrink());
        if alone {
            name
        } else {
            name.group_opacity(1.0, 0.0)
                .group_motion(even(BADGES_FADE), even(BADGES_FADE))
        }
    });
    let up = if name.is_some() { -SECOND_LINE } else { 0.0 };
    let badges = (!alone).then(|| {
        row()
            .h(SECOND_LINE)
            .mt(up)
            .max_w_full()
            .gap(BADGES_GAP)
            .items_center()
            .grayscale(1.0)
            .group_opacity(0.0, BADGES_INK)
            .group_motion(even(BADGES_FADE), even(BADGES_FADE))
            .children(badges)
    });
    Some(
        col()
            .h(SECOND_LINE)
            .max_w_frac(part)
            .items_end()
            .children(name)
            .children(badges),
    )
}

fn second_line(parts: impl IntoIterator<Item = El>) -> El {
    row()
        .h(SECOND_LINE)
        .gap(SECOND_GAP)
        .items_center()
        .children(parts)
}

/// A row's own ground, and what presses on it do.
fn ground(look: &Look, body: El, chosen: bool) -> El {
    let (fill, hover) = if chosen {
        let face = look.finishes.as_ref().map(|all| all.open.middle());
        let face = face.unwrap_or(look.card);
        (face, face)
    } else {
        (look.card.alpha(0.0), look.hover)
    };
    body.key("card")
        .role("listitem")
        .focus_selected(chosen)
        // A stop of Tab before its buttons: Return and Space open it, as in the cards.
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
        .focus_ring(2.0, -2.0, look.kit.c.border_focus)
        .hover_group()
        .radius(CORNER)
        .clip_x()
        .fill(fill)
        .hover_fill(hover)
}

impl It<'_> {
    fn link(&self) -> Option<Link> {
        self.main.link()
    }

    fn before(&self) -> talia_native_client::time::Millis {
        self.app.short_kept().unread_before()
    }

    fn picked(&self) -> bool {
        self.app
            .main()
            .is_some_and(|main| main.is_picked(self.server, &self.thread.id))
    }

    fn surface(&self, body: El, said: &str) -> El {
        let word = glance::shown(self.thread, self.link()).mark;
        let mut label = format!(
            "{}, {}",
            self.thread.title,
            word.map_or("idle", Word::spoken)
        );
        if !said.is_empty() {
            label.push_str(", ");
            label.push_str(said);
        }
        let row = ground(self.look, body, self.chosen).label(label);
        let row = presses(
            self.look,
            row,
            self.server,
            &self.thread.id,
            self.starting(),
        );
        let row = glance_card_view::pointed(row, self.server, &self.thread.id, CardPart::Row);
        let row = if self.chosen {
            self.look.open_face(row)
        } else {
            row
        };
        let of = self.app.main().unwrap_or(self.main);
        let own = (self.server, &*self.thread.id);
        let row = tidy_view::marked(self.look, row, of, own, self.swept);
        let marked = self.swept.is_some() || self.picked();
        let row = if self.look.is_dark() && marked && !self.chosen {
            let fill = self.look.card.alpha(SELECTED_PART);
            row.fill(fill).hover_fill(fill)
        } else {
            row
        };
        row.radius(CORNER)
    }

    /// The icon of its project, none for a thread without one.
    fn project(&self, size: f32) -> Option<El> {
        let mut projects = self.main.view.shell.projects.iter();
        let has = projects.any(|one| one.id == self.thread.project_id);
        has.then(|| project_icon::of(self.look, self.main, &self.thread.project_id, size))
    }

    fn two_lines(self, grouped: bool) -> El {
        let look = self.look;
        let (link, before, now) = (self.link(), self.before(), self.app.now);
        let sign = inbox::mark(self.thread, link, before, now);
        let calls = matches!(sign, Some(Mark::Needs | Mark::Failed | Mark::Unread));
        let line = inbox::line(self.thread, link, before, now);
        let project = Some(self.thread.project.as_str());
        let asked = match &line {
            Line::Asks { server, thread, .. } => {
                let on = server.as_deref().unwrap_or(self.server);
                { self.app.server_screen(on) }.and_then(|main| main.asked_words(thread))
            }
            _ => None,
        };
        let words = line.words(asked, project);
        let bright = self.chosen || calls || self.picked() || self.swept.is_some();
        let marks = self.main.row_marks(self.thread);
        self.app.sees_issues_of(self.main, self.thread);
        let badges = glance_view::marks(look, (self.server, &self.thread.id), &marks, 0);
        let badges: Vec<El> = { [badges.pull, badges.issues].into_iter() }
            .flatten()
            .collect();
        let clock = inbox::clock(self.thread, link, before, now);
        let clock = match clock {
            _ if self.deleting => DELETING.to_owned(),
            Clock::Pending => "Pending".to_owned(),
            Clock::For(since) => since.map(|since| working(now - since)).unwrap_or_default(),
            Clock::Age => age(self.thread.at, now),
        };
        let end = text(clock).font(COUNT).color(look.muted);
        let end = if self.thread.pending {
            end.label("Waiting to sync with its environment")
        } else {
            end
        };
        let machine = self.app.machine_named(self.server);
        let second = second_line(
            { self.project(ICON).into_iter() }
                .chain([detail(look, &line, &words)])
                .chain(end_of_second(look, machine, badges))
                .chain(self.draft.then(|| {
                    text("Draft")
                        .font(SMALL)
                        .color(look.muted)
                        .label("Unsent draft")
                })),
        );
        let title = |hovered: bool| {
            let (ink, over) = if bright {
                (look.title, look.title)
            } else {
                (look.title.alpha(QUIET_INK), look.title)
            };
            let words = text(self.thread.title.as_str())
                .key(title_light::TITLED)
                .font(TITLE)
                .color(ink)
                .truncate()
                .shrink();
            let words = if title_light::runs(self.thread, self.app.now) {
                title_light::over(look, words.color(look.section))
            } else if hovered {
                words
                    .group_color(over)
                    .group_motion(even(TITLE_FADE), even(TITLE_FADE))
            } else {
                words
            };
            // Under the word "Pinned" the pin is only the button that takes it off.
            // At rest it has its room there, so that the title is cut where it was.
            let hidden = !hovered && !grouped && self.kind == Kind::Pinned;
            row()
                .h(TITLE_LINE)
                .gap(PIN_GAP)
                .items_center()
                .child(words)
                .children(self.thread.pinned.then(|| {
                    let pin = self.unpin(hovered);
                    if hidden { pin.opacity(0.0) } else { pin }
                }))
        };
        let title = if let Some(carried) = self.carried {
            title_line(
                (title(false), verb_badge(look, carried.verb)),
                None,
                Over::Pointer,
            )
        } else if self.swept.is_some() {
            // The buttons stay where they are, unseen: one of them holds the pointer.
            let hover = { self.controls() }.map(|buttons| (title(true), buttons));
            let rest = (title(false), verb_badge(look, self.swept));
            title_line(rest, hover, Over::Never)
        } else if let Some(field) = &self.field {
            title_line((field.clone(), end), None, Over::Pointer)
        } else if let Some(keys) = self.hint.as_deref() {
            title_line(
                (title(false), jump_hint(look, end, keys)),
                None,
                Over::Pointer,
            )
        } else if self.deleting {
            title_line((title(false), end), None, Over::Pointer)
        } else {
            let hover = { self.controls() }.map(|buttons| (title(true), buttons));
            title_line(
                (title(false), end),
                hover,
                if self.held {
                    Over::Always
                } else {
                    Over::Pointer
                },
            )
        };
        let body = content(mark::slot(look, sign), title, second);
        self.surface(body, &words)
    }

    /// The pin behind a title, which takes it off again.
    fn unpin(&self, button: bool) -> El {
        let ink = self.look.section.alpha(PIN_INK);
        let sign = |sign| icon(sign, PIN).color(ink);
        if !button {
            return sign(&icons::PIN);
        }
        let off = icon(&icons::PIN_OFF, PIN).color(self.look.title);
        el().key("unpin")
            .role("button")
            .focusable(true)
            .press_on_return()
            .label("Unpin thread")
            .help("Unpin thread")
            .size(PIN, PIN)
            .hover_group()
            .child(sign(&icons::PIN).group_opacity(1.0, 0.0))
            .child(el().absolute(0.0, 0.0).child(off).group_opacity(0.0, 1.0))
            .on_press(sidebar::row_entry(
                self.server,
                &self.thread.id,
                RowAction::Unpin,
            ))
    }

    /// The server does not have it yet: nothing can be done to it.
    fn starting(&self) -> bool {
        self.main.starting_row(&self.thread.id).is_some()
    }

    /// Discard draft, Snooze and Settle, in the place of the time. None where there is nothing to
    /// do to it: the time stays under the pointer then.
    fn controls(&self) -> Option<El> {
        let look = self.look;
        let starting = self.starting();
        if starting && !self.draft {
            return None;
        }
        let snoozable = self.thread.can_snooze(self.app.now) && !starting;
        let snooze = snoozable.then(|| {
            // While it says that it woke, its menu puts that away.
            let (words, sign, color) = if glance::woke(self.thread) {
                ("Woke from snooze", &icons::WOKE, look.working)
            } else {
                ("Snooze thread", &icons::CLOCK, look.section)
            };
            let (of, id) = (Arc::clone(self.server), self.thread.id.clone());
            control(look, "row-snooze", words)
                .child(
                    icon(sign, CONTROL_ICON)
                        .color(color)
                        .group_color(look.title),
                )
                .on_press(meant(move |app: &mut App, tx: &mut Tx| {
                    if !counts(app, &of, &id, tx) {
                        return;
                    }
                    let at = tx
                        .press_point()
                        .map_or((24.0, 120.0), |point| (point.window_x, point.window_y));
                    app.row_menu_on(&of, |main, now| main.open_snooze_menu(&id, at, now));
                }))
        });
        let settle = (!self.thread.settled && !starting).then(|| {
            let button = control(look, "row-settle", "Settle thread")
                .mr(-CONTROL_OUT)
                .child(
                    icon(&icons::CHECK, CONTROL_ICON)
                        .color(look.section)
                        .group_color(look.title),
                )
                .child(
                    text("Settle")
                        .font(CONTROL)
                        .color(look.section)
                        .group_color(look.title),
                )
                .on_press(meant(sidebar::row_entry(
                    self.server,
                    &self.thread.id,
                    RowAction::Settle,
                )));
            sidebar::sweeps(button, self.server, &self.thread.id, RowAction::Settle)
        });
        let buttons = row()
            .h(TITLE_LINE)
            .children(self.draft.then(|| {
                let discard = control(look, "row-discard", "Discard draft");
                discards(look, discard, self.server, &self.thread.id)
            }))
            .children(snooze)
            .children(settle);
        Some(buttons)
    }

    /// A thread that rests: one line, with when it wakes or how old it is.
    fn slim(self) -> El {
        let look = self.look;
        let settled = self.kind == Kind::Settled;
        let word = glance::shown(self.thread, self.link()).mark;
        let calls = matches!(word, Some(Word::Input | Word::NeedsYou | Word::Request));
        let rests = if self.chosen || calls {
            look.title
        } else {
            look.muted
        };
        let title = match &self.field {
            Some(field) => field.clone(),
            None => {
                let words = text(self.thread.title.as_str())
                    .key(title_light::TITLED)
                    .font(if self.chosen { TITLE } else { RESTING })
                    .truncate();
                if title_light::runs(self.thread, self.app.now) {
                    title_light::over(look, words.color(look.section)).grow(1.0)
                } else {
                    words.color(rests).group_color(look.title).grow(1.0)
                }
            }
        };
        // Grey and faint until the pointer is on the row. A snoozed one that is open has its colours.
        let sign = self.project(SLIM_ICON).map(|sign| {
            if self.chosen && !settled {
                return sign;
            }
            let hovered = sign.clone().absolute(0.0, 0.0).group_opacity(0.0, 1.0);
            el().size(SLIM_ICON, SLIM_ICON)
                .child(sign.grayscale(1.0).group_opacity(0.4, 0.0))
                .child(hovered)
        });
        let end = if self.deleting {
            text(DELETING).font(CONTROL).color(look.muted)
        } else if self.thread.pending {
            text("Pending").font(CONTROL).color(look.muted)
        } else if let Some(snooze) = self.thread.snooze.as_ref().filter(|_| !settled) {
            row()
                .gap(WAKE_GAP)
                .items_center()
                .child(icon(&icons::ALARM, WAKE_ICON).color(look.working))
                .child(
                    text(wake_label(snooze.until, self.app.now))
                        .font(AGE)
                        .color(look.working),
                )
        } else {
            text(age(inbox::rested_at(self.thread), self.app.now))
                .font(AGE)
                .color(look.muted)
        };
        let end = match self.hint.as_deref() {
            _ if self.carried.is_some() => verb_badge(look, self.carried.and_then(|it| it.verb)),
            Some(keys) => jump_hint(look, end, keys),
            None if self.deleting => end,
            None => {
                let (words, sign, size, action) = if settled {
                    ("Un-settle thread", &icons::UNDO, 14.0, RowAction::Unsettle)
                } else {
                    ("Wake thread now", &icons::ALARM_OFF, 12.0, RowAction::Wake)
                };
                let back = control(look, "row-back", words)
                    .h(24.0)
                    .mr(-4.0)
                    .child(icon(sign, size).color(look.section).group_color(look.title))
                    .on_press(sidebar::row_entry(self.server, &self.thread.id, action));
                let back = sidebar::sweeps(back, self.server, &self.thread.id, action);
                let rest = row().w_full().h(24.0).items_center().justify_end();
                let over = row().absolute(0.0, 0.0).w_full().justify_end();
                let (rest, over) = if self.swept.is_some() {
                    let badge = verb_badge(look, self.swept);
                    (rest.child(badge), over.opacity(0.0))
                } else {
                    let rest = rest.group_opacity(1.0, 0.0).child(end);
                    (rest, over.group_opacity(0.0, 1.0))
                };
                el().min_w(32.0).child(rest).child(over.child(back))
            }
        };
        let body = row()
            .h(SLIM)
            .px(SLIM_IN)
            .gap(SLIM_GAP)
            .items_center()
            .children(sign)
            .children(self.draft.then(|| {
                text("Draft")
                    .font(SMALL)
                    .color(look.muted)
                    .label("Unsent draft")
            }))
            .child(title)
            .children(self.thread.pinned.then(|| self.unpin(true)))
            .child(end);
        self.surface(body, "")
    }

    /// One that rests under its group's heading, as today's list has it.
    fn under_group(self) -> El {
        let (look, now) = (self.look, self.app.now);
        let layout = self.app.main().map(Main::row_layout).unwrap_or_default();
        let marks = self.main.row_marks(self.thread);
        self.app.sees_issues_of(self.main, self.thread);
        let when = if self.deleting {
            DELETING.to_owned()
        } else {
            sidebar::when(self.thread, now)
        };
        let thread = sidebar::Row {
            thread: self.thread,
            server: self.server,
            shown: glance::shown(self.thread, self.link()),
            chosen: self.chosen,
            hint: self.hint.as_deref(),
            draft: self.draft,
            swept: self.swept,
            lit: title_light::runs(self.thread, now),
            starting: self.starting(),
        };
        let second = sidebar::folder_lines(
            look,
            &layout,
            self.main,
            (self.server, self.thread),
            &marks,
            true,
        );
        let line = folders_view::Folded {
            layout: &layout,
            icon: Some(self.project(SLIM_ICON).unwrap_or_else(el)),
            when: &when,
            marks: &marks,
            now,
            title: self.field,
            snoozable: false,
            held: self.held,
            carried: self.carried.is_some(),
            second: Some(second),
        };
        let body = folders_view::thread(look, thread, line);
        let of = self.app.main().unwrap_or(self.main);
        let body = tidy_view::marked(look, body, of, (self.server, &self.thread.id), self.swept);
        let place = col().h(folders_view::OUTLINE).pb(1.0).child(body);
        crate::thread_groups_view::member(look, place, true, None)
    }
}

/// What the second line says. The thread below that asks is named, but the request keeps most of
/// the line.
fn detail(look: &Look, line: &Line, words: &str) -> El {
    let said = |words: &str| {
        text(words.to_owned())
            .font(SMALL)
            .color(look.section)
            .truncate()
    };
    let asks = match line {
        Line::Asks {
            child: Some(child), ..
        } => words
            .strip_prefix(child.as_str())
            .and_then(|rest| rest.strip_prefix(" · "))
            .map(|asked| (child, asked)),
        _ => None,
    };
    let Some((child, asked)) = asks else {
        return said(words).grow(1.0).min_w(0.0);
    };
    row()
        .grow(1.0)
        .min_w(0.0)
        .gap(CHILD_GAP)
        .items_center()
        .child(said(child).max_w_frac(CHILD_PART))
        .child(text("·").font(SMALL).color(look.section))
        .child(said(asked).shrink())
}

/// A button's ring beside a row's own, as the fork's page draws them.
const BUTTON_RING: f32 = 0.5;

/// A button at the end of a title.
fn control(look: &Look, key: &str, words: &str) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(words)
        .help(words)
        .h(TITLE_LINE)
        .px(CONTROL_IN)
        .gap(CONTROL_GAP)
        .center()
        .radius(CORNER)
        // Inside the button: what reaches past it, the row's edge cuts off.
        .focus_ring(2.0, -3.0, look.kit.c.border_focus.alpha(BUTTON_RING))
        .hover_group()
        .hover_fill(look.hover.alpha(0.0))
}

/// "Discard draft", but not on a row that the list has just moved under the pointer.
fn discards(look: &Look, button: El, server: &Arc<str>, thread: &str) -> El {
    let (of, id) = (Arc::clone(server), thread.to_owned());
    button
        .child(
            icon(&icons::CLOSE, CONTROL_ICON)
                .color(look.section)
                .group_color(look.title),
        )
        .on_press(meant(move |app: &mut App, tx: &mut Tx| {
            if !counts(app, &of, &id, tx) {
                return;
            }
            if let Some(main) = app.server_mut(&of) {
                main.discard_draft(&id);
            }
        }))
}

/// A new thread that something is written in.
pub(super) fn draft(
    app: &App,
    look: &Look,
    shown: &Main,
    server: &Arc<str>,
    draft: &DraftRow,
    hints: &RowHints,
) -> Option<El> {
    let main = if **server == *app.shown_server() {
        shown
    } else {
        app.server_screen(server)?
    };
    let names = app.project_names(shown);
    let project = match names.title(server, &draft.project) {
        Some(name) => name.to_owned(),
        None => main.draft_thread(&draft.id)?.project.clone(),
    };
    let mut projects = main.view.shell.projects.iter();
    let has = projects.any(|one| one.id == draft.project);
    let title = |hovered: bool| {
        let quiet = look.title.alpha(QUIET_INK);
        let ink = if draft.open { look.title } else { quiet };
        let words = text(draft.preview.as_str())
            .font(TITLE)
            .color(ink)
            .truncate()
            .shrink();
        let words = if hovered {
            words
                .group_color(look.title)
                .group_motion(even(TITLE_FADE), even(TITLE_FADE))
        } else {
            words
        };
        row().h(TITLE_LINE).items_center().child(words)
    };
    // The word and the button have one place, as wide as the wider of the two.
    let word = |ink: f32| {
        row()
            .min_w(CONTROL_ICON + 2.0 * DISCARD_IN)
            .justify_end()
            .child(text("Draft").font(SMALL).color(look.waiting).opacity(ink))
    };
    let title = match hints.of(server, &draft.id) {
        Some(keys) => title_line(
            (title(false), jump_hint(look, word(1.0), &keys)),
            None,
            Over::Pointer,
        ),
        None => {
            let discard = control(look, "draft-discard", "Discard draft").px(DISCARD_IN);
            let discard = discards(look, discard, server, &draft.id);
            let over = row().absolute(0.0, -1.0).w_full().justify_end();
            let place = el().child(word(0.0)).child(over.child(discard));
            title_line(
                (title(false), word(1.0)),
                Some((title(true), place)),
                Over::Pointer,
            )
        }
    };
    let second = second_line(
        has.then(|| project_icon::of(look, main, &draft.project, ICON))
            .into_iter()
            .chain([text(project.clone())
                .font(SMALL)
                .color(look.section)
                .grow(1.0)
                .min_w(0.0)
                .truncate()])
            .chain(end_of_second(look, app.machine_named(server), Vec::new())),
    );
    let own = || (Arc::clone(server), draft.id.clone());
    let ((of_open, open), (of_tab, tab), (of_menu, menu)) = (own(), own(), own());
    let row = ground(
        look,
        content(mark::slot(look, None), title, second),
        draft.open,
    )
    .label(format!("{}, Unsent draft, {project}", draft.preview))
    .on_press(move |app: &mut App, tx: &mut Tx| {
        app.open_there(&of_open, tx, |main| main.open_row(&open));
        composer::focus_shown(app, tx);
    })
    .on_middle_press(move |app: &mut App, tx: &mut Tx| {
        app.open_row_aside(&of_tab, &tab, tx);
    })
    .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
        app.row_menu_on(&of_menu, |main, _| main.open_draft_row_menu(&menu, at));
    });
    Some(if draft.open { look.open_face(row) } else { row })
}
