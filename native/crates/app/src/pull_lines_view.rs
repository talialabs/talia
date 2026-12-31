//! What stands under the lines of a pull request's diff: the host's conversations, the comments
//! that wait for the review and the one being written.

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::TextArea;
use rune_kit::diff::Annotation;
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_code::comments::{self, Held};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::comment_help::Field;
use crate::app::dictation::Press;
use crate::app::pull_lines::{WRITING, Writing};
use crate::app::{App, Main};
use crate::diff_comments::send_keys;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::opened::opened_once_in_pane;
use crate::{comment_help_view, icons};

/// The key of the field a comment is written in.
pub const FIELD: &str = "pull-line-comment";

fn act(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

fn card_of(look: &Look) -> El {
    col()
        .mx(8.0)
        .my(8.0)
        .padding(10.0)
        .gap(8.0)
        .radius(values::ROW_CARD)
        .border(1.0, look.line)
        .fill(look.raised)
}

/// One annotation of the diff.
pub fn card(app: &App, main: &Main, mark: &Annotation, dark: bool) -> El {
    let look = app.look(dark);
    let Some(detail) = main.pull_page().and_then(|page| page.detail.as_ref()) else {
        return col();
    };
    if mark.id == WRITING {
        return main
            .pull_writing()
            .map_or_else(col, |writing| field(look, main, writing));
    }
    if let Some(id) = mark.id.strip_prefix("thread:") {
        return main.pull_thread(id).map_or_else(col, |thread| {
            col()
                .key(format!("pull-line-thread:{id}"))
                .mx(8.0)
                .my(6.0)
                .child(crate::pull_talk_view::thread(
                    look, main, detail, &thread, false,
                ))
                .children(crate::pull_ask_view::chat_thread(
                    look, main, detail, &thread,
                ))
        });
    }
    main.pull_held()
        .iter()
        .find(|one| one.id == mark.id)
        .map_or_else(col, |one| held(look, main, one, false))
}

/// A comment that waits, with its bin. `placed` says where, when it is not under its line.
pub(crate) fn held(look: &Look, main: &Main, one: &Held, placed: bool) -> El {
    let page = main.pull_key().unwrap_or_default();
    let id = one.id.clone();
    let delete = row()
        .key(format!("pull-held-delete:{id}"))
        .role("button")
        .focusable(true)
        .label("Remove pending comment")
        .size(22.0, 22.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            act(app, |main| main.discard_pull_held(&page, Some(&id)));
        })
        .child(icon(&icons::TRASH, 13.0).color(look.muted));
    let mut words = if placed {
        format!("Pending · {}", one.place())
    } else {
        "Pending".to_owned()
    };
    words.push_str(&written_on(main, one.head.as_deref()));
    if one.unsure {
        words.push_str(" · may already be posted");
    }
    card_of(look)
        .key(format!("pull-held:{}", one.id))
        .child(
            row()
                .key("head")
                .gap(8.0)
                .items_center()
                .child(text(words).font(TINY_MEDIUM).color(look.waiting))
                .child(el().key("room").grow(1.0))
                .child(delete),
        )
        .child(text(one.body.clone()).font(SMALL).color(look.text).wrap())
}

/// Said of what a review would put on lines it was not written for.
fn written_on(main: &Main, head: Option<&str>) -> String {
    if comments::stale(head, main.pull_review_head()) {
        format!(" · written on {}", comments::commit_words(head))
    } else {
        String::new()
    }
}

/// In the composer: comments of other commits wait for a yes of their own.
pub fn stale(look: &Look, main: &Main) -> Option<El> {
    let stale = main.pull_stale();
    let summary = main.pull_summary_doubted();
    let looking = main.pull_looking();
    if stale.is_empty() && !summary && !looking {
        return None;
    }
    let counted = |count: usize| {
        if count == 1 {
            "1 pending comment".to_owned()
        } else {
            format!("{count} pending comments")
        }
    };
    let head = main.pull_review_head().map(str::to_owned);
    let mut words = String::new();
    let moved: Vec<_> = { stale.iter() }
        .filter(|one| comments::stale(one.head.as_deref(), head.as_deref()))
        .collect();
    if let Some(first) = moved.first() {
        let was = if moved.len() == 1 { "was" } else { "were" };
        let subject = counted(moved.len());
        let written = comments::commit_words(first.head.as_deref());
        let applies = comments::commit_words(head.as_deref());
        words = format!(
            "{subject} {was} written on {written}. This review applies to {applies}, where the \
             lines may have moved. "
        );
    }
    let unsure = stale.iter().filter(|one| one.unsure).count();
    if unsure > 0 {
        let subject = counted(unsure);
        words.push_str(&format!(
            "{subject} may already be posted: look at the conversations first. "
        ));
    }
    if summary {
        words.push_str("The summary may already be posted as a comment. ");
    }
    words.push_str(if looking {
        "Waiting for the conversations to be read again."
    } else {
        "Remove them, or say that they go as they are."
    });
    let page = main.pull_key()?;
    let accepted = main.pull_stale_accepted();
    let label = if accepted {
        "They will be sent as they are"
    } else {
        "Send them as they are"
    };
    let yes = button(label, Variant::Secondary, looking)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            act(app, |main| main.accept_pull_stale(&page, head.as_deref()));
        })
        .key("pull-stale-accept")
        .checked(accepted);
    let again = looking.then(|| {
        button("Read again", Variant::Ghost, false)
            .build(look.paint())
            .on_press(|app: &mut App| act(app, Main::refresh_pull))
            .key("pull-stale-read")
    });
    Some(
        col()
            .key("pull-stale")
            .gap(6.0)
            .child(
                text(words)
                    .font(SMALL)
                    .color(look.waiting)
                    .wrap()
                    .role("status"),
            )
            .child(row().gap(6.0).child(yes).children(again)),
    )
}

fn button(words: &str, variant: Variant, off: bool) -> Button {
    Button::new(words)
        .variant(variant)
        .size(Size::Micro)
        .disabled(off)
}

fn add_to_review(main: &mut Main) {
    if !main.field_send_waits(Field::Line, Press::Hold) {
        main.hold_pull_comment();
    }
}

fn field(look: &Look, main: &Main, writing: &Writing) -> El {
    let place = writing.place();
    let said = format!("{place}{}", written_on(main, writing.head.as_deref()));
    // While it records, the button sends what will have been said.
    let held = main.field_is_held(Field::Line);
    let empty = writing.text.text.trim().is_empty() && !held;
    let pane = main.pane();
    let area = TextArea::new(&writing.text)
        .label(format!("Comment on {place}"))
        .placeholder("Leave a comment")
        .width(None)
        .auto_grow(2, 8)
        // Return begins a line; with ⌘ or Ctrl it is "Add to review".
        .return_inserts_newline(true)
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape {
                act(app, Main::cancel_pull_comment);
            }
            escape
        })
        .on_edit(move |app: &mut App| app.field_of(pane, |main| main.pull_writing_mut(pane)));
    let area = comment_help_view::sending_field(look, main, Field::Line, FIELD, area, |app| {
        act(app, add_to_review)
    });
    let area = opened_once_in_pane(area, Field::Line, FIELD);
    let off = empty || main.field_prepares(Field::Line);
    let add = button("Add to review", Variant::Default, off)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, add_to_review))
        .key("pull-line-add");
    let agent = main.pull_key().map(|page| {
        button("Add to agent", Variant::Secondary, empty)
            .build(look.paint())
            .on_press(move |app: &mut App, tx: &mut Tx| {
                act(app, |main| main.add_lines_to_agent(&page));
                app.hand_over(tx);
            })
            .key("pull-line-agent")
    });
    let cancel = button("Cancel", Variant::Ghost, false)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::cancel_pull_comment))
        .key("pull-line-cancel");
    card_of(look)
        .key("pull-line-new")
        .child(text(said).key("place").font(TINY).color(look.muted))
        .child(area)
        .child(
            row()
                .key("foot")
                .gap(6.0)
                .items_center()
                .flex_wrap()
                .justify_end()
                .child(
                    col()
                        .key("keys")
                        .grow(1.0)
                        .child(text(send_keys()).font(TINY).color(look.muted)),
                )
                .children(comment_help_view::microphone(
                    look,
                    main,
                    Field::Line,
                    FIELD,
                ))
                .child(cancel)
                .children(agent)
                .child(add),
        )
}

/// Above the diff: what has no line in it.
pub fn orphans(look: &Look, main: &Main, detail: &Detail) -> Option<El> {
    let orphans = main.pull_orphans();
    let count = orphans.threads.len() + orphans.held.len();
    // Never folded away: its words must be in reach, and "+" waits for it.
    let writing = { main.pull_writing() }
        .filter(|_| orphans.writing)
        .map(|writing| field(look, main, writing));
    if count == 0 {
        return writing.map(|field| {
            col()
                .key("pull-orphans")
                .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
                .child(field)
        });
    }
    let open = main.pull_code.lines.orphans_open;
    let head = row()
        .key("pull-orphans-toggle")
        .role("button")
        .focusable(true)
        .expanded(open)
        .label(format!("Conversations not on the current diff, {count}"))
        .h(28.0)
        .px(12.0)
        .gap(6.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            act(app, |main| {
                main.pull_code.lines.orphans_open = !main.pull_code.lines.orphans_open;
            });
        })
        .child(
            text("Conversations not on the current diff")
                .font(TINY)
                .color(look.muted),
        )
        .child(
            icon(
                if open {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON
                },
                12.0,
            )
            .color(look.muted),
        )
        .child(text(count.to_string()).font(TINY).color(look.muted));
    let list = open.then(|| {
        let mut list = col()
            .key("pull-orphans-list")
            .max_h(260.0)
            .scroll(ScrollSpec::default())
            .px(12.0)
            .gap(6.0);
        for thread in &orphans.threads {
            list = list.child(crate::pull_talk_view::thread(
                look, main, detail, thread, false,
            ));
        }
        list.children(orphans.held.iter().map(|one| held(look, main, one, true)))
    });
    Some(
        col()
            .key("pull-orphans")
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .children(writing)
            .child(head)
            .children(list),
    )
}
