//! An app of an MCP server in the answer: its frame, what runs in it, and what it waits for.

use rune::{El, Key, KeyEvent, Tx, col, el, row, text};
use serde_json::Value;
use talia_native_client::approval_text;
use talia_native_client::html;
use talia_native_client::mcp_frame::{self, Shown};
use talia_native_parts::button::{Button, Variant};

use crate::app::html::{Size, Spot};
use crate::app::live_html::State as Live;
use crate::app::mcp_frame::{Question, State};
use crate::app::{App, Main};
use crate::keys;
use crate::look::{Look, SMALL};
use crate::page_look::css;
use crate::web_engine::tab::{Tabs, Unfit};
use crate::{browser_here_view, live_html_view};

/// The theme under the names `mcpAppStyleVariables` reads.
fn variables(look: &Look) -> Value {
    mcp_frame::style_variables(|name| {
        Some(match name {
            "--background" => css(look.panel),
            "--card" => css(look.raised),
            "--muted" => css(look.code),
            "--foreground" => css(look.text),
            "--muted-foreground" => css(look.muted),
            "--border" => css(look.line),
            "--input" => css(look.edge),
            "--destructive" | "--destructive-foreground" => css(look.failed),
            "--success-foreground" => css(look.done),
            "--warning-foreground" => css(look.waiting),
            "--radius" => "8px".to_owned(),
            _ => return None,
        })
    })
}

fn button(key: &str, label: &str, look: &Look) -> El {
    el().key(key.to_owned())
        .px(10.0)
        .py(4.0)
        .radius(6.0)
        .border(1.0, look.line)
        .role("button")
        .focusable(true)
        .hover_fill(look.hover)
        .label(label.to_owned())
        .child(text(label.to_owned()).font(SMALL).color(look.text))
}

/// What lets the app do what it asks for, or does not.
fn answers(key: &str, label: &str, variant: Variant, look: &Look) -> El {
    let button = Button::new(label).variant(variant);
    button.build(look.paint()).key(key.to_owned())
}

fn question(look: &Look, number: u64, left: u32, asked: &Question) -> El {
    let token = asked.token;
    let answer = move |allow: bool| {
        move |app: &mut App| {
            let folder = app.downloads.clone();
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.app_decide((number, token), allow, folder, now);
            }
        }
    };
    let mut card = col()
        // Anew after a full screen, so that it says again where it stands.
        .key(format!("app-question-{token}-{left}"))
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.app_question_shown(number, token, rect, now);
            }
        })
        .w_full()
        .fill(look.panel)
        .py(6.0)
        .gap(6.0)
        .role("group")
        .label(approval_text::named(&asked.words))
        .child(
            text(approval_text::named(&asked.words))
                .font(SMALL)
                .color(look.text)
                .wrap(),
        );
    let cut = asked.cut();
    if !asked.detail.is_empty() {
        let mut detail = col()
            .key("detail")
            .w_full()
            .px(8.0)
            .py(6.0)
            .radius(6.0)
            .fill(look.code)
            .child(
                crate::approval::exact(look, &asked.detail)
                    .font(SMALL)
                    .color(look.muted),
            );
        if cut {
            detail = detail.max_h(120.0).scroll(rune::ScrollSpec::default());
        }
        card = card.child(detail);
    }
    if cut {
        let all = button("show-all", "Show all", look).on_press(move |app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.app_question_all(number, token, now);
            }
        });
        let more = "More follows. Look at all of it before you allow it.";
        card = card.child(
            col()
                .key("more")
                .gap(6.0)
                .child(text(more).font(SMALL).color(look.text).wrap())
                .child(row().child(all)),
        );
    }
    let mut buttons = row().key("answers").gap(8.0);
    if !cut {
        buttons = buttons.child(
            answers("allow", "Allow", Variant::Default, look).on_press(keys::answers(answer(true))),
        );
    }
    card.child(
        buttons.child(
            answers("decline", "Decline", Variant::Secondary, look)
                .on_press(keys::answers(answer(false))),
        ),
    )
}

const BARE: &str = " · Runs without a sandbox";

/// Under an app that was started without a sandbox: that it was, why, and what the person can do.
fn bare(look: &Look, tabs: &Tabs, spot: Spot, shown: &Shown) -> El {
    let words = |unfit: &Unfit| {
        let why = &unfit.why;
        format!("This app runs without a sandbox, which would keep it away from your files. {why}")
    };
    let note = browser_here_view::boxless(look, tabs, words).unwrap_or_else(|| {
        let shown = shown.clone();
        let words = match tabs {
            Tabs::Untried => "This app runs without a sandbox.",
            _ => "This app still runs without a sandbox. One works now.",
        };
        let again = answers("app-again", "Start it again", Variant::Secondary, look);
        col()
            .role("status")
            .gap(8.0)
            .items_start()
            .child(text(words).font(SMALL).color(look.text).wrap())
            .child(again.on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.run_app_again(spot, &shown);
                }
            }))
    });
    note.key("app-boxless").py(4.0)
}

#[must_use]
pub fn row_of(
    look: &Look,
    shown: &Shown,
    state: &State,
    live: &Live,
    spot: Spot,
    dark: bool,
) -> El {
    let attachment = shown.app.attachment.clone();
    let view = state.view(spot, &attachment);
    let name = shown.app.server.clone();
    let running = live.get(spot, &attachment);
    // The note is under the app, which says itself how tall it is.
    let is_bare = running.is_some_and(|running| running.bare.is_some());
    let bare_too = if is_bare { BARE } else { "" };
    let mut card = col()
        .key(format!("mcp-app-{attachment}"))
        .w_full()
        .gap(4.0)
        .py(6.0)
        .child(
            text(format!("{name} · {}{bare_too}", shown.app.tool))
                .font(SMALL)
                .color(look.muted),
        );
    if view.is_some_and(|view| view.closed) {
        let shown = shown.clone();
        let again = button("show-app", "Show app", look).on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.run_app(spot, &shown, true);
            }
        });
        return card
            .child(
                text(format!("The {name} app was closed"))
                    .font(SMALL)
                    .color(look.muted),
            )
            .child(row().child(again));
    }
    let height = view
        .and_then(|view| view.height)
        .unwrap_or(mcp_frame::DEFAULT_HEIGHT);
    let background = crate::html_view::rgb(look.panel);
    let laid = shown.clone();
    let look_variables = variables(look);
    let seen = shown.clone();
    let mut frame = col()
        .key("frame")
        .w_full()
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a window's width and scale"
            )]
            let size = Size {
                width: (rect[2].round().max(0.0) as u32).clamp(html::WIDTHS.0, html::WIDTHS.1),
                scale: (tx.scale().ceil() as u32).clamp(1, 2),
                dark,
                background,
            };
            if rect[2] >= 1.0
                && let Some(main) = app.main_mut()
            {
                main.app_laid_out(spot, &laid, size, look_variables.clone());
            }
        })
        .on_visible(move |app: &mut App, on: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.app_seen(spot, &seen, on);
            }
        })
        .on_unmount({
            let attachment = attachment.clone();
            move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.app_gone(spot, &attachment);
                }
            }
        });
    if shown.app.border == Some(true) {
        frame = frame.border(1.0, look.line).radius(8.0);
    }
    #[expect(clippy::cast_precision_loss, reason = "a height up to 2000")]
    let room = height as f32;
    match running {
        Some(running) if state.is_full(running.number) => {
            // The row keeps its height: nothing below it moves.
            let words = text("Shown full screen").font(SMALL).color(look.muted);
            let away = col().key("away").w_full().h(room).center().child(words);
            frame = frame.child(away);
        }
        Some(running) if running.web.is_some() => {
            let title = crate::app::mcp_frame::page(shown, height);
            // Nothing of the app's is drawn outside its own room.
            #[expect(clippy::cast_precision_loss, reason = "a height up to 2000")]
            let high = running.height as f32;
            let held = col()
                .key("held")
                .w_full()
                .h(high)
                .clip_rounded(8.0)
                .child(live_html_view::running(look, &title, running));
            frame = frame.child(held);
        }
        _ => {
            let refused = live.refused(spot, &attachment).map(str::to_owned);
            let mut waiting = col().key("waiting").w_full().h(room).center().gap(6.0);
            if running.is_some() {
                waiting = waiting.child(
                    text(format!("Loading the {name} app…"))
                        .font(SMALL)
                        .color(look.muted),
                );
            } else {
                if let Some(why) = refused {
                    waiting = waiting.child(text(why).font(SMALL).color(look.muted).wrap());
                }
                let shown = shown.clone();
                waiting = waiting.child(button("show-app", "Show app", look).on_press(
                    move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.run_app(spot, &shown, true);
                        }
                    },
                ));
            }
            frame = frame.child(waiting);
        }
    }
    card = card.child(frame);
    if let Some(tabs) = running.and_then(|running| running.bare.as_ref()) {
        card = card.child(bare(look, tabs, spot, shown));
    }
    if let Some(running) = running
        && let Some(run) = &running.app
        && let Some(first) = run.questions.front()
    {
        card = card.child(question(look, running.number, state.left, first));
    }
    card
}

/// The app that fills the window, with its way back.
#[must_use]
pub fn full(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> Option<El> {
    let number = main.full_app()?;
    let live = main
        .html
        .live
        .all()
        .iter()
        .find(|one| one.number == number)?;
    let shown = &live.app.as_ref()?.app;
    let look = app.look(dark);
    let width = (window.0 - 32.0).max(1.0);
    // The window's own buttons lie over its top on a Mac.
    let top = if cfg!(target_os = "macos") {
        44.0
    } else {
        16.0
    };
    let height = (window.1 - 54.0 - top).max(80.0);
    let back = button("leave-full", "Exit full screen", look).on_press(leave);
    let mut server = shown.app.server.clone();
    if live.bare.is_some() {
        server.push_str(BARE);
    }
    let server = text(server).font(SMALL).color(look.text);
    let head = row()
        .key("head")
        .w(width)
        .h(28.0)
        .items_center()
        .child(server.grow(1.0).min_w(0.0))
        .child(back);
    let title = crate::app::mcp_frame::page(shown, live.height);
    let mut body = col()
        .key("body")
        .w(width)
        .h(height)
        .clip_rounded(8.0)
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], _: &mut Tx| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "points of a window"
            )]
            let (width, height) = (rect[2].max(0.0) as u32, rect[3].max(0.0) as u32);
            if let Some(main) = app.main_mut() {
                main.app_full_laid_out(number, width, height);
            }
        });
    if live.web.is_some() {
        body = body.child(live_html_view::running(look, &title, live));
    }
    Some(
        col()
            .key("app-full")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .pt(top)
            .pb(16.0)
            .gap(10.0)
            .items_center()
            .fill(look.panel)
            .role("dialog")
            .label(format!("{} app, full screen", shown.app.server))
            .modal(true, leave)
            .child(head)
            .child(body),
    )
}

/// What becomes of a shortcut's key behind an app that fills the window: it does nothing there.
/// With the keyboard in the app it goes on to the app, if the app can use it. `None` where the
/// key is as ever: Escape, which leaves the full screen, among them.
pub(crate) fn full_key(app: &mut App, event: &KeyEvent, tx: &Tx) -> Option<bool> {
    let main = app.main_mut()?;
    let number = main.full_app()?;
    if event.key == Key::Escape || main.shortcut(event, tx).is_none() {
        return None;
    }
    let in_app = tx.focused() == Some(live_html_view::key_of(number).as_str());
    Some(!(in_app && main.full_takes(event)))
}

fn leave(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.leave_full();
    }
}
