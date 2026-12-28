//! The read-only window "Subagent work" (`NativeChildWorkDialog.tsx`).

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::ButtonVariant;
use talia_native_client::native_work::{Helper, Step};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::sign_in_view::{button, over_window, strong};

pub fn dialog(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> Option<El> {
    let open = main.native_work()?;
    let look = app.look(dark);
    let said = |words: &str, ink| {
        let words = text(words.to_owned()).font(SMALL).color(ink);
        words.wrap_anywhere().selectable(true)
    };
    let found = match &open.found {
        Some(Err(why)) => vec![
            col()
                .key("native-work-error")
                .role("alert")
                .child(said(why, look.failed)),
        ],
        Some(Ok(helpers)) if helpers.is_empty() => vec![col().key("native-work-none").child(said(
            "The provider has no record of which subagents this call started.",
            look.muted,
        ))],
        Some(Ok(helpers)) => helpers.iter().map(|one| helper(look, one)).collect(),
        None => vec![
            col()
                .key("native-work-loading")
                .role("status")
                .child(said("Loading…", look.muted)),
        ],
    };
    // What the window's edges, its head and its buttons leave.
    let high = (window.1 - 220.0).max(96.0);
    let refresh = button(
        look,
        "native-work-refresh",
        "Refresh",
        ButtonVariant::Neutral,
        open.is_asking(),
        Main::ask_native_work,
    );
    let close = button(
        look,
        "native-work-close",
        "Close",
        ButtonVariant::Neutral,
        false,
        Main::close_native_work,
    );
    let content = col()
        .gap(12.0)
        .child(
            col()
                .gap(4.0)
                .child(strong(look, "Subagent work"))
                .child(said(
                    "Read only. These subagents cannot take messages.",
                    look.muted,
                )),
        )
        .child(
            col()
                .key("native-work")
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .selection_group(true)
                .gap(16.0)
                .max_h(high)
                .children(found),
        )
        .child(
            row()
                .gap(8.0)
                .justify_end()
                .child(refresh)
                .child(close.autofocus()),
        );
    Some(over_window(
        look,
        "Subagent work",
        672.0_f32.min(window.0 - 32.0),
        Main::close_native_work,
        content,
    ))
}

fn helper(look: &Look, helper: &Helper) -> El {
    let small = |words: &str| {
        let words = text(words.to_owned()).font(TINY).color(look.muted);
        words.selectable(true)
    };
    let steps = match &helper.steps {
        Some(steps) => col()
            .key("steps")
            .pl(12.0)
            .gap(8.0)
            .children(steps.iter().map(|one| step(look, one))),
        None => col().key("steps").child(small("No transcript yet.")),
    };
    col()
        .key(helper.conversation.clone())
        .role("group")
        .label(helper.role.as_str())
        .min_w(0.0)
        .gap(8.0)
        .child(
            text(helper.role.as_str())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .selectable(true),
        )
        .child(
            text(helper.prompt.as_str())
                .font(SMALL)
                .color(look.muted)
                .wrap_anywhere()
                .selectable(true),
        )
        .children(
            helper
                .truncated
                .then(|| small("Earlier steps are not shown.")),
        )
        .child(steps)
}

fn step(look: &Look, step: &Step) -> El {
    let code = |words: &str| {
        text(words.to_owned())
            .font(TINY.mono())
            .color(look.text)
            .wrap_anywhere()
            .selectable(true)
    };
    col()
        .key(format!("step-{}", step.index))
        .min_w(0.0)
        .gap(4.0)
        .child(
            text(step.title.as_str())
                .font(TINY_MEDIUM)
                .color(look.muted)
                .selectable(true),
        )
        .children((!step.calls.is_empty()).then(|| code(&step.calls)))
        .children(step.text.as_deref().map(|words| {
            col()
                .key("said")
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .max_h(192.0)
                .child(code(words))
        }))
}
