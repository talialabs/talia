//! A Codex that the server installs: the fields of what runs, on its provider's page, and the
//! dialog that adds a ChatGPT account. The "ChatGPT account" card is with the other sign-ins.

use rune::{El, TextEdit, Tx, col, el, row, text};
use rune_kit::{ButtonVariant, TextInput};

use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TITLE};
use crate::providers_view::{line, several_accounts};
use crate::sign_in_view::{self, alert, button, over_window, strong, words};

/// What runs, for the "Runtime" section: chosen by the server, so only shown.
pub(crate) fn runtime(look: &Look, main: &Main, id: &str) -> Vec<El> {
    let install = main.codex_install(id);
    let paths = main.codex_paths(id);
    let path = install.and_then(|one| one.path.clone()).unwrap_or_default();
    let unread = main.codex_setup_problem().is_some() && install.is_none();
    let binary = if unread {
        "Could not read runtime path"
    } else {
        "Not installed"
    };
    let (home, shadow) = match &paths {
        Some((home, shadow)) => (home.clone(), shadow.clone()),
        None => (String::new(), None),
    };
    let none = if paths.is_some() {
        "Not used"
    } else {
        "Unavailable"
    };
    let about = if shadow.is_some() {
        "Account-specific home sharing the Codex state above."
    } else {
        "This instance uses the shared Codex home directly."
    };
    let field = |key: &str, label: &str, value: String, placeholder: &str| {
        TextInput::new(&TextEdit::new(&value))
            .label(label)
            .placeholder(placeholder.to_owned())
            .width(None)
            .height(30.0)
            .text_style(SMALL)
            .disabled(true)
            .build(&look.kit)
            .key(key.to_owned())
    };
    vec![
        line(
            look,
            "Binary path",
            "Selected by talia.",
            field("codex-binary-path", "Codex binary path", path, binary),
        ),
        line(
            look,
            "CODEX_HOME path",
            "Shared Codex config, sessions, and state.",
            field("codex-home-path", "Codex home path", home, "Unavailable"),
        ),
        line(
            look,
            "Shadow home path",
            about,
            field(
                "codex-shadow-path",
                "Codex shadow home path",
                shadow.unwrap_or_default(),
                none,
            ),
        ),
    ]
}

/// The dialog that adds a ChatGPT account. It makes way for the sign-in's own dialog.
pub(crate) fn dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let account = main.codex_account()?;
    if main.sign_in_dialog().is_some() || main.account_picker().is_some() {
        return None;
    }
    let made = account.instance.as_deref();
    let typed = account.name.text.trim();
    let title = if made.is_some() {
        format!("ChatGPT - {typed}")
    } else {
        "Add ChatGPT account".to_owned()
    };
    let mut body = col().gap(14.0).child(strong(look, title)).child(words(
        look,
        "Each account has its own Codex instance and sign-in. Choose the other account on the \
             sign-in page.",
    ));
    body = match made {
        None => {
            let input = TextInput::new(&account.name)
                .label("Account name")
                .placeholder("e.g. Personal or Work")
                .width(None)
                .disabled(account.pending)
                .on_submit(|app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.create_codex_account();
                    }
                })
                .on_edit(|app: &mut App| match &mut app.screen {
                    Screen::Main(main) => match main.codex_account_name_mut() {
                        Some(edit) => edit,
                        None => &mut app.nowhere,
                    },
                    Screen::Pairing(_) => &mut app.nowhere,
                })
                .build(&look.kit)
                .key("codex-account-name");
            let name = col()
                .gap(4.0)
                .child(text("Account name").font(SMALL_MEDIUM).color(look.text))
                .child(input)
                .child(words(look, "Shown in the provider list and model picker."));
            body.child(name)
                .children(several_accounts(look, main, "codex"))
        }
        Some(id) => body.child(sign_in_view::account(look, main, id).unwrap_or_else(|| {
            col()
                .key("codex-account-preparing")
                .gap(2.0)
                .child(text("Codex runtime").font(TITLE).color(look.text))
                .child(words(look, "Preparing managed setup."))
        })),
    };
    let problem = account.error.as_deref();
    body = body.children(problem.map(|problem| alert(look, problem).key("codex-account-problem")));
    // Its key keeps the buttons in their place once a refusal comes to stand before them.
    let mut footer = row()
        .key("codex-account-actions")
        .gap(8.0)
        .child(el().grow(1.0));
    footer = if made.is_some() {
        footer.child(button(
            look,
            "codex-account-later",
            "Finish later",
            ButtonVariant::Neutral,
            false,
            Main::close_codex_account,
        ))
    } else {
        let add = if account.pending {
            "Adding account..."
        } else {
            "Continue"
        };
        footer
            .child(button(
                look,
                "codex-account-cancel",
                "Cancel",
                ButtonVariant::Ghost,
                account.pending,
                Main::close_codex_account,
            ))
            .child(button(
                look,
                "codex-account-add",
                add,
                ButtonVariant::Contrast,
                account.pending || typed.is_empty(),
                Main::create_codex_account,
            ))
    };
    Some(over_window(
        look,
        "Add ChatGPT account",
        460.0_f32.min(window.0 - 40.0),
        Main::close_codex_account,
        body.child(footer),
    ))
}
