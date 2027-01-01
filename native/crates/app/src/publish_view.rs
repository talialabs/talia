//! "Publish repository" (`PublishRepositoryDialog.tsx`): where to host it, its name, who can see it,
//! and the place said before the press.

use rune::{Color, El, Icon, Key, KeyEvent, TextEdit, Tx, col, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::publish::Published;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::choice_card::{ChoiceCard, one_of, two_across};
use talia_native_parts::choices::{Choice, Segmented};
use talia_native_parts::dialog::Dialog as Shared;

use crate::app::publish::{Dialog, Field};
use crate::app::{App, Main, Screen};
use crate::icons;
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

fn hosts(look: &Look, main: &Main) -> El {
    let chosen = main.publish_host();
    let running = main.publishing().is_some();
    let cards = main.publish_offered().into_iter().map(|host| {
        let why = main.publish_not_ready(host.kind);
        let kind = host.kind;
        let state = main.publish_host_state().filter(|_| why.is_some());
        let said = [Some(host.label), state].into_iter().flatten();
        let card = ChoiceCard::new(host.tile, host == chosen && why.is_none())
            .label(said.collect::<Vec<_>>().join(", "))
            .disabled(running);
        let card = match state {
            Some(state) => card.about(state),
            None => card,
        };
        let card = if why.is_none() {
            card.on_press(move |app: &mut App| act(app, |main| main.publish_choose(kind)))
        } else {
            card.unavailable(!running && !main.publish_sets_up())
                // One that could not be asked about is pressed to ask again, and looks like it.
                .dimmed(!main.publish_unchecked())
                .on_press(|app: &mut App| act(app, Main::publish_set_up))
        };
        let card = card.build(look.paint()).key(format!("publish-host:{kind}"));
        match why {
            Some(why) => card.help(why),
            None => card,
        }
    });
    // An arrow only goes: a press on a host that is not ready leaves for the settings.
    one_of("Provider", two_across(cards)).no_focus_follows()
}

fn visibility(look: &Look, dialog: &Dialog, off: bool) -> El {
    let choice = |private: bool, key: &str, words: &str, about: &str, sign: &'static Icon| {
        ChoiceCard::new(words, dialog.private == private)
            .about(about)
            .before(icon(sign, 16.0).color(look.muted))
            .disabled(off)
            .on_press(move |app: &mut App| act(app, |main| main.publish_private(private)))
            .build(look.paint())
            .key(key.to_owned())
    };
    let cards = [
        choice(
            true,
            "publish-private",
            "Private",
            "Only invited people",
            &icons::LOCK,
        ),
        choice(
            false,
            "publish-public",
            "Public",
            "Anyone on the web",
            &icons::GLOBE,
        ),
    ];
    one_of("Visibility", two_across(cards).key("publish-visibility"))
}

fn protocol(look: &Look, dialog: &Dialog, off: bool) -> El {
    let choices = [
        (true, "publish-ssh", "SSH"),
        (false, "publish-https", "HTTPS"),
    ];
    Segmented::new("publish-protocol", "Remote protocol")
        .choices(choices.map(|(ssh, key, words)| {
            Choice::new(key, words, dialog.ssh == ssh)
                .on_press(move |app: &mut App| act(app, |main| main.publish_ssh(ssh)))
        }))
        .disabled(off)
        .build(look.paint())
}

fn form(look: &Look, main: &Main, dialog: &Dialog) -> Vec<El> {
    let host = main.publish_host();
    let pending = main.publishing();
    let why = main.publish_not_ready(host.kind);
    let running = pending.is_some();
    let advanced = Button::new("Remote name")
        .variant(Variant::GhostMuted)
        .size(Size::Sm)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::publish_advanced))
        .key("publish-advanced")
        .expanded(dialog.advanced);
    let place = place(main, dialog);
    let mut parts = vec![labelled(
        look,
        "publish-hosts",
        "Provider",
        hosts(look, main),
    )];
    // Said under the cards too: a card's help is out of sight until it is pointed at.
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
    parts.push(labelled(
        look,
        "publish-who",
        "Visibility",
        visibility(look, dialog, running),
    ));
    let how = row().child(protocol(look, dialog, running));
    parts.push(
        row()
            .key("publish-choices")
            .items_end()
            .gap(12.0)
            .child(labelled(look, "publish-how", "Remote", how).grow(1.0))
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
        .disabled(why.is_some())
        .busy(main.git_busy())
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
