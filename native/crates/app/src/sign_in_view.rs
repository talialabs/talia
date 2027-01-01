//! Signing a provider in again: the "Account" card of the settings' providers, the dialog with the
//! steps, the saved ChatGPT accounts, the question before signing out, and the notice over the
//! message field.

use rune::{El, ScrollFade, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Select, SelectOption, TextInput};
use talia_native_client::sign_in::{self, Account, Auth, Sign, Step, Subject, Way};
use talia_native_client::usage;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::dialog::{Act, Dialog, Question};
use talia_native_parts::values::{self, DIALOG_FADE, DIALOG_PAD};

use crate::app::codex_setup;
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TITLE};
use crate::notices_over_view::Said;
use crate::pill_view::once_still;
use crate::{keys, sign_in_terminal_view, terminal_view};

pub(crate) fn words(look: &Look, words: impl Into<String>) -> El {
    text(words.into())
        .font(SMALL.lh(18.0))
        .color(look.muted)
        .wrap()
}

pub(crate) fn strong(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TITLE).color(look.text).wrap()
}

pub(crate) fn alert(look: &Look, words: &str) -> El {
    text(words.to_owned())
        .role("alert")
        .font(SMALL.lh(18.0))
        .color(look.failed)
        .wrap()
}

pub(crate) fn button(
    look: &Look,
    key: &str,
    label: &str,
    variant: impl Into<Variant>,
    off: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(label)
        .variant(variant.into())
        .size(Size::Xs)
        .disabled(off)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .key(key.to_owned())
}

/// The same in the pill, where something else may have stood a moment ago.
fn in_pill(
    look: &Look,
    key: &str,
    label: &str,
    variant: Variant,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(label)
        .variant(variant)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(once_still(move |app: &mut App, _| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        }))
        .key(key.to_owned())
}

fn framed(look: &Look) -> El {
    col()
        .padding(16.0)
        .gap(10.0)
        .radius(values::CARD)
        .border(1.0, look.line)
        .fill(look.raised)
}

/// The "Account" card of one provider, with what can be done about its sign-in.
///
/// Where there are several ways to sign in, one is chosen here (`ProviderAuthenticationSection`).
pub fn account(look: &Look, main: &Main, id: &str, layer: &mut Vec<El>) -> Option<El> {
    let subject = main.sign_in_subject(id)?;
    let managed = codex_setup::is_chatgpt(main, &subject);
    if !subject.has_account() {
        return managed.then(|| {
            let line = words(look, "Preparing sign-in.");
            card(look, main, "ChatGPT account", line, Vec::new(), true)
        });
    }
    let account = Account {
        subject: &subject,
        auth: main.auth(id),
    };
    if managed || account.auth.is_some_and(Auth::has_chatgpt_accounts) {
        return Some(chatgpt(look, main, &account));
    }
    let off = main.sign_in_stopped();
    let mut buttons = Vec::new();
    let docs = subject
        .documentation
        .clone()
        .filter(|_| account.needs_setup_elsewhere());
    if let Some(docs) = docs {
        buttons.push(open_button("account-docs", "Open docs", look, docs, false));
    } else if account.active() && account.auth.is_some_and(|auth| auth.flow.is_some()) {
        buttons.extend(under_way(look, id, off));
    } else if account.offers_sign_in() {
        let instance = id.to_owned();
        buttons.push(
            Button::new(account.start_label())
                .variant(Variant::Secondary)
                .size(Size::Xs)
                .disabled(off || !account.can_start())
                .build(look.paint())
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    sign_in_terminal_view::start(app, tx, |main| main.sign_in_from_page(&instance));
                })
                .key("account-sign-in"),
        );
    }
    if account.can_sign_out() {
        let instance = id.to_owned();
        buttons.push(button(
            look,
            "account-sign-out",
            "Sign out",
            Variant::Ghost,
            off || account.auth.is_none(),
            move |main| main.ask_sign_out(&instance),
        ));
    }
    let line = (!account.active() && account.signed_in())
        .then(|| signed_in_as(look, main, id, "account-email", ""))
        .flatten()
        .unwrap_or_else(|| words(look, account.description(&main.environment)));
    // The dialog over the page has the same choice, for those who did not come from here.
    let chooses = account.offers_sign_in() && main.sign_in_dialog().is_none();
    let ways = chooses
        .then(|| method_picker(look, main, layer, account.auth, off))
        .flatten();
    Some(card(look, main, "Account", line, buttons, false).children(ways))
}

/// The card: its title and the line under it, the buttons, and what went wrong. Buttons with long
/// words stand `below`, where they leave the title its room.
fn card(look: &Look, main: &Main, title: &str, line: El, buttons: Vec<El>, below: bool) -> El {
    let problem = (main.sign_in_dialog().is_none() && main.account_picker().is_none())
        .then(|| main.sign_in_problem())
        .flatten();
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(strong(look, title))
        .child(line);
    let top = row().gap(12.0).items_center().child(words);
    let (beside, under) = if below {
        (Vec::new(), buttons)
    } else {
        (buttons, Vec::new())
    };
    let under = (!under.is_empty()).then(|| row().key("account-actions").gap(8.0).children(under));
    framed(look)
        .key("account")
        .child(top.children(beside))
        .children(under)
        .children(problem.map(|problem| alert(look, problem)))
}

/// What can be done about an attempt that runs.
fn under_way(look: &Look, id: &str, off: bool) -> [El; 2] {
    let instance = id.to_owned();
    [
        button(
            look,
            "account-continue",
            "Continue sign-in",
            Variant::Secondary,
            off,
            move |main| main.open_sign_in(&instance, true),
        ),
        button(
            look,
            "account-cancel",
            "Cancel",
            Variant::Ghost,
            off,
            |main| main.cancel_sign_in(false),
        ),
    ]
}

/// "Signed in as …", the address hidden until it is pressed; none where the server says none.
fn signed_in_as(look: &Look, main: &Main, id: &str, key: &str, end: &str) -> Option<El> {
    let email = usage::login_email(main.server_config().value(), id)?;
    let shown = main.usage.email_shown(id);
    let said = if shown { email } else { "••••••" };
    let help = if shown {
        "Click to hide email"
    } else {
        "Click to reveal email"
    };
    let instance = id.to_owned();
    let label = "Toggle account email visibility".to_owned();
    let shown = words(look, format!("Signed in as {said}{end}"));
    Some(redacted(key, label, help, shown, move |main| {
        main.toggle_login_email(&instance);
    }))
}

/// A button over what is hidden until it is pressed, as the web's `RedactedSensitiveText`. The
/// label says what it does, and nothing of what is hidden.
pub(crate) fn redacted(
    key: &str,
    label: String,
    help: &str,
    face: El,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(label)
        .help(help.to_owned())
        .child(face)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

/// The card of a Codex the server runs itself: which ChatGPT account it uses, and changing it.
fn chatgpt(look: &Look, main: &Main, account: &Account<'_>) -> El {
    let subject = account.subject;
    let id = subject.instance.as_str();
    let managed = codex_setup::is_chatgpt(main, subject);
    let install = main.codex_install(id);
    let busy = main.codex_setup_pending();
    let off = main.sign_in_stopped() || busy;
    // The server cannot run what is off or not there; a Codex it installs may be got first.
    let unready = off
        || !subject.enabled
        || if managed {
            install.is_none_or(|install| install.installed.is_none() && !main.codex_can_install(id))
        } else {
            !subject.installed
        };
    let press = |key: &str, label: &str, variant, off, then: fn(&mut Main, &str)| {
        let instance = id.to_owned();
        button(look, key, label, variant, off, move |main| {
            then(main, &instance);
        })
    };
    let installing = install.filter(|install| install.active());
    let mut buttons = Vec::new();
    if account.active() {
        buttons.extend(under_way(look, id, off));
    } else if installing.is_some() {
        buttons.push(press(
            "codex-install-cancel",
            "Cancel",
            Variant::Secondary,
            busy,
            Main::cancel_codex_install,
        ));
    } else if account.signed_in() {
        if install.is_some_and(|install| install.update_available()) {
            buttons.push(press(
                "codex-update",
                "Update Codex",
                Variant::Secondary,
                off || !subject.enabled,
                |main, id| main.install_codex(id, None),
            ));
        }
        buttons.push(press(
            "account-change",
            "Change account",
            Variant::Secondary,
            unready,
            Main::open_account_picker,
        ));
        buttons.push(press(
            "account-sign-out",
            "Disconnect",
            Variant::Ghost,
            unready,
            Main::ask_sign_out,
        ));
    } else if account
        .auth
        .is_some_and(|auth| auth.saved_accounts().next().is_some())
    {
        buttons.push(press(
            "account-reconnect",
            "Reconnect account",
            Variant::Secondary,
            unready,
            Main::open_account_picker,
        ));
        buttons.push(press(
            "account-other",
            "Use a different account",
            Variant::Ghost,
            unready,
            |main, id| main.connect_chatgpt(id, sign_in::OTHER_ACCOUNT),
        ));
    } else {
        let label = if busy {
            "Setting up..."
        } else {
            "Continue with ChatGPT"
        };
        buttons.push(press(
            "account-sign-in",
            label,
            Variant::Secondary,
            unready,
            |main, id| main.connect_chatgpt(id, sign_in::CHATGPT),
        ));
    }
    // A new account is one of ChatGPT; it has no other Codex to go to.
    let fresh = main.codex_account().and_then(|one| one.instance.as_deref()) == Some(id);
    if managed && !fresh && installing.is_none() && !account.active() && !account.signed_in() {
        buttons.push(press(
            "codex-use-existing",
            "Use existing CLI",
            Variant::Ghost,
            busy,
            |main, id| main.set_codex_mode(id, false),
        ));
    }
    let progress = installing.and_then(|install| install.progress_words());
    let asked = account.chatgpt_description(main.sign_in_method());
    let line = match progress.or(asked) {
        Some(line) => words(look, line),
        None => signed_in_as(look, main, id, "account-email", ".")
            .unwrap_or_else(|| words(look, "Signed in with ChatGPT.")),
    };
    let warning = account
        .signed_out_locally()
        .map(|words| alert(look, words).key("account-warning"));
    let problem = main
        .codex_setup_problem()
        .filter(|_| managed)
        .map(|words| alert(look, words).key("codex-setup-problem"));
    card(look, main, "ChatGPT account", line, buttons, true)
        .children(warning)
        .children(problem)
}

/// The saved accounts, one to connect.
fn account_picker(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let picker = main.account_picker()?;
    let auth = main.auth(&picker.instance)?;
    let chosen = main.picked_account()?;
    let off = main.sign_in_stopped();
    let choice = |id: &str, name: &str| {
        let on = chosen == id;
        let way = id.to_owned();
        row()
            .key(format!("pick-{id}"))
            .role("radio")
            .focusable(true)
            .label(name)
            .checked(on)
            .px(12.0)
            .py(12.0)
            .gap(12.0)
            .items_center()
            .radius(8.0)
            .border(1.0, if on { look.muted } else { look.line })
            .child(
                el().size(14.0, 14.0)
                    .radius(7.0)
                    .center()
                    .border(1.0, look.muted)
                    .children(on.then(|| el().size(8.0, 8.0).radius(4.0).fill(look.text))),
            )
            .child(
                col().grow(1.0).min_w(0.0).child(
                    text(name.to_owned())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .wrap(),
                ),
            )
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.pick_account(&way);
                }
            })
    };
    let saved = auth.saved_accounts().map(|way| choice(&way.id, &way.name));
    let removable = auth
        .saved_accounts()
        .any(|way| way.id == chosen && way.can_remove);
    // Both buttons keep the account they were drawn for, in their key and in what they do.
    let remove = removable.then(|| {
        let way = chosen.clone();
        button(
            look,
            &format!("account-remove-{chosen}"),
            "Remove connection",
            Variant::Ghost,
            off,
            move |main| main.remove_account(&way),
        )
    });
    let way = chosen.clone();
    let connect = button(
        look,
        &format!("account-connect-{chosen}"),
        "Continue with ChatGPT",
        Variant::Default,
        off,
        move |main| main.connect_account(&way),
    );
    let content = col()
        .gap(14.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Reconnect ChatGPT")
                        .role("heading")
                        .font(TITLE)
                        .color(look.title),
                )
                .child(words(
                    look,
                    "On OpenAI, sign in with the account you choose here.",
                )),
        )
        .child(
            col()
                .key("account-choices")
                .role("radiogroup")
                .label("ChatGPT account to connect")
                .gap(8.0)
                .children(saved)
                .child(choice(sign_in::OTHER_ACCOUNT, "Use a different account")),
        )
        .children(main.sign_in_problem().map(|problem| alert(look, problem)))
        .child(
            row()
                .key("account-picker-foot")
                .gap(8.0)
                .justify_end()
                .children(remove)
                .child(connect),
        );
    Some(over_window(
        look,
        "account-picker",
        440.0_f32.min(window.0 - 32.0),
        Main::close_account_picker,
        content,
    ))
}

/// A button that opens a page in the system's browser.
fn open_button(key: &str, label: &str, look: &Look, link: String, off: bool) -> El {
    Button::new(label)
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(off)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| open(app, tx, &link))
        .key(key.to_owned())
}

const NOT_OPENED: &str =
    "Could not open the sign-in page. Copy the link and open it in your browser.";

/// Opens the sign-in page. A provider that asks for consent first is told, and the page opens
/// once the server has taken that.
fn open(app: &mut App, tx: &mut Tx, link: &str) {
    let Some(main) = app.main_mut() else { return };
    if !sign_in::is_web_address(link) {
        main.sign_in_failed_to("This sign-in link is not a web address, so it was not opened.");
    } else if main.sign_in_asks_consent() {
        main.accept_sign_in_page(Some(link.to_owned()));
    } else {
        launch(app, tx, link, NOT_OPENED);
    }
}

/// Hands the page to the system and says so if that does not work. The link holds secrets of the
/// attempt, so Rune keeps it out of its logs.
fn launch(app: &mut App, tx: &mut Tx, link: &str, failed: &'static str) {
    let asked_from = app.place();
    let asked = tx.open_url_redacted_then(link, move |app: &mut App, result, _| {
        if result.is_err() {
            app.browser_did_not_open(&asked_from, failed);
        }
    });
    if let (Err(_), Some(main)) = (asked, app.main_mut()) {
        main.sign_in_failed_to(failed);
    }
}

/// Opens the page that waited for the server, if one does. True when it did something.
pub(crate) fn open_waiting(app: &mut App, tx: &mut Tx) -> bool {
    let Some(link) = app.main_mut().and_then(Main::take_page_to_open) else {
        return false;
    };
    launch(app, tx, &link, NOT_OPENED);
    true
}

/// A web address a person clicked in the sign-in's terminal.
pub(crate) fn open_from_terminal(app: &mut App, tx: &mut Tx, link: &str) {
    launch(app, tx, link, "Could not open the provider link.");
}

/// "Open browser" and "Copy link".
fn link_actions(look: &Look, main: &Main, link: &str, filled: bool) -> El {
    let off = main.sign_in_stopped();
    let opened = link.to_owned();
    let copied = link.to_owned();
    let variant = if filled {
        Variant::Secondary
    } else {
        Variant::Default
    };
    row()
        .gap(8.0)
        .child(
            Button::new("Open browser")
                .variant(variant)
                .size(Size::Xs)
                .disabled(off)
                .build(look.paint())
                .on_press(move |app: &mut App, tx: &mut Tx| open(app, tx, &opened))
                .key("sign-in-open"),
        )
        .child(
            Button::new("Copy link")
                .variant(Variant::Secondary)
                .size(Size::Xs)
                .disabled(off)
                .build(look.paint())
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    tx.copy(copied.clone());
                    if let Some(main) = app.main_mut() {
                        main.accept_sign_in_page(None);
                    }
                })
                .key("sign-in-copy"),
        )
}

fn code_step(look: &Look, main: &Main, subject: &Subject) -> El {
    let off = main.sign_in_stopped();
    let claude = subject.driver == "claudeAgent";
    let label = if claude {
        "Paste the code"
    } else {
        "If the final localhost page does not load, paste its full URL here."
    };
    let edit = main.sign_in_code();
    let empty = edit.text.trim().is_empty();
    let mut field = TextInput::new(edit).label(label).placeholder(if claude {
        ""
    } else {
        "http://127.0.0.1:..."
    });
    if main.code_is_masked() {
        field = field.secure();
    }
    let field = field
        .width(None)
        .disabled(off)
        .on_edit(|app: &mut App| app.field(|main| Some(main.sign_in_code_mut())))
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.send_sign_in_code();
            }
        })
        .build(&look.kit)
        .key("sign-in-code");
    col()
        .gap(6.0)
        .pt(10.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(words(look, label))
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).child(field))
                .child(button(
                    look,
                    "sign-in-continue",
                    "Continue",
                    Variant::Secondary,
                    off || empty,
                    Main::send_sign_in_code,
                )),
        )
}

fn credentials_step(
    look: &Look,
    main: &Main,
    auth: &Auth,
    fields: &[sign_in::Field],
    body: El,
) -> El {
    let off = main.sign_in_stopped();
    let link = auth.link.as_deref();
    let typed = main
        .sign_in_fields()
        .iter()
        .any(|edit| !edit.text.is_empty());
    let message = auth.message.clone();
    let body = match link {
        Some(link) => body
            .child(strong(look, "Finish signing in in your browser."))
            .child(words(
                look,
                message.unwrap_or_else(|| {
                    "Approve access in your browser, then return here to continue.".to_owned()
                }),
            ))
            .child(link_actions(look, main, link, typed)),
        None => body.child(words(
            look,
            message.unwrap_or_else(|| "Enter your credentials below.".to_owned()),
        )),
    };
    let inputs =
        fields
            .iter()
            .zip(main.sign_in_fields())
            .enumerate()
            .map(|(index, (field, edit))| {
                let mut input = TextInput::new(edit).label(field.label.clone());
                if field.secret {
                    input = input.secure();
                }
                let input = input
                    .width(None)
                    .disabled(off)
                    .on_submit(|app: &mut App, _: &mut Tx| {
                        if let Some(main) = app.main_mut() {
                            main.send_credentials();
                        }
                    })
                    .on_edit(move |app: &mut App| app.field(|main| main.sign_in_field_mut(index)))
                    .build(&look.kit)
                    .key(format!("sign-in-field-{index}"));
                col()
                    .gap(4.0)
                    .child(
                        text(field.label.clone())
                            .font(SMALL_MEDIUM)
                            .color(look.text),
                    )
                    .child(input)
            });
    body.children(inputs)
        .child(row().justify_end().child(button(
            look,
            "sign-in-connect",
            "Connect",
            Variant::Default,
            off,
            Main::send_credentials,
        )))
}

/// What the dialog shows between its heading and its buttons.
fn steps(look: &Look, main: &Main, layer: &mut Vec<El>, account: &Account<'_>, window: f32) -> El {
    let off = main.sign_in_stopped();
    let auth = account.auth;
    let active = account.active();
    if main.sign_in_done(account) {
        return framed(look).child(
            row()
                .gap(12.0)
                .items_center()
                .child(icon(&icons::CHECK, 16.0).color(look.done))
                .child(
                    col()
                        .gap(2.0)
                        .child(strong(look, "Signed in.").role("status"))
                        .child(
                            signed_in_as(
                                look,
                                main,
                                &account.subject.instance,
                                "sign-in-email",
                                "",
                            )
                            .unwrap_or_else(|| {
                                words(look, format!("Connected on {}.", main.environment))
                            }),
                        ),
                ),
        );
    }
    let waits = main.sign_in_pending() && !active;
    // A login that asks in a terminal shows it whatever the attempt is called meanwhile.
    let asks_in_terminal = main.sign_in_terminal().is_some();
    match auth {
        Some(auth)
            if active
                && (asks_in_terminal
                    || !matches!(
                        auth.phase,
                        sign_in::Phase::Starting | sign_in::Phase::Verifying
                    )) =>
        {
            let body = framed(look);
            match (&auth.step, auth.link.as_deref()) {
                (Some(Step::Terminal { .. }), link) => body
                    .child(words(look, "Complete sign-in in the terminal below."))
                    .children(sign_in_terminal_view::terminal(look, main, layer, window))
                    .children(link.map(|link| link_actions(look, main, link, false))),
                (Some(Step::Credentials { fields, .. }), _) => {
                    credentials_step(look, main, auth, fields, body)
                }
                (Some(Step::DeviceCode { code }), link) => {
                    let copied = code.clone();
                    body.child(words(
                        look,
                        "Enter this code in your browser to finish signing in.",
                    ))
                    .child(
                        row()
                            .gap(12.0)
                            .px(12.0)
                            .py(8.0)
                            .radius(values::CONTROL)
                            .fill(look.code)
                            .items_center()
                            .child(
                                text(code.clone())
                                    .key("sign-in-user-code")
                                    .font(TITLE)
                                    .color(look.title)
                                    .grow(1.0),
                            )
                            .child(
                                Button::new("Copy code")
                                    .variant(Variant::Secondary)
                                    .size(Size::Xs)
                                    .disabled(off)
                                    .build(look.paint())
                                    .on_press(move |_: &mut App, tx: &mut Tx| {
                                        tx.copy(copied.clone());
                                    })
                                    .key("sign-in-copy-code"),
                            ),
                    )
                    .children(link.map(|link| link_actions(look, main, link, false)))
                }
                (_, Some(link)) => body
                    .child(strong(look, "Finish signing in in your browser."))
                    .child(words(
                        look,
                        "Approve access in your browser, then return here to continue.",
                    ))
                    .child(link_actions(look, main, link, false))
                    .children(
                        auth.takes_code()
                            .then(|| code_step(look, main, account.subject)),
                    ),
                (_, None) => body.child(words(look, account.description(&main.environment))),
            }
        }
        _ if waits || active => {
            let verifying = auth.is_some_and(|auth| auth.phase == sign_in::Phase::Verifying);
            let title = if verifying {
                account.checking()
            } else {
                account.connecting()
            };
            framed(look)
                .key("sign-in-working")
                .role("status")
                .child(strong(look, title))
                .children(
                    auth.filter(|_| active)
                        .and_then(|auth| auth.message.clone())
                        .map(|message| words(look, message)),
                )
        }
        _ => framed(look)
            .child(strong(look, "Account"))
            .child(words(look, account.description(&main.environment)).role("status"))
            .children(method_picker(look, main, layer, auth, off)),
    }
}

fn method_picker(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    auth: Option<&Auth>,
    off: bool,
) -> Option<El> {
    let methods = auth?.methods.as_ref().filter(|methods| methods.len() > 1)?;
    let options: Vec<SelectOption> = std::iter::once(SelectOption::new("", "Provider default"))
        .chain(
            methods
                .iter()
                .map(|method| SelectOption::new(method.id.clone(), method.name.clone())),
        )
        .collect();
    let current = main
        .sign_in_method()
        .filter(|id| methods.iter().any(|method| method.id == *id))
        .unwrap_or("");
    let select = Select::options("sign-in-method", options)
        .label("Sign-in method")
        .current(Some(current))
        .disabled(off)
        .open(main.methods_open())
        .on_toggle(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_methods();
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut()
                && main.methods_open()
            {
                main.toggle_methods();
            }
        })
        .on_choose(|app: &mut App, id, _| {
            if let Some(main) = app.main_mut() {
                main.choose_method(id);
            }
        })
        .build(&look.kit, layer);
    Some(
        col()
            .gap(4.0)
            .child(text("Sign-in method").font(SMALL_MEDIUM).color(look.text))
            .child(crate::settings_page::outlined(look, select)),
    )
}

/// A dialog in the middle of the window, over a shade, with its own heading and buttons in `content`.
/// Escape and a press beside it close it. All of it scrolls where the window is too low.
pub(crate) fn over_window(
    look: &Look,
    name: &str,
    width: f32,
    close: fn(&mut Main),
    content: El,
) -> El {
    dialog_over_window(look, (name, name), width, close, content, true)
}

/// The same for a form in which more is written than one would want to write again: a press beside
/// it does nothing, as in the web app.
pub(crate) fn form_over_window(
    look: &Look,
    name: &str,
    width: f32,
    close: fn(&mut Main),
    content: El,
) -> El {
    dialog_over_window(look, (name, name), width, close, content, false)
}

/// As [`over_window`], for a name that changes while it is open: with a key of its own the dialog
/// stays the same, and with it what has the keyboard.
pub(crate) fn renamed_over_window(
    look: &Look,
    key_and_name: (&str, &str),
    width: f32,
    close: fn(&mut Main),
    content: El,
) -> El {
    dialog_over_window(look, key_and_name, width, close, content, true)
}

fn dialog_over_window(
    look: &Look,
    (key, name): (&str, &str),
    width: f32,
    close: fn(&mut Main),
    content: El,
    press_beside_closes: bool,
) -> El {
    let inside = format!("{key}-inside");
    let content = col()
        .key(inside.clone())
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_fade(ScrollFade::feather(DIALOG_FADE))
        .scroll_margin(DIALOG_PAD)
        .child(col().padding(DIALOG_PAD).child(content));
    let close = move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            close(main);
        }
    };
    Dialog::new(format!("{key}-backdrop"), key, name, close)
        .wide(width)
        .untitled()
        .plain(content, inside)
        .closes_outside(press_beside_closes)
        .build(look.paint())
}

/// A question over the window about what the server's screen shows. `no` is the key of "Cancel" and
/// what it does, as Escape; a press beside it does nothing.
pub(crate) fn asks(key: &str, title: &str, (no, keep): (&str, fn(&mut Main))) -> Question {
    let keep = move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            keep(main);
        }
    };
    Question::new(format!("{key}-backdrop"), key, title, keep, (no, "Cancel"))
}

/// What takes something away, on that screen.
pub(crate) fn takes_away(key: &str, words: &str, press: fn(&mut Main)) -> Act {
    let act = keys::act(key, words, move |app, _| {
        if let Some(main) = app.main_mut() {
            press(main);
        }
    });
    act.variant(Variant::DestructiveOutline)
}

/// Asks before `act` is done, with nothing but words.
pub(crate) fn asks_over_window(
    look: &Look,
    key: &str,
    [title, about]: [&str; 2],
    no: (&str, fn(&mut Main)),
    act: Act,
) -> El {
    asks(key, title, no)
        .words(about)
        .act(act.variant(Variant::DestructiveOutline))
        .build(look.paint())
}

fn sign_in_dialog(look: &Look, main: &Main, window: (f32, f32)) -> Vec<El> {
    let Some(dialog) = main.sign_in_dialog() else {
        return Vec::new();
    };
    let Some(subject) = main.sign_in_subject(&dialog.instance) else {
        return Vec::new();
    };
    let account = Account {
        subject: &subject,
        auth: main.auth(&dialog.instance),
    };
    let off = main.sign_in_stopped();
    let active = account.active();
    let done = main.sign_in_done(&account);
    let mut layer = Vec::new();
    let body = steps(look, main, &mut layer, &account, window.1);
    let has_flow = account.auth.is_some_and(|auth| auth.flow.is_some());
    let leading = (active && has_flow).then(|| {
        button(
            look,
            "sign-in-cancel",
            "Cancel sign-in",
            Variant::Ghost,
            off,
            |main| main.cancel_sign_in(true),
        )
    });
    let mut trailing = Vec::new();
    if done {
        trailing.push(button(
            look,
            "sign-in-done",
            "Done",
            Variant::Default,
            false,
            Main::close_sign_in,
        ));
    } else if active {
        trailing.push(button(
            look,
            "sign-in-close",
            "Close",
            Variant::Secondary,
            false,
            Main::close_sign_in,
        ));
    } else {
        trailing.push(button(
            look,
            "sign-in-close",
            "Cancel",
            Variant::Secondary,
            false,
            Main::close_sign_in,
        ));
        let docs = subject
            .documentation
            .clone()
            .filter(|_| account.needs_setup_elsewhere());
        if let Some(docs) = docs {
            trailing.push(open_button("sign-in-docs", "Open docs", look, docs, false));
        } else if account.offers_sign_in() {
            trailing.push(
                Button::new(account.start_label())
                    .variant(Variant::Default)
                    .size(Size::Xs)
                    .disabled(off || !account.can_start())
                    .build(look.paint())
                    .on_press(|app: &mut App, tx: &mut Tx| {
                        sign_in_terminal_view::start(app, tx, Main::start_sign_in);
                    })
                    .key("sign-in-start"),
            );
        }
    }
    let content = col()
        .gap(14.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text(account.title())
                        .role("heading")
                        .font(TITLE)
                        .color(look.title)
                        .wrap(),
                )
                .child(words(look, account.subtitle(&main.environment))),
        )
        .child(body)
        .children(main.sign_in_problem().map(|problem| alert(look, problem)))
        .child(
            row()
                .key("sign-in-foot")
                .gap(8.0)
                .items_center()
                .children(leading)
                .child(el().grow(1.0))
                .children(trailing),
        );
    // A login program's screen wants more letters in a line.
    let wanted = if main.sign_in_terminal().is_some() {
        640.0_f32
    } else {
        440.0
    };
    let width = wanted.min(window.0 - 32.0);
    let mut all = vec![over_window(
        look,
        "sign-in",
        width,
        Main::close_sign_in,
        content,
    )];
    all.append(&mut layer);
    all
}

fn sign_out_question(look: &Look, main: &Main) -> Option<El> {
    let id = main.signing_out()?;
    let subject = main.sign_in_subject(id)?;
    let (title, about) = sign_in::sign_out_question(&subject.name, &main.environment);
    let act = takes_away("sign-out-yes", "Sign out", |main| {
        main.answer_sign_out(true)
    });
    Some(asks_over_window(
        look,
        "sign-out",
        [&title, about],
        ("sign-out-no", |main| main.answer_sign_out(false)),
        act,
    ))
}

/// What lies over the settings page: the sign-in's dialog, the saved accounts, or the question
/// before signing out.
pub fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Vec<El> {
    let mut all = sign_in_dialog(look, main, window);
    all.extend(account_picker(look, main, window));
    all.extend(sign_out_question(look, main));
    all
}

/// "Claude is not signed in on devbox", and what else keeps a provider from being used, in the pill
/// over the message field with the way on.
pub(crate) fn notice(look: &Look, main: &Main) -> Option<Said> {
    let notice = main.provider_notice()?;
    let instance = notice.instance.clone();
    let page = move |main: &mut Main| {
        main.open_settings(Page::Providers);
        main.show_provider(&instance);
    };
    let mut actions = Vec::new();
    match notice.way {
        Some(Way::SetUp(label)) => actions.push(in_pill(
            look,
            "signed-out-set-up",
            &label,
            Variant::Default,
            page,
        )),
        way => {
            actions.extend(way.map(|way| {
                match way {
                    Way::Terminal => Button::new("Open terminal")
                        .variant(Variant::Ghost)
                        .size(Size::Xs)
                        .build(look.paint())
                        .on_press(once_still(|app: &mut App, tx: &mut Tx| {
                            if let Some(main) = app.main_mut()
                                && let Some(tab) = main.open_terminal()
                            {
                                // The caret goes where the sign-in is typed, as in the web app.
                                let screen = terminal_view::key(&main.terminal_active(&tab));
                                // Its tab can have come up in a pane of its own.
                                tx.focus_when_shown_in(main.keyboard_key(), screen, false);
                            }
                        }))
                        .key("provider-terminal"),
                    _ => in_pill(
                        look,
                        "provider-setup",
                        "Provider setup",
                        Variant::Ghost,
                        page,
                    ),
                }
            }));
            let instance = notice.instance.clone();
            actions.push(in_pill(
                look,
                "signed-out-refresh",
                "Refresh",
                Variant::Ghost,
                move |main| main.refresh_provider(&instance),
            ));
        }
    }
    let (mark, ink) = match notice.sign {
        Sign::Setup => (&icons::INFO, look.working),
        Sign::Error => (&icons::ERROR, look.failed),
        Sign::SignedOut | Sign::NoModels | Sign::Warning => (&icons::WARNING, look.waiting),
    };
    let key = notice.key.clone();
    let dismiss = el()
        .key("signed-out-dismiss")
        .role("button")
        .focusable(true)
        .label(notice.dismiss)
        .size(22.0, 22.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::CLOSE, 12.0).color(look.muted))
        .on_press(once_still(move |app: &mut App, _| {
            if let Some(main) = app.main_mut() {
                main.dismiss_signed_out(&key);
            }
        }));
    actions.push(dismiss);
    Some(Said {
        key: "signed-out",
        sign: mark,
        ink,
        title: notice.title,
        more: Some(notice.words).filter(|words| !words.is_empty()),
        body: None,
        ends: actions,
        alert: matches!(notice.sign, Sign::Error),
        brief: false,
    })
}
