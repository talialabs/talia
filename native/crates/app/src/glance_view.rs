//! What a row of the thread list says at a glance: what is drawn.

use std::sync::Arc;

use rune::{Color, Cycle, El, Icon, Tx, el, hex, icon, row, text};
use talia_native_client::glance::marks::{IssueTone, State};
use talia_native_client::glance::{Mark, Shown};
use talia_native_client::row_layout::{Item, Layout};
use talia_native_client::settings::Machine;
use talia_native_client::time::{Millis, working};
use talia_native_parts::link::Link;

use crate::app::glance::Marks;
use crate::app::glance::card::Part;
use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::composer;
use crate::glance_card_view::pointed;
use crate::icons;
use crate::look::{Look, TINY, TINY_MEDIUM};

/// Ten steps a second are enough for a sign that something runs, and leave the machine alone.
const PULSE: Cycle = Cycle {
    period: 2.0,
    phase: 0.0,
    stops: &[(0.0, 1.0), (0.5, 0.4), (1.0, 1.0)],
    still: 1.0,
    fps: 10.0,
};

/// The colour of a word.
pub(crate) fn ink_of(look: &Look, mark: Mark) -> Color {
    sign(look, mark).1
}

/// `picture` as a sign that something runs. It is a picture and no more, or Rune paints a whole frame
/// at each of its steps instead of the picture alone: what it says for a screen reader stands beside
/// it. It holds still while the user is in another app and in a row that is out of sight.
fn pulsing(look: &Look, picture: El) -> El {
    let picture = picture.a11y_hidden();
    look.signs.set(true);
    // Another key, so another element: one that loses its movement goes on asking Rune for frames.
    if look.away.get() {
        picture.key("rests")
    } else {
        picture.key("pulses").cycle(PULSE)
    }
}

/// The colour of what is a guest's (`--guest-foreground`).
pub(crate) fn guest(look: &Look) -> Color {
    sign(look, Mark::Request).1
}

/// The web app's sign and colour of each word.
fn sign(look: &Look, mark: Mark) -> (&'static Icon, Color) {
    let dark = look.kit.dark;
    let tint =
        |light: &str, night: &str| hex(if dark { night } else { light }).unwrap_or(look.working);
    match mark {
        Mark::Connecting | Mark::Reconnecting | Mark::Unapproved | Mark::Offline => {
            (&icons::UNPLUG, look.muted)
        }
        Mark::SettingUp | Mark::Goal | Mark::Working => (&icons::RUNNING, look.working),
        Mark::Waiting => (&icons::WAITING, look.muted),
        Mark::Approval => (&icons::APPROVAL, look.waiting),
        Mark::Input => (&icons::HELP, tint("#4f46e5", "#a5b4fc")),
        Mark::NeedsYou => (&icons::USER_ALERT, tint("#4f46e5", "#a5b4fc")),
        Mark::Request => (&icons::USER, tint("#c026d3", "#f0abfc")),
        Mark::Limited => (&icons::FAILED, look.waiting),
        Mark::Failed => (&icons::FAILED, look.failed),
        Mark::Woke => (&icons::ALARM, look.working),
        Mark::Done => (&icons::DONE, look.done),
    }
}

/// The sign of a word by itself.
pub(crate) fn sign_of(look: &Look, mark: Mark) -> El {
    let (picture, color) = sign(look, mark);
    icon(picture, 14.0).color(color)
}

/// The corner of a card: the word of the row, with how long it has been so, else `rest`, which is
/// its age.
pub(crate) fn corner(look: &Look, shown: Shown, rest: &str, now: Millis) -> El {
    let Some(mark) = shown.mark else {
        return text(rest).font(TINY).color(look.faint);
    };
    let (picture, color) = sign(look, mark);
    let picture = icon(picture, 14.0).color(color);
    row()
        .gap(4.0)
        .items_center()
        .child(if matches!(mark, Mark::Working | Mark::Goal) {
            pulsing(look, picture)
        } else {
            picture
        })
        .child(text(mark.said()).font(TINY_MEDIUM).color(color))
        .children(
            shown
                .since
                .map(|since| text(working(now - since)).font(TINY_MEDIUM).color(color)),
        )
}

/// What stands for a thread beside its agent: its running terminals, its subagents, its pull
/// request and its issues (`SidebarThreadRow`). A settled or snoozed line has no subagents. A
/// press is done on the screen of the row's server, which is then shown.
pub(crate) struct Signs {
    pub terminal: Option<El>,
    pub subagents: Option<El>,
    pub pull: Option<El>,
    pub issues: Option<El>,
}

impl Signs {
    /// Those the layout does not hide, in the order of a line.
    pub(crate) fn shown(self, layout: &Layout) -> impl Iterator<Item = El> {
        let kept = |item, sign: Option<El>| sign.filter(|_| !layout.hides(item));
        [
            kept(Item::Terminals, self.terminal),
            kept(Item::Subagents, self.subagents),
            kept(Item::PullRequest, self.pull),
            kept(Item::Issues, self.issues),
        ]
        .into_iter()
        .flatten()
    }
}

pub(crate) fn marks(
    look: &Look,
    (server, thread): (&Arc<str>, &str),
    marks: &Marks,
    subagents: u64,
) -> Signs {
    let terminal = (marks.terminals > 0).then(|| {
        let count = marks.terminals;
        let es = if count == 1 { "" } else { "es" };
        let label = format!("{count} terminal process{es} running. Open terminal");
        pressed(
            look,
            "row-terminal",
            label,
            (server, thread),
            Main::open_row_terminal,
        )
        .child(pulsing(
            look,
            icon(&icons::TERMINAL, 12.0).color(look.added),
        ))
    });
    let subagents = (subagents > 0).then(|| {
        let s = if subagents == 1 { "" } else { "s" };
        row()
            .key("row-subagents")
            .role("img")
            .label(format!("{subagents} subagent{s} running"))
            .gap(2.0)
            .items_center()
            .child(icon(&icons::AGENT, 12.0).color(look.muted))
            .child(text(subagents.to_string()).font(TINY).color(look.muted))
    });
    let pull = marks.pull.as_ref().map(|badge| {
        let (picture, color) = match badge.state {
            None => (&icons::PULL_REQUEST, look.muted),
            Some(State::Open) => (&icons::PULL_REQUEST, look.added),
            Some(State::Draft) => (&icons::PULL_REQUEST, look.faint),
            Some(State::Closed) => (&icons::PULL_REQUEST, look.failed),
            Some(State::Merged) => (&icons::MERGE, merged(look)),
        };
        // A draft's number is as readable as any other.
        let ink = match badge.state {
            Some(State::Draft) | None => look.muted,
            Some(_) => color,
        };
        let picture = if badge.stack { &icons::LAYERS } else { picture };
        let url = badge.target.url.clone();
        let own = (Arc::clone(server), thread.to_owned());
        counted(
            look,
            &badge.text,
            badge.label.clone(),
            picture,
            (color, ink),
        )
        .key("row-pull")
        // With "Open pull requests in talia" off, the badge leads to the host.
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if app.main().is_none_or(Main::opens_pulls_here) {
                app.open_there(&own.0, tx, |main| main.open_row_pull(&own.1));
                composer::focus_shown(app, tx);
            } else if tx.open_url(&url).is_err()
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(url.clone()));
            }
        })
    });
    let pull = pull.map(|el| pointed(el, server, thread, Part::Pulls));
    let issues = marks.issues.as_ref().map(|badge| {
        let (picture, color) = match badge.tone {
            IssueTone::Unknown => (&icons::CIRCLE_DOT, look.muted),
            IssueTone::Open => (&icons::CIRCLE_DOT, look.added),
            IssueTone::Dropped => (&icons::CIRCLE_SLASH, look.faint),
            IssueTone::Done => (&icons::CIRCLE_CHECK, merged(look)),
        };
        let inks = (color, look.muted);
        counted(look, &badge.text, badge.label.clone(), picture, inks)
            .key("row-issue")
            .on_press(opens(server, thread, Main::open_row_issue))
    });
    let issues = issues.map(|el| pointed(el, server, thread, Part::Issues));
    Signs {
        terminal,
        subagents,
        pull,
        issues,
    }
}

/// The sign of the server's machine, before its name on a card (`EnvironmentMachineIcon`).
/// Without a kind its room is there and empty.
pub(crate) fn machine(look: &Look, kind: impl Into<Option<Machine>>) -> El {
    let Some(kind) = kind.into() else {
        return el().size(14.0, 14.0);
    };
    el().key(format!("machine-{}", kind.wire()))
        .child(icon(machine_sign(kind), 14.0).color(look.muted))
}

pub(crate) fn machine_sign(kind: Machine) -> &'static Icon {
    match kind {
        Machine::Server => &icons::SERVER,
        Machine::Cloud => &icons::CLOUD,
        Machine::Linux => &icons::LINUX,
        Machine::Desktop => &icons::MONITOR,
        Machine::Laptop => &icons::LAPTOP,
        Machine::MacMini => &icons::MAC_MINI,
        Machine::MacStudio => &icons::MAC_STUDIO,
    }
}

/// The web app's colour of what was merged or done.
pub(crate) fn merged(look: &Look) -> Color {
    let tone = if look.kit.dark { "#a78bfa" } else { "#7c3aed" };
    hex(tone).unwrap_or(look.done)
}

/// The sign and the number of a pull request or an issue, in the colours of its state.
fn counted(
    look: &Look,
    words: &str,
    name: String,
    picture: &'static Icon,
    (color, ink): (Color, Color),
) -> El {
    Link::new(words)
        .name(name)
        .font(TINY)
        .ink(ink)
        .icon(picture)
        .icon_size(12.0)
        .icon_color(color)
        .build(look.paint())
        .press_on_return()
        .h(16.0)
}

/// What a press of a mark does: its thread is shown, and what the mark stands for.
fn opens(
    server: &Arc<str>,
    thread: &str,
    press: fn(&mut Main, &str),
) -> impl Fn(&mut App, &mut Tx) + 'static {
    let (server, thread) = (Arc::clone(server), thread.to_owned());
    move |app: &mut App, tx: &mut Tx| {
        app.open_there(&server, tx, |main| press(main, &thread));
        composer::focus_shown(app, tx);
    }
}

/// A mark that is a button of its own on the row.
fn pressed(
    look: &Look,
    key: &str,
    label: String,
    (server, thread): (&Arc<str>, &str),
    press: fn(&mut Main, &str),
) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(label.clone())
        .help(label)
        .h(16.0)
        .px(2.0)
        .gap(2.0)
        .items_center()
        .radius(4.0)
        .hover_fill(look.hover)
        .on_press(opens(server, thread, press))
}
