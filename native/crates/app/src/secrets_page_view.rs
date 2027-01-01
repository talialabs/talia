//! Settings, Secrets: the secret providers of the environment, the dialog that adds or edits one
//! and the question before one is removed.

use rune::{El, ScrollSpec, TextEdit, Tx, col, icon, row, text};
use rune_kit::{ButtonVariant, TextInput};
use talia_native_client::secrets_page::Provider;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::opened::opened;
use crate::preferences_view::marked;
use crate::settings_page::card;
use crate::sign_in_view::{alert, button, over_window, words};
use crate::tools_view::{about, saying};
use talia_native_parts::group::Group;

pub(crate) fn page(look: &Look, main: &Main) -> El {
    let section = col().key("secrets-page").gap(10.0);
    let config = main.server_config();
    if !config.loaded() {
        return section.child(words(
            look,
            "Connect an environment to manage the secret providers its provider variables read \
             from.",
        ));
    }
    if !talia_native_client::secrets_page::managed(config.value()) {
        return section.child(words(
            look,
            format!(
                "Update talia on {} to manage its secret providers.",
                environment(main)
            ),
        ));
    }
    let editable = main.changes_secrets();
    let add = editable.then(|| {
        button(
            look,
            "secret-add",
            "Add provider",
            ButtonVariant::Neutral,
            false,
            |main| main.open_secret_provider(None),
        )
    });
    let providers = main.secret_providers();
    let mut rows: Vec<El> = providers
        .iter()
        .map(|one| listed(look, main, one, editable))
        .collect();
    if rows.is_empty() {
        let empty = "Add a 1Password account, then pick it as the source of a provider variable.";
        rows.push(
            saying(
                look,
                "No secret providers configured.",
                Some(about(look, empty)),
                None,
            )
            .key("no-secret-providers"),
        );
    }
    let list = marked(look, main, "secret-providers", card(look, rows));
    let list = Group::new("Secret providers", list).actions(add);
    // The whole group: who may not change secrets has no button that a search could lead to.
    let list = list.build(look.paint());
    section.child(marked(look, main, "secret-providers-add", list))
}

fn environment(main: &Main) -> String {
    let label = &main.server_config().value()["environment"]["label"];
    label.as_str().unwrap_or("this server").to_owned()
}

fn listed(look: &Look, main: &Main, one: &Provider, editable: bool) -> El {
    let known = one.account.is_some();
    let under = match &one.account {
        Some(account) => col()
            .gap(2.0)
            .items_start()
            .child(about(look, "1Password"))
            .child(hidden(look, main, &one.id, account)),
        None => about(look, &format!("Unsupported provider ({})", one.kind)),
    };
    let naming = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(10.0)
        .items_center()
        .children(known.then(|| icon(&icons::KEY, 16.0).color(look.muted)))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(text(one.label.clone()).font(TITLE).color(look.text).wrap())
                .child(under),
        );
    // Plain, as in the web app: neither is the one thing to do here. Removing asks first.
    let controls = editable.then(|| {
        let edit = known.then(|| {
            let id = one.id.clone();
            button(
                look,
                &format!("secret-edit-{}", one.id),
                "Edit",
                ButtonVariant::Ghost,
                false,
                move |main| main.open_secret_provider(Some(&id)),
            )
        });
        let id = one.id.clone();
        row()
            .key("controls")
            .gap(6.0)
            .items_center()
            .children(edit)
            .child(button(
                look,
                &format!("secret-remove-{}", one.id),
                "Remove",
                ButtonVariant::Ghost,
                false,
                move |main| main.ask_remove_secret_provider(&id),
            ))
    });
    row()
        .key(format!("secret-provider-{}", one.id))
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(naming)
        .children(controls)
}

/// The account, hidden until it is pressed.
fn hidden(look: &Look, main: &Main, id: &str, account: &str) -> El {
    let shown = main.secret_account_shown(id);
    let words = if shown {
        account
    } else {
        "••••••••••••"
    };
    let help = if shown {
        "Click to hide account"
    } else {
        "Click to reveal account"
    };
    let id = id.to_owned();
    row()
        .key(format!("secret-account-{id}"))
        .role("button")
        .focusable(true)
        .label("Toggle account visibility")
        .help(help)
        .checked(shown)
        .radius(5.0)
        .hover_fill(look.hover)
        .child(
            text(words.to_owned())
                .font(SMALL)
                .color(look.muted)
                .truncate(),
        )
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.show_secret_account(&id);
            }
        })
}

/// The dialog and the question, over the whole window.
pub(crate) fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Vec<El> {
    let mut all = Vec::new();
    all.extend(editor_dialog(look, main, window));
    all.extend(removal_dialog(look, main, window));
    all
}

fn title(look: &Look, words_: String) -> El {
    text(words_)
        .role("heading")
        .font(TITLE)
        .color(look.title)
        .wrap()
}

/// An edit of one field of the dialog, or nowhere when it is gone.
fn edited(account: bool) -> impl Fn(&mut App) -> &mut TextEdit + 'static {
    move |app: &mut App| {
        app.field(|main| {
            let editor = main.secret_editor_mut()?;
            Some(if account {
                &mut editor.account
            } else {
                &mut editor.name
            })
        })
    }
}

struct Field<'a> {
    account: bool,
    key: &'a str,
    label: &'a str,
    placeholder: &'a str,
}

fn field(look: &Look, edit: &TextEdit, one: &Field, wrong: Option<&str>) -> El {
    let input = TextInput::new(edit)
        .label(one.label)
        .placeholder(one.placeholder)
        .width(None)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_secret_provider();
            }
        })
        .on_edit(edited(one.account))
        .build(&look.kit)
        .key(one.key.to_owned());
    let input = if one.account {
        input
    } else {
        opened(input, one.key.to_owned())
    };
    col()
        .key(format!("{}-field", one.key))
        .gap(5.0)
        .child(
            text(one.label.to_owned())
                .font(SMALL_MEDIUM)
                .color(look.text),
        )
        .child(input)
        .children(wrong.map(|words_| {
            text(words_.to_owned())
                .key("problem")
                .role("alert")
                .font(TINY)
                .color(look.failed)
                .wrap()
        }))
}

fn editor_dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let editor = main.secret_editor().filter(|_| main.changes_secrets())?;
    let adding = editor.editing.is_none();
    let issues = main.secret_provider_issues();
    let heading_ = if adding {
        "Add a 1Password provider".to_owned()
    } else {
        format!("Edit {}", editor.was)
    };
    let name = Field {
        account: false,
        key: "secret-name",
        label: "Name",
        placeholder: "Personal",
    };
    let account = Field {
        account: true,
        key: "secret-account",
        label: "Account",
        placeholder: "my.1password.com",
    };
    let wrong = issues.name.is_some() || issues.account.is_some();
    let save = button(
        look,
        "secret-save",
        if adding {
            "Add provider"
        } else {
            "Save changes"
        },
        ButtonVariant::Contrast,
        wrong || editor.saving,
        Main::save_secret_provider,
    );
    let content = col()
        .gap(12.0)
        .child(title(look, heading_))
        .child(words(
            look,
            format!(
                "Provider variables on {} can read values from it by name. Values are read with \
                 the op CLI on that server when a provider starts.",
                environment(main)
            ),
        ))
        .child(field(look, &editor.name, &name, issues.name))
        .child(field(look, &editor.account, &account, issues.account))
        .child(
            text(
                "The account shorthand, sign-in address without https://, or ID that op account \
                 list shows.",
            )
            .font(TINY)
            .color(look.muted)
            .wrap(),
        )
        .children(editor.failure.as_deref().map(|why| alert(look, why)))
        .child(
            row()
                .key("buttons")
                .gap(8.0)
                .justify_end()
                .child(button(
                    look,
                    "secret-cancel",
                    "Cancel",
                    ButtonVariant::Neutral,
                    false,
                    Main::close_secret_provider,
                ))
                .child(save),
        );
    Some(over_window(
        look,
        "Secret provider",
        440.0_f32.min(window.0 - 32.0),
        Main::close_secret_provider,
        content,
    ))
}

fn removal_dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let id = main.secret_removal().filter(|_| main.changes_secrets())?;
    let label = main
        .secret_providers()
        .into_iter()
        .find(|one| one.id == id)?
        .label;
    let uses = main.secret_uses(id);
    let said = if uses.is_empty() {
        format!("Nothing reads from {label}. The secrets themselves are untouched.")
    } else {
        format!("These read from {label} and will be unset. The secrets themselves are untouched.")
    };
    let list = (!uses.is_empty()).then(|| {
        col()
            .key("secret-uses")
            .role("list")
            .max_h(192.0_f32.min(window.1 / 2.0))
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .gap(2.0)
            .children(uses.into_iter().enumerate().map(|(at, one)| {
                row()
                    .key(format!("secret-use-{at}"))
                    .role("listitem")
                    .gap(8.0)
                    .child(text("•").font(SMALL).color(look.muted))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(text(one).font(SMALL.lh(18.0)).color(look.text).wrap()),
                    )
            }))
    });
    let content = col()
        .gap(10.0)
        .child(title(look, format!("Remove {label}?")))
        .child(words(look, said))
        .children(list)
        .child(
            row()
                .key("buttons")
                .gap(8.0)
                .justify_end()
                .child(
                    button(
                        look,
                        "secret-remove-no",
                        "Cancel",
                        ButtonVariant::Neutral,
                        false,
                        Main::keep_secret_provider,
                    )
                    .autofocus(),
                )
                .child(button(
                    look,
                    "secret-remove-yes",
                    "Remove provider",
                    ButtonVariant::Danger,
                    false,
                    Main::remove_secret_provider,
                )),
        );
    Some(over_window(
        look,
        "Remove secret provider",
        440.0_f32.min(window.0 - 32.0),
        Main::keep_secret_provider,
        content,
    ))
}
