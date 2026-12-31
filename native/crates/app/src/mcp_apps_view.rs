//! "Use in another app (MCP)": what is drawn. The web app's `mcp/UseInAnotherAppDialog.tsx`.
//!
//! The web app opens the dialog only for a machine whose tunnel is open. Here the apps that run
//! beside the machine are offered without one too, and below them stands what the others need, with
//! the switch "Talia Connect".
//!
//! The approval code is drawn as a secure text shown, so that it is in no element's name and no
//! dump.

use rune::{El, Tx, col, el, row, text};
use rune_kit::ButtonVariant;
use talia_native_client::access::Secret;
use talia_native_client::mcp_apps::{self, APPS, AgentApp, Handover, OTHER_STEPS};
use talia_native_client::network;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::access_extras_view::connect_row;
use crate::access_view::copy;
use crate::app::access::{Choice, Gate, Step, Wizard};
use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::pane_view::Asked;
use crate::sign_in_view::{alert, button, over_window, strong, words};

/// How many apps stand beside each other.
const COLUMNS: usize = 3;

pub(crate) fn dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let wizard = main.mcp_wizard()?;
    let gate = main.mcp_gate();
    let title = format!("Use talia in another app (MCP) ({})", main.environment);
    let mut head = col().gap(4.0).child(strong(look, title));
    let open = matches!(gate, Gate::Open { .. });
    if open {
        head = head.child(steps(look, wizard.step).key("steps"));
    }
    let body = match &gate {
        Gate::Update => col().child(words(
            look,
            format!(
                "Update talia on {} to use it in another app.",
                main.environment
            ),
        )),
        Gate::NoUrl if main.connect_row().is_none() => col().child(words(
            look,
            format!(
                "Agents sign in over HTTPS, or on the machine itself. Reach {} that way to use it \
                 in another app.",
                main.environment
            ),
        )),
        // It is on: turning it on is not the way out.
        Gate::NoUrl if main.withholds_connect_address() => col().child(words(
            look,
            format!(
                "The URL is not known here. {}",
                network::TUNNEL_WITHHELD_SAID
            ),
        )),
        // In a holder as in the first step, so that the switch is the same one in all of them.
        Gate::NoUrl => col().child(cloud_way(look, main)),
        // The tunnel closed since the app was chosen.
        Gate::Open { .. } if wizard.step != Step::App && main.mcp_out_of_reach() => {
            col().child(cloud_way(look, main))
        }
        Gate::Open { url, public } => match wizard.step {
            Step::App => app_step(look, main, wizard, *public),
            Step::Access => access_step(look, main, wizard),
            Step::Connect => connect_step(look, main, wizard, url),
        },
    };
    let body = col()
        .key("mcp-body")
        .max_h((window.1 - 220.0).max(160.0))
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .child(body);
    let content = col()
        .gap(14.0)
        .child(head)
        .child(body)
        .child(footer(look, main, wizard, open).key("mcp-actions"));
    Some(over_window(
        look,
        "use-in-another-app",
        480.0_f32.min(window.0 - 32.0),
        Main::close_mcp_wizard,
        content,
    ))
}

/// "App · Access · Connect", the present one marked.
fn steps(look: &Look, step: Step) -> El {
    let all = [
        (Step::App, "App"),
        (Step::Access, "Access"),
        (Step::Connect, "Connect"),
    ];
    row().gap(10.0).children(all.into_iter().map(|(one, said)| {
        let on = one == step;
        text(if on {
            format!("\u{25cf} {said}")
        } else {
            said.to_owned()
        })
        .font(TINY)
        .color(if on { look.text } else { look.faint })
    }))
}

fn footer(look: &Look, main: &Main, wizard: &Wizard, open: bool) -> El {
    let mut actions = row().gap(8.0).justify_end();
    if !open {
        return actions.child(button(
            look,
            "mcp-done",
            "Done",
            ButtonVariant::Neutral,
            false,
            Main::close_mcp_wizard,
        ));
    }
    if wizard.step != Step::Connect {
        // The last step ends with "Done".
        actions = actions.child(button(
            look,
            "mcp-close",
            "Cancel",
            ButtonVariant::Ghost,
            false,
            Main::close_mcp_wizard,
        ));
    }
    if wizard.step != Step::App {
        actions = actions.child(button(
            look,
            "mcp-back",
            "Back",
            ButtonVariant::Neutral,
            false,
            Main::mcp_back,
        ));
    }
    actions.child(match wizard.step {
        Step::Connect => button(
            look,
            "mcp-done",
            "Done",
            ButtonVariant::Contrast,
            false,
            Main::close_mcp_wizard,
        ),
        step => {
            let chosen = if step == Step::App {
                wizard.choice.is_some()
            } else {
                main.mcp_level().is_some()
            };
            let ready = chosen && !main.mcp_out_of_reach();
            button(
                look,
                "mcp-next",
                "Next",
                ButtonVariant::Contrast,
                !ready,
                Main::mcp_next,
            )
        }
    })
}

/// One choice of a list: a box that says whether it is the chosen one.
fn choice_box(look: &Look, key: &str, label: &str, on: bool, off: bool) -> El {
    let entry = row()
        .key(key.to_owned())
        .role("radio")
        .checked(on)
        .disabled(off)
        .focusable(!off)
        .label(label.to_owned())
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .radius(values::ROW_CARD)
        .border(1.0, if on { look.link } else { look.line });
    if on || off {
        entry
    } else {
        entry.hover_fill(look.hover)
    }
}

fn app_step(look: &Look, main: &Main, wizard: &Wizard, public: bool) -> El {
    let entry = |choice: Choice, key: String, name: &str| {
        let on = wizard.choice == Some(choice);
        choice_box(look, &key, name, on, false)
            .justify_center()
            .child(text(name.to_owned()).font(SMALL).color(look.text))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.choose_agent(choice);
                }
            })
    };
    // An app in a cloud cannot reach an address of a private network.
    let offered: Vec<(usize, &AgentApp)> = APPS
        .iter()
        .enumerate()
        .filter(|(_, app)| public || app.runs_commands())
        .collect();
    let rows = offered.chunks(COLUMNS).enumerate().map(|(number, chunk)| {
        let cells = chunk.iter().map(|(index, app)| {
            entry(Choice::App(*index), format!("app-{}", app.id), app.name)
                .grow(1.0)
                .flex_basis(0.0)
        });
        // Empty places keep the last row's boxes as wide as the others.
        let empty = (chunk.len()..COLUMNS).map(|_| el().grow(1.0).flex_basis(0.0));
        row()
            .key(format!("apps-{number}"))
            .gap(8.0)
            .children(cells.collect::<Vec<_>>())
            .children(empty.collect::<Vec<_>>())
    });
    let other = entry(Choice::Other, "app-other".into(), "Something else\u{2026}");
    col()
        .gap(8.0)
        .child(text("Which app?").font(TITLE).color(look.text))
        .child(
            col()
                .key("apps")
                .role("radiogroup")
                .label("Which app?")
                .gap(8.0)
                .children(rows.collect::<Vec<_>>())
                .child(other),
        )
        .children((!public).then(|| cloud_way(look, main)))
}

/// What an app in a cloud needs and has not, with the switch that gives it.
fn cloud_way(look: &Look, main: &Main) -> El {
    let name = &main.environment;
    let needs = format!(
        "Apps like Poke and Claude run in the cloud. They need a public address to reach {name}."
    );
    let way = connect_row(look, main, None).map(|connect| {
        let gives =
            format!("Talia Connect gives {name} that address. Each app still needs your approval.");
        let again = main.looks_again().map(|ready| {
            let label = if ready {
                "Check again"
            } else {
                "Checking\u{2026}"
            };
            let again = Button::new(label)
                .variant(Variant::Outline)
                .size(Size::Xs)
                .disabled(!ready)
                .build(look.paint())
                .on_press(|app: &mut App| {
                    let now = app.time();
                    if let Some(main) = app.main_mut() {
                        main.look_again(now);
                    }
                })
                .key("check-again");
            row().key("check-again-row").child(again)
        });
        col()
            .gap(10.0)
            .child(words(look, gives))
            .child(
                col()
                    .radius(values::ROW_CARD)
                    .border(1.0, look.line)
                    .child(connect),
            )
            .children(again)
    });
    col()
        .key("not-public")
        .gap(6.0)
        .child(words(look, needs))
        .children(way)
}

fn access_step(look: &Look, main: &Main, wizard: &Wizard) -> El {
    let heading = match wizard.choice.and_then(Choice::app) {
        Some(app) => format!("What can {} do?", app.name),
        None => "What can the app do?".to_owned(),
    };
    let chosen = main.mcp_level();
    let levels = mcp_apps::levels().map(|(level, said)| {
        let on = chosen == Some(level);
        let refusal = main.level_refusal(level);
        let off = refusal.is_some();
        let detail = refusal.or_else(|| {
            (level == "full-access")
                .then(|| "Runs commands and edits files without asking".to_owned())
        });
        let about = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(
                text(said)
                    .font(SMALL)
                    .color(if off { look.faint } else { look.text }),
            )
            .children(detail.map(|said| text(said).font(TINY).color(look.muted).wrap()));
        let entry = choice_box(look, &format!("level-{level}"), said, on, off).child(about);
        if off {
            entry
        } else {
            entry.on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.choose_level(level);
                }
            })
        }
    });
    col()
        .gap(8.0)
        .child(text(heading.clone()).font(TITLE).color(look.text))
        .child(
            col()
                .key("levels")
                .role("radiogroup")
                .label(heading)
                .gap(6.0)
                .children(levels.collect::<Vec<_>>()),
        )
}

/// A value with its copy button.
fn copy_row(look: &Look, main: &Main, key: &str, label: &str, value: Secret, hidden: bool) -> El {
    let shown = text(value.reveal().to_owned())
        .key("value")
        .font(TINY.mono())
        .color(look.text);
    let shown = if hidden {
        // Secure and shown: drawn as it is, and left out of the accessibility tree.
        shown
            .secure()
            .revealed(true)
            .label(label.to_owned())
            .wrap_anywhere()
    } else {
        shown.truncate()
    };
    row()
        .key(key.to_owned())
        .role("group")
        .label(label.to_owned())
        .px(10.0)
        .py(6.0)
        .gap(10.0)
        .radius(values::CONTROL)
        .fill(look.code)
        .items_center()
        .child(text(label.to_owned()).font(TINY).color(look.muted))
        .child(col().grow(1.0).min_w(0.0).child(shown))
        .child(copy(look, main, "copy", "Copy", key, value))
}

/// A link in the dialog's text.
fn text_button(
    look: &Look,
    key: &str,
    label: &str,
    press: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    // The two ways to connect have other lines before it.
    row().key(format!("{key}-row")).child(
        Button::new(label)
            .variant(Variant::Ghost)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(press)
            .key(key.to_owned()),
    )
}

fn open(app: &mut App, tx: &mut Tx, link: &str) {
    let from = Asked::from(app.main());
    open_for(app, tx, link, from);
}

/// Opens it for whoever asked: that server hears of a failure, whichever has the keyboard then.
fn open_for(app: &mut App, tx: &mut Tx, link: &str, from: Asked) {
    let shown = link.to_owned();
    let later = from.clone();
    let asked = tx.open_url_then(link, move |app: &mut App, result, _| {
        if result.is_err() {
            later.there(app, |main| could_not_open(main, &shown));
        }
    });
    if asked.is_err() {
        from.there(app, |main| could_not_open(main, link));
    }
}

fn could_not_open(main: &mut Main, link: &str) {
    main.notify(Notice::error("Could not open the link").text(link.to_owned()));
}

/// Copies first, where there is something to copy: the page opens only once the copy is made, so
/// that the app never gets an older clipboard.
fn hand_over(app: &mut App, tx: &mut Tx, handover: &Handover) {
    let link = handover.link.clone();
    let Some((copied, said)) = handover.copy.clone() else {
        open(app, tx, &link);
        return;
    };
    let from = Asked::from(app.main());
    tx.copy_then(copied, move |app: &mut App, result, tx| {
        if result.is_ok() {
            from.there(app, |main| {
                main.notify(Notice::success(said));
            });
            open_for(app, tx, &link, from);
        } else {
            let notice = Notice::error("Could not copy").text("Use Set up another way.");
            from.there(app, |main| {
                main.notify(notice);
            });
        }
    });
}

fn main_action(look: &Look, app: &AgentApp, url: &str) -> El {
    let note = app.note.map(|said| words(look, said).key("note"));
    let Some(handover) = app.handover(url) else {
        return col().key("primary").gap(6.0).children(note);
    };
    let label = handover.label.clone();
    col()
        .key("primary")
        .gap(6.0)
        .child(
            Button::new(&label)
                .variant(Variant::Default)
                .size(Size::Xs)
                .build(look.paint())
                .on_press(move |app: &mut App, tx: &mut Tx| hand_over(app, tx, &handover))
                .key("hand-over"),
        )
        .children(note)
}

fn commands(look: &Look, main: &Main, app: &AgentApp, url: &str) -> El {
    let blocks = app
        .commands(url)
        .into_iter()
        .enumerate()
        .map(|(index, command)| {
            let key = format!("mcp-command-{index}");
            row()
                .key(key.clone())
                .px(10.0)
                .py(6.0)
                .gap(10.0)
                .radius(values::CONTROL)
                .fill(look.code)
                .items_center()
                .child(
                    col().grow(1.0).min_w(0.0).child(
                        text(command.clone())
                            .key("command")
                            .font(TINY.mono())
                            .color(look.text)
                            .wrap_anywhere(),
                    ),
                )
                .child(copy(look, main, "copy", "Copy", &key, Secret::new(command)))
        });
    col()
        .key("commands")
        .gap(6.0)
        .children(blocks.collect::<Vec<_>>())
        .child(words(look, format!("Run these where {} runs.", app.name)))
        .children(app.note.map(|said| words(look, said)))
}

fn numbered(look: &Look, steps: &[&str]) -> El {
    col()
        .key("how")
        .gap(4.0)
        .children(steps.iter().enumerate().map(|(index, step)| {
            text(format!("{}. {step}", index + 1))
                .font(SMALL)
                .color(look.text)
                .wrap()
        }))
}

fn connect_step(look: &Look, main: &Main, wizard: &Wizard, url: &str) -> El {
    let Some(choice) = wizard.choice else {
        return col();
    };
    let app = choice.app();
    let url_row = copy_row(look, main, "mcp-url", "URL", Secret::new(url), false);
    let code = approval(look, main, wizard).key("approval");
    let mut step = col().key("connect-step").gap(12.0);
    let Some(app) = app.filter(|_| !wizard.another_way) else {
        let message = app.and_then(|app| app.message(url));
        let help = app.and_then(|app| Some((app.name, app.docs?)));
        return step
            .child(url_row)
            .children(message.map(|message| {
                copy_row(
                    look,
                    main,
                    "mcp-message",
                    "Message",
                    Secret::new(message),
                    false,
                )
            }))
            .child(numbered(look, app.map_or(OTHER_STEPS, |app| app.steps)))
            .children(app.is_none().then(|| {
                words(
                    look,
                    "Apps that require their own client ID cannot connect.",
                )
                .key("client-id")
            }))
            .children(help.map(|(name, docs)| {
                text_button(look, "help", &format!("{name} help"), move |app, tx| {
                    open(app, tx, docs);
                })
            }))
            .child(code)
            .children(app.map(|app| {
                let label = if app.runs_commands() {
                    "Back to commands"
                } else {
                    "Back to one click"
                };
                text_button(look, "another-way", label, |app, _| {
                    if let Some(main) = app.main_mut() {
                        main.toggle_another_way();
                    }
                })
            }));
    };
    step = step.child(if app.runs_commands() {
        commands(look, main, app, url)
    } else {
        main_action(look, app, url)
    });
    step.child(url_row).child(code).child(text_button(
        look,
        "another-way",
        "Set up another way",
        |app, _| {
            if let Some(main) = app.main_mut() {
                main.toggle_another_way();
            }
        },
    ))
}

/// "Code to approve …": asked for on a press.
fn approval(look: &Look, main: &Main, wizard: &Wizard) -> El {
    let level = main.mcp_level().unwrap_or_default();
    let live = main.approval_code();
    let ask = live.is_none().then(|| {
        let label = if wizard.getting {
            "Getting code\u{2026}"
        } else if wizard.expired {
            "New code"
        } else {
            "Get code"
        };
        let off = wizard.getting || main.connection_banner().is_some();
        button(
            look,
            "get-code",
            label,
            ButtonVariant::Neutral,
            off,
            Main::get_approval_code,
        )
    });
    let head = row()
        .key("approval-head")
        .gap(8.0)
        .items_center()
        .child(
            text(format!("Code to approve {}", mcp_apps::level_said(level)))
                .font(SMALL)
                .color(look.text)
                .grow(1.0),
        )
        .children(ask);
    let code = live.map(|(code, left)| {
        col()
            .key("code")
            .gap(4.0)
            .child(copy_row(look, main, "mcp-code", "Code", code.clone(), true))
            .child(
                text(format!("Expires {left} \u{b7} one use"))
                    .key("code-expires")
                    .font(TINY)
                    .color(look.muted),
            )
    });
    col()
        .gap(6.0)
        .child(head)
        .children(code)
        .children(
            wizard
                .expired
                .then(|| words(look, "The code expired.").key("expired")),
        )
        .children(wizard.failed.then(|| {
            alert(
                look,
                &format!("Could not get a code from {}. Try again.", main.environment),
            )
            .key("code-failed")
        }))
}
