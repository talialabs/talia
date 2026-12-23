//! The conversation of a pull request's page and the composer under it.

use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, TextArea};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_talk::{self, Item, Remark, Thread};
use talia_native_client::reactions::Reaction;

use crate::app::comment_help::Field;
use crate::app::commits::pulls::Page;
use crate::app::{App, Main, Screen};
use crate::git_actions::pull::{card, heading, quiet, waiting};
use crate::issues_view::{Reacting, reaction_bar};
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::opened::opened_in_pane;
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

fn draft_field(app: &mut App) -> &mut rune::TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.pull_draft_mut() {
            Some(field) => field,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn reply_field(app: &mut App) -> &mut rune::TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.pull_reply_mut() {
            Some(field) => field,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn rewrite_field(app: &mut App) -> &mut rune::TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.pull_rewriting_mut() {
            Some(field) => field,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// The open field of a comment, with what saves it and what drops it.
fn rewriting(look: &Look, main: &Main, one: &Remark, field: &rune::TextEdit) -> El {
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
    let input = TextArea::new(field)
        .label("Edit comment")
        .width(None)
        .auto_grow(2, 12)
        .return_inserts_newline(true)
        .disabled(busy)
        .on_edit(rewrite_field)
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
    let input = opened_in_pane(input, REWRITE);
    let words = if busy {
        "Saving..."
    } else if main.pull_rewrite_changed().is_some() {
        "Save over it"
    } else {
        "Save"
    };
    let save = Button::new(words)
        .variant(ButtonVariant::Contrast)
        .disabled(busy || field.text.trim().is_empty())
        .on_press(save_with())
        .build(&look.kit)
        .key("pull-comment-save");
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .disabled(busy)
        .on_press({
            let (page, id) = (main.pull_key().unwrap_or_default(), one.id.clone());
            move |app: &mut App| act(app, |main| main.cancel_pull_rewrite(&page, &id))
        })
        .build(&look.kit)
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

fn gone_field(app: &mut App) -> &mut rune::TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.pull_gone_mut() {
            Some(field) => field,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// The words written over a comment that has since been deleted, to be copied or discarded.
fn gone(look: &Look, main: &Main) -> Option<El> {
    let (id, field) = main.pull_rewrite_gone()?;
    let (page, id) = (main.pull_key()?, id.to_owned());
    let input = TextArea::new(field)
        .label("Your words for the deleted comment")
        .width(None)
        .auto_grow(2, 12)
        .return_inserts_newline(true)
        .on_edit(gone_field);
    let input = comment_help_view::field(look, main, Field::Gone, "pull-comment-gone-field", input);
    let discard = Button::new("Discard")
        .variant(ButtonVariant::Ghost)
        .on_press(move |app: &mut App| act(app, |main| main.cancel_pull_rewrite(&page, &id)))
        .build(&look.kit)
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

fn remark(look: &Look, main: &Main, detail: &Detail, one: &Remark, key: &str) -> El {
    let did = match one.review.as_deref().map(str::to_lowercase).as_deref() {
        Some("approved") => " approved",
        Some("changes_requested" | "changes-requested") => " requested changes",
        _ => "",
    };
    let day = one.at.split('T').next().unwrap_or_default();
    let kind = pull_talk::comment_kind(one);
    let can = pull_talk::can_react(detail, kind) && !one.id.is_empty() && main.pull_may_write();
    let open = main
        .pull_rewriting()
        .filter(|(id, _)| *id == one.id && !one.id.is_empty());
    let editable = pull_talk::can_edit(detail, one) && !one.id.is_empty();
    let offer = (editable && main.pull_may_write() && open.is_none()).then(|| {
        let (id, body) = (one.id.clone(), one.body.clone());
        small_button(look, format!("pull-edit:{}", one.id), "Edit", false)
            .on_press(move |app: &mut App| act(app, |main| main.rewrite_pull_comment(&id, &body)))
    });
    col()
        .key(format!("comment:{key}"))
        .gap(4.0)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(
                    text(format!("{}{did}", one.author))
                        .font(TINY_MEDIUM)
                        .color(look.title),
                )
                .child(text(day.to_owned()).font(TINY).color(look.faint))
                .child(el().grow(1.0))
                .children(offer),
        )
        .children(
            one.path
                .clone()
                .map(|path| text(path).font(TINY.mono()).color(look.muted).truncate()),
        )
        .children(match open {
            Some((_, field)) => Some(rewriting(look, main, one, field)),
            None => (!one.body.trim().is_empty()).then(|| {
                let key = format!("comment-body:{key}");
                crate::pull_media_view::pulled(look, main, detail, key, &one.body)
            }),
        })
        .children(reactions(look, main, &one.id, &one.reactions, can))
}

fn reply(page: String, thread: String) -> impl Fn(&mut App, &mut Tx) {
    move |app: &mut App, _: &mut Tx| act(app, |main| main.send_pull_reply(&page, &thread))
}

fn small_button(look: &Look, key: String, words: &str, busy: bool) -> El {
    Button::new(words)
        .variant(ButtonVariant::Ghost)
        .disabled(busy)
        .build(&look.kit)
        .key(key)
}

pub(crate) fn thread(look: &Look, main: &Main, detail: &Detail, one: &Thread) -> El {
    let id = one.id.clone();
    let place = match (&one.path, one.line) {
        (Some(path), Some(line)) => format!("{path}:{line}"),
        (Some(path), None) => path.clone(),
        (None, _) => "Conversation".to_owned(),
    };
    let folded = one.resolved && !main.pull_unfolded(&id);
    let mut marks = Vec::new();
    if one.resolved {
        marks.push("Resolved");
    }
    if one.outdated {
        marks.push("Outdated");
    }
    let count = if one.count == 1 {
        "1 comment".to_owned()
    } else {
        format!("{} comments", one.count)
    };
    let mut head = row()
        .gap(8.0)
        .items_center()
        .child(
            text(place.clone())
                .font(TINY.mono())
                .color(look.muted)
                .truncate()
                .min_w(0.0),
        )
        .children((!marks.is_empty()).then(|| text(marks.join(" · ")).font(TINY).color(look.faint)))
        .child(el().grow(1.0));
    if one.resolved {
        let words = if folded {
            format!("Show {count}")
        } else {
            "Hide".to_owned()
        };
        let toggled = id.clone();
        head = head.child(
            small_button(look, format!("pull-unfold:{id}"), &words, false).on_press(
                move |app: &mut App| {
                    act(app, |main| main.toggle_pull_unfolded(&toggled));
                },
            ),
        );
    }
    let block = col()
        .key(format!("pull-thread:{id}"))
        .label(format!("Thread on {place}"))
        .gap(8.0)
        .radius(10.0)
        .border(1.0, look.line)
        .px(10.0)
        .py(8.0)
        .child(head);
    if folded {
        return block;
    }
    let comments = one
        .comments
        .iter()
        .enumerate()
        .map(|(index, comment)| remark(look, main, detail, comment, &format!("{id}:{index}")));
    let left_out = one.count.saturating_sub(one.comments.len() as u64);
    let busy = main.pull_thread_busy(&id);
    let page = main.pull_key().unwrap_or_default();
    let may = main.pull_may_write();
    let replying = may && main.pull_replying() == Some(id.as_str());
    // Keyed, so that its buttons stay the same ones when a reply comes in above them.
    let mut actions = row().key("pull-thread-actions").gap(6.0).items_center();
    if may && pull_talk::can_reply(detail) {
        let toggled = id.clone();
        let words = if replying { "Cancel reply" } else { "Reply" };
        actions = actions.child(
            small_button(look, format!("pull-reply:{id}"), words, false).on_press(
                move |app: &mut App| {
                    act(app, |main| main.toggle_pull_reply(&toggled));
                },
            ),
        );
    }
    if may && pull_talk::can_resolve(detail, one) {
        let words = if one.resolved { "Unresolve" } else { "Resolve" };
        let resolved = !one.resolved;
        let (asked, on) = (id.clone(), page.clone());
        actions = actions.child(
            small_button(look, format!("pull-resolve:{id}"), words, busy).on_press(
                move |app: &mut App| {
                    act(app, |main| main.resolve_pull_thread(&on, &asked, resolved));
                },
            ),
        );
    }
    let field = replying.then(|| {
        let field = TextArea::new(main.pull_reply())
            .label("Reply")
            .placeholder("Write a reply")
            .width(None)
            .auto_grow(2, 8)
            // Return is a new line; with the command key it sends, as in the web app.
            .return_inserts_newline(true)
            .disabled(busy)
            .on_edit(reply_field)
            .on_submit(reply(page.clone(), id.clone()));
        let field = comment_help_view::field(look, main, Field::Reply, REPLY, field);
        let field = opened_in_pane(field, REPLY);
        let send = Button::new(if busy { "Sending..." } else { "Send reply" })
            .variant(ButtonVariant::Contrast)
            .disabled(busy || main.pull_reply().text.trim().is_empty())
            .on_press({
                let (page, thread) = (page.clone(), id.clone());
                move |app: &mut App| act(app, |main| main.send_pull_reply(&page, &thread))
            })
            .build(&look.kit)
            .key("pull-reply-send");
        col()
            .key("pull-reply-box")
            .gap(6.0)
            .child(field)
            .child(row().child(send))
    });
    block
        .children(comments)
        .children(rest(look, main, one, &page, left_out))
        .child(actions)
        .children(field)
}

/// What of a long conversation is not here: read from the host's next page, or else seen there.
fn rest(look: &Look, main: &Main, one: &Thread, page: &str, left_out: u64) -> Option<El> {
    let id = one.id.clone();
    if let Some(cursor) = one.cursor.clone() {
        let busy = main.pull_more_busy(&id);
        let words = if busy { "Loading..." } else { "Load more comments" };
        let (page, thread) = (page.to_owned(), id.clone());
        let button = small_button(look, format!("pull-more:{id}"), words, busy).on_press(
            move |app: &mut App| {
                act(app, |main| {
                    main.load_more_pull_comments(&page, &thread, &cursor);
                });
            },
        );
        return Some(row().key("pull-thread-more").child(button));
    }
    if left_out == 0 {
        return None;
    }
    let words = if left_out == 1 {
        "1 more reply".to_owned()
    } else {
        format!("{left_out} more replies")
    };
    let url = one.comments.iter().find_map(|comment| comment.url.clone());
    let link = url.filter(|url| url.starts_with("https://")).map(|url| {
        row()
            .key(format!("pull-more-host:{id}"))
            .role("link")
            .focusable(true)
            .label("View on host")
            .px(4.0)
            .radius(6.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if tx.open_url(&url).is_err() {
                    act(app, |main| {
                        main.notify(
                            crate::app::notices::Notice::error("Unable to open link")
                                .text(url.clone()),
                        );
                    });
                }
            })
            .child(text("View on host").font(TINY).color(look.link))
    });
    Some(
        row()
            .key("pull-thread-more")
            .gap(8.0)
            .items_center()
            .child(quiet(look, words))
            .children(link),
    )
}

pub(crate) fn conversation(look: &Look, main: &Main, page: &Page, detail: &Detail) -> El {
    let title = heading(look, "Conversation");
    // A read that failed leaves what was read before, with why above it.
    let error = page.said_error.as_ref().map(|error| {
        quiet(look, error.clone())
            .color(look.failed)
            .key("pull-said-error")
    });
    let body = match &page.talk {
        None if error.is_some() => col(),
        None => col().child(waiting(look, "Loading comments…")),
        Some(talk) if talk.items.is_empty() => {
            col().child(quiet(look, "No comments yet.".to_owned()))
        }
        Some(talk) => col()
            .gap(10.0)
            .children({ talk.items.iter().enumerate() }.map(|(index, item)| {
                let said = match item {
                    Item::Comment(one) => {
                        let key = if one.id.is_empty() {
                            index.to_string()
                        } else {
                            one.id.clone()
                        };
                        remark(look, main, detail, one, &key)
                    }
                    Item::Thread(one) => thread(look, main, detail, one),
                };
                match crate::pull_ask_view::chat(look, main, detail, item) {
                    Some(chat) => col().gap(4.0).child(said).child(chat),
                    None => said,
                }
            })),
    };
    card(look)
        .key("pull-conversation")
        .child(title)
        .children(error)
        .child(body.key("pull-said"))
        .children(gone(look, main))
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
                main.send_pull_review(&page, mode, head.as_deref())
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
    let field = TextArea::new(main.pull_draft())
        .label(label)
        .placeholder(placeholder)
        .width(None)
        .auto_grow(3, 10)
        .return_inserts_newline(true)
        .disabled(busy)
        .on_edit(draft_field)
        .on_submit({
            let send = send_with();
            move |app: &mut App, _: &mut Tx| send(app)
        });
    let field = comment_help_view::field(look, main, Field::Draft, DRAFT, field);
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
    .variant(ButtonVariant::Contrast)
    .disabled(
        busy || !mode.is_some_and(|mode| {
            let body = &main.pull_draft().text;
            pull_talk::can_send_review(mode, body, held, &detail.provider)
        }) || (!plain && (main.pull_review_held_back() || main.pull_approving(&page))),
    )
    .on_press(send_with())
    .build(&look.kit)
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
                .variant(ButtonVariant::Neutral)
                .disabled(
                    busy || main.pull_draft().text.trim().is_empty() || main.pull_stack_held(),
                )
                .on_press(move |app: &mut App| {
                    let now = app.time();
                    act(app, |main| main.comment_and(&page, action, now));
                })
                .build(&look.kit)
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
                    .children(also),
            ),
    )
}
