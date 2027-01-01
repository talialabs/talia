//! The arrow at the foot of the sidebar and the window it opens, which updates this app, the
//! servers and the agents' programs of all machines at once; and the capsule that stands there
//! while that goes on, with its list (`SidebarUpdatePill.tsx`, `DesktopUpdateStatusIcon.tsx`,
//! `UpdateEverythingDialog.tsx` and `SidebarUpdateCapsule.tsx`).

use rune::{Align, Color, El, ScrollSpec, Side, Tx, col, el, icon, row, text};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::App;
use crate::app::everything::capsule::{Act, Capsule, Line, Tone, WAITS};
use crate::app::everything::{Plan, Row, Sign};
use crate::icons;
use crate::left::Left as _;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::release_view::{SIGN, foot_button, notes};

pub(crate) const WINDOW: &str = "updates-window";
pub(crate) const LIST: &str = "updates-list";
const WIDTH: f32 = 520.0;
const MACHINE: f32 = 132.0;
const WHAT: f32 = 92.0;

/// The colour of the arrow. Agents' programs alone are as quiet as the settings' sign beside it.
fn ink(sign: Sign, look: &Look) -> Color {
    match sign {
        Sign::Available | Sign::Downloaded | Sign::Everything => look.waiting,
        Sign::Failed => look.failed,
        Sign::Checking | Sign::Updating | Sign::Downloading(_) | Sign::Programs => look.muted,
    }
}

/// How much of a version is fetched, under a sign.
fn fetched(look: &Look, percent: f64) -> El {
    #[expect(clippy::cast_possible_truncation, reason = "points on the screen")]
    let wide = (percent.clamp(0.0, 100.0) / 100.0 * 20.0) as f32;
    el().absolute(6.0, 27.0)
        .size(20.0, 2.0)
        .radius(1.0)
        .fill(look.line)
        .child(el().size(wide, 2.0).radius(1.0).fill(look.muted))
}

/// The arrow, while there is something to do.
pub fn arrow(app: &App, look: &Look) -> Option<El> {
    let (sign, words) = app.update_sign()?;
    let color = ink(sign, look);
    let drawn = |drawn| icon(drawn, 16.0).color(color);
    let mark = match sign {
        Sign::Checking | Sign::Updating => look.spinner(16.0, color),
        Sign::Available | Sign::Downloading(_) => drawn(&icons::DOWNLOAD),
        Sign::Downloaded | Sign::Everything | Sign::Programs | Sign::Failed => {
            drawn(&icons::UPDATE)
        }
    };
    let bar = match sign {
        Sign::Downloading(percent) => percent.map(|percent| fetched(look, percent)),
        _ => None,
    };
    let button = foot_button(look, SIGN)
        .label(words.clone())
        .help(words)
        .child(mark)
        .children(bar);
    Some(if sign == Sign::Checking {
        button.aria_disabled(true)
    } else {
        button
            .expanded(app.everything.open)
            .on_press(App::press_updates)
            .press_on_return()
    })
}

fn line(words: impl Into<String>, color: Color) -> El {
    let words = words.into();
    text(words.clone())
        .label(words)
        .font(SMALL.lh(18.0))
        .color(color)
        .wrap()
}

fn cell(wide: Option<f32>) -> El {
    let cell = col().gap(2.0).min_w(0.0);
    match wide {
        Some(wide) => cell.w(wide),
        None => cell.grow(1.0).flex_basis(0.0),
    }
}

/// A machine that is updated: what it gets, and what its restart ends.
fn machine(look: &Look, at: usize, one: &Row) -> El {
    let small = |words: String| text(words).font(TINY).color(look.muted).wrap();
    let restarts = one.what.map(|what| {
        let last = if what == crate::app::everything::What::ThisApp {
            "restarts last"
        } else {
            "restarts"
        };
        small(last.to_owned())
    });
    let threads = match one.running {
        0 => None,
        1 => Some("1 thread runs".to_owned()),
        many => Some(format!("{many} threads run")),
    };
    let after = { one.after.as_ref() }.map(|what| line(format!("Waits for {what}"), look.muted));
    row()
        .key(format!("updates-row:{at}"))
        .role("row")
        .py(7.0)
        .gap(12.0)
        .child(cell(Some(MACHINE)).child(line(one.label.clone(), look.text)))
        .child(
            cell(Some(WHAT))
                .children(one.what.map(|what| line(what.words(), look.text)))
                .children(restarts),
        )
        .child(
            cell(None)
                .children(
                    (!one.programs.is_empty()).then(|| line(one.programs.join(", "), look.text)),
                )
                .children(threads.map(small))
                .children(after),
        )
}

fn heads(look: &Look) -> El {
    let head = |words: &str| text(words.to_owned()).font(TINY).color(look.muted);
    row()
        .role("row")
        .pb(6.0)
        .gap(12.0)
        .child(cell(Some(MACHINE)).child(head("Machine")))
        .child(cell(Some(WHAT)).child(head("talia")))
        .child(cell(None).child(head("Agents")))
}

/// The machines that stay as they are, folded until somebody asks, unless the person has to do
/// something there.
fn skipped(app: &App, look: &Look, plan: &Plan) -> Option<El> {
    let count = plan.skipped().count();
    if count == 0 {
        return None;
    }
    let open = { app.everything.unfolded }.unwrap_or_else(|| plan.needs_a_hand());
    let mark = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let title = row()
        .key("updates-skipped")
        .role("button")
        .focusable(true)
        .expanded(open)
        .press_on_return()
        .gap(4.0)
        .items_center()
        .child(icon(mark, 12.0).color(look.muted))
        .child(
            text(format!("{count} skipped"))
                .font(TINY)
                .color(look.muted),
        )
        .on_press(move |app: &mut App| app.everything.unfolded = Some(!open));
    let those = plan.skipped().map(|(row, why)| {
        rune::row()
            .gap(12.0)
            .pl(16.0)
            .child(cell(Some(MACHINE - 16.0)).child(line(row.label.clone(), look.muted)))
            .child(cell(None).child(line(why.to_owned(), look.muted)))
    });
    let those: Vec<El> = if open { those.collect() } else { Vec::new() };
    let ones = col().key("updates-skipped-ones").gap(4.0);
    Some(ones.child(title).children(those))
}

/// `UpdateEverythingDialog`'s sentence about what the restarts end.
fn interrupted(plan: &Plan) -> Option<String> {
    let (all, on) = plan.interrupted();
    let sentence = |after: &str| match all {
        1 => format!("1 running thread will be interrupted{after}."),
        many => format!("{many} running threads will be interrupted{after}."),
    };
    match (all, on) {
        (0, _) => None,
        (all, on) if all == on => Some(sentence(" and can resume after the restart")),
        (_, 0) => Some(sentence("")),
        (_, on) => Some(format!(
            "{} {on} can resume after the restart.",
            sentence("")
        )),
    }
}

fn button(
    look: &Look,
    key: &'static str,
    words: &str,
    variant: Variant,
    press: fn(&mut App),
) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(press)
        .key(key)
        .press_on_return()
}

/// What the window says and offers.
fn before(app: &App, look: &Look, plan: &Plan) -> (String, Vec<El>, Vec<El>) {
    let state = &app.everything;
    let count = plan.updating().count();
    let title = if count > 0 {
        format!("{}?", plan.title())
    } else if state.looks() {
        "Checking for updates…".to_owned()
    } else if plan.skipped().next().is_some() {
        "Nothing to update".to_owned()
    } else {
        "Up to date".to_owned()
    };
    let mut body = Vec::new();
    let to = { plan.app().map(|version| format!("talia {version}")) }
        .or_else(|| {
            let to = plan.updating().find_map(|row| row.to.clone())?;
            Some(format!("Servers to {to}"))
        })
        .into_iter();
    let programs: usize = plan.updating().map(|row| row.programs.len()).sum();
    let programs = match programs {
        0 => None,
        1 => Some("1 agent update".to_owned()),
        many => Some(format!("{many} agent updates")),
    };
    let more = (state.looks() && count > 0).then(|| "Checking for more…".to_owned());
    let said: Vec<String> = to.chain(programs).chain(more).collect();
    if !said.is_empty() {
        body.push(line(said.join(" · "), look.muted));
    }
    let new = { app.updater.release() }.filter(|release| plan.app() == Some(&release.version));
    let new = new.map(|release| release.notes.trim());
    body.extend(
        new.filter(|new| !new.is_empty())
            .map(|new| notes(look, new)),
    );
    if count > 0 {
        let rows = plan.updating().enumerate();
        body.push(
            col()
                .role("table")
                .pt(4.0)
                .child(heads(look))
                .children(rows.map(|(at, one)| machine(look, at, one))),
        );
    }
    body.extend(skipped(app, look, plan));
    if let Some(stands) = app.updater.versions.stands() {
        let words = format!("This app: {}.", stands.words());
        body.push(line(words, look.muted).role("status"));
    }
    let ends = interrupted(plan);
    let has_threads = ends.is_some();
    body.extend(ends.map(|words| line(words, look.muted).role("status")));

    let words = if count > 0 { "Cancel" } else { "Close" };
    let quiet = |key, words, press| button(look, key, words, Variant::Secondary, press);
    let mut buttons = vec![quiet("updates-close", words, App::close_updates)];
    if has_threads {
        let press = App::update_everything_when_done;
        buttons.push(quiet("updates-when-done", "When they are done", press));
    }
    if count > 0 {
        let update = button(
            look,
            "updates-go",
            "Update",
            Variant::Default,
            App::update_everything,
        );
        buttons.push(update.autofocus());
    }
    (title, body, buttons)
}

/// Below this the capsule is a circle (`@min-[5rem]/sidebar-update`).
const CIRCLE: f32 = 80.0;
/// How high it is, and how wide its sign and that circle are.
const HIGH: f32 = 32.0;

fn wide_of(words: &str) -> f32 {
    rune::text::measure(words, &[], TINY, None).0
}

/// What stands in the place of the arrow while an update goes on. `room`: what the foot has for it.
pub fn capsule(app: &App, look: &Look, shown: &Capsule, room: f32) -> Vec<El> {
    let ring = match shown.tone {
        Tone::Plain => None,
        Tone::Slow => Some(look.waiting.alpha(0.4)),
        Tone::Failed => Some(look.failed.alpha(0.4)),
    };
    // It holds the words and the sign, and what can be done lies on its end.
    let button = row()
        .key(SIGN)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .items_center()
        .radius(HIGH / 2.0)
        .role("button")
        .label(shown.sentence.clone())
        .focusable(true)
        .expanded(app.everything.listed)
        .hover_fill(look.hover)
        .press_on_return()
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.press_capsule();
            // The keyboard goes into the list, where Tab reaches its buttons and Escape closes it.
            if app.everything.listed {
                tx.focus(LIST, false);
            }
        });
    let mut pill = row()
        .key("update-capsule")
        .h(HIGH)
        .radius(HIGH / 2.0)
        .items_center()
        .fill(look.control);
    if let Some(ring) = ring {
        pill = pill.border(1.0, ring);
    }
    if shown.counts {
        // Once, and not each second.
        let said = el()
            .role("status")
            .label("This app restarts in a few seconds.");
        pill = pill.child(
            said.key("update-capsule-said")
                .absolute(0.0, 0.0)
                .size(1.0, 1.0),
        );
    }
    if room < CIRCLE {
        let seconds = shown.short.as_ref().filter(|_| shown.counts);
        let inner = match seconds {
            Some(seconds) => {
                pill = pill.border(1.0, look.text.alpha(0.22));
                text(seconds.clone()).font(TINY_MEDIUM).color(look.text)
            }
            None => mark(app, look),
        };
        let gap = el().key("release-gap").grow(1.0);
        let inner = el().size(HIGH, HIGH).center().child(inner);
        return vec![gap, pill.w(HIGH).child(button.child(inner))];
    }
    let act = shown.act.map(|act| {
        let words = act_words(act);
        let line = text(words).font(TINY).color(look.text);
        let line = row()
            .child(line)
            .border_sides([0.0, 0.0, 1.0, 0.0], look.faint);
        row()
            // Another one is another button: a press that was meant for "Later" is no "Retry".
            .key(format!("update-capsule:{words}"))
            .role("button")
            .label(words)
            .focusable(true)
            .press_on_return()
            .h(HIGH)
            .pl(6.0)
            .pr(12.0)
            .items_center()
            .child(line)
            .on_press(goes_back(act_press(act)))
    });
    let beside = shown.act.map_or(HIGH, |act| wide_of(act_words(act)) + 18.0);
    let short = { shown.short.as_ref() }.filter(|_| wide_of(&shown.label) > room - 12.0 - beside);
    let color = match shown.tone {
        Tone::Failed => look.failed,
        Tone::Plain | Tone::Slow => look.text,
    };
    let words = short.unwrap_or(&shown.label).clone();
    let words = text(words)
        .font(TINY)
        .color(color)
        .truncate()
        .shrink()
        .min_w(0.0);
    let elapsed = { shown.elapsed.clone() }.map(|time| text(time).font(TINY).color(look.waiting));
    let words = row()
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .pl(12.0)
        .gap(4.0)
        .child(words)
        .children(elapsed);
    let end = match act {
        Some(_) => el().w(beside),
        None => el().size(HIGH, HIGH).center().child(mark(app, look)),
    };
    let button = button.child(words).child(end);
    let act = act.into_iter();
    vec![
        { pill.grow(1.0).min_w(HIGH).justify_end() }
            .child(button)
            .children(act),
    ]
}

/// The sign of a run: what is fetched, or the arrow.
fn mark(app: &App, look: &Look) -> El {
    let Some((Sign::Downloading(percent), _)) = app.update_sign() else {
        return icon(&icons::UPDATE, 16.0).color(look.text);
    };
    el().size(HIGH, HIGH)
        .center()
        .child(icon(&icons::DOWNLOAD, 16.0).color(look.text))
        .children(percent.map(|percent| fetched(look, percent)))
}

fn act_words(act: Act) -> &'static str {
    match act {
        Act::Later => "Later",
        Act::Retry => "Retry",
        Act::Dismiss => "Dismiss",
    }
}

/// After a press of the keyboard that takes its button away, it goes back to the foot. What opens
/// over the window has it first.
fn goes_back(press: fn(&mut App)) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app, tx| {
        press(app);
        let covered = app.everything.open || app.shows_the_question();
        if covered || tx.press_point().is_some() {
            return;
        }
        if app.everything.listed {
            // "Retry" goes, and the list stays.
            tx.focus(LIST, false);
        } else {
            tx.focus_when_shown(SIGN, true);
        }
    }
}

fn act_press(act: Act) -> fn(&mut App) {
    match act {
        Act::Later => App::restart_later,
        Act::Retry => App::update_everything,
        Act::Dismiss => App::dismiss_updates,
    }
}

/// What the list offers under its lines: for this app's restart, and for the run.
fn offers(app: &App, look: &Look, shown: &Capsule) -> [Vec<El>; 2] {
    let button = |key, words, variant, press: fn(&mut App)| {
        button(look, key, words, variant, press).on_press(goes_back(press))
    };
    let quiet = |key, words, press| button(key, words, Variant::Outline, press);
    let mut offers = Vec::new();
    if app.updater.versions.waits() {
        offers.push(quiet("updates-later", "Later", App::restart_later));
        let press = App::restart_now;
        offers.push(button(
            "updates-restart",
            "Restart now",
            Variant::Default,
            press,
        ));
    }
    if app.everything.waits() {
        let press = App::wait_no_more;
        return [offers, vec![quiet("updates-wait-no-more", "Cancel", press)]];
    }
    let mut run = Vec::new();
    if shown.act == Some(Act::Retry) {
        run.push(quiet("updates-go", "Retry", App::update_everything));
    }
    if matches!(shown.act, Some(Act::Retry | Act::Dismiss)) {
        run.push(quiet("updates-dismiss", "Dismiss", App::dismiss_updates));
    }
    [offers, run]
}

fn list_line(look: &Look, at: usize, line: &Line) -> El {
    let says = if line.restarts {
        let press = App::restart_after_all;
        button(
            look,
            "updates-restart",
            "Restart to update",
            Variant::Outline,
            press,
        )
        .on_press(goes_back(press))
    } else {
        let color = if line.failed { look.failed } else { look.muted };
        // No "status": it is another one each second or minute, and would be read out each time.
        text(line.says.clone())
            .label(line.says.clone())
            .font(TINY)
            .color(color)
    };
    let why = { line.why.as_ref() }.map(|why| {
        text(why.clone())
            .label(why.clone())
            .font(TINY)
            .color(look.muted)
            .wrap_anywhere()
    });
    let who = text(line.who.clone()).font(TINY).color(look.text);
    let first = row()
        .gap(12.0)
        .items_center()
        .justify_between()
        .child(who.truncate().shrink().min_w(0.0))
        .child(says);
    col()
        .key(format!("updates-line:{at}"))
        .gap(2.0)
        .child(first)
        .children(why)
}

/// The list over the capsule: this app and each machine with how it stands.
pub fn list(app: &App, dark: bool) -> Vec<El> {
    let shown = app
        .capsule()
        .filter(|_| app.everything.listed && app.shows_the_foot());
    let Some(shown) = shown else {
        return Vec::new();
    };
    let look = &app.look(dark);
    let scrim = crate::floats::scrim("updates-scrim", SIGN.to_owned(), App::close_updates);
    let lines = app.capsule_lines();
    let lines = lines.iter().enumerate();
    let waits = app.everything.waits();
    // Another machine is behind, and nobody updates it: this app's restart was chosen by itself.
    let alone = app.everything.run().is_none() && !waits;
    let plan = app.everything();
    // Not once this app's restart has begun: it would end them.
    let others = alone && app.updater.versions.waits() && plan.has_others();
    let others = others.then(|| {
        let press = App::choose_updates;
        button(
            look,
            "updates-others",
            "Other updates",
            Variant::Ghost,
            press,
        )
    });
    let [restart, run] = offers(app, look, &shown);
    let restart: Vec<El> = others.into_iter().chain(restart).collect();
    let offers = [("updates-restarts", restart), ("updates-run", run)].into_iter();
    let offers = offers
        .filter(|(_, ones)| !ones.is_empty())
        .map(|(key, ones)| {
            let ones = row().children(ones);
            ones.key(key).pt(4.0).gap(4.0).justify_end()
        });
    let offers: Vec<El> = offers.collect();
    let list = col()
        .key(LIST)
        .focusable(true)
        // Not a `surface`: it has the keyboard itself, and Space would press it and not page.
        .hit()
        .role("dialog")
        .label("Updates")
        .anchored(SIGN.to_owned(), Side::Top, Align::End, 4.0)
        .w(256.0)
        .max_h(420.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(12.0)
        .py(8.0)
        .gap(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .on_escape(|app: &mut App, tx: &mut Tx| {
            app.close_updates();
            tx.focus(SIGN, true);
        })
        .closes_when_left(App::close_updates)
        .children(waits.then(|| line(WAITS, look.muted).key("updates-waits")))
        .children(lines.map(|(at, line)| list_line(look, at, line)))
        .children(offers);
    vec![scrim, list]
}

/// The window. What goes on after it is said by the [`capsule`].
pub fn window(app: &App, dark: bool) -> Option<El> {
    if !app.everything.open || app.everything.run().is_some() {
        return None;
    }
    let look = &app.look(dark);
    let (title, body, buttons) = before(app, look, &app.everything());
    let card = col()
        .key("updates-card")
        .role("alertdialog")
        .label(title.clone())
        .w(WIDTH)
        .max_w_full()
        .max_h(620.0)
        .padding(20.0)
        .gap(10.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal_tx(true, |app: &mut App, _: &mut Tx| app.close_updates())
        .child(text(title).font(TITLE).color(look.text).wrap())
        .child(
            col()
                .key("updates-body")
                .min_h(0.0)
                .shrink()
                .gap(10.0)
                .scroll(ScrollSpec::default())
                .children(body),
        )
        .child(
            row()
                .gap(8.0)
                .pt(6.0)
                .child(el().grow(1.0))
                .children(buttons),
        );
    Some(
        col()
            .key(WINDOW)
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .px(16.0)
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_update_of_talia_is_orange() {
        for look in [Look::new(false), Look::new(true)] {
            assert_ne!(look.muted, look.waiting);
            assert_eq!(ink(Sign::Programs, &look), look.muted);
            for talia in [Sign::Everything, Sign::Available, Sign::Downloaded] {
                assert_eq!(ink(talia, &look), look.waiting, "{talia:?}");
            }
        }
    }
}
