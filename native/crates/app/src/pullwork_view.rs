//! The buttons of a thread's pull request: "Resolve", "Ready" and "Fix", beside the card's row and
//! on its page.

use rune::{El, Tx, col, icon, row, text};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pullwork::{self, Action};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::pullwork::{At, Task};
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::{icons, keys};

const READY: &str = "Mark this pull request as ready for review";

fn button(
    look: &Look,
    key: &str,
    words: &str,
    help: &str,
    busy: bool,
    run: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .busy(busy)
        .help(help.to_owned())
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                run(main);
            }
        })
        .key(key.to_owned())
}

fn resolve(look: &Look, at: At, key: &str, words: &str) -> El {
    button(
        look,
        key,
        words,
        "Resolve the conflicts in this thread",
        false,
        move |main| main.hand_off(at, Task::Resolve),
    )
}

/// "Ready" on the card.
fn ready(look: &Look, main: &Main) -> El {
    let busy = main.marking_ready(At::Card);
    button(
        look,
        "pull-card-ready",
        if busy { "Marking..." } else { "Ready" },
        READY,
        busy,
        |main| main.mark_ready(At::Card),
    )
}

/// The card's row, with what can be done at once beside it.
pub fn card(look: &Look, main: &Main, pull: El) -> El {
    let offered = main.pullwork_detail(At::Card).and_then(pullwork::action);
    let action = match offered {
        Some(Action::Resolve) if main.hands_off() => {
            Some(resolve(look, At::Card, "pull-card-resolve", "Resolve"))
        }
        Some(Action::Ready) if main.pull_may_write() => Some(ready(look, main)),
        Some(Action::Fix) if main.hands_off() => Some(button(
            look,
            "pull-card-fix",
            "Fix",
            "Fix the failing checks in this thread",
            false,
            |main| main.hand_off(At::Card, Task::Fix),
        )),
        _ => None,
    };
    // Always so: a button that comes must not move the row under a press.
    row()
        .key("thread-pull-line")
        .items_center()
        .gap(6.0)
        .pr(if action.is_some() { 4.0 } else { 0.0 })
        .child(pull.grow(1.0).min_w(0.0))
        .children(action)
}

/// "Resolve conflicts" on the page: in the thread beside it, else in a new one on the pull
/// request's own checkout.
pub fn page_resolve(look: &Look, main: &Main) -> El {
    let here = main.hands_off();
    let help = if here {
        "Resolve the conflicts in this thread"
    } else {
        "Resolve the conflicts in a new thread"
    };
    let busy = !here && main.pull_preparing();
    let words = if busy {
        "Preparing..."
    } else {
        "Resolve conflicts"
    };
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .icon(&icons::WARNING)
        .disabled(!here && main.pull_fix_off())
        .help(help)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.hand_off(At::Page, Task::Resolve);
            }
            app.hand_over(tx);
        })
        .key("pull-resolve")
}

/// "Ready for review" on the page of a draft.
pub fn page_ready(look: &Look, main: &Main, detail: &Detail) -> Option<El> {
    if !(pullwork::may_mark_ready(detail) && main.pull_may_write()) {
        return None;
    }
    let busy = main.marking_ready(At::Page);
    let ready = Button::new(if busy {
        "Marking..."
    } else {
        "Ready for review"
    })
    .variant(Variant::Secondary)
    .size(Size::Compact)
    .busy(busy)
    .help(READY)
    .build(look.paint())
    // It comes by itself to where "Resolve conflicts" was: a press for that one is not for it.
    .on_press(keys::meant_here(|app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.mark_ready(At::Page);
        }
    }))
    .key("pull-ready");
    let page = main.pull_key().unwrap_or_default();
    Some(keys::comes(
        ready,
        format!("{}:{page}:ready", main.pane_key()),
    ))
}

/// What the "Link pull request" dialog shows of the link in its field: the pull request once the
/// host answered, else its repository and number. Both are as tall, so that the buttons below
/// stay where they are.
pub fn preview(look: &Look, main: &Main, url: &str, named: &str) -> El {
    let plate = col()
        .key("link-pull-found")
        .role("status")
        .h(52.0)
        .justify_center();
    let Some(detail) = main.link_preview(url) else {
        return plate.label(named.to_owned()).child(
            text(named.to_owned())
                .font(TINY)
                .color(look.muted)
                .truncate(),
        );
    };
    let (color, state) = match detail.state.as_str() {
        "merged" => (look.working, "Merged"),
        "closed" => (look.failed, "Closed"),
        _ if detail.is_draft => (look.muted, "Draft"),
        _ => (look.done, "Open"),
    };
    let author = detail
        .author
        .as_ref()
        .map_or("ghost", |author| author.login.as_str());
    let number = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let merges = format!(
        "#{number} {author} wants to merge into {}",
        detail.base_branch
    );
    plate
        .label(format!("{}, {state}. {merges}", detail.title))
        .px(12.0)
        .radius(8.0)
        .border(1.0, look.line)
        .child(
            row()
                .gap(10.0)
                .items_center()
                .child(icon(&icons::PULL_REQUEST, 16.0).color(color))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(detail.title.clone())
                                .font(SMALL_MEDIUM)
                                .color(look.title)
                                .truncate(),
                        )
                        .child(text(merges).font(TINY).color(look.muted).truncate()),
                )
                .child(text(state).font(TINY_MEDIUM).color(color)),
        )
}
