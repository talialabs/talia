//! The arrow at the foot of the sidebar and the window it opens, which updates this app, the
//! servers and the agents' programs of all machines at once (`SidebarUpdatePill.tsx`,
//! `DesktopUpdateStatusIcon.tsx`, `UpdateEverythingDialog.tsx` and `SidebarUpdateCapsule.tsx`).

use rune::{Color, El, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::updater::states::Update;
use talia_native_client::updates::Stage;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::App;
use crate::app::everything::{Own, OwnStep, Part, Plan, Row, Run, Sign, Step};
use crate::app::updater::versions::Stands;
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::release_view::{SIGN, foot_button, notes};

pub(crate) const WINDOW: &str = "updates-window";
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
    let done = |percent: f64| {
        #[expect(clippy::cast_possible_truncation, reason = "points on the screen")]
        let wide = (percent.clamp(0.0, 100.0) / 100.0 * 20.0) as f32;
        el().absolute(6.0, 27.0)
            .size(20.0, 2.0)
            .radius(1.0)
            .fill(look.line)
            .child(el().size(wide, 2.0).radius(1.0).fill(look.muted))
    };
    let bar = match sign {
        Sign::Downloading(percent) => percent.map(done),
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

/// What this app is at in a run.
fn own(app: &App, look: &Look, one: &OwnStep) -> El {
    let spins = || look.spinner(12.0, look.muted);
    let update = app.updater.update();
    let (mark, words, color) = match &one.stands {
        Own::Failed(why) => {
            let mark = icon(&icons::WARNING, 14.0).color(look.failed);
            (mark, why.clone(), look.failed)
        }
        Own::Done => {
            let mark = icon(&icons::CIRCLE_CHECK, 14.0).color(look.done);
            (mark, "Updated".to_owned(), look.muted)
        }
        Own::Waits | Own::Asks if app.updater.is_downloading() => {
            let words = update.map(Update::words);
            (spins(), words.unwrap_or_default(), look.muted)
        }
        Own::Asks => {
            let mark = icon(&icons::UPDATE, 14.0).color(look.waiting);
            let words = format!("talia {} is ready. Restart to update.", one.to);
            (mark, words, look.text)
        }
        Own::Restarts => {
            let stands = app.updater.versions.stands();
            let when = stands.map_or_else(|| "Restarting…".to_owned(), Stands::words);
            let words = format!("talia {} is ready. {when}", one.to);
            (spins(), words, look.muted)
        }
        Own::Waits => {
            let words = format!("talia {} is ready. Restarts after the others…", one.to);
            (spins(), words, look.muted)
        }
    };
    done(look, "updates-this-app", "This app", mark, words, color)
}

/// A line of a run.
fn done(look: &Look, key: &str, who: &str, mark: El, words: String, color: Color) -> El {
    row()
        .key(key.to_owned())
        .role("row")
        .py(7.0)
        .gap(12.0)
        .child(cell(Some(MACHINE)).child(line(who, look.text)))
        .child(
            row()
                .grow(1.0)
                .flex_basis(0.0)
                .min_w(0.0)
                .gap(8.0)
                .child(el().h(18.0).center().child(mark))
                .child(
                    line(words, color)
                        .role("status")
                        .grow(1.0)
                        .flex_basis(0.0)
                        .min_w(0.0),
                ),
        )
}

/// What a machine of a run is at.
fn step(look: &Look, at: usize, one: &Step) -> El {
    let spins = || look.spinner(12.0, look.muted);
    let (mark, words, color) = if let Some(why) = one.failure() {
        let mark = icon(&icons::WARNING, 14.0).color(look.failed);
        (mark, why.to_owned(), look.failed)
    } else if one.programs == Part::Runs {
        (spins(), "Updating its agents…".to_owned(), look.muted)
    } else if one.itself.eq(&Part::Runs) {
        let words = match (&one.note, one.stage) {
            (Some(note), _) => note.as_str(),
            (None, Some(Stage::Resuming)) => "Its server restarts…",
            (None, Some(Stage::Installing)) => "Installing its server…",
            (None, Some(Stage::Downloading) | None) => "Downloading its server…",
        };
        (spins(), words.to_owned(), look.muted)
    } else if one.is_open() {
        let words = { one.after.as_ref() }.map(|what| format!("Waits for {what}…"));
        let words = words.unwrap_or_else(|| "Waiting…".to_owned());
        (spins(), words, look.muted)
    } else {
        let mark = icon(&icons::CIRCLE_CHECK, 14.0).color(look.done);
        (mark, "Updated".to_owned(), look.muted)
    };
    let key = format!("updates-row:{at}");
    done(look, &key, &one.label, mark, words, color)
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
        .size(Size::Compact)
        .build(look.paint())
        .on_press(press)
        .key(key)
        .press_on_return()
}

/// What the window says and offers before a run.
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

    let mut buttons = Vec::new();
    if state.waits() {
        body.push(line("It starts when no agent is working.", look.muted));
        buttons.push(button(
            look,
            "updates-wait-no-more",
            "Do not wait",
            Variant::Secondary,
            App::wait_no_more,
        ));
    } else {
        let words = if count > 0 { "Cancel" } else { "Close" };
        let cancel = button(
            look,
            "updates-close",
            words,
            Variant::Secondary,
            App::close_updates,
        );
        buttons.push(cancel);
        if has_threads {
            buttons.push(button(
                look,
                "updates-when-done",
                "When they are done",
                Variant::Secondary,
                App::update_everything_when_done,
            ));
        }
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

/// What it says while a run goes on, and when some of it failed.
fn during(app: &App, look: &Look, run: &Run) -> (String, Vec<El>, Vec<El>) {
    let asks = run.own() == Some(&Own::Asks);
    let failed = !run.is_open() && run.has_failed();
    let title = if failed {
        "Not everything was updated"
    } else if run.is_open() {
        "Updating…"
    } else {
        app.updated()
    };
    let title = title.to_owned();
    let steps = run.steps.iter().enumerate();
    let mut body = vec![
        line(run.words(), look.muted),
        col()
            .role("table")
            .children(steps.map(|(at, one)| step(look, at, one)))
            .children(run.app.as_ref().map(|one| own(app, look, one))),
    ];
    if !run.is_open() {
        // What is not updated is not hidden behind what is.
        body.extend(skipped(app, look, &app.everything()));
    }
    let quiet = |key, words, press| button(look, key, words, Variant::Secondary, press);
    let strong = |key, words, press| button(look, key, words, Variant::Default, press);
    let mut buttons: Vec<El> = Vec::new();
    if failed || asks {
        // What still goes on is not put away with this app's restart.
        buttons.push(if run.is_open() {
            quiet("updates-later", "Later", App::restart_later)
        } else {
            let words = if asks { "Later" } else { "Dismiss" };
            quiet("updates-dismiss", words, App::dismiss_updates)
        });
        if failed && asks {
            buttons.push(quiet("updates-go", "Retry", App::update_everything));
        } else if failed {
            buttons.push(strong("updates-go", "Retry", App::update_everything).autofocus());
        }
        if asks {
            let words = "Restart to update";
            let restart = strong("updates-restart", words, App::restart_after_all);
            buttons.push(restart.autofocus());
        }
    } else {
        let stands = app.updater.versions.stands();
        let restarts = run.own() == Some(&Own::Restarts);
        let stands = stands.filter(|_| restarts);
        if !stands.is_some_and(Stands::counts) {
            let close = quiet("updates-close", "Close", App::close_updates);
            buttons.push(if stands.is_some() {
                close
            } else {
                close.autofocus()
            });
        }
        if restarts {
            buttons.push(quiet("updates-later", "Later", App::restart_later));
        }
        if stands.is_some() {
            let now = strong("updates-restart", "Restart now", App::restart_now);
            buttons.push(now.autofocus());
        }
    }
    (title, body, buttons)
}

/// The window. Closing it stops nothing.
pub fn window(app: &App, dark: bool) -> Option<El> {
    if !app.everything.open {
        return None;
    }
    let look = &app.look(dark);
    let (title, body, buttons) = if let Some(run) = app.everything.run() {
        during(app, look, run)
    } else {
        let plan = app.everything();
        match app.restarts_alone(&plan) {
            Some(run) => during(app, look, &run),
            None => before(app, look, &plan),
        }
    };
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
