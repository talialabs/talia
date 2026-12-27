//! The dialog after a sign-in to Talia Connect (`ConnectOnboardingDialog.tsx` of the web app), and
//! the page of the first start that asks to sign in (`DesktopSignInStep.tsx`).

use rune::{Align, Color, El, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::access;
use talia_native_client::connect::{Control, SignIn};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::checkbox::Checkbox;

use crate::access_extras_view::{approval_words, command_block};
use crate::app::connect_setup::{Offer, Setup, Step};
use crate::app::{App, Main};
use crate::connect_view::{SIGN_IN, machine_row, not_yet, under};
use crate::environments::{address_of, connection_of};
use crate::environments_page::state_words;
use crate::icons;
use crate::keys::{comes, meant, meant_here};
use crate::logo;
use crate::look::{self, HEADING, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::opened::opened;
use crate::settings_page::{card, setting_noted, switch};

const TITLE: &str = "Set up Talia Connect";
/// Upstream's width (`max-w-xl`).
const WIDTH: f32 = 576.0;
/// What the dialog has above and below the part that scrolls, with the least room around it.
const AROUND: f32 = 250.0;

fn small(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).wrap()
}

/// A press in the dialog. One that was under way when it opened, or when its parts changed, was
/// meant for something else.
fn takes(act: impl Fn(&mut App, &mut Tx) + 'static) -> impl Fn(&mut App, &mut Tx) + 'static {
    meant_here(move |app, tx| {
        if app.takes_setup_press(tx) {
            act(app, tx);
        }
    })
}

fn button(
    look: &Look,
    key: &str,
    words: &str,
    variant: Variant,
    off: bool,
    press: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let button = Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        // Not switched off for the keyboard: that would go to the button beside it.
        .unavailable(off)
        .build(look.paint())
        .on_press(takes(press))
        .key(key.to_owned())
        .press_on_return();
    comes(button, key.to_owned())
}

/// The dialog, where it is open.
pub(crate) fn dialog(app: &App, dark: bool, window: (f32, f32)) -> Option<El> {
    let setup = app.connect_setup.open.as_ref()?;
    let look = &app.look(dark);
    let busy = setup.is_busy();
    let offered = matches!(app.setup_offer(), Offer::Yes);
    let publish = setup.step == Step::Publish;
    let steps = (offered || publish).then(|| {
        let step = |key: &str, words: &str, to: Step| {
            let on = setup.step == to;
            let step = Button::new(words)
                .variant(if on {
                    Variant::Secondary
                } else {
                    Variant::Ghost
                })
                .size(Size::Micro)
                .unavailable(busy)
                .build(look.paint())
                .checked(on)
                .on_press(takes(move |app, tx| {
                    if app
                        .connect_setup
                        .open
                        .as_ref()
                        .is_some_and(|one| one.step != to)
                    {
                        app.setup_goes_to(to, tx.clock());
                    }
                }))
                .key(key.to_owned())
                .press_on_return();
            comes(step, key.to_owned())
        };
        row()
            .key("setup-steps")
            .pt(8.0)
            .gap(6.0)
            .child(step("setup-step-publish", "1. Publish", Step::Publish))
            .child(step(
                "setup-step-devices",
                "2. Connect devices",
                Step::Devices,
            ))
    });
    let page = match app.setup_main().filter(|_| publish) {
        Some(main) => publish_step(look, app, main, setup),
        None => devices_step(look, app),
    };
    let never = Checkbox::new(setup.never_again)
        .label("Don't show this again")
        .wrap()
        .on_toggle_tx(takes(|app, _| {
            // Also while "Continue" is under way, as in the web app: it changes nothing there.
            if let Some(setup) = &mut app.connect_setup.open {
                setup.never_again = !setup.never_again;
            }
        }))
        .build(look.paint())
        .key("setup-never");
    let ends = if publish {
        let words = if busy { "Enabling…" } else { "Continue" };
        let ready = app.setup_main().is_some_and(can_go_on);
        vec![
            button(
                look,
                "setup-later",
                "Not now",
                Variant::Ghost,
                busy,
                |app, tx| app.setup_goes_to(Step::Devices, tx.clock()),
            )
            // It has the keyboard when the dialog opens, so that Return links nothing.
            .autofocus(),
            button(
                look,
                "setup-continue",
                words,
                Variant::Default,
                busy || !ready,
                |app, tx| app.apply_setup(tx.clock()),
            ),
        ]
    } else {
        let done = button(
            look,
            "setup-done",
            "Done",
            Variant::Default,
            busy,
            |app, _| app.leave_setup(),
        );
        vec![opened(done.autofocus(), "setup-done")]
    };
    let about = "Mesh your devices together. Publish this environment and connect the rest, all \
        in one place.";
    let card = col()
        .key("connect-setup-card")
        .role("dialog")
        .label(TITLE)
        .w(WIDTH.min(window.0 - 32.0))
        .padding(20.0)
        .gap(8.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(|app: &mut App, tx: &mut Tx| app.setup_appeared(tx.clock()))
        // A press beside it does nothing: it may have been under way when the dialog came.
        .modal_tx(false, |app: &mut App, tx: &mut Tx| {
            if app.takes_setup_press(tx) {
                app.leave_setup();
            }
        })
        .child(
            text(TITLE)
                .role("heading")
                .font(look::TITLE)
                .color(look.text),
        )
        .child(text(about).font(SMALL).color(look.muted).wrap())
        .children(steps)
        .child(
            col()
                .key("setup-panel")
                .max_h((window.1 - AROUND).max(120.0))
                .pt(6.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(page),
        )
        .child(
            row()
                .key("setup-foot")
                .pt(10.0)
                .gap(8.0)
                .items_center()
                .child(never)
                .child(el().grow(1.0))
                .children(ends),
        );
    Some(
        col()
            .key("connect-setup")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    )
}

/// A change of what is ticked.
type Turn = fn(&mut Setup);

fn turn_publish(setup: &mut Setup) {
    setup.publish = !setup.publish;
}

fn turn_approval(setup: &mut Setup) {
    setup.approval = !setup.approval;
}

/// Whether "Continue" does something: the server can be linked, or is linked and stays so.
fn can_go_on(main: &Main) -> bool {
    let row = main.connect_row();
    let control = row.map(|row| row.control);
    // Nor is it known whether new devices need approval while the server is away.
    !main.tunnel_stale() && matches!(control, Some(Control::Switch { on, ready }) if on || ready)
}

/// "Publish": this computer's server, by its name, and whether new devices need approval.
fn publish_step(look: &Look, app: &App, main: &Main, setup: &Setup) -> El {
    let busy = setup.is_busy();
    let shown = main.connect_row();
    let known = { app.machines.known.iter() }
        .find(|one| Some(&one.environment_id) == setup.server.as_ref());
    let address = known.map(|one| address_of(app, one));
    let which = row()
        .key("setup-server")
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(icon(&icons::SERVER, 16.0).color(look.muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(main.environment.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .child(small(
                    look,
                    match address {
                        Some(address) => format!("This computer · {address}"),
                        None => "This computer".to_owned(),
                    },
                )),
        );
    let toggle = |key: &str, title: &str, words: &str, on: bool, change: Option<Turn>| {
        let control = switch(look, on).key(key.to_owned()).label(title.to_owned());
        let control = match change {
            Some(change) => control
                .on_press(takes(move |app, _| app.change_setup(change)))
                .press_on_return(),
            None => control.disabled(true).opacity(0.5),
        };
        setting_noted(look, title, words, None, None, vec![control]).key(format!("{key}-row"))
    };
    let (words, control) = match &shown {
        Some(row) => (row.words.as_str(), row.control),
        None => ("", Control::Unknown),
    };
    // One that is linked stays so: this dialog ends no link.
    let (on, free) = match control {
        Control::Switch { on: true, .. } => (true, false),
        Control::Switch { ready, .. } => (setup.publish, ready && !busy),
        _ => (setup.publish, false),
    };
    let publish = toggle(
        "setup-publish",
        "Publish this environment",
        words,
        on,
        free.then_some(turn_publish),
    );
    let required = main.approval_required();
    let may = main.may(access::WRITE) == Some(true);
    let approval = required.filter(|_| may).map(|required| {
        let required = required && !main.approval_unsure();
        toggle(
            "setup-approval",
            "Require approval for new devices",
            approval_words(main),
            required || setup.approval,
            (!required && !busy && !main.tunnel_stale()).then_some(turn_approval),
        )
    });
    let problem = setup.problem.clone().map(|why| (why, false));
    // Why the last press failed, or why the server cannot be asked.
    let said = shown.as_ref().filter(|row| row.bad || row.asks);
    let said = said.and_then(|row| {
        let mut why = row.note.clone()?;
        if row.asks {
            why.push_str(" The settings, under Sharing & access, ask whether to go on.");
        }
        Some((why, row.in_account))
    });
    let problem = problem.or(said).map(|(why, in_account)| {
        let there = in_account.then(|| {
            let words = "Talia Connect settings";
            button(
                look,
                "setup-account",
                words,
                Variant::Secondary,
                busy,
                |app, _| app.leave_setup_for_account(),
            )
        });
        col()
            .key("setup-problem")
            .role("alert")
            .gap(6.0)
            .items_start()
            .child(text(why).font(TINY).color(look.failed).wrap_anywhere())
            .children(there)
    });
    let rows = [Some(which), Some(publish), approval];
    col()
        .key("setup-publish-step")
        .gap(12.0)
        .child(card(look, rows.into_iter().flatten().collect()))
        .children(problem)
}

/// "Connect devices": the other machines of the account.
fn devices_step(look: &Look, app: &App) -> El {
    let roster = &app.connect.roster;
    let machines = app.setup_machines();
    let alone = |words: &str| {
        // Not in a row: there the words keep the width of one line, whatever holds them.
        col().px(16.0).py(24.0).child(
            text(words.to_owned())
                .role("status")
                .w_full()
                .font(SMALL)
                .color(look.muted)
                .align(Align::Center)
                .wrap(),
        )
    };
    let problem = roster.problem.as_ref().filter(|_| !roster.asking);
    let unlisted = problem.map(|problem| {
        let words = format!("Could not load Talia Connect environments: {problem}");
        col()
            .key("setup-unlisted")
            .role("alert")
            .px(16.0)
            .py(12.0)
            .gap(6.0)
            .items_start()
            .child(text(words).font(TINY).color(look.failed).wrap())
            .child(button(
                look,
                "setup-again",
                "Try again",
                Variant::Secondary,
                false,
                |app, _| app.refresh_connect(),
            ))
    });
    // Those that were heard of before stay.
    let rows: Vec<El> = if machines.is_empty() && unlisted.is_some() {
        Vec::new()
    } else if machines.is_empty() && roster.sign_in.is_none() {
        vec![alone("Looking for the environments of your account…")]
    } else if machines.is_empty() {
        vec![alone(
            "No other environments are published to your account yet. Publish one from another \
             device and it will show up here.",
        )]
    } else {
        { machines.into_iter() }
            .map(|listed| {
                let id = listed.linked.environment_id.clone();
                let key = format!("setup-machine:{id}");
                let mut known = app.machines.known.iter();
                let is_saved = known.any(|one| one.environment_id == id);
                if is_saved && !app.lacks_way_over_account(&id) {
                    let main = app.main();
                    let connection = main.and_then(|main| connection_of(app, main, &id));
                    let words = state_words(connection, app.ssh.connecting(&id));
                    return machine_row(look, listed.label(), words.to_owned(), None).key(key);
                }
                let (words, add) = not_yet(app, listed);
                let add = add.map(|(add, named)| {
                    let key = format!("setup-add:{id}");
                    button(look, &key, add, Variant::Secondary, false, move |app, _| {
                        app.add_of_account(&id)
                    })
                    .label(named)
                });
                machine_row(look, listed.label(), words, add).key(key)
            })
            .collect()
    };
    let left_out = app.setup_leaves_out().map(|why| {
        col()
            .key("setup-left-out")
            .role("status")
            .gap(3.0)
            .child(
                text("This computer is not published from here")
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .wrap(),
            )
            .child(small(look, why))
            .children(
                app.setup_command()
                    .map(|one| command_block(look, "setup-command", &one)),
            )
    });
    col()
        .key("setup-devices-step")
        .gap(12.0)
        .child(card(look, unlisted.into_iter().chain(rows).collect()).key("setup-machines"))
        .children(left_out)
}

/// The last page of the first start: what an account is for, and that it is not needed. `imports`:
/// the import from T3 Code was chosen before.
pub(crate) fn last_page(look: &Look, app: &App, imports: bool) -> El {
    let sign_in = app.connect_sign_in();
    let under_way = matches!(sign_in, Some(SignIn::Under(_)));
    let signed_in = matches!(sign_in, Some(SignIn::In { .. }));
    let offer = (!under_way && !signed_in).then(|| {
        let offer = Button::new(SIGN_IN)
            .variant(Variant::Default)
            .size(Size::Xs)
            // Until it is known whether somebody is signed in.
            .unavailable(!matches!(sign_in, Some(SignIn::Out { .. })))
            .build(look.paint())
            .on_press(meant_here(|app: &mut App, _: &mut Tx| {
                if matches!(app.connect_sign_in(), Some(SignIn::Out { .. })) {
                    app.sign_in_to_connect(|_, _, _| ());
                }
            }))
            .key("welcome-sign-in")
            .press_on_return();
        comes(offer, "welcome-sign-in".to_owned())
    });
    let skip = Button::new(if signed_in { "Go on" } else { "Skip for now" })
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(meant(|app: &mut App, _: &mut Tx| {
            app.leave_welcome_question();
        }))
        .key("welcome-skip")
        .press_on_return();
    let words = |words: &str| {
        text(words.to_owned())
            .font(SMALL.lh(19.0))
            .color(look.muted)
            .align(Align::Center)
            .wrap()
    };
    col()
        .key("welcome-question")
        .w_full()
        .max_w(420.0)
        .px(24.0)
        .py(64.0)
        .gap(12.0)
        .items_center()
        .child(logo::large(look).mb(12.0))
        .child(
            text("Talia Connect")
                .role("heading")
                .font(HEADING)
                .color(look.text),
        )
        .child(words(if signed_in {
            "You are signed in."
        } else {
            "Use your computers from your phone or another computer."
        }))
        .children(offer)
        .child(
            col()
                .key("welcome-sign-in-more")
                .gap(8.0)
                .items_center()
                .children(under(look, app, "welcome-connect")),
        )
        .child(skip)
        .children(imports.then(|| words("The import from T3 Code starts after this page.")))
}
