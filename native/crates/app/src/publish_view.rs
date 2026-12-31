//! "Publish repository" (`PublishRepositoryDialog.tsx`): where to host it, its name, who can see it,
//! and the place said before the press.

use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, el, row, text};
use rune_kit::{SegmentedControl, TextInput};
use talia_native_client::publish::Published;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::dialog::Dialog as Shared;

use crate::app::publish::{Dialog, Field};
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::starts_view::foot;

/// `max-w-xl`.
const WIDE: f32 = 576.0;

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn field_of(app: &mut App, field: Field) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match &mut main.publish.dialog {
            Some(dialog) => match field {
                Field::Owner => &mut dialog.owner,
                Field::Name => &mut dialog.name,
                Field::Remote => &mut dialog.remote,
            },
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn owner(app: &mut App) -> &mut TextEdit {
    field_of(app, Field::Owner)
}

fn name(app: &mut App) -> &mut TextEdit {
    field_of(app, Field::Name)
}

fn remote(app: &mut App) -> &mut TextEdit {
    field_of(app, Field::Remote)
}

/// Return publishes, as the button does.
fn submits(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key != Key::Enter {
        return false;
    }
    // A Return that is still held from before publishes nothing.
    if !tx.key_repeat() {
        act(app, Main::submit_publish);
    }
    true
}

fn said(words: impl Into<String>, color: Color) -> El {
    text(words.into()).font(TINY.lh(16.0)).color(color).wrap()
}

fn labelled(look: &Look, key: &str, label: &str, under: El) -> El {
    col()
        .key(key.to_owned())
        .gap(6.0)
        .min_w(0.0)
        .child(text(label.to_owned()).font(TINY_MEDIUM).color(look.muted))
        .child(under)
}

/// One of two choices in a line, which is as wide as its two words at least.
fn choice(part: El) -> El {
    part.grow(1.0).flex_basis(0.0).min_w(232.0)
}

fn input(look: &Look, key: &str, label: &str, edit: &TextEdit, field: Field) -> El {
    let shown = TextInput::new(edit)
        .label(label.to_owned())
        .width(None)
        .text_style(SMALL.mono());
    let shown = match field {
        Field::Owner => shown.placeholder("owner").on_edit(owner),
        Field::Name => shown.placeholder("repository").on_edit(name),
        Field::Remote => shown.placeholder("origin").on_edit(remote),
    };
    let built = shown
        .on_change(move |app: &mut App, _: &mut Tx| act(app, |main| main.publish_typed(field)))
        .build(&look.kit)
        .key(key.to_owned());
    match field {
        Field::Name | Field::Owner => built.on_key_preview(submits),
        Field::Remote => built,
    }
}

fn tiles(look: &Look, main: &Main) -> El {
    let chosen = main.publish_host();
    let running = main.publishing().is_some();
    let tiles = main.publish_offered().into_iter().map(|host| {
        let why = main.publish_not_ready(host.kind);
        let on = host == chosen && why.is_none();
        let kind = host.kind;
        let tile = el()
            .key(format!("publish-host:{kind}"))
            .role("radio")
            .label(host.label)
            .checked(on)
            .disabled(running)
            .h(34.0)
            .px(12.0)
            .radius(8.0)
            .center()
            .border(1.0, if on { look.text } else { look.line })
            .child(text(host.tile).font(TINY_MEDIUM).color(if why.is_some() {
                look.faint
            } else {
                look.text
            }));
        match why {
            Some(why) if main.publish_sets_up() => tile
                .focusable(true)
                .hover_fill(look.hover)
                .help(why)
                .on_press(|app: &mut App| act(app, Main::publish_set_up)),
            Some(why) => tile.aria_disabled(true).help(why),
            None => tile
                .focusable(true)
                .hover_fill(look.hover)
                .on_press(move |app: &mut App| act(app, |main| main.publish_choose(kind))),
        }
    });
    row()
        .role("radiogroup")
        .label("Provider")
        .flex_wrap()
        .gap(6.0)
        .children(tiles)
}

fn form(look: &Look, main: &Main, dialog: &Dialog) -> Vec<El> {
    let host = main.publish_host();
    let pending = main.publishing();
    let why = main.publish_not_ready(host.kind);
    let visibility =
        SegmentedControl::new(&["Private", "Public"], Some(usize::from(!dialog.private)))
            .label("Visibility")
            .on_pick(|app: &mut App, picked, _: &mut Tx| {
                act(app, |main| main.publish_private(picked == 0));
            })
            .build(&look.kit)
            .key("publish-visibility")
            .disabled(pending.is_some());
    let protocol = SegmentedControl::new(&["SSH", "HTTPS"], Some(usize::from(!dialog.ssh)))
        .label("Remote protocol")
        .on_pick(|app: &mut App, picked, _: &mut Tx| {
            act(app, |main| main.publish_ssh(picked == 0));
        })
        .build(&look.kit)
        .key("publish-protocol")
        .disabled(pending.is_some());
    let who = if dialog.private {
        "Only invited people can see it."
    } else {
        "Anyone on the web can see it."
    };
    let advanced = Button::new("Remote name")
        .variant(Variant::GhostMuted)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::publish_advanced))
        .key("publish-advanced")
        .expanded(dialog.advanced);
    let place = place(main, dialog);
    let mut parts = vec![labelled(
        look,
        "publish-hosts",
        "Provider",
        tiles(look, main),
    )];
    // Said under the tiles too: a tile's help is out of sight until it is pointed at.
    parts.extend(why.map(|why| said(why, look.waiting).key("publish-not-ready")));
    parts.push(
        row()
            .key("publish-names")
            .gap(12.0)
            .child(
                labelled(
                    look,
                    "publish-owner-part",
                    host.owner,
                    input(
                        look,
                        "publish-owner",
                        host.owner,
                        &dialog.owner,
                        Field::Owner,
                    )
                    .disabled(pending.is_some()),
                )
                .grow(1.0),
            )
            .child(
                labelled(
                    look,
                    "publish-name-part",
                    "Repository",
                    input(
                        look,
                        "publish-name",
                        "Repository",
                        &dialog.name,
                        Field::Name,
                    )
                    .disabled(pending.is_some()),
                )
                .grow(1.0),
            ),
    );
    parts.extend(
        main.publish_bad_place()
            .map(|why| said(why, look.failed).key("publish-bad-place")),
    );
    parts.push(
        row()
            .key("publish-choices")
            // Under each other where both have no room in one line.
            .flex_wrap()
            .gap(12.0)
            .child(choice(labelled(
                look,
                "publish-who",
                "Visibility",
                visibility,
            )))
            .child(choice(labelled(look, "publish-how", "Remote", protocol))),
    );
    parts.push(
        row()
            .key("publish-hint")
            .items_center()
            .gap(12.0)
            .child(said(who, look.muted).grow(1.0))
            .child(advanced),
    );
    if dialog.advanced {
        parts.push(labelled(
            look,
            "publish-remote-part",
            "Remote name",
            input(
                look,
                "publish-remote",
                "Remote name",
                &dialog.remote,
                Field::Remote,
            )
            .disabled(pending.is_some()),
        ));
    }
    parts.push(
        col()
            .key("publish-place")
            .role("status")
            .label(place.clone())
            .child(said(place, look.text)),
    );
    parts.extend(main.publish_signed_in().map(|host| {
        let words = format!("glab is signed in to {host}");
        col()
            .key("publish-signed-in")
            .role("note")
            .label(words.clone())
            .child(said(words, look.muted))
    }));
    if main.publish_overtaken() {
        parts.push(overtaken(look, main));
    } else if pending.is_none() && main.publish_branch().is_none() {
        let why = "No branch is checked out. Check out a branch before publishing.";
        parts.push(said(why, look.waiting).key("publish-detached"));
    }
    parts
}

/// Said in the place of a publishing that would now make a second repository. "Push" is up here,
/// away from where "Publish" was pressed.
fn overtaken(look: &Look, main: &Main) -> El {
    // Not by what the other buttons ask: a folder with only its default branch counts no commit
    // ahead of anything, and it is all to be pushed.
    let why = if main.publish_branch().is_none() {
        Some("No branch is checked out.")
    } else if main.git().is_some_and(|status| status.has_upstream) {
        Some("The branch has an upstream already.")
    } else {
        None
    };
    let mut push = Button::new("Push")
        .variant(Variant::Outline)
        .size(Size::Xs)
        .disabled(why.is_some() || main.git_busy())
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::publish_push))
        .key("publish-push");
    if let Some(why) = why {
        push = push.help(why);
    }
    row()
        .key("publish-overtaken")
        .role("status")
        .label("This folder now has a remote")
        .items_center()
        .gap(12.0)
        .child(said("This folder now has a remote.", look.waiting).grow(1.0))
        .child(push)
}

/// What a press would make, and where.
fn place(main: &Main, dialog: &Dialog) -> String {
    let host = main.publish_host();
    if let Some(repository) = main.publishing() {
        return format!("Publishing {repository}. You can close this; the outcome is told.");
    }
    let who = if dialog.private { "private" } else { "public" };
    let branch = main.publish_branch().filter(|_| main.publish_has_commits());
    let pushes = branch.map_or_else(String::new, |branch| format!(" and pushes branch {branch}"));
    let (owner, name) = (dialog.owner.text.trim(), dialog.name.text.trim());
    let owner = if owner.is_empty() { "…" } else { owner };
    let name = if name.is_empty() { "…" } else { name };
    match main.publish_address() {
        Some(address) => {
            format!("Creates a {who} repository at {address}/{owner}/{name}{pushes}")
        }
        None => format!(
            "Creates a {who} repository on {}: {owner}/{name}{pushes}",
            host.label
        ),
    }
}

fn done(look: &Look, published: &Published) -> El {
    col()
        .key("publish-done")
        .gap(4.0)
        .child(
            text(published.title())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap(),
        )
        .child(said(published.words(), look.muted))
        .child(
            text(published.repository.name_with_owner.clone())
                .font(TINY_MEDIUM.mono())
                .color(look.text)
                .wrap_anywhere()
                .pt(8.0),
        )
}

/// What the finished dialog offers.
fn done_foot(look: &Look, published: &Published) -> [El; 2] {
    let host = talia_native_client::publish::of(&published.repository.provider);
    let url = published.repository.url.clone();
    let words = format!("Open on {}", host.label);
    let open = move |app: &mut App, tx: &mut Tx| {
        if tx.open_url(&url).is_err() {
            act(app, |main| {
                main.notice = Some(format!("This link cannot be opened here: {url}"));
            });
        }
    };
    let close = |app: &mut App, _: &mut Tx| act(app, Main::close_publish_dialog);
    [
        foot(look, "publish-open", &words, Variant::Outline, false, open),
        foot(
            look,
            "publish-close",
            "Done",
            Variant::Default,
            false,
            close,
        ),
    ]
}

fn form_foot(look: &Look, main: &Main) -> [El; 2] {
    let pending = main.publishing().is_some();
    let words = if pending { "Publishing..." } else { "Publish" };
    let close = |app: &mut App, _: &mut Tx| act(app, Main::close_publish_dialog);
    let submit = |app: &mut App, _: &mut Tx| act(app, Main::submit_publish);
    let off = main.publish_request().is_none();
    [
        foot(
            look,
            "publish-cancel",
            "Cancel",
            Variant::Secondary,
            pending,
            close,
        ),
        foot(look, "publish-submit", words, Variant::Default, off, submit),
    ]
}

pub fn dialog(app: &App, main: &Main, dark: bool) -> Option<El> {
    let dialog = main.publish_dialog()?;
    let look = app.look(dark);
    let close = |app: &mut App| act(app, Main::close_publish_dialog);
    let shared = Shared::new(
        "publish-backdrop",
        "publish-dialog",
        "Publish repository",
        close,
    )
    .wide(WIDE);
    let shared = match &dialog.result {
        Some(published) => shared
            .body([done(look, published)])
            .closes_outside(true)
            .foot(done_foot(look, published)),
        None => {
            // It says that it can be closed while it is at work, and then loses nothing.
            let closes = main.publishing().is_some() || main.publish_is_untouched();
            let error = dialog.error.as_ref();
            let error = error.filter(|_| main.publishing().is_none());
            shared
                .words("Pick where to host it, then point us at a repo to push to.")
                .body(form(look, main, dialog))
                .error(error.map(|why| format!("Publish failed: {why}")))
                .closes_outside(closes)
                .foot(form_foot(look, main))
        }
    };
    Some(shared.build(look.paint()))
}
