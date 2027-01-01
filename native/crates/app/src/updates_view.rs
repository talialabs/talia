//! Updating a server and the agents' programs: what is drawn. The sidebar's card (an old server,
//! programs that are behind, what became of their updates), the card of a provider's page with
//! "Update all", the About page's two versions, and the question before a desktop app restarts.
//! The part that installs a program is in `updates_view/install.rs`.

mod install;

pub(crate) use install::install;

use rune::{Color, El, Tx, col, el, icon, row, text};
use talia_native_client::connection::State as Connection;
use talia_native_client::limits::driver_name;
use talia_native_client::updates::{self as update, Offer, Offered, Tone, Way};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values;

use crate::app::notices::Notice;
use crate::app::settings::Page;
use crate::app::updates::{Apart, Run};
use crate::app::{App, Main};
use crate::environments_page::of_row;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::pane_view::own_machine;
use crate::release_view::version_row;
use crate::settings_page::{card, heading, setting};

type Press = fn(&mut Main);

/// A button whose press knows the time it is made at.
fn button(
    look: &Look,
    key: &str,
    words: &str,
    variant: Variant,
    on: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        .disabled(!on)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.note_time(now);
                press(main);
            }
        })
        .key(key.to_owned())
        .press_on_return()
}

/// The button that updates the server, and under it why it cannot be pressed.
fn update_button(
    look: &Look,
    main: &Main,
    prefix: &str,
    key: &str,
    words: &str,
    variant: Variant,
) -> El {
    let why = main.why_not_update_server();
    let key = format!("{prefix}{key}");
    let on = why.is_none();
    col()
        .gap(4.0)
        .child(row().child(button(look, &key, words, variant, on, Main::update_server)))
        .children(why.map(|why| {
            line(why.clone(), look.muted)
                .key(format!("{prefix}update-why"))
                .label(why)
        }))
}

/// Puts `command` on the clipboard and says so.
fn copy(look: &Look, key: &str, words: &str, command: String, said: (String, String)) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            tx.copy(command.clone());
            if let Some(main) = app.main_mut() {
                main.notify(Notice::success(said.0.clone()).text(said.1.clone()));
            }
        })
        .key(key.to_owned())
        .press_on_return()
}

fn line(words: impl Into<String>, color: Color) -> El {
    text(words.into()).font(TINY).color(color).wrap()
}

/// What an update restarts, and what runs there (`UpdateEverythingDialog`).
pub(crate) fn restarts(running: usize, continues: bool) -> String {
    let after = if continues {
        " and can resume after the restart"
    } else {
        ""
    };
    match running {
        0 => "The server restarts. No threads are running there.".to_owned(),
        1 => format!("The server restarts. 1 running thread will be interrupted{after}."),
        count => {
            format!("The server restarts. {count} running threads will be interrupted{after}.")
        }
    }
}

/// The button, the command or the reason, for a server that is behind.
fn action(look: &Look, main: &Main, offer: &Offer, prefix: &str, words: &str) -> El {
    if let Some(denial) = &offer.denial {
        return line(denial.clone(), look.muted);
    }
    match &offer.way {
        Way::Note(note) => line(note.clone(), look.muted),
        Way::Run { .. } => {
            update_button(look, main, prefix, "update-server", words, Variant::Default)
        }
        Way::Copy { command, install } => {
            let label = main.server_label();
            let (words, title, said) = if *install {
                (
                    COPY_UPDATE,
                    "Update command copied",
                    format!("Run `{command}` on {label}, then restart t3 with your usual options."),
                )
            } else {
                (
                    "Copy relaunch command",
                    "Relaunch command copied",
                    format!(
                        "Stop t3 on {label}, then relaunch with `{command}` using the same \
                         subcommand and options. This does not update an installed t3 command."
                    ),
                )
            };
            let key = format!("{prefix}copy-update");
            copy(look, &key, words, command.clone(), (title.to_owned(), said))
        }
    }
}

/// A small framed block of the sidebar.
fn frame(look: &Look, key: &str) -> El {
    col()
        .key(key.to_owned())
        .mx(8.0)
        .mb(4.0)
        .px(10.0)
        .py(8.0)
        .gap(6.0)
        .radius(values::ROW_CARD)
        .border(1.0, look.line)
        .fill(look.raised)
}

fn close(look: &Look, key: &str, label: &str, press: Press) -> El {
    IconButton::new(&icons::CLOSE, label)
        .size(Square::Micro)
        .icon_size(12.0)
        .help(label)
        .build(look.paint())
        .key(key.to_owned())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

/// An update under way or failed.
fn run_block(look: &Look, main: &Main, run: &Run, prefix: &str) -> El {
    let block = col().gap(6.0);
    match &run.failed {
        Some(why) => {
            let offered = main.server_offer();
            let again = offered.as_ref().is_some_and(|offer| {
                offer.denial.is_none() && matches!(offer.way, Way::Run { .. })
            });
            block
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(
                            text(format!("{} update failed", run.label))
                                .font(SMALL_MEDIUM)
                                .color(look.failed)
                                .wrap()
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .child(close(
                            look,
                            &format!("{prefix}dismiss-update"),
                            "Dismiss update notice",
                            Main::forget_update,
                        )),
                )
                .child(
                    line(why.clone(), look.muted)
                        .role("alert")
                        .label(why.clone()),
                )
                .children(again.then(|| {
                    update_button(
                        look,
                        main,
                        prefix,
                        "retry-update",
                        "Retry",
                        Variant::Secondary,
                    )
                }))
        }
        None => block
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(look.spinner(12.0, look.muted))
                    .child(text("Updating").font(SMALL_MEDIUM).color(look.text)),
            )
            .child(
                line(run.says(), look.muted)
                    .key(format!("{prefix}update-stage"))
                    .role("status")
                    .label(run.says().to_owned()),
            )
            .child(line(format!("{} to {}", run.label, run.to), look.muted)),
    }
}

/// What a machine's row in the settings has of an update of its server.
#[derive(Default)]
pub(crate) struct InRow {
    /// "Update", for the end of the row.
    pub press: Option<El>,
    /// How the update goes, or what stands in its way.
    pub below: Option<El>,
}

const COPY_UPDATE: &str = "Copy update command";

/// Says that the command for the machine `name` was copied, and what to do then.
fn note_command(app: &mut App, command: &str, name: &str, then: &str) {
    if let Some(main) = app.main_mut() {
        let words = format!("Run `{command}` on {name}. {then}");
        main.notify(Notice::success("Update command copied").text(words));
    }
}

type HelpPress = Box<dyn Fn(&mut App, &mut Tx)>;

/// What helps where a machine and this app speak different versions: the words of the button, what
/// it is called, and the press.
pub(crate) struct Help {
    pub words: &'static str,
    pub named: String,
    pub press: HelpPress,
}

/// This app is the older one: its own update is on the About page.
pub(crate) fn update_this_app(name: &str) -> Help {
    Help {
        words: "Update this app",
        named: format!("Update this app to connect to {name}"),
        press: Box::new(|app, _| {
            if let Some(main) = app.main_mut() {
                main.open_settings(Page::About);
            }
        }),
    }
}

/// The machine is, and has to be told by a person. `then`: what to do after that.
pub(crate) fn copy_for(name: &str, command: String, then: &'static str) -> Help {
    let machine = name.to_owned();
    Help {
        words: COPY_UPDATE,
        named: format!("{COPY_UPDATE} for {name}"),
        press: Box::new(move |app, tx| {
            tx.copy(command.clone());
            note_command(app, &command, &machine, then);
        }),
    }
}

/// The row of a machine that this app cannot talk to, for its version or the app's
/// (`OutdatedServerUpdateAction`). `again`: the last update failed.
fn apart_row(look: &Look, id: &str, main: &Main, apart: &Apart, again: bool) -> InRow {
    let name = main.environment.as_str();
    let key = format!("machine-update:{id}");
    let help = match apart {
        Apart::App => update_this_app(name),
        Apart::Server(Way::Copy { command, .. }) => {
            copy_for(name, command.clone(), "Then press Reconnect.")
        }
        Apart::Server(Way::Run { .. }) => {
            let words = if again { "Retry update" } else { "Update" };
            let press = of_row(look, key, words, format!("{words}: {name}"));
            let press = press
                .help("Its machine updates it over SSH. The server restarts.")
                .on_press(|app: &mut App| {
                    let now = app.time();
                    if let Some(main) = app.main_mut() {
                        main.note_time(now);
                        main.update_unasked();
                    }
                });
            return InRow {
                press: Some(own_machine(id, press)),
                below: None,
            };
        }
        Apart::Server(Way::Note(note)) => {
            let says = line(note.clone(), look.muted).key(format!("machine-update-says:{id}"));
            return InRow {
                press: None,
                below: Some(says),
            };
        }
    };
    let Help {
        words,
        named,
        press,
    } = help;
    let button = of_row(look, key, words, named);
    InRow {
        press: Some(button.on_press(move |app: &mut App, tx: &mut Tx| press(app, tx))),
        below: None,
    }
}

/// The update of the server of machine `id`, whose screen is `main` and need not be the shown one.
pub(crate) fn in_row(
    look: &Look,
    id: &str,
    main: &Main,
    (offer, apart): (Option<&Offer>, Option<&Apart>),
) -> InRow {
    let prefix = format!("machine-{id}-");
    let block = || col().key(format!("machine-update-says:{id}")).gap(4.0);
    if let Some(run) = main.updates.run() {
        let below = block()
            .max_w(448.0)
            .child(run_block(look, main, run, &prefix));
        let again = apart.filter(|_| run.failed.is_some());
        return InRow {
            press: again.and_then(|apart| apart_row(look, id, main, apart, true).press),
            below: Some(own_machine(id, below)),
        };
    }
    if let Some(apart) = apart {
        return apart_row(look, id, main, apart, false);
    }
    let connected = matches!(main.view.connection, Connection::Connected { .. });
    let Some(offer) = offer.filter(|_| connected) else {
        return InRow::default();
    };
    if offer.denial.is_some() || !matches!(offer.way, Way::Run { .. }) {
        let says = action(look, main, offer, &prefix, "Update");
        let below = block().items_start().child(says);
        return InRow {
            press: None,
            below: Some(own_machine(id, below)),
        };
    }
    let why = main.why_not_update_server();
    let named = format!("Update {} to {}", main.environment, offer.to);
    let press = of_row(look, format!("machine-update:{id}"), "Update", named);
    let press = match &why {
        Some(why) => press.aria_disabled(true).opacity(0.5).help(why.clone()),
        None => press
            .help(restarts(main.running_threads(), offer.continues))
            .on_press(|app: &mut App| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.note_time(now);
                    main.update_server();
                }
            }),
    };
    InRow {
        press: Some(own_machine(id, press)),
        below: why.map(|why| block().child(line(why.clone(), look.muted).label(why))),
    }
}

/// The server's part of the sidebar: an update of it that was begun on its page, or failed.
fn server(look: &Look, main: &Main) -> Option<El> {
    let run = main.updates.run()?;
    Some(frame(look, "server-update").child(run_block(look, main, run, "")))
}

/// What became of the updates of the programs.
fn programs(look: &Look, main: &Main) -> Option<El> {
    if let Some(pill) = main.update_pill() {
        let (mark, color) = match pill.tone {
            Tone::Loading => (look.spinner(12.0, look.muted), look.text),
            Tone::Warning => (icon(&icons::WARNING, 14.0).color(look.waiting), look.text),
            Tone::Error => (icon(&icons::WARNING, 14.0).color(look.failed), look.failed),
            Tone::Success => (icon(&icons::CIRCLE_CHECK, 14.0).color(look.done), look.text),
        };
        let open = row()
            .key("update-pill")
            .role("button")
            .focusable(true)
            .label(format!("{}. {}", pill.title, pill.description))
            .help(pill.description.clone())
            .grow(1.0)
            .min_w(0.0)
            .gap(8.0)
            .items_center()
            .child(mark)
            .child(
                text(pill.title.clone())
                    .font(TINY)
                    .color(color)
                    .wrap()
                    .min_w(0.0),
            )
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_settings(crate::app::settings::Page::Providers);
                }
            });
        let dismiss = matches!(pill.tone, Tone::Error | Tone::Warning).then(|| {
            close(
                look,
                "dismiss-update-pill",
                "Dismiss",
                Main::dismiss_update_pill,
            )
        });
        return Some(
            frame(look, "provider-updates")
                .child(row().gap(6.0).items_center().child(open).children(dismiss)),
        );
    }
    None
}

/// What the sidebar says about updates, if anything.
pub(crate) fn sidebar(look: &Look, main: &Main) -> Option<El> {
    // The web app has no card for a server at all: the capsule at the foot says it.
    let server = { (!main.updates_in_a_run()).then(|| server(look, main)) }.flatten();
    let programs = programs(look, main);
    (server.is_some() || programs.is_some())
        .then(|| col().key("updates").children(server).children(programs))
}

/// "Update all" beside the providers' heading.
pub(crate) fn update_all(look: &Look, main: &Main) -> Option<El> {
    let running = main.updates.updating_all();
    let those = main.updatable_at_once();
    if !main.updates.may_manage() || (those.is_empty() && !running) {
        return None;
    }
    let words = if running { "Updating…" } else { "Update all" };
    let names: Vec<String> = { those.iter() }
        .map(|one| driver_name(one["driver"].as_str().unwrap_or_default()).to_owned())
        .collect();
    let help = format!("{}: {}", main.environment, names.join(", "));
    Some(
        button(
            look,
            "update-all",
            words,
            Variant::GhostMuted,
            !running,
            Main::update_all_providers,
        )
        .help(help),
    )
}

/// What a provider's page says about its program: its installation and its version.
pub(crate) fn provider(look: &Look, main: &Main, instance: &str) -> Option<El> {
    let (install, version) = (install(look, main, instance), version(look, main, instance));
    (install.is_some() || version.is_some()).then(|| {
        col()
            .key("provider-installed")
            .gap(12.0)
            .children(install)
            .children(version)
    })
}

fn version(look: &Look, main: &Main, instance: &str) -> Option<El> {
    let said = { main.providers_said().as_array()? }
        .iter()
        .find(|one| one["instanceId"] == instance)?;
    let shown = update::advisory(said);
    let (problem, restart) = (update::problem(said), update::restart_notice(said));
    if shown.is_none() && problem.is_none() && restart.is_none() {
        return None;
    }
    let driver = said["driver"].as_str().unwrap_or_default();
    let name = driver_name(driver).to_owned();
    let mut rows: Vec<El> = Vec::new();
    let mut block = col().px(16.0).py(14.0).gap(8.0);
    if let Some(shown) = &shown {
        block = block
            .child(
                text(shown.title.clone())
                    .font(TITLE)
                    .color(look.text)
                    .key("provider-update-title"),
            )
            .child(
                line(
                    shown.detail.clone(),
                    if shown.strong {
                        look.waiting
                    } else {
                        look.muted
                    },
                )
                .key("provider-update-detail"),
            );
    }
    let updating = main.updates.asked(instance) || update::active(said);
    let offered = update::offered(said).filter(|_| main.updates.may_manage());
    if let Some(offered) = offered {
        let words = if updating {
            "Updating".to_owned()
        } else {
            match offered {
                Offered::Install(version) => {
                    format!("Install {}", update::version_label(&version))
                }
                Offered::Update { reinstall: true } => "Reinstall".to_owned(),
                Offered::Update { reinstall: false } => "Update now".to_owned(),
            }
        };
        let running = main.running_on(instance);
        let there = match running {
            0 => "No threads are running on it.".to_owned(),
            1 => "1 thread is running on it.".to_owned(),
            count => format!("{count} threads are running on it."),
        };
        block = block.child(
            line(
                format!("Installs the {name} program; new sessions use it. {there}"),
                look.muted,
            )
            .key("provider-update-there"),
        );
        let of = instance.to_owned();
        block = block.child(
            row().key("provider-update-buttons").child(
                Button::new(words.as_str())
                    .variant(Variant::Secondary)
                    .size(Size::Xs)
                    .disabled(
                        updating || main.server_updating() || main.updates.installs.busy(instance),
                    )
                    .build(look.paint())
                    .on_press(move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.update_provider(&of);
                        }
                    })
                    .key("provider-update-run")
                    .press_on_return(),
            ),
        );
    }
    if updating {
        let words = update::progress(said).unwrap_or_else(|| "Starting update".to_owned());
        block = block.child(
            line(words.clone(), look.muted)
                .key("provider-update-progress")
                .role("status")
                .label(words),
        );
    } else if let Some(problem) = &problem {
        block = block.child(
            line(problem.clone(), look.waiting)
                .key("provider-update-problem")
                .role("alert")
                .label(problem.clone()),
        );
        if let Some(output) = update::output(said) {
            block = block.child(
                col()
                    .key("provider-update-output")
                    .role("log")
                    .label(output.clone())
                    .padding(8.0)
                    .radius(values::CONTROL)
                    .fill(look.code)
                    .child(text(output).font(TINY.mono()).color(look.muted).wrap()),
            );
        }
    }
    if let Some(command) = shown.as_ref().and_then(|shown| shown.command.clone()) {
        let title = format!("{name} update command copied");
        let after = "Run it in a terminal when you are ready to update.".to_owned();
        block = block
            .child(line("or, update manually using", look.faint).key("provider-update-or"))
            .child(
                row()
                    .key("provider-update-command")
                    .gap(8.0)
                    .items_center()
                    .child(
                        text(command.clone())
                            .font(TINY.mono())
                            .color(look.text)
                            .wrap()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(copy(
                        look,
                        "copy-provider-command",
                        "Copy",
                        command,
                        (title, after),
                    )),
            );
    }
    if let Some(restart) = restart.filter(|_| !updating) {
        block = block.child(line(restart, look.waiting).key("provider-update-restart"));
    }
    rows.push(block);
    Some(card(look, rows).key("provider-program"))
}

/// The server's version as a row of a page, with what updates it.
pub(crate) fn server_version(look: &Look, main: &Main, title: &str, prefix: &str) -> El {
    let version = update::said(&main.server_config().value()["environment"]);
    let version = version.unwrap_or_else(|| "Loading…".to_owned());
    let mut control = Vec::new();
    let mut about = version.clone();
    let run = main.updates.run();
    if run.is_none()
        && let Some(offer) = main.server_offer()
    {
        if matches!(offer.way, Way::Run { .. }) && offer.denial.is_none() {
            about = format!(
                "{version}. {}",
                restarts(main.running_threads(), offer.continues)
            );
        }
        let words = format!("Update to {}", offer.to);
        control.push(action(look, main, &offer, prefix, &words));
    }
    col()
        .child(setting(look, title, &about, None, control))
        .children(run.map(|run| {
            col()
                .px(16.0)
                .pb(14.0)
                .child(run_block(look, main, run, prefix))
        }))
}

/// The About page: this app's version and the server's.
pub(crate) fn page(look: &Look, app: &App, main: &Main) -> El {
    if app.about.licenses {
        return crate::about_view::licenses_page(look, app, main);
    }
    // A build with a release version says that one and looks for newer ones.
    let own = version_row(look, app).unwrap_or_else(|| {
        setting(
            look,
            "Version",
            "Current version of the application.",
            None,
            vec![text(update::APP_VERSION).font(SMALL).color(look.muted)],
        )
    });
    let own = own.key("about-version");
    let server = server_version(look, main, "Server version", "about-").key("about-server");
    col()
        .key("about-page")
        .gap(10.0)
        .child(crate::logo::whole(look).mb(14.0))
        .child(heading(look, "App"))
        .child(
            card(
                look,
                [
                    Some(own),
                    crate::about_view::command_row(look, main, app),
                    Some(server),
                    Some(crate::about_view::welcome_row(look, main)),
                ]
                .into_iter()
                .flatten()
                .collect(),
            )
            .key("about-card"),
        )
        .child(crate::preferences_view::around(
            look,
            main,
            "open-source-licenses",
            crate::about_view::legal(look),
        ))
}

/// The question before the desktop app of a server is updated.
pub fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    removal(app.look(dark), main, layer);
    // Another machine can be asked about too, from its row in the settings.
    let asks = |main: &Main| main.updates.confirming();
    let (machine, main) = if asks(main) {
        (None, main)
    } else if let Some((id, main)) = app.all_screens().find(|(_, main)| asks(main)) {
        (Some(id), main)
    } else {
        return;
    };
    let look = &app.look(dark);
    let said = format!(
        "Update the desktop app that runs the {}? It will close and relaunch on that \
         machine.",
        main.server_label()
    );
    let running = main.running_threads();
    let continues = main.server_offer().is_some_and(|offer| offer.continues);
    let why = main.why_not_update_server();
    let answer = |key: &str, words: &str, variant, yes: bool| {
        Button::new(words)
            .variant(variant)
            .size(Size::Xs)
            .disabled(yes && why.is_some())
            .build(look.paint())
            .on_press(move |app: &mut App| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.note_time(now);
                    main.answer_update_question(yes);
                }
            })
            .key(key.to_owned())
            .press_on_return()
    };
    let body = col()
        .gap(6.0)
        .child(text("Update the desktop app?").font(TITLE).color(look.text))
        .child(text(said).font(SMALL.lh(18.0)).color(look.muted).wrap())
        .child(line(restarts(running, continues), look.muted))
        .children(why.clone().map(|why| line(why, look.waiting)))
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(answer(
                    "update-question-cancel",
                    "Cancel",
                    Variant::Secondary,
                    false,
                ))
                .child(
                    answer("update-question-confirm", "Update", Variant::Default, true).autofocus(),
                ),
        );
    let question = question(
        look,
        "update-question",
        "Update the desktop app?",
        |main| main.answer_update_question(false),
        body,
    );
    layer.push(match machine {
        Some(id) => own_machine(id, question),
        None => question,
    });
}

/// A question in the middle of the window, over a shade.
fn question(look: &Look, key: &str, label: &str, away: Press, body: El) -> El {
    let dialog = col()
        .key(key.to_owned())
        .role("alertdialog")
        .label(label)
        .w(420.0)
        .max_w_full()
        .padding(20.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(false, move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                away(main);
            }
        })
        .child(body);
    col()
        .key(format!("{key}-veil"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .px(16.0)
        .items_center()
        .justify_center()
        .fill(Color::BLACK.alpha(0.35))
        .hit()
        .child(dialog)
}

/// The question before a downloaded program is removed.
fn removal(look: &Look, main: &Main, layer: &mut Vec<El>) {
    let Some(subject) =
        { main.updates.installs.removing() }.and_then(|instance| main.install_subject(instance))
    else {
        return;
    };
    let users = main.runtime_users(&subject.driver);
    let said = talia_native_client::updates::install::remove_question(
        &subject,
        main.machine_name(),
        &users,
    );
    let answer = |key: &str, words: &str, variant, yes: bool| {
        button(look, key, words, variant, true, move |main: &mut Main| {
            main.answer_remove_install(yes);
        })
    };
    let body = col()
        .gap(6.0)
        .child(
            text("Remove downloaded runtime?")
                .font(TITLE)
                .color(look.text),
        )
        .child(
            text(said.clone())
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap()
                .label(said),
        )
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(
                    answer(
                        "remove-question-cancel",
                        "Cancel",
                        Variant::Secondary,
                        false,
                    )
                    .autofocus(),
                )
                .child(answer(
                    "remove-question-confirm",
                    "Remove",
                    Variant::Default,
                    true,
                )),
        );
    layer.push(question(
        look,
        "remove-question",
        "Remove downloaded runtime?",
        |main| main.answer_remove_install(false),
        body,
    ));
}
