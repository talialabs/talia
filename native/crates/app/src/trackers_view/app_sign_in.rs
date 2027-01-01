//! The card of the GitHub App's sign-in, in GitHub's settings: offered, waiting for the code to be
//! typed on GitHub, signed in, or failed.

use rune::{El, Tx, WakeKey, col, el, icon, row, text};
use talia_native_client::app_sign_in::{self, APP_NAME, Prompt};
use talia_native_client::trackers::{self, Tool};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use super::link;
use crate::app::notices::Notice;
use crate::app::trackers::app_sign_in::Step;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::sign_in_view::{alert, button, words};

/// Wakes the window when a "Copied" is over.
const COPIED: WakeKey = WakeKey::new(173);

/// The card, and the line under it that leads to the other credentials.
pub(super) fn part(look: &Look, main: &Main, github: &Tool) -> El {
    let rule = || el().grow(1.0).h(1.0).fill(look.line);
    let divider = row()
        .gap(12.0)
        .items_center()
        .child(rule())
        .child(
            text("Or use your own credentials")
                .font(TINY)
                .color(look.faint),
        )
        .child(rule());
    col()
        .key("app-sign-in-part")
        .px(16.0)
        .pb(14.0)
        .gap(12.0)
        .child(card(look, main, github))
        .child(divider)
}

fn card(look: &Look, main: &Main, github: &Tool) -> El {
    let signed = main.app_signed_in();
    let step = main.app_sign_in();
    let waiting = match step {
        Step::Waiting(prompt) if !signed => Some(prompt),
        _ => None,
    };
    let failed = match step {
        Step::Failed(why) if !signed => Some(why.as_str()),
        _ => None,
    };
    let off = !main.may_write_tokens();
    let (about, action) = if signed {
        let sign_out = button(
            look,
            "app-sign-out",
            "Sign out",
            Variant::Secondary,
            off,
            Main::app_sign_out,
        );
        (signed_in_as(look, main, github), sign_out)
    } else if waiting.is_some() {
        let cancel = button(
            look,
            "app-cancel",
            "Cancel",
            Variant::Ghost,
            false,
            Main::cancel_app_sign_in,
        );
        let about = words(look, "Approve the app on GitHub to finish signing in.");
        (about, cancel)
    } else {
        let starting = *step == Step::Starting;
        let label = if failed.is_some() {
            "Try again"
        } else {
            "Sign in with GitHub"
        };
        let sign_in = button(
            look,
            "app-sign-in",
            label,
            Variant::Default,
            off || starting,
            Main::start_app_sign_in,
        );
        let spinner = starting.then(|| look.spinner(14.0, look.muted));
        let action = row()
            .gap(8.0)
            .items_center()
            .children(spinner.map(|spinner| spinner.key("app-starting")))
            .child(sign_in);
        let about = "A far higher GitHub API rate limit than a personal token or gh login.";
        (words(look, about), action)
    };
    let name = row()
        .gap(6.0)
        .items_center()
        .children(signed.then(|| icon(&icons::CIRCLE_CHECK, 14.0).color(look.done)))
        .child(text(APP_NAME).font(TITLE).color(look.text));
    let head = row()
        .key("app-head")
        .padding(12.0)
        .gap(12.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).gap(3.0).child(name).child(about))
        .child(action);
    let edge = if failed.is_some() {
        look.failed
    } else {
        look.line
    };
    col()
        .key("app-sign-in-card")
        .radius(values::CARD)
        .border(1.0, edge)
        .fill(look.raised)
        .child(head)
        .children(waiting.map(|prompt| approval(look, main, prompt)))
        .children(signed.then(|| reach(look)))
        .children(failed.map(|why| {
            col()
                .key("app-failed")
                .px(12.0)
                .pb(10.0)
                .child(alert(look, why))
        }))
}

/// Who is signed in: hidden until it is asked for. A saved token goes before the sign-in.
fn signed_in_as(look: &Look, main: &Main, github: &Tool) -> El {
    let tokens = trackers::saved_hosts(main.server_config().settings(), "github");
    if tokens.iter().any(|host| host == app_sign_in::HOST) {
        let about = "Signed in, but the token saved below is used while it can be read.";
        return words(look, about);
    }
    let Some(account) = &github.account else {
        return words(look, "Signed in");
    };
    let shown = main.app_account_shown();
    let account = if shown {
        account.as_str()
    } else {
        "••••••"
    };
    let label = if shown {
        "Hide account"
    } else {
        "Show account"
    };
    row()
        .key("app-account")
        .gap(6.0)
        .items_center()
        .child(words(look, "Signed in as"))
        .child(text(account.to_owned()).font(SMALL).color(look.text))
        .child(button(
            look,
            "app-show-account",
            label,
            Variant::Ghost,
            false,
            move |main| main.show_app_account(!shown),
        ))
}

/// The code, one box per character, as GitHub prints it.
fn code(look: &Look, code: &str) -> El {
    let cells = code.chars().map(|one| {
        if one == '-' {
            return row().px(2.0).child(text("–").font(TITLE).color(look.muted));
        }
        row()
            .w(30.0)
            .h(38.0)
            .radius(6.0)
            .border(1.0, look.line)
            .fill(look.panel)
            .items_center()
            .justify_center()
            .child(text(one.to_string()).font(TITLE).color(look.title))
    });
    row()
        .key("app-code")
        .label(format!("Code {code}"))
        .gap(4.0)
        .items_center()
        .children(cells.collect::<Vec<_>>())
}

/// The code to type, the way to GitHub and until when it holds.
fn approval(look: &Look, main: &Main, prompt: &Prompt) -> El {
    let label = if main.app_code_copied() {
        "Copied"
    } else {
        "Copy code"
    };
    let copied = prompt.code.clone();
    let copy = Button::new(label)
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| copy_code(app, tx, &copied))
        .key("app-copy");
    let (copied, page) = (prompt.code.clone(), prompt.page.clone());
    let open = Button::new("Copy code & open GitHub")
        .variant(Variant::Default)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            copy_code(app, tx, &copied);
            if tx.open_url(&page).is_err()
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(page.clone()));
            }
        })
        .key("app-open");
    let until = format!(
        "Waiting for approval · code expires at {}",
        prompt.expires_at()
    );
    col()
        .key("app-approval")
        .padding(12.0)
        .gap(10.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .flex_wrap()
                .child(code(look, &prompt.code))
                .child(copy),
        )
        .child(row().child(open))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(el().w(6.0).h(6.0).radius(3.0).fill(look.waiting))
                .child(text(until).font(TINY).color(look.muted)),
        )
}

fn copy_code(app: &mut App, tx: &mut Tx, code: &str) {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        tx.copy(code.to_owned());
        let until = main.app_code_was_copied(now);
        tx.wake_at_unix_key(COPIED, until);
    }
}

/// Under a session: what it reaches, and where that is changed.
fn reach(look: &Look) -> El {
    let about = "Reaches repositories in accounts and organizations that installed the app.";
    col()
        .key("app-reach")
        .px(12.0)
        .pb(8.0)
        .gap(4.0)
        .child(words(look, about))
        .child(
            row()
                .gap(8.0)
                .child(link(
                    look,
                    "app-install",
                    "Install on an organization",
                    app_sign_in::INSTALL_URL.to_owned(),
                ))
                .child(link(
                    look,
                    "app-manage",
                    "Manage on GitHub",
                    app_sign_in::REVOKE_URL.to_owned(),
                )),
        )
}
