//! An app of an MCP server in the answer: its frame, what runs in it, and what it waits for.

use rune::{Color, El, Tx, col, el, row, text};
use serde_json::Value;
use talia_native_client::html;
use talia_native_client::mcp_frame::{self, Shown};

use crate::app::App;
use crate::app::html::{Size, Spot};
use crate::app::live_html::State as Live;
use crate::app::mcp_frame::{Question, State};
use crate::live_html_view;
use crate::look::{Look, SMALL};

/// The theme under the names `mcpAppStyleVariables` reads.
fn variables(look: &Look) -> Value {
    let css = |colour: Color| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped first"
        )]
        let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
        let (r, g, b) = (byte(colour.r), byte(colour.g), byte(colour.b));
        format!("#{r:02x}{g:02x}{b:02x}{:02x}", byte(colour.a))
    };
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

fn question(look: &Look, number: u64, asked: &Question) -> El {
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
        .key(format!("app-question-{token}"))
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
        .label(asked.words.clone())
        .child(
            text(asked.words.clone())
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
                text(asked.detail.clone())
                    .font(SMALL)
                    .color(look.muted)
                    .wrap(),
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
        buttons = buttons.child(button("allow", "Allow", look).on_press(answer(true)));
    }
    card.child(buttons.child(button("decline", "Decline", look).on_press(answer(false))))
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
    let mut card = col()
        .key(format!("mcp-app-{attachment}"))
        .w_full()
        .gap(4.0)
        .py(6.0)
        .child(
            text(format!("{name} · {}", shown.app.tool))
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
    if shown.app.border != Some(false) {
        frame = frame.border(1.0, look.line).radius(8.0);
    }
    let running = live.get(spot, &attachment);
    #[expect(clippy::cast_precision_loss, reason = "a height up to 2000")]
    let room = height as f32;
    match running {
        Some(running) if running.ready => {
            let title = crate::app::mcp_frame::page(shown, height);
            // The pictures of a page lie on top of what holds them: here they get their own
            // room, and nothing of the app's is drawn outside it.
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
    if let Some(running) = running
        && let Some(run) = &running.app
        && let Some(first) = run.questions.front()
    {
        card = card.child(question(look, running.number, first));
    }
    card
}
