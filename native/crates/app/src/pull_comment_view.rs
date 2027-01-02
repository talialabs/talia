//! One comment and one thread of a pull request (`WorkItemCommentCard`, `ReviewThreadCard`,
//! `PullRequestReviewEntry`, `PullRequestCommentBody`, `PullRequestMoreReplies`).

use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::TextArea;
use talia_native_client::commits::pulls::Detail;
use talia_native_client::issues::Actor;
use talia_native_client::pull_comment::{self, Outcome};
use talia_native_client::pull_talk::{self, Remark, Thread};
use talia_native_client::time::{Millis, age, millis};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::comment_help::Field;
use crate::app::dictation::Press;
use crate::app::{App, Main};
use crate::git_actions::pull::quiet;
use crate::issues_view::avatar;
use crate::late::{self, What};
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::opened::opened_once_in_pane;
use crate::pull_talk_view::{REPLY, reactions, rewriting};
use crate::{comment_help_view, pull_media_view};

/// How wide the rule beside the replies is.
const RULE: f32 = 2.0;

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// Said above words that went out and were not heard of.
pub(crate) fn unheard(look: &Look, key: &'static str, words: &'static str) -> El {
    let words = text(words).font(SMALL).color(look.waiting);
    words.wrap().role("status").key(key)
}

/// Sends the reply, or has it sent once what is being said is written.
fn send_reply(main: &mut Main, page: &str, thread: &str) {
    let press = Press::Reply {
        page: page.to_owned(),
        thread: thread.to_owned(),
    };
    if !main.field_send_waits(Field::Reply, press) {
        main.send_pull_reply(page, thread);
    }
}

/// In the head line of a comment or a conversation, and in a line of small words.
fn small_button(look: &Look, key: String, words: &str, off: bool) -> El {
    sized_button(Size::Xs, look, key, words, off)
}

fn button(look: &Look, key: String, words: &str, off: bool) -> El {
    sized_button(Size::Compact, look, key, words, off)
}

fn sized_button(size: Size, look: &Look, key: String, words: &str, off: bool) -> El {
    Button::new(words)
        .variant(Variant::Ghost)
        .size(size)
        .disabled(off)
        .build(look.paint())
        .key(key)
}

/// A press that opens `url` in the person's browser.
fn opens(el: El, url: String) -> El {
    el.on_press(move |app: &mut App, tx: &mut Tx| {
        if tx.open_url(&url).is_err() {
            act(app, |main| {
                main.notify(
                    crate::app::notices::Notice::error("Unable to open link").text(url.to_string()),
                );
            });
        }
    })
}

/// How long ago, which opens the remark on the host where the host says where it is.
fn when(look: &Look, main: &Main, one: &Remark, key: &str) -> El {
    let words = millis(&one.at).map_or_else(String::new, |at| ago(at, main.outbox_time()));
    let words = text(words).font(TINY).color(look.faint);
    match one.url.clone() {
        None => words,
        Some(url) => opens(
            row()
                .key(format!("pull-when:{key}"))
                .role("link")
                .focusable(true)
                .label(format!("Open {}'s comment on the host", one.author))
                .radius(4.0)
                .hover_fill(look.hover)
                .child(words),
            url,
        ),
    }
}

fn ago(then: Millis, now: Millis) -> String {
    match age(then, now).as_str() {
        "now" => "just now".to_owned(),
        age => format!("{age} ago"),
    }
}

fn verdict_color(look: &Look, review: Option<&str>) -> Color {
    match pull_comment::outcome(review) {
        Some(Outcome::Approved) => look.added,
        Some(Outcome::ChangesRequested) => look.failed,
        _ => look.muted,
    }
}

/// The mark of a verdict or of another state of a review.
fn badge(look: &Look, review: Option<&str>) -> Option<El> {
    let review = review.filter(|state| !state.trim().is_empty())?;
    let color = verdict_color(look, Some(review));
    Some(
        row()
            .px(6.0)
            .radius(8.0)
            .border(1.0, color.alpha(0.5))
            .child(
                text(pull_comment::state_label(review))
                    .font(TINY)
                    .color(color),
            ),
    )
}

fn face(look: &Look, login: &str) -> El {
    let actor = Actor {
        login: login.to_owned(),
        name: None,
    };
    avatar(look, &actor)
}

/// "Fix", in this thread where one is beside the page, else in a new one.
fn fix_button(look: &Look, main: &Main, id: &str, thread: Option<&str>) -> El {
    let here = main.hands_off();
    let words = if here { "Fix" } else { "Fix in a thread" };
    let off = !here && main.pull_fix_off();
    let page = main.pull_key().unwrap_or_default();
    let (id, thread) = (id.to_owned(), thread.map(str::to_owned));
    small_button(look, format!("pull-fix:{id}"), words, off).on_press(
        move |app: &mut App, tx: &mut Tx| {
            act(app, |main| {
                main.fix_pull_finding(&page, thread.as_deref(), &id);
            });
            app.hand_over(tx);
        },
    )
}

/// The words of a remark with its pictures: a long one shows its start until asked for.
fn body(look: &Look, main: &Main, detail: &Detail, one: &Remark, key: &str) -> El {
    let full = format!("full:{key}");
    let open = main.pull_unfolded(&full);
    let short = pull_comment::cut(&one.body, pull_comment::CUT_LINES);
    let words = match &short {
        Some(short) if !open => short.as_str(),
        _ => one.body.as_str(),
    };
    let drawn = pull_media_view::pulled(look, main, detail, format!("comment-body:{key}"), words);
    if short.is_none() {
        return drawn;
    }
    let said = if open {
        "Show less"
    } else {
        "Show full comment"
    };
    let more =
        button(look, format!("pull-full:{key}"), said, false).on_press(move |app: &mut App| {
            act(app, |main| main.toggle_pull_unfolded(&full));
        });
    col().gap(2.0).child(drawn).child(row().child(more))
}

/// The words, or the field that rewrites them.
fn said(look: &Look, main: &Main, detail: &Detail, one: &Remark, key: &str) -> Option<El> {
    let open = main
        .pull_rewriting()
        .filter(|(id, _)| *id == one.id && !one.id.is_empty());
    match open {
        Some((_, field)) => Some(rewriting(look, main, one, field)),
        None => (!one.body.trim().is_empty()).then(|| body(look, main, detail, one, key)),
    }
}

fn edit_button(size: Size, look: &Look, main: &Main, detail: &Detail, one: &Remark) -> Option<El> {
    let editable = pull_talk::can_edit(detail, one) && !one.id.is_empty();
    let rewriting = { main.pull_rewriting() }.is_some_and(|(id, _)| id == one.id);
    (editable && main.pull_may_write() && !rewriting).then(|| {
        let (id, body) = (one.id.clone(), one.body.clone());
        sized_button(size, look, format!("pull-edit:{}", one.id), "Edit", false)
            .on_press(move |app: &mut App| act(app, |main| main.rewrite_pull_comment(&id, &body)))
    })
}

fn reacted(look: &Look, main: &Main, detail: &Detail, one: &Remark) -> Option<El> {
    let kind = pull_talk::comment_kind(one);
    let can = pull_talk::can_react(detail, kind) && !one.id.is_empty() && main.pull_may_write();
    reactions(look, main, &one.id, &one.reactions, can)
}

/// Where in a file it is.
fn place_of(look: &Look, path: String) -> El {
    text(path).font(TINY.mono()).color(look.muted).truncate()
}

/// A review: one line until opened.
fn entry(look: &Look, main: &Main, detail: &Detail, one: &Remark, key: &str) -> El {
    let words = !one.body.trim().is_empty();
    let detailed = words || !one.reactions.is_empty() || pull_talk::can_edit(detail, one);
    let shut_as = format!("open:{key}");
    let open = detailed
        && (main.pull_unfolded(&shut_as) || { main.pull_rewriting() }
            .is_some_and(|(id, _)| id == one.id && !id.is_empty()));
    let name = format!(
        "{} {}",
        one.author,
        pull_comment::did(one.review.as_deref())
    );
    let mut line = row()
        .key(format!("pull-entry:{key}"))
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .child(face(look, &one.author))
        .child(
            text(name.clone())
                .font(TINY_MEDIUM)
                .color(verdict_color(look, one.review.as_deref()))
                .truncate()
                .min_w(0.0),
        )
        .child(
            text(if open {
                String::new()
            } else {
                pull_comment::preview(&one.body)
            })
            .font(TINY)
            .color(look.muted)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
        )
        .child(when(look, main, one, key));
    if detailed {
        line = line
            .role("button")
            .focusable(true)
            .label(name)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                act(app, |main| main.toggle_pull_unfolded(&shut_as));
            });
    }
    let fix = (pull_comment::fixable(one) && !one.id.is_empty())
        .then(|| fix_button(look, main, &one.id, None));
    let head = row()
        .gap(4.0)
        .items_center()
        // The button goes under who said what where it leaves that no room.
        .flex_wrap()
        .justify_end()
        .child(line.grow(1.0).shrink().flex_basis(240.0).min_w(0.0))
        .children(fix);
    let below = open.then(|| {
        col()
            .key(format!("pull-entry-body:{key}"))
            .gap(4.0)
            .children(
                edit_button(Size::Compact, look, main, detail, one).map(|edit| row().child(edit)),
            )
            .children(said(look, main, detail, one, key))
            .children(reacted(look, main, detail, one))
    });
    col()
        .key(format!("comment:{key}"))
        .gap(4.0)
        .child(head)
        .children(below)
}

/// A comment, or the first or a later one of a thread (`thread` names it, `reply` says that it
/// answers).
fn card(
    look: &Look,
    main: &Main,
    detail: &Detail,
    one: &Remark,
    key: &str,
    thread: Option<&Thread>,
    reply: bool,
) -> El {
    let on_line = thread.is_some_and(|thread| thread.path.is_some());
    // A thread on a line is fixed as a whole, from its head.
    let fix = (!reply && !on_line && pull_comment::fixable(one) && !one.id.is_empty()).then(|| {
        let thread = thread.map(|thread| thread.id.as_str());
        fix_button(look, main, &one.id, thread)
    });
    col()
        .key(format!("comment:{key}"))
        .gap(4.0)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(face(look, &one.author))
                .child(text(one.author.clone()).font(TINY_MEDIUM).color(look.title))
                .child(when(look, main, one, key))
                .children(badge(look, one.review.as_deref()))
                .child(el().grow(1.0))
                .children(fix)
                .children(edit_button(Size::Xs, look, main, detail, one)),
        )
        .children(
            { one.path.clone() }
                .filter(|_| thread.is_none())
                .map(|path| place_of(look, path)),
        )
        .children(said(look, main, detail, one, key))
        .children(reacted(look, main, detail, one))
}

/// A comment or a review that stands by itself.
pub(crate) fn remark(look: &Look, main: &Main, detail: &Detail, one: &Remark, key: &str) -> El {
    if one.kind == "review" {
        entry(look, main, detail, one, key)
    } else {
        card(look, main, detail, one, key, None, false)
    }
}

/// The replies, set in behind a rule.
fn set_in(look: &Look, replies: Vec<El>) -> El {
    row()
        .gap(10.0)
        .child(el().w(RULE).fill(look.line))
        .child(col().gap(8.0).grow(1.0).min_w(0.0).children(replies))
}

/// What of a long conversation is not here: read from the host's next page, or else "N more
/// replies" with the way to the host.
fn more_replies(look: &Look, main: &Main, one: &Thread) -> Option<El> {
    if let Some(cursor) = one.cursor.clone() {
        let busy = main.pull_more_busy(&one.id);
        let what = What::MoreComments;
        let lost = main.pull_more_lost(&one.id, &cursor);
        let told = lost.and_then(|lost| late::told(what, &main.stand_of(Some(lost))));
        let (page, thread) = (main.pull_key().unwrap_or_default(), one.id.clone());
        let at = cursor.clone();
        let load = move |main: &mut Main| main.load_more_pull_comments(&page, &thread, &at);
        let button = match &told {
            Some(told) => { told.retry }.map(|asked| late::retry(look.paint(), what, asked, load)),
            None => {
                let words = if busy || lost.is_some() {
                    "Loading..."
                } else {
                    "Load more comments"
                };
                let button = Button::new(words)
                    .variant(Variant::Ghost)
                    .size(Size::Compact)
                    .busy(busy || lost.is_some())
                    .build(look.paint())
                    .on_press(move |app: &mut App| act(app, |main| load(main)));
                Some(button)
            }
        };
        // The same button whatever it says, so that it keeps the keyboard. Once it goes the
        // conversation has that.
        let (of, place) = (one.id.clone(), format!("pull-thread:{}", one.id));
        let button = button.map(|button| {
            let button = button.key(format!("pull-more:{}", one.id));
            late::to_place(button, &place, move |main| {
                main.pull_more_cursor(&of).as_ref() == Some(&cursor) && {
                    main.pull_more_lost(&of, &cursor)
                }
                .is_none_or(|lost| main.offers_again(Some(lost)))
            })
        });
        let said = told.map(|told| late::words(look, &told).key("pull-more-why").role("status"));
        return Some(
            row()
                .key("pull-thread-more")
                .gap(8.0)
                .items_center()
                .children(said)
                .children(button),
        );
    }
    let left_out = one.count.saturating_sub(one.comments.len() as u64);
    if left_out == 0 {
        return None;
    }
    let words = if left_out == 1 {
        "1 more reply".to_owned()
    } else {
        format!("{left_out} more replies")
    };
    let link = { one.comments.first() }
        .and_then(|first| first.url.clone())
        .map(|url| {
            let button = small_button(look, format!("pull-more:{}", one.id), "View on host", false);
            opens(button, url)
        });
    Some(
        row()
            .gap(6.0)
            .items_center()
            .child(quiet(look, words))
            .children(link),
    )
}

/// The code a thread is about, shown where the thread is not under it already.
fn quoted(look: &Look, one: &Thread) -> Option<El> {
    let lines = one.snippet.iter().enumerate().map(|(index, line)| {
        let tint = match line.kind.as_str() {
            "added" => Some(look.added),
            "deleted" => Some(look.removed),
            _ => None,
        };
        let number = line.line.map(|line| line.to_string()).unwrap_or_default();
        let held = row()
            .key(format!("snippet:{index}"))
            .gap(10.0)
            .px(8.0)
            .items_center()
            .child(text(number).font(TINY.mono()).color(look.faint).w(28.0))
            .child(
                text(line.text.clone())
                    .font(TINY.mono())
                    .color(look.text)
                    .truncate()
                    .min_w(0.0),
            );
        match tint {
            Some(tint) => held.fill(tint.alpha(0.14)),
            None => held,
        }
    });
    (!one.snippet.is_empty()).then(|| {
        col()
            .key("pull-snippet")
            .radius(6.0)
            .fill(look.code)
            .py(4.0)
            .children(lines)
    })
}

/// `quote`: the thread stands by itself, so the code it is about is drawn with it.
pub(crate) fn thread(look: &Look, main: &Main, detail: &Detail, one: &Thread, quote: bool) -> El {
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
    } else if one.path.is_some() {
        marks.push("Unresolved");
    }
    if one.outdated {
        marks.push("Outdated");
    }
    let count = if one.count == 1 {
        "1 comment".to_owned()
    } else {
        format!("{} comments", one.count)
    };
    // Where the file's path has no room beside the rest, the rest goes under it.
    let mut head = row()
        .flex_wrap()
        .gap(8.0)
        .items_center()
        .child(
            text(place.clone())
                .font(TINY.mono())
                .color(look.muted)
                // The name of the file and the line stand at its end.
                .truncate_head()
                .min_w(0.0),
        )
        .children((!marks.is_empty()).then(|| text(marks.join(" · ")).font(TINY).color(look.faint)))
        .child(el().grow(1.0));
    let fixable = one.path.is_some() && one.comments.iter().any(pull_comment::fixable);
    if fixable && !one.resolved {
        head = head.child(fix_button(look, main, &id, Some(&id)));
    }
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
        .radius(values::ROW_CARD)
        .border(1.0, look.line)
        .px(10.0)
        .py(8.0)
        .child(head);
    let block = late::holds(main, block, &format!("pull-thread:{id}"));
    if folded {
        return block;
    }
    let mut comments = one.comments.iter().enumerate().map(|(index, comment)| {
        let key = format!("{id}:{index}");
        card(look, main, detail, comment, &key, Some(one), index > 0)
    });
    let first = comments.next();
    let replies: Vec<El> = comments.collect();
    let replies = (!replies.is_empty()).then(|| set_in(look, replies));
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
            button(look, format!("pull-reply:{id}"), words, false).on_press(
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
            button(look, format!("pull-resolve:{id}"), words, busy).on_press(
                move |app: &mut App| {
                    act(app, |main| main.resolve_pull_thread(&on, &asked, resolved));
                },
            ),
        );
    }
    let pane = main.pane();
    let field = replying.then(|| {
        let field = TextArea::new(main.pull_reply())
            .label("Reply")
            .placeholder("Write a reply")
            .width(None)
            .auto_grow(2, 8)
            // Return is a new line; with the command key it sends, as in the web app.
            .return_inserts_newline(true)
            .disabled(busy)
            .on_edit(move |app: &mut App| app.field_of(pane, |main| main.pull_reply_mut(pane)));
        let send = {
            let (page, thread) = (page.clone(), id.clone());
            move |app: &mut App| act(app, |main| send_reply(main, &page, &thread))
        };
        let field =
            comment_help_view::sending_field(look, main, Field::Reply, REPLY, field, send.clone());
        let field = opened_once_in_pane(field, Field::Reply, REPLY);
        let empty = main.pull_reply().text.trim().is_empty();
        let held = main.field_is_held(Field::Reply);
        let send = Button::new(if busy { "Sending..." } else { "Send reply" })
            .variant(Variant::Default)
            .size(Size::Compact)
            .disabled(main.field_prepares(Field::Reply) || (empty && !held))
            .busy(busy)
            .build(look.paint())
            .on_press(send)
            .key("pull-reply-send");
        let doubt = main.pull_reply_doubted().then(|| {
            let words = "The reply may already be posted: look at the conversation first.";
            unheard(look, "pull-reply-unheard", words)
        });
        col()
            .key("pull-reply-box")
            .gap(6.0)
            .child(field)
            .child(
                row()
                    .gap(6.0)
                    .child(send)
                    .children(comment_help_view::microphone(
                        look,
                        main,
                        Field::Reply,
                        REPLY,
                    )),
            )
            // Last: what comes and goes here moves no control.
            .children(doubt)
    });
    block
        .children(quote.then(|| quoted(look, one)).flatten())
        .children(first)
        .children(replies)
        .children(more_replies(look, main, one))
        .child(actions)
        .children(field)
}
