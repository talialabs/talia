//! The conversation of a pull request's page and the composer under it.

use rune::{Color, El, Tx, col, icon, row, text};
use rune_kit::TextArea;
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_talk::{self, Item, Remark};
use talia_native_client::reactions::Reaction;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::comment_help::Field;
use crate::app::commits::pulls::Page;
use crate::app::dictation::Press;
use crate::app::{App, Main};
use crate::diff_comments::SUBMIT_KEYS;
use crate::git_actions::pull::{card, quiet};
use crate::issues_view::{Reacting, reaction_bar};
use crate::keys;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::opened::opened_once_in_pane;
use crate::pull_comment_view::remark;
pub(crate) use crate::pull_comment_view::thread;
use crate::{comment_help_view, icons};

/// The key of the composer's field.
pub const DRAFT: &str = "pull-draft";
/// The key of the open reply field.
pub const REPLY: &str = "pull-reply";
/// The key of the field of a comment being rewritten.
pub const REWRITE: &str = "pull-comment-edit";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// The open field of a comment, with what saves it and what drops it.
pub(crate) fn rewriting(look: &Look, main: &Main, one: &Remark, field: &rune::TextEdit) -> El {
    let page = main.pull_key().unwrap_or_default();
    let busy = main.pull_thread_busy(&format!("edit:{}", one.id));
    let kind = pull_talk::comment_kind(one).to_owned();
    let save_with = {
        let id = one.id.clone();
        move || {
            let (page, id, kind) = (page.clone(), id.clone(), kind.clone());
            move |app: &mut App| {
                let now = app.time();
                act(app, |main| main.save_pull_rewrite(&page, &id, &kind, now));
            }
        }
    };
    let pane = main.pane();
    let input = TextArea::new(field)
        .label("Edit comment")
        .width(None)
        .auto_grow(2, 12)
        .return_inserts_newline(true)
        .disabled(busy)
        .on_edit(move |app: &mut App| app.field_of(pane, |main| main.pull_rewriting_mut(pane)))
        .on_submit({
            let save = save_with();
            // Over somebody else's words only by the button that says so.
            let changed = main.pull_rewrite_changed().is_some();
            move |app: &mut App, _: &mut Tx| {
                if !changed {
                    save(app);
                }
            }
        });
    let input = comment_help_view::field(look, main, Field::Rewrite, REWRITE, input);
    let input = opened_once_in_pane(input, Field::Rewrite, REWRITE);
    let words = if busy {
        "Saving..."
    } else if main.pull_rewrite_changed().is_some() {
        "Save over it"
    } else {
        "Save"
    };
    let save = Button::new(words)
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(busy || field.text.trim().is_empty())
        .build(look.paint())
        .on_press(save_with())
        .key("pull-comment-save");
    let cancel = Button::new("Cancel")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .disabled(busy)
        .build(look.paint())
        .on_press({
            let (page, id) = (main.pull_key().unwrap_or_default(), one.id.clone());
            move |app: &mut App| act(app, |main| main.cancel_pull_rewrite(&page, &id))
        })
        .key("pull-comment-cancel");
    let other = main.pull_rewrite_changed().map(|now| {
        let said = "Somebody changed it on the host since you began. It now reads:";
        col()
            .key("pull-comment-changed")
            .gap(4.0)
            .child(text(said).font(TINY).color(look.muted).wrap())
            .child(text(now.to_owned()).font(SMALL).color(look.text).wrap())
    });
    let buttons = row()
        .key("pull-comment-buttons")
        .gap(6.0)
        .child(save)
        .child(cancel);
    col()
        .key("pull-comment-rewrite")
        .gap(6.0)
        .child(input)
        .children(other)
        .child(buttons)
}

/// The words written over a comment that has since been deleted, to be copied or discarded.
pub(crate) fn gone(look: &Look, main: &Main) -> Option<El> {
    let (id, field) = main.pull_rewrite_gone()?;
    let (page, id) = (main.pull_key()?, id.to_owned());
    let pane = main.pane();
    let input = TextArea::new(field)
        .label("Your words for the deleted comment")
        .width(None)
        .auto_grow(2, 12)
        .return_inserts_newline(true)
        .on_edit(move |app: &mut App| app.field_of(pane, |main| main.pull_gone_mut(pane)));
    let input = comment_help_view::field(look, main, Field::Gone, "pull-comment-gone-field", input);
    let discard = Button::new("Discard")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, |main| main.cancel_pull_rewrite(&page, &id)))
        .key("pull-comment-discard");
    let said = "The comment you were editing is gone from the host. Your words are still here.";
    let block = col()
        .key("pull-comment-gone")
        .gap(6.0)
        .child(text(said).font(TINY).color(look.failed).wrap())
        .child(input)
        .child(row().key("pull-comment-gone-buttons").child(discard));
    Some(block)
}

/// The reactions on the description or on a comment.
pub(crate) fn reactions(
    look: &Look,
    main: &Main,
    subject: &str,
    read: &[Reaction],
    can: bool,
) -> Option<El> {
    let shown = main.pull_reactions(subject, read);
    if shown.is_empty() && !can {
        return None;
    }
    let page = main.pull_key()?;
    let how = Reacting {
        main,
        id: &page,
        open: main.pull_reacting(),
        react: Main::react_to_pull,
        toggle: Main::toggle_pull_reactions,
        close: Main::close_pull_reactions,
    };
    Some(reaction_bar(look, &how, subject, &shown, can))
}

pub(crate) fn conversation(now: i64, look: &Look, main: &Main, page: &Page, detail: &Detail) -> El {
    crate::pull_talk_list_view::conversation(now, look, main, page, detail)
        .children(gone(look, main))
}

/// One conversation of the list, with what hands it to the agent.
pub(crate) fn item(look: &Look, main: &Main, detail: &Detail, item: &Item, index: usize) -> El {
    let said = match item {
        Item::Comment(one) => {
            let key = if one.id.is_empty() {
                index.to_string()
            } else {
                one.id.clone()
            };
            remark(look, main, detail, one, &key)
        }
        Item::Thread(one) => thread(look, main, detail, one, true),
    };
    match crate::pull_ask_view::chat(look, main, detail, item) {
        Some(chat) => col().gap(4.0).child(said).child(chat),
        None => said,
    }
}

fn words(mode: &str) -> &'static str {
    match mode {
        "approve" => "Approve",
        "request-changes" => "Request changes",
        _ => "Comment",
    }
}

/// Where a comment or a review is written; nothing where neither can be.
pub(crate) fn composer(look: &Look, main: &Main, detail: &Detail) -> Option<El> {
    let mode = main.pull_mode();
    let offered = pull_talk::modes(detail);
    if offered.is_empty() || !main.pull_may_write() {
        return None;
    }
    let page = main.pull_key()?;
    let head = main.pull_page()?.seen_head().map(str::to_owned);
    let drawn = page.clone();
    let send_with = move || {
        let (page, head) = (drawn.clone(), head.clone());
        move |app: &mut App| {
            let Some(mode) = mode else { return };
            act(app, |main| {
                let press = Press::Review {
                    page: page.clone(),
                    mode,
                    head: head.clone(),
                };
                if !main.field_send_waits(Field::Draft, press) {
                    main.send_pull_review(&page, mode, head.as_deref())
                }
            });
        }
    };
    let busy = main.pull_sending();
    let choices = (offered.len() > 1 || mode.is_none()).then(|| {
        row()
            .key("pull-modes")
            .role("radiogroup")
            .label("Composer mode")
            .gap(6.0)
            .children(offered.iter().map(|&one| {
                let on = Some(one) == mode;
                row()
                    .key(format!("pull-mode:{one}"))
                    .role("radio")
                    .checked(on)
                    .focusable(true)
                    .label(words(one))
                    .h(26.0)
                    .px(10.0)
                    .radius(7.0)
                    .items_center()
                    .border(1.0, look.line)
                    .fill(if on { look.hover } else { Color::TRANSPARENT })
                    .hover_fill(look.hover)
                    .children(on.then(|| icon(&icons::CHECK, 12.0).color(look.text).mr(6.0)))
                    .child(text(words(one)).font(TINY_MEDIUM).color(look.text))
                    .on_press(move |app: &mut App| act(app, |main| main.set_pull_mode(one)))
            }))
    });
    let plain = !main.pull_reviewing();
    let held = if plain { 0 } else { main.pull_held().len() };
    let (label, placeholder) = match mode {
        _ if plain => ("Comment", "Leave a comment"),
        Some("approve") => ("Review summary", "Summarize your review (optional)"),
        _ if pull_talk::can_send_review(mode.unwrap_or_default(), "", held, &detail.provider) => {
            ("Review summary", "Summarize your review (optional)")
        }
        _ => ("Review summary", "Summarize your review"),
    };
    let pane = main.pane();
    let field = TextArea::new(main.pull_draft())
        .label(label)
        .placeholder(placeholder)
        .width(None)
        .auto_grow(3, 10)
        .return_inserts_newline(true)
        .disabled(busy)
        .on_edit(move |app: &mut App| app.field_of(pane, |main| main.pull_draft_mut(pane)));
    let field =
        comment_help_view::sending_field(look, main, Field::Draft, DRAFT, field, send_with());
    let dictated = main.field_is_held(Field::Draft);
    let preparing = main.field_prepares(Field::Draft);
    let advisory = (mode == Some("approve")
        && detail.viewer_permissions.approval_advisory == Some(true))
    .then(|| {
        quiet(
            look,
            "Without write access, your approval is visible but doesn't count toward required \
             reviews."
                .to_owned(),
        )
        .key("pull-advisory")
    });
    let send = Button::new(if busy {
        "Submitting..."
    } else if plain {
        "Comment"
    } else {
        "Submit review"
    })
    .variant(Variant::Default)
    .size(Size::Xs)
    .shortcut(SUBMIT_KEYS)
    .show_shortcut()
    .disabled(
        // While it records, the button sends what will have been said.
        busy || preparing
            || !mode.is_some_and(|mode| {
                let body = &main.pull_draft().text;
                dictated || pull_talk::can_send_review(mode, body, held, &detail.provider)
            })
            || (!plain && (main.pull_review_held_back() || main.pull_approving(&page))),
    )
    .build(look.paint())
    .on_press(send_with())
    .key("pull-send");
    let also = pull_talk::follow_up(detail)
        .filter(|_| plain)
        .map(|action| {
            let armed = action == "close" && main.pull_close_armed();
            let words = match action {
                "close" if armed => "Confirm close?",
                "close" => "Close with comment",
                _ => "Reopen with comment",
            };
            let page = page.clone();
            Button::new(words)
                .variant(Variant::Secondary)
                .size(Size::Xs)
                .disabled(
                    busy || preparing
                        || (!dictated && main.pull_draft().text.trim().is_empty())
                        || main.pull_stack_held(),
                )
                .build(look.paint())
                .on_press(keys::confirms(
                    Main::closing_asked,
                    move |app: &mut App, _: &mut Tx| {
                        let now = app.time();
                        act(app, |main| main.comment_and(&page, action, now));
                    },
                ))
                // Both labels as wide, so that the confirming press lands on the button.
                .min_w(170.0)
                .key(format!("pull-comment-{action}"))
        });
    let waiting = main.pull_held().len();
    let waiting = (waiting > 0).then(|| {
        let words = if waiting == 1 {
            "1 line comment".to_owned()
        } else {
            format!("{waiting} line comments")
        };
        let page = page.clone();
        row()
            .key("pull-held")
            .gap(6.0)
            .items_center()
            .child(quiet(look, words).key("count"))
            .child(
                row()
                    .key("pull-held-discard")
                    .role("button")
                    .focusable(true)
                    .label("Discard pending line comments")
                    .size(20.0, 20.0)
                    .radius(6.0)
                    .center()
                    .hover_fill(look.hover)
                    .on_press(move |app: &mut App| {
                        act(app, |main| main.discard_pull_held(&page, None));
                    })
                    .child(icon(&icons::CLOSE, 11.0).color(look.muted)),
            )
    });
    Some(
        card(look)
            .key("pull-composer")
            .children(waiting)
            .children(crate::pull_lines_view::stale(look, main).filter(|_| !plain))
            .children(choices)
            .child(field)
            .children(advisory)
            .child(
                row()
                    .key("pull-sending")
                    .flex_wrap()
                    .gap(8.0)
                    .child(send)
                    .children(also)
                    .children(comment_help_view::microphone(
                        look,
                        main,
                        Field::Draft,
                        DRAFT,
                    )),
            )
            // Last: what comes and goes here moves no control.
            .children(main.pull_comment_doubted().then(|| {
                let words = "The comment may already be posted: look at the conversations first.";
                crate::pull_comment_view::unheard(look, "pull-comment-unheard", words)
            }))
            .children(main.pull_send_doubted().then(|| {
                let words = "The review may already be posted: look at the conversations first.";
                crate::pull_comment_view::unheard(look, "pull-review-unheard", words)
            })),
    )
}
