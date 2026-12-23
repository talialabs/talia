//! The dialog that publishes the open folder to a code host.

use rune::{El, TextEdit, Tx, col, icon, row, text};
use rune_kit::{ButtonVariant, TextInput};
use talia_native_client::starts::publish::{self, Published};

use super::approval::middle;
use super::over;
use super::pull::button;
use crate::app::starts::publish::{Dialog, Shown};
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::{composer, icons};

fn close(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.close_publish();
        composer::focus(main, tx);
    }
}

fn open_dialog(app: &mut App) -> Option<&mut Dialog> {
    match &mut app.screen {
        Screen::Main(main) => main.publish_form(),
        Screen::Pairing(_) => None,
    }
}

fn change(press: fn(&mut Dialog)) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app: &mut App, _: &mut Tx| {
        if let Some(dialog) = open_dialog(app) {
            press(dialog);
        }
    }
}

fn field(
    look: &Look,
    key: &str,
    label: &str,
    hint: &str,
    value: &TextEdit,
    running: bool,
    edited: fn(&mut App) -> &mut TextEdit,
) -> El {
    let input = TextInput::new(value)
        .label(label.to_owned())
        .placeholder(hint.to_owned())
        .width(None)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.publish_repository();
            }
        })
        .on_edit(edited)
        .build(&look.kit)
        .key(key.to_owned())
        .disabled(running);
    col()
        .key(format!("{key}-field"))
        .gap(4.0)
        .grow(1.0)
        .min_w(0.0)
        .child(text(label.to_owned()).font(TINY).color(look.muted))
        .child(input)
}

fn owner(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.publish_form() {
            Some(dialog) => {
                dialog.owner_typed = true;
                &mut dialog.owner
            }
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn name(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.publish_form() {
            Some(dialog) => &mut dialog.name,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn remote(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.publish_form() {
            Some(dialog) => &mut dialog.remote,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn label(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(TINY).color(look.muted)
}

/// One of two choices side by side.
fn either(
    look: &Look,
    key: &str,
    words: &str,
    on: bool,
    running: bool,
    press: fn(&mut Dialog),
) -> El {
    button(
        look,
        key,
        words,
        ButtonVariant::Neutral,
        running,
        change(press),
    )
    .checked(on)
}

fn tiles(look: &Look, main: &Main, shown: &Shown) -> El {
    let settings = &main.server_config().value()["settings"];
    let hosts = main.starts.making.hosts.as_ref();
    let tiles: Vec<El> = publish::tiles(settings)
        .into_iter()
        .map(|host| {
            let why = match hosts {
                Some(hosts) => publish::not_ready(hosts, host),
                None => Some("Looking for code hosts\u{2026}".to_owned()),
            };
            // A tile that cannot be used is quiet, and says on a press what is missing.
            let variant = if why.is_some() {
                ButtonVariant::Ghost
            } else {
                ButtonVariant::Neutral
            };
            let tile = button(
                look,
                &format!("publish-host:{}", host.kind),
                publish::tile_label(host),
                variant,
                shown.running,
                move |app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.publish_on(host);
                    }
                },
            )
            .checked(shown.ready && shown.host == host);
            match why {
                Some(why) => tile.help(why),
                None => tile,
            }
        })
        .collect();
    // Four to a line.
    let mut lines = col()
        .key("publish-provider")
        .role("group")
        .label("Provider")
        .gap(6.0);
    let mut tiles = tiles.into_iter().peekable();
    let mut at = 0;
    while tiles.peek().is_some() {
        let line = row().key(format!("publish-line:{at}")).gap(6.0);
        lines = lines.child(line.children(tiles.by_ref().take(4)));
        at += 1;
    }
    lines
}

fn form(look: &Look, main: &Main, dialog: &Dialog, shown: &Shown) -> Vec<El> {
    let names = row()
        .key("publish-names")
        .gap(8.0)
        .items_end()
        .child(field(
            look,
            "publish-owner",
            &publish::owner_label(shown.host),
            "owner",
            &dialog.owner,
            shown.running,
            owner,
        ))
        .child(field(
            look,
            "publish-name",
            "Repository",
            "repository",
            &dialog.name,
            shown.running,
            name,
        ));
    let visibility = row()
        .key("publish-visibility")
        .gap(6.0)
        .items_center()
        .child(label(look, "Visibility"))
        .child(either(
            look,
            "publish-private",
            "Private",
            !dialog.public,
            shown.running,
            |one| {
                one.public = false;
            },
        ))
        .child(either(
            look,
            "publish-public",
            "Public",
            dialog.public,
            shown.running,
            |one| {
                one.public = true;
            },
        ));
    let seen = if dialog.public {
        "Anyone on the web can see it."
    } else {
        "Only invited people can see it."
    };
    let protocol = row()
        .key("publish-protocol")
        .gap(6.0)
        .items_center()
        .child(label(look, "Remote"))
        .child(either(
            look,
            "publish-ssh",
            "SSH",
            !dialog.https,
            shown.running,
            |one| {
                one.https = false;
            },
        ))
        .child(either(
            look,
            "publish-https",
            "HTTPS",
            dialog.https,
            shown.running,
            |one| {
                one.https = true;
            },
        ))
        .child(
            button(
                look,
                "publish-advanced",
                "Advanced",
                ButtonVariant::Ghost,
                false,
                change(|one| one.advanced = !one.advanced),
            )
            .expanded(dialog.advanced),
        );
    let mut rows = vec![
        col().key("publish-said").child(
            text("Pick where to host it, then point us at a repo to push to.")
                .font(SMALL)
                .color(look.muted)
                .wrap(),
        ),
        tiles(look, main, shown),
        names,
    ];
    if let Some(machine) = &shown.machine {
        let line = format!("{machine}/");
        rows.push(
            col()
                .key("publish-machine")
                .child(text(line).font(TINY).color(look.muted).truncate()),
        );
    }
    rows.push(visibility);
    rows.push(
        col()
            .key("publish-seen")
            .child(text(seen).font(TINY).color(look.muted)),
    );
    rows.push(protocol);
    if dialog.advanced {
        rows.push(field(
            look,
            "publish-remote",
            "Remote name",
            "origin",
            &dialog.remote,
            shown.running,
            remote,
        ));
    }
    if let Some(failure) = dialog.error.as_ref().filter(|_| !shown.running) {
        let (title, why) = (failure.title, failure.why.clone());
        rows.push(
            col()
                .key("publish-error")
                .role("alert")
                .label(format!("{title}. {why}"))
                .gap(2.0)
                .child(text(title).font(SMALL_MEDIUM).color(look.failed))
                .child(text(why).font(TINY).color(look.failed).wrap()),
        );
    }
    let words = if shown.running {
        "Publishing..."
    } else {
        "Publish"
    };
    rows.push(
        row()
            .key("publish-buttons")
            .gap(8.0)
            .justify_end()
            .child(button(
                look,
                "publish-cancel",
                "Cancel",
                ButtonVariant::Neutral,
                false,
                close,
            ))
            .child(button(
                look,
                "publish-go",
                words,
                ButtonVariant::Contrast,
                !shown.can,
                |app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.publish_repository();
                    }
                },
            )),
    );
    rows
}

fn finished(look: &Look, done: &Published) -> Vec<El> {
    let url = done.url.clone();
    let open = button(
        look,
        "publish-open",
        &format!("Open on {}", done.host),
        ButtonVariant::Neutral,
        false,
        move |app: &mut App, tx: &mut Tx| {
            let page = url.starts_with("http://") || url.starts_with("https://");
            if !(page && tx.open_url(&url).is_ok())
                && let Some(main) = app.main_mut()
            {
                main.notify(
                    crate::app::notices::Notice::error("Unable to open link").text(url.clone()),
                );
            }
        },
    );
    vec![
        col()
            .key("publish-done")
            .role("status")
            .label(format!("{} {}", done.said(), done.name))
            .gap(6.0)
            .child(text(done.said()).font(SMALL).color(look.muted).wrap())
            .child(
                text(done.name.clone())
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .wrap(),
            ),
        row()
            .key("publish-done-buttons")
            .gap(8.0)
            .justify_end()
            .child(open)
            .child(button(
                look,
                "publish-finish",
                "Done",
                ButtonVariant::Contrast,
                false,
                close,
            )),
    ]
}

/// The open dialog, over the window.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, high: f32, layer: &mut Vec<El>) {
    let (Some(dialog), Some(shown)) = (&main.starts.publishing.dialog, main.publish_shown()) else {
        return;
    };
    let look = &app.look(dark);
    let (title, mut rows) = match &dialog.done {
        Some(done) => (done.title(), finished(look, done)),
        None => ("Publish repository", form(look, main, dialog, &shown)),
    };
    // The last row is the buttons: they stay, and what is above them can scroll.
    let buttons = rows.pop();
    let card = col()
        .key("publish-dialog")
        .role("dialog")
        .label(title)
        .w(520.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_publish();
            }
        })
        .child(
            row()
                .key("publish-head")
                .gap(8.0)
                .items_center()
                .child(icon(&icons::PUSH_CLOUD, 16.0).color(look.text))
                .child(text(title).font(TITLE).color(look.text)),
        )
        .child(middle(look, "publish-body", high - 180.0).children(rows))
        .children(buttons);
    layer.push(over("publish-scrim", card));
}
