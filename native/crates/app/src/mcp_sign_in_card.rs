//! The card of an MCP server the agent needs a sign-in for (the web app's `McpSignInCard.tsx`) and
//! its dialog (`McpSignInDialog.tsx`). What is typed lives in `app/mcp_sign_in.rs`.

use rune::{Color, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{Button as KitButton, ButtonVariant, ControlSize, TextInput};
use talia_native_client::browser;
use talia_native_client::mcp_sign_in::Asked;
use talia_native_client::thread::Item;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::mcp_sign_in::{Card, Dialog, Quiet};
use crate::app::{App, Main, PaneId, Screen};
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::sign_in_view::{alert, button, over_window, strong, words};
use crate::{icons, pane_view};

pub fn view(item: &Item, asked: &Asked, told: Option<&Card>, look: &Look) -> El {
    let name = asked.name();
    match told {
        Some(told) if told.signed_in => line(
            format!("Signed in to {name}"),
            &icons::CHECK,
            look.muted,
            look,
        ),
        Some(told) if !told.allowed => line(
            format!("{name} needs a sign-in"),
            &icons::PLUG,
            look.text,
            look,
        ),
        _ => card(&item.id, name, told, look),
    }
}

/// What the line of a notice offers (`McpSignInAction.tsx`): the sign-in, and to be left alone.
/// Nothing for a session that may not sign in.
pub(crate) fn action(
    look: &Look,
    item: &str,
    asked: &Asked,
    told: &Card,
    pane: PaneId,
) -> Option<El> {
    if !told.allowed {
        return None;
    }
    let state = |words: &str, ink| {
        let words = text(words).font(TINY).color(ink);
        row().key("mcp-state").h(24.0).items_center().child(words)
    };
    if told.signed_in {
        return Some(state("Signed in", look.done));
    }
    if told.off {
        return Some(state("Turned off", look.muted));
    }
    let name = asked.name();
    let press = |act: fn(&mut Main, &str)| {
        let item = item.to_owned();
        move |app: &mut App| {
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    act(main, &item);
                }
            });
        }
    };
    let small = |words: &str, variant| {
        KitButton::new(words)
            .variant(variant)
            .control_size(ControlSize::Small)
            .build(&look.kit)
    };
    let begin = small("Sign in", ButtonVariant::Neutral)
        .key("mcp-begin")
        .label(format!("Sign in to {name}"))
        .on_press(press(Main::begin_mcp_sign_in));
    let quiet = told.quiet.map(|quiet| {
        let (words, label) = match quiet {
            Quiet::TurnOff => ("Turn off", format!("Turn off {name} for agents in talia")),
            Quiet::DontAsk => (
                "Don't ask again",
                format!("Don't ask to sign in to {name} again"),
            ),
        };
        small(words, ButtonVariant::Ghost)
            .key("mcp-quiet")
            .label(label)
            .on_press(press(Main::quiet_mcp_sign_in))
    });
    let line = row().key("mcp-action").gap(4.0).flex_wrap();
    Some(line.child(begin).children(quiet))
}

fn line(words: String, sign: &'static Icon, color: Color, look: &Look) -> El {
    row()
        .py(6.0)
        .gap(8.0)
        .child(el().pt(1.0).child(icon(sign, 14.0).color(look.muted)))
        .child(
            text(words)
                .font(SMALL)
                .color(color)
                .grow(1.0)
                .wrap_anywhere()
                .selectable(true),
        )
}

fn card(item: &str, name: &str, told: Option<&Card>, look: &Look) -> El {
    let item = item.to_owned();
    let title = format!("Sign in to {name}");
    let summary = told.and_then(|told| told.summary.clone()).map(|summary| {
        text(summary)
            .key("summary")
            .font(SMALL)
            .color(look.muted)
            .wrap_anywhere()
    });
    let head = row()
        .gap(8.0)
        .items_center()
        .child(icon(&icons::PLUG, 16.0).color(look.waiting))
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(title.clone())
                        .font(TITLE)
                        .color(look.text)
                        .wrap_anywhere(),
                )
                .children(summary),
        )
        .child(
            KitButton::new("Sign in")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .build(&look.kit)
                .key("begin")
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.begin_mcp_sign_in(&item);
                    }
                }),
        );
    col().py(6.0).child(
        col()
            .key("mcp-sign-in")
            .role("group")
            .label(title)
            .padding(12.0)
            .gap(10.0)
            .radius(14.0)
            .fill(look.card)
            .border(1.0, look.line)
            .child(head)
            .child(
                text(
                    "The agent needs this sign-in to use the server. You'll finish it in your \
                     browser.",
                )
                .font(SMALL)
                .color(look.text)
                .wrap(),
            ),
    )
}

/// Hands the page to the system. The link holds what belongs to this try, so Rune keeps it out of
/// its logs.
fn open(app: &mut App, tx: &mut Tx, link: &str) {
    let server = app.shown_server().to_owned();
    let asked = tx.open_url_redacted_then(link, move |app: &mut App, result, _| {
        if result.is_err()
            && let Some(main) = app.server_mut(&server)
        {
            main.agent_sign_in_not_opened();
        }
    });
    if let (Err(_), Some(main)) = (asked, app.main_mut()) {
        main.agent_sign_in_not_opened();
    }
}

fn page(look: &Look, open_dialog: &Dialog, link: &str) -> El {
    let host = browser::host(link).unwrap_or_default();
    let opened = link.to_owned();
    let copied = link.to_owned();
    let copy: &'static Icon = if open_dialog.copied {
        &icons::CHECK
    } else {
        &icons::COPY
    };
    col()
        .key("page")
        .gap(10.0)
        .child(words(look, format!("The sign-in page is on {host}.")))
        .child(
            row()
                .gap(8.0)
                .flex_wrap()
                .child(
                    Button::new("Open sign-in page")
                        .variant(Variant::Secondary)
                        .size(Size::Micro)
                        .build(look.paint())
                        .key("open")
                        .on_press(move |app: &mut App, tx: &mut Tx| open(app, tx, &opened)),
                )
                .child(
                    Button::new("Copy link")
                        .variant(Variant::Ghost)
                        .size(Size::Micro)
                        .icon(copy)
                        .build(look.paint())
                        .key("copy")
                        .on_press(move |app: &mut App, tx: &mut Tx| {
                            tx.copy(copied.clone());
                            if let Some(main) = app.main_mut() {
                                main.mcp_link_copied();
                            }
                        }),
                ),
        )
        .child(words(look, "Address of the page your browser opened"))
        .child(
            TextInput::new(&open_dialog.callback)
                .label("Address of the page your browser opened")
                .secure()
                .width(None)
                .disabled(open_dialog.busy)
                .on_edit(|app: &mut App| match &mut app.screen {
                    Screen::Main(main) => match main.agent_callback_mut() {
                        Some(edit) => edit,
                        None => &mut app.nowhere,
                    },
                    Screen::Pairing(_) => &mut app.nowhere,
                })
                .on_submit(|app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.finish_mcp_sign_in();
                    }
                })
                .build(&look.kit)
                .key("callback"),
        )
}

/// The dialog, over the window.
pub fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(open_dialog) = main.mcp.dialog() else {
        return;
    };
    let look = &app.look(dark);
    let title = format!("Sign in to {}", open_dialog.server());
    let link = open_dialog.link.as_deref();
    // Without a page there is nothing to finish: the sign-in is started again.
    let last = if link.is_none() && !open_dialog.busy {
        button(
            look,
            "retry",
            "Try again",
            ButtonVariant::Contrast,
            false,
            Main::restart_mcp_sign_in,
        )
    } else {
        button(
            look,
            "finish",
            "Finish sign-in",
            ButtonVariant::Contrast,
            !open_dialog.complete(),
            Main::finish_mcp_sign_in,
        )
    };
    let content = col()
        .gap(10.0)
        .child(strong(look, title.clone()))
        .child(words(
            look,
            "Approve access in your browser. It then opens a page that may not load: copy that \
             page's address and paste it here.",
        ))
        .children((open_dialog.busy && link.is_none()).then(|| {
            text("Starting the sign-in…")
                .key("starting")
                .font(SMALL)
                .color(look.muted)
        }))
        .children(link.map(|link| page(look, open_dialog, link)))
        .children(
            open_dialog
                .error
                .as_deref()
                .map(|error| alert(look, error).key("error")),
        )
        .child(
            row()
                .key("footer")
                .gap(8.0)
                .child(el().grow(1.0))
                .child(button(
                    look,
                    "cancel",
                    "Cancel",
                    ButtonVariant::Neutral,
                    false,
                    Main::close_agent_sign_in,
                ))
                .child(last),
        );
    layer.push(over_window(
        look,
        &title,
        480.0,
        Main::close_agent_sign_in,
        content,
    ));
}
