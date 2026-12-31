//! Talia Connect as it is seen: signing in at the foot of the settings' list, on the page of the
//! environments and beside the pairing link; the machines of the account that are not saved here;
//! and the account's own page (`T3ConnectSidebarSignIn.tsx`, `CloudEnvironmentConnectList.tsx`,
//! `T3ConnectUserProfilePage.tsx` and `TunnelUsage.tsx` of the web app).

use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::Machine;
use talia_native_client::connect::{Listed, Reach, SignIn, Step};
use talia_native_client::failure::Cause;
use talia_native_client::preferences::CONNECT_ACCOUNT;
use talia_native_client::time;
use talia_native_client::updates::UPDATE_COMMAND;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::connect::{InAccount, is_of_account};
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::connect_requests_view;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::opened::opened;
use crate::preferences_view;
use crate::settings_page::{card, heading};
use crate::updates_view::{copy_for, update_this_app};

pub(crate) const SIGN_IN: &str = "Sign in to Talia Connect";
const ANOTHER: &str = "Use another account";
const NO_OTHER: &str = "You are signed out of Talia Connect. No other account was signed in.";

fn button(
    look: &Look,
    key: String,
    words: &str,
    named: String,
    variant: Variant,
    press: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(press)
        .key(key)
        .label(named)
        .press_on_return()
}

fn plain(look: &Look, key: &str, words: &str, press: impl Fn(&mut App, &mut Tx) + 'static) -> El {
    let named = words.to_owned();
    button(
        look,
        key.to_owned(),
        words,
        named,
        Variant::Secondary,
        press,
    )
}

fn small(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).wrap()
}

/// After "Use another account", when that came to nothing.
fn no_other(look: &Look, app: &App, at: &str) -> Option<El> {
    let out = matches!(app.connect_sign_in(), Some(SignIn::Out { .. }));
    (out && app.connect.no_other).then(|| {
        text(NO_OTHER)
            .key(format!("{at}-no-other"))
            .role("status")
            .font(SMALL)
            .color(look.text)
            .wrap()
    })
}

/// What stands under the offer: that the browser waits, with a way to give up, or why nobody is
/// signed in.
pub(crate) fn under(look: &Look, app: &App, at: &str) -> Vec<El> {
    match app.connect_sign_in() {
        Some(SignIn::Under(step)) => {
            let words = match step {
                Step::Starting => "Opening your browser…",
                Step::Browser { .. } if app.connect.unopened => {
                    "No browser opened. Open this address in one on this computer:"
                }
                Step::Browser { .. } => "Finish signing in in your browser.",
                Step::Finishing => "Signing in…",
            };
            let address = match step {
                Step::Browser { address, .. } => Some(address.clone()),
                _ => None,
            };
            let shown = address.clone().filter(|_| app.connect.unopened);
            vec![
                small(look, words).key(format!("{at}-says")).role("status"),
                col()
                    .key(format!("{at}-address"))
                    .children(shown.map(|address| {
                        text(address)
                            .font(TINY)
                            .color(look.text)
                            .selectable(true)
                            .wrap_anywhere()
                    })),
                row()
                    .key(format!("{at}-ways"))
                    .gap(8.0)
                    .child(plain(look, &format!("{at}-cancel"), "Cancel", |app, _| {
                        app.cancel_connect_sign_in();
                    }))
                    .children(address.map(|address| {
                        plain(look, &format!("{at}-copy"), "Copy link", move |_, tx| {
                            tx.copy(address.clone());
                        })
                    })),
            ]
        }
        Some(SignIn::Out { why: Some(why) }) => vec![
            text(why.clone())
                .key(format!("{at}-why"))
                .role("alert")
                .font(TINY)
                .color(look.failed)
                .wrap(),
        ],
        _ => Vec::new(),
    }
}

/// Below the settings' list, which scrolls without it: signing in, or who is signed in, which leads
/// to the account. In a low window what stands under the sign-in scrolls by itself; `height` is the
/// window's.
pub(crate) fn foot(look: &Look, app: &App, current: Option<Page>, height: f32) -> Option<El> {
    let more = || {
        col()
            .key("nav-connect-more")
            .max_h(height / 3.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .px(10.0)
            .gap(6.0)
            // The account's page says it itself.
            .children(no_other(look, app, "nav-connect").filter(|_| current != Some(Page::Connect)))
            .children(under(look, app, "nav-connect"))
    };
    let line = |sign, words: &str| {
        row()
            .role("button")
            .focusable(true)
            .press_on_return()
            .min_h(32.0)
            .px(10.0)
            .py(4.0)
            .gap(10.0)
            .radius(8.0)
            .items_center()
            .child(icon(sign, 16.0).color(look.muted))
            .child(
                text(words.to_owned())
                    .font(SMALL)
                    .color(look.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .hover_fill(look.hover)
    };
    let shown = match app.connect_sign_in()? {
        SignIn::Loading => return None,
        SignIn::In { identity, .. } => {
            let who = identity.as_deref().unwrap_or("Talia Connect");
            let on = current == Some(Page::Connect);
            let one = line(&icons::USER, who)
                .key("nav-talia-connect")
                .label(format!("Talia Connect account, {who}"))
                .on_press(|app: &mut App| {
                    app.leave_provider_on();
                    if let Some(main) = app.main_mut() {
                        main.open_settings(Page::Connect);
                    }
                });
            vec![match current {
                None => one,
                Some(_) if on => one.checked(true).fill(look.hover),
                Some(_) => one.checked(false),
            }]
        }
        SignIn::Under(_) => vec![
            row()
                .key("nav-connect-under")
                .min_h(32.0)
                .px(10.0)
                .gap(10.0)
                .items_center()
                .child(icon(&icons::USER, 16.0).color(look.muted))
                .child(text(SIGN_IN).font(SMALL).color(look.muted).truncate()),
            more(),
        ],
        SignIn::Out { .. } => vec![
            line(&icons::USER, SIGN_IN)
                .key("nav-connect-sign-in")
                .label(SIGN_IN)
                .on_press(|app: &mut App| app.sign_in_to_connect(|_, _, _| ())),
            more(),
        ],
    };
    Some(
        col()
            .key("nav-connect")
            .w_full()
            .py(8.0)
            .gap(4.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .children(shown),
    )
}

/// Signing in as a row of a page. None while somebody is signed in. `another`: with another account
/// than the browser's too, which is also offered to whoever has just wanted one and has none.
fn offer(look: &Look, app: &App, another: bool) -> Option<El> {
    let ends = match app.connect_sign_in()? {
        SignIn::Loading | SignIn::In { .. } => return None,
        SignIn::Under(_) => Vec::new(),
        SignIn::Out { .. } => {
            let another = (another || app.connect.no_other).then(|| {
                button(
                    look,
                    "connect-another-here".to_owned(),
                    ANOTHER,
                    "Sign in to Talia Connect with another account".to_owned(),
                    Variant::Ghost,
                    |app, _| app.sign_in_as_another(),
                )
            });
            let sign_in = button(
                look,
                "connect-sign-in-here".to_owned(),
                "Sign in",
                SIGN_IN.to_owned(),
                Variant::Secondary,
                |app, _| app.sign_in_to_connect(|_, _, _| ()),
            );
            another.into_iter().chain([sign_in]).collect()
        }
    };
    let words = "The machines of your account appear here and connect by themselves.";
    Some(
        col()
            .key("connect-offer")
            .px(16.0)
            .py(12.0)
            .gap(8.0)
            .child(
                row()
                    .gap(12.0)
                    .items_center()
                    .child(icon(&icons::CLOUD, 16.0).color(look.muted))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(3.0)
                            .child(text(SIGN_IN).font(SMALL_MEDIUM).color(look.text).wrap())
                            .child(small(look, words)),
                    )
                    .children(ends),
            )
            .children(no_other(look, app, "connect-here"))
            .children(under(look, app, "connect-here")),
    )
}

/// On the first screen, for whoever has no pairing link and a machine in their account, or one that
/// asks to be let into it.
pub(crate) fn beside_pairing(look: &Look, app: &App) -> Option<El> {
    let offer = offer(look, app, false);
    let offer = offer.map(|offer| card(look, vec![offer]).key("connect-beside-pairing"));
    offer.or_else(|| connect_requests_view::section(look, app))
}

/// Under the saved servers: signing in, or the machines of the account that are not among them.
pub(crate) fn of_environments(look: &Look, app: &App) -> Option<El> {
    let roster = &app.connect.roster;
    let rows = match app.connect_sign_in()? {
        SignIn::Loading => return None,
        SignIn::Under(_) | SignIn::Out { .. } => offer(look, app, false).into_iter().collect(),
        SignIn::In { .. } => {
            let problem = roster.problem.as_ref().filter(|_| !roster.asking);
            { problem.map(|problem| unlisted(look, &problem.to_string())) }
                .into_iter()
                .chain({ app.not_added().into_iter() }.map(|listed| not_added(look, app, listed)))
                .collect::<Vec<_>>()
        }
    };
    (!rows.is_empty()).then(|| {
        col()
            .key("connect-environments")
            .gap(8.0)
            .child(heading(look, "Talia Connect"))
            .child(card(look, rows).key("connect-rows"))
    })
}

/// The list of the account did not come.
fn unlisted(look: &Look, why: &str) -> El {
    col()
        .key("connect-problem")
        .role("alert")
        .px(16.0)
        .py(12.0)
        .gap(6.0)
        .items_start()
        .child(
            text("Could not load Talia Connect environments")
                .font(SMALL_MEDIUM)
                .color(look.failed)
                .wrap(),
        )
        .child(small(look, why))
        .child(plain(look, "connect-again", "Try again", |app, _| {
            app.refresh_connect();
        }))
}

/// How a machine of the account stands that is not saved, or saved without the account, and the
/// words and the name of the button that changes that (`CloudEnvironmentConnectRows`).
pub(crate) fn not_yet(app: &App, listed: &Listed) -> (String, Option<(&'static str, String)>) {
    let label = listed.label();
    let (not_yet, add, named) = if app.lacks_way_over_account(&listed.linked.environment_id) {
        (
            "Saved without Talia Connect",
            "Add route",
            format!("Add Talia Connect route to {label}"),
        )
    } else {
        ("Not added", "Add", format!("Add {label}"))
    };
    let state = |how: &str| format!("Talia Connect · {not_yet} · {how}");
    // The web app says "Client not supported" of both.
    let words = match &listed.reach {
        _ if listed.other_version == Some(Cause::Outdated) => state("Runs an older talia"),
        _ if listed.other_version.is_some() => state("Runs a newer talia"),
        Reach::Checking => state("Checking relay status…"),
        Reach::Online => state("Relay online"),
        Reach::Offline { why } => why.clone().unwrap_or_else(|| state("Relay offline")),
        Reach::Unknown { why } => why.clone(),
    };
    (
        words,
        listed.other_version.is_none().then_some((add, named)),
    )
}

/// A machine of the account, with `end` at its right.
pub(crate) fn machine_row(look: &Look, label: &str, words: String, end: Option<El>) -> El {
    row()
        .role("listitem")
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
                    text(label.to_owned())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .child(small(look, words)),
        )
        .children(end)
}

fn not_added(look: &Look, app: &App, listed: &Listed) -> El {
    let id = listed.linked.environment_id.clone();
    let (words, add) = not_yet(app, listed);
    let key = format!("connect-machine:{id}");
    let add = add.map(|(add, named)| {
        button(
            look,
            format!("connect-add:{id}"),
            add,
            named,
            Variant::Secondary,
            move |app, _| app.add_of_account(&id),
        )
    });
    let apart = { listed.other_version }.map(|cause| other_version(look, listed, cause));
    machine_row(look, listed.label(), words, add.or(apart)).key(key)
}

/// What to press at a machine of the account that speaks another version than this app. Nothing is
/// known of how it is installed.
fn other_version(look: &Look, listed: &Listed, cause: Cause) -> El {
    let name = listed.label();
    let help = if cause == Cause::Newer {
        update_this_app(name)
    } else {
        copy_for(
            name,
            UPDATE_COMMAND.to_owned(),
            "Then it can be added here.",
        )
    };
    let key = format!("connect-update:{}", listed.linked.environment_id);
    let variant = Variant::Secondary;
    button(look, key, help.words, help.named, variant, help.press)
}

/// In the question before a server is removed: that the account keeps it
/// (`RemoveT3ConnectEnvironmentDialog.tsx`). None for a server that has nothing to do with it.
pub(crate) fn stays_in_account(look: &Look, app: &App, machine: &Machine) -> Option<El> {
    let there = app.in_account(&machine.environment_id);
    let words = match there {
        InAccount::Yes => {
            "It stays on your Talia Connect account and keeps its host space. Deregister it in Talia Connect settings to free it."
        }
        _ if !is_of_account(machine) => return None,
        InAccount::No => "It’s no longer on your Talia Connect account.",
        InAccount::Unknown => {
            "This doesn’t change your Talia Connect account. To deregister it there, use Talia Connect settings."
        }
    };
    let leads = (there != InAccount::No && app.main().is_some()).then(|| {
        plain(
            look,
            "remove-connect-settings",
            "Talia Connect settings",
            |app, _| {
                app.ask_to_remove(None);
                if let Some(main) = app.main_mut() {
                    main.open_settings(Page::Connect);
                }
            },
        )
    });
    Some(
        col()
            .key("remove-of-account")
            .gap(6.0)
            .items_start()
            .child(small(look, words))
            .children(leads),
    )
}

/// The way to what the sign-in service has pages for. In the web app these open over the settings
/// (Clerk's `UserProfile`); this app has no session of its own there, but the browser has. It keeps
/// that when somebody signs out here, so another account has a way of its own.
fn manage(look: &Look, app: &App) -> El {
    let words = "Your name, email addresses and where you are signed in. Opens Talia Connect in your browser: press your picture at the bottom left there. “Use another account” signs you out here first.";
    row()
        .key("connect-manage-row")
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text("Manage account")
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .wrap(),
                )
                .child(small(look, words)),
        )
        .child(
            col()
                .gap(6.0)
                .items_end()
                .child(button(
                    look,
                    "connect-manage".to_owned(),
                    "Open in browser",
                    "Manage account in your browser".to_owned(),
                    Variant::Secondary,
                    App::manage_connect_account,
                ))
                .children(app.connect.signing_out.is_none().then(|| {
                    plain(look, "connect-another", ANOTHER, |app, _| {
                        app.use_another_account();
                    })
                })),
        )
}

/// The computers on which the app is signed in are on the page alone: only the browser's session may
/// sign one out, not an app that somebody else may have. Nothing while the service does not know
/// them.
fn signed_in_apps(look: &Look, app: &App) -> Option<El> {
    let apps = app.connect.roster.apps.as_ref()?;
    let words = "Every computer on which talia is signed in to your account. If one is lost, sign it out there: open the page in your browser, press your picture at the bottom left, then “Apps”.";
    // It stays signed in until another one is signed out.
    let unconfirmed = (!apps.confirmed).then(|| {
        small(look, "To stay signed in here when you sign out another computer, sign out here and in again once.")
            .key("connect-app-unconfirmed")
    });
    Some(
        row()
            .key("connect-apps-row")
            .px(16.0)
            .py(12.0)
            .gap(12.0)
            .items_center()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(
                        text("Signed-in apps")
                            .font(SMALL_MEDIUM)
                            .color(look.text)
                            .wrap(),
                    )
                    .child(small(look, words))
                    .children(unconfirmed),
            )
            .child(button(
                look,
                "connect-apps".to_owned(),
                "Open in browser",
                "Signed-in apps in your browser".to_owned(),
                Variant::Secondary,
                App::manage_connect_account,
            )),
    )
}

/// The account: who, its machines and how many of its tunnels are in use.
pub(crate) fn page(look: &Look, app: &App, main: &Main) -> El {
    let page = col().key("connect-page").gap(24.0);
    // What the settings' search leads to.
    let found = |card: El| preferences_view::around(look, main, CONNECT_ACCOUNT, card);
    let Some(SignIn::In { identity, .. }) = app.connect_sign_in() else {
        return page.children(offer(look, app, true).map(|offer| found(card(look, vec![offer]))));
    };
    let who = identity.as_deref().unwrap_or("Talia Connect");
    let account = row()
        .key("connect-account")
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(icon(&icons::USER, 16.0).color(look.muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(who.to_owned())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .child(small(look, "Signed in to Talia Connect")),
        )
        .children(app.connect.signing_out.is_none().then(|| {
            plain(look, "connect-sign-out", "Sign out", |app, _| {
                app.ask_to_sign_out();
            })
        }));
    let asked = app.connect.signing_out.as_deref();
    let asked = asked.map(|loses| {
        col()
            .key("connect-sign-out-asked")
            .px(16.0)
            .pb(12.0)
            .child(signing_out(look, loses, app.connect.for_another))
    });
    let roster = &app.connect.roster;
    let known = roster.sign_in.is_some();
    let refresh = Button::new(if roster.asking {
        "Refreshing…"
    } else {
        "Refresh"
    })
    .variant(Variant::Secondary)
    .size(Size::Micro)
    .disabled(roster.asking)
    .build(look.paint())
    .on_press(|app: &mut App, _: &mut Tx| {
        app.refresh_connect();
        app.ask_host_requests();
    })
    .key("connect-refresh")
    .press_on_return();
    let head = row()
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(heading(look, "Environments"))
                .child(small(
                    look,
                    "Environments registered to your account. Connections on this device are managed in Settings.",
                )),
        )
        .child(refresh);
    let mut rows: Vec<El> = Vec::new();
    if let Some(problem) = roster.problem.as_ref().filter(|_| !roster.asking) {
        rows.push(unlisted(look, &problem.to_string()));
    }
    rows.extend({ roster.machines.iter() }.map(|listed| registered(look, app, listed)));
    if rows.is_empty() {
        rows.push(if known {
            nothing(
                look,
                "No Talia Connect environments",
                "Link an environment from its local Settings to make it available through Talia Connect.",
            )
        } else {
            row()
                .key("connect-loading")
                .role("status")
                .px(16.0)
                .py(14.0)
                .child(small(look, "Loading environments…"))
        });
    }
    let account = col().child(account).children(asked);
    let requests = connect_requests_view::section(look, app);
    let mut of_account = vec![account, manage(look, app)];
    of_account.extend(signed_in_apps(look, app));
    let account = found(card(look, of_account));
    let page = page.child(account).children(requests);
    page.child(
        col()
            .key("connect-registered")
            .gap(12.0)
            .child(head)
            .children(app.tunnels().map(|(used, limit)| meter(look, used, limit)))
            .child(card(look, rows).key("connect-registered-rows")),
    )
}

/// Asked before a sign-out that loses something. The web app asks nothing. `for_another`: the
/// sign-in with another account follows, and nothing more is asked.
fn signing_out(look: &Look, loses: &[String], for_another: bool) -> El {
    let title = if for_another {
        "Sign out to use another account?"
    } else {
        "Sign out of Talia Connect?"
    };
    let confirm = Button::new("Sign out")
        .variant(Variant::DestructiveOutline)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(crate::keys::meant(|app: &mut App, _: &mut Tx| {
            app.answer_sign_out(true);
        }))
        .key("connect-sign-out-confirm")
        .press_on_return();
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(|app: &mut App, _: &mut Tx| app.answer_sign_out(false))
        .key("connect-sign-out-cancel")
        .press_on_return();
    let line = |words: &String| {
        text(words.clone())
            .font(TINY)
            .color(look.failed)
            .wrap_anywhere()
    };
    let question = col()
        .key("connect-sign-out-question")
        .role("alertdialog")
        .label("Sign out of Talia Connect")
        .on_escape(|app: &mut App, _: &mut Tx| app.answer_sign_out(false))
        .padding(12.0)
        .gap(8.0)
        .radius(8.0)
        .fill(look.raised)
        .child(
            text(title)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap(),
        )
        .child(small(
            look,
            "The machines of your account leave this device. Message drafts are kept. Not saved or sent, and lost:",
        ))
        .children(loses.iter().map(line))
        .child(
            row()
                .gap(8.0)
                // It has the keyboard, so that a second press of the key that asked says no.
                .child(opened(cancel, "connect-sign-out-cancel"))
                .child(confirm),
        );
    let stops = vec!["connect-sign-out-cancel", "connect-sign-out-confirm"];
    crate::keys::holds_tab(question, "connect-sign-out-question", stops)
}

fn nothing(look: &Look, title: &str, words: &str) -> El {
    col()
        .key("connect-nothing")
        .px(16.0)
        .py(20.0)
        .gap(4.0)
        .items_center()
        .child(
            text(title.to_owned())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap(),
        )
        .child(small(look, words))
}

/// With more tunnels than this, one part for each is too thin to see (`MAX_SEGMENTS`).
const PARTS: usize = 10;

/// "2 of 5 tunnels in use", with one part of the bar for each. The service says how many there are.
pub(crate) fn meter(look: &Look, used: usize, limit: usize) -> El {
    let words = format!("{used} of {limit} tunnels in use");
    let full = used >= limit;
    let ink = if full { look.waiting } else { look.text };
    // A bar for many is cut into ten all the same, and one that is used is always seen.
    let (parts, filled) = if limit > PARTS {
        (PARTS, (used * PARTS).div_ceil(limit))
    } else {
        (limit, used)
    };
    let parts = (0..parts).map(|at| {
        let ink = if at < filled { ink } else { look.line };
        el().grow(1.0).h(6.0).radius(3.0).fill(ink)
    });
    col()
        .key("connect-tunnels")
        .role("meter")
        .label(words.clone())
        .max_w(384.0)
        .gap(6.0)
        .child(text(words).font(TINY).color(ink))
        .child(row().gap(4.0).children(parts))
}

fn registered(look: &Look, app: &App, listed: &Listed) -> El {
    let id = listed.linked.environment_id.clone();
    let label = listed.label().to_owned();
    let linked = listed.linked.linked_at.map_or_else(
        || "Linked".to_owned(),
        |at| format!("Linked {}", time::day(at)),
    );
    let way = if listed.linked.tunnel {
        "Managed tunnel".to_owned()
    } else {
        listed.linked.origin.clone()
    };
    let asked = app.connect.asked_out.as_deref() == Some(&*id);
    let going = app.connect.going_out.as_deref() == Some(&*id);
    let ask = {
        let id = id.clone();
        button(
            look,
            format!("connect-deregister:{id}"),
            "Deregister",
            format!("Deregister {label}"),
            Variant::Secondary,
            move |app, _| app.ask_to_deregister(Some(&id)),
        )
    };
    let question = asked.then(|| question(look, &id, &label, going));
    let without = app.without_connect(&id);
    let without = without.map(|words| small(look, words).key(format!("connect-without:{id}")));
    col()
        .key(format!("connect-registered:{id}"))
        .role("listitem")
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .child(
            row()
                .gap(12.0)
                .items_center()
                .child(icon(&icons::SERVER, 16.0).color(look.muted))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(3.0)
                        .child(text(label).font(SMALL_MEDIUM).color(look.text).truncate())
                        .child(small(look, format!("{linked} · {way}"))),
                )
                .children((!asked).then_some(ask)),
        )
        .children(without)
        .children(question)
}

fn question(look: &Look, id: &str, label: &str, going: bool) -> El {
    let id = id.to_owned();
    let confirm = Button::new(if going {
        "Deregistering…"
    } else {
        "Deregister"
    })
    .variant(Variant::DestructiveOutline)
    .size(Size::Micro)
    .disabled(going)
    .build(look.paint())
    // A question that closes above moves this one under the pointer.
    .on_press(crate::keys::meant(move |app: &mut App, _: &mut Tx| {
        app.deregister(&id);
    }))
    .key("connect-deregister-confirm")
    .press_on_return();
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .disabled(going)
        .build(look.paint())
        .on_press(|app: &mut App, _: &mut Tx| app.ask_to_deregister(None))
        .key("connect-deregister-cancel")
        .press_on_return();
    let question = col()
        .key("connect-deregister-question")
        .role("alertdialog")
        .label("Deregister server")
        .on_escape(|app: &mut App, _: &mut Tx| app.ask_to_deregister(None))
        .padding(12.0)
        .gap(8.0)
        .radius(8.0)
        .fill(look.raised)
        .child(
            text("Deregister server")
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap(),
        )
        .child(small(
            look,
            format!("“{label}” will be removed from this account."),
        ))
        .child(small(
            look,
            "Talia Connect access will be revoked, any managed tunnel will be removed, and a host space will become available. It leaves this app too, unless it has a connection of its own here. Local connections on your devices are not changed.",
        ))
        .child(
            row()
                .gap(8.0)
                // It has the keyboard, so that a second press of the key that asked says no.
                .child(opened(cancel, "connect-deregister-cancel"))
                .child(confirm),
        );
    let stops = vec!["connect-deregister-cancel", "connect-deregister-confirm"];
    crate::keys::holds_tab(question, "connect-deregister-question", stops)
}
