//! The rows of a linked thread. What only shows something is drawn as in every thread; a row
//! with something to press, a picture or a link is drawn here, so that nothing of it reaches a
//! file or a thread of the shown server (`ReadOnlyThreadTimeline`).

use std::collections::HashMap;

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::MissingImage;
use talia_native_client::events::{self, Author};
use talia_native_client::thread::{Item, Kind, Older, Status};
use talia_native_client::timeline::Row;
use talia_native_client::{attached, linked};

use crate::agent_sign;
use crate::app::linked::Read;
use crate::app::notices::Notice;
use crate::app::{App, Aside, Main};
use crate::events_view;
use crate::look::{BODY, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::rows::{self, Shown};
use crate::tables;
use crate::{approval, ask, broadcast_view, code_blocks_view, icons};

#[allow(clippy::too_many_arguments)]
pub(super) fn view(
    app: &App,
    main: &Main,
    look: &Look,
    dark: bool,
    read: &Read,
    line: &Row,
    aside: &Aside,
    open: bool,
    tight: bool,
) -> El {
    let around = Default::default();
    let pictures = HashMap::new();
    let shown = Shown {
        look,
        open,
        now: app.now,
        aside,
        root: None,
        tight,
        pictures: &pictures,
        seen: main.seen(),
        code: &main.code_blocks,
        html: &main.html,
        apps: &main.mcp_frame,
        dark,
        place: crate::app::html::Place::Side,
        pane: main.pane(),
        secrets: &main.secrets,
        handoffs: &main.handoff_cards,
        around: &around,
        link_cards: &main.link_cards,
        machines: &app.machines.known,
        links: main,
        beside: Some(""),
        error: Default::default(),
    };
    match line {
        Row::Older(older) => earlier(look, read, *older),
        // Its pictures are on the other machine.
        Row::Viewed { .. } => col(),
        Row::Item(item) => match own(&shown, read, item) {
            Some(drawn) if rows::is_step(item) => rows::apart(drawn, tight),
            Some(drawn) => drawn,
            None => rows::view(line, &shown),
        },
        Row::Member(item) => match own(&shown, read, item) {
            Some(drawn) => col().pl(16.0).pb(4.0).child(drawn),
            None => rows::view(line, &shown),
        },
        Row::Answer(item) => answer(&shown, item),
        Row::Meta { item, .. } => match &item.kind {
            Kind::Assistant { text, .. } => col().pt(2.0).pb(16.0).child(meta(&shown, item, text)),
            _ => col(),
        },
        Row::Working {
            preview,
            since,
            paused,
            compacting,
            ..
        } => {
            // A turn's warnings open over the thread of this window, which this is not.
            let quiet = Row::Working {
                preview: preview.clone(),
                since: *since,
                paused: *paused,
                compacting: *compacting,
                warnings: Vec::new(),
                history: None,
            };
            rows::view(&quiet, &shown)
        }
        _ => rows::view(line, &shown),
    }
}

/// The row where this thread draws it itself.
fn own(shown: &Shown, read: &Read, item: &Item) -> Option<El> {
    let look = shown.look;
    let drawn = match &item.kind {
        Kind::User { .. } => user(shown, item),
        Kind::Assistant { text, streaming } => col()
            .pb(10.0)
            .child(said(shown, &item.id, text, *streaming))
            .children(events_view::cut_off(look, item)),
        Kind::SentMessage(text) => col().pb(10.0).child(said(shown, &item.id, text, false)),
        Kind::Plan { text, streaming } => plan(shown, item, text, *streaming),
        Kind::Agent(agent) => {
            let elsewhere = agent.remote.as_ref();
            let elsewhere = elsewhere.map(|remote| format!(" on {}", remote.label));
            let words = format!(
                "{}{} · {}",
                agent.title,
                elsewhere.unwrap_or_default(),
                agent.state.label()
            );
            signed(look, agent_sign::logo(look, &agent.driver, 14.0), words)
        }
        Kind::Approval(approval) if approval.waiting.pending => {
            let what = talia_native_client::approval_text::line(&approval.prompt, 300);
            let words = format!("Waiting for approval: {what}");
            plain(look, &icons::QUESTION, words)
        }
        Kind::Approval(one) => approval::answered(one, item.status == Status::Done, look),
        Kind::Question(asked) => {
            let said = asked.given.iter().map(|(_, answer)| answer.as_str());
            let said = said.collect::<Vec<_>>().join(" · ").replace('\n', " ");
            let words = format!("{} {said}", ask::title(asked));
            let id = item.id.clone();
            let head = plain(look, &icons::QUESTION, words.trim().to_owned())
                .role("button")
                .focusable(true)
                .hover_fill(look.hover)
                .expanded(shown.open)
                .on_press(move |app: &mut App, tx: &mut Tx| rows::toggle(app, tx, &id));
            let history = shown.open.then(|| {
                col()
                    .pl(24.0)
                    .pt(6.0)
                    .pb(14.0)
                    .child(ask::history(look, asked))
            });
            col().child(head).children(history)
        }
        Kind::Secret(asked) => plain(look, &icons::QUESTION, format!("Asked for {}", asked.label)),
        Kind::Handoff(_) => plain(
            look,
            &icons::MONITOR_UP,
            "Asked to move this thread to another machine".to_owned(),
        ),
        Kind::Link(_) => plain(
            look,
            &icons::QUESTION,
            "Asked for a link to another machine".to_owned(),
        ),
        Kind::McpSignIn(asked) => plain(
            look,
            &icons::QUESTION,
            format!("{} needs a sign-in", asked.server),
        ),
        Kind::ContextHandoff(_) => plain(
            look,
            &icons::ARROWS_RIGHT_LEFT,
            "Context handoff".to_owned(),
        ),
        Kind::Fork { from, .. } => {
            let words = match from {
                true => "Forked from conversation",
                false => "Conversation fork",
            };
            plain(look, &icons::FORK, words.to_owned()).pb(8.0)
        }
        // A file or visual lives on the linked machine, which this client has no way to ask.
        Kind::Page(_) | Kind::App(_) => col().py(6.0).child(
            text(format!(
                "Open this thread on {} to see this visual.",
                read.label()
            ))
            .font(SMALL)
            .color(look.muted)
            .wrap(),
        ),
        _ => return None,
    };
    Some(drawn)
}

/// A quiet line: a sign and words.
fn plain(look: &Look, sign: &'static rune::Icon, words: String) -> El {
    signed(look, icon(sign, 14.0).color(look.muted), words)
}

/// A line of one sentence behind its sign.
fn signed(look: &Look, sign: El, words: String) -> El {
    row()
        .key("linked-line")
        .min_h(24.0)
        .gap(10.0)
        .items_center()
        .radius(6.0)
        .child(sign)
        .child(
            text(words)
                .font(SMALL)
                .color(look.muted)
                .min_w(0.0)
                .truncate(),
        )
}

fn earlier(look: &Look, read: &Read, older: Older) -> El {
    let words = match older {
        Older::Loading => "Loading earlier turns…",
        _ => "Load earlier turns",
    };
    let (machine, thread) = read.at();
    let (machine, thread) = (machine.to_owned(), thread.to_owned());
    let button = row()
        .key("linked-earlier")
        .h(28.0)
        .px(10.0)
        .radius(8.0)
        .items_center()
        .role("button")
        .focusable(true)
        .press_on_return()
        .label("Load earlier turns")
        .aria_disabled(older == Older::Loading)
        .hover_fill(look.hover)
        .child(text(words).font(SMALL).color(look.muted));
    let button = match older {
        Older::Loading => button,
        _ => button.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.load_older_linked(&machine, &thread);
            }
        }),
    };
    let failed = (older == Older::Failed).then(|| {
        text("Could not load earlier turns. Try again.")
            .font(TINY)
            .color(look.failed)
    });
    col()
        .py(8.0)
        .gap(4.0)
        .items_center()
        .children(failed)
        .child(button)
}

/// Markdown as the thread's own answers have it, without what reads or opens files.
fn markdown(shown: &Shown, key: String, words: &str, streaming: bool) -> El {
    let look = shown.look;
    let markdown = tables::markdown(words, false)
        .key(key.clone())
        .style(look.markdown.clone())
        .streaming(streaming)
        .selectable(true)
        .wrap_anywhere(true)
        // Nothing of it is fetched: an image is its words.
        .missing_image(MissingImage::AltText)
        .on_link_tx(press);
    let markdown = broadcast_view::written(markdown);
    code_blocks_view::frames(markdown, look, &key, words, streaming, shown.code)
        .build(&look.kit)
        .selection_group(false)
}

/// A link of its words: an address of the web opens in the browser, nothing else does anything
/// here.
fn press(app: &mut App, url: &str, tx: &mut Tx) {
    let opened = linked::opens_here(url) && tx.open_url(url).is_ok();
    if !opened && let Some(main) = app.main_mut() {
        main.notify(Notice::error("Unable to open link").text(url.to_string()));
    }
}

fn said(shown: &Shown, id: &str, words: &str, streaming: bool) -> El {
    col()
        .py(2.0)
        .role("article")
        .label("Answer")
        .child(markdown(shown, format!("text:{id}"), words, streaming))
}

/// The last answer of a turn, with a button to copy it.
fn answer(shown: &Shown, item: &Item) -> El {
    let Kind::Assistant { text: words, .. } = &item.kind else {
        return col();
    };
    let meta = meta(shown, item, words).mt(6.0).group_opacity(0.0, 1.0);
    col()
        .hover_group()
        .pb(16.0)
        .child(said(shown, &item.id, words, false))
        .child(meta)
}

/// What can be done with an answer, and when it was said.
fn meta(shown: &Shown, item: &Item, words: &str) -> El {
    let look = shown.look;
    let at = item.completed.or(item.started);
    row()
        .key("meta")
        .h(24.0)
        .gap(8.0)
        .items_center()
        .children(events_view::ended(look, item))
        .child(rows::copy_button(
            look.muted,
            look.hover,
            "copy-answer",
            "Copy answer",
            words,
        ))
        .children(at.map(|at| {
            text(talia_native_client::time::clock(at, shown.now))
                .font(TINY)
                .color(look.muted)
        }))
}

/// A sent message: its words, and the names of what it carried, whose bytes are not here.
fn user(shown: &Shown, item: &Item) -> El {
    let look = shown.look;
    let Kind::User {
        text: words,
        attachments,
        context,
        author,
        ..
    } = &item.kind
    else {
        return col();
    };
    let carried = attached::attached(attachments);
    let (plain, _) = events::chips(words, context, &carried);
    let from = match author {
        Author::You => None,
        Author::T3Code => Some("Sent by talia".to_owned()),
        Author::Agent(_) => Some("Agent".to_owned()),
        Author::Automation(_) => Some("Automation".to_owned()),
        Author::Guest(name) => Some(name.clone()),
        Author::Moved(_) => Some("Thread moved".to_owned()),
    };
    let long = plain.len() > 1_100 || plain.lines().count() > 16;
    let body = text(plain.clone())
        .font(BODY.lh(22.0))
        .color(look.text)
        .wrap_anywhere()
        .selectable(true);
    let body = match long && !shown.open {
        true => col()
            .max_h(176.0)
            .clip_fade_linear(0.0, 0.0, 0.0, 28.0)
            .child(body),
        false => body,
    };
    let id = item.id.clone();
    let more = long.then(|| {
        let words = if shown.open {
            "Show less"
        } else {
            "Show full message"
        };
        row().mt(6.0).justify_end().child(
            text(words)
                .key("full")
                .font(SMALL_MEDIUM)
                .color(look.muted)
                .role("button")
                .focusable(true)
                .expanded(shown.open)
                .on_press(move |app: &mut App, tx: &mut Tx| rows::toggle(app, tx, &id)),
        )
    });
    let bubble = (!plain.trim().is_empty()).then(|| {
        col()
            .key("bubble")
            .role("article")
            .label("Message")
            .max_w_frac(0.8)
            .px(14.0)
            .py(10.0)
            .radius(14.0)
            .fill(look.bubble)
            .child(body)
            .children(more)
    });
    let files = carried.into_iter().map(|one| {
        row()
            .key(format!("linked-file:{}", one.id))
            .px(8.0)
            .h(24.0)
            .gap(6.0)
            .items_center()
            .radius(8.0)
            .border(1.0, look.line)
            .child(icon(&icons::FILE, 12.0).color(look.muted))
            .child(text(one.name).font(TINY).color(look.muted).truncate())
    });
    let copy = (!plain.trim().is_empty()).then(|| {
        rows::copy_button(
            look.muted,
            look.hover,
            "copy-message",
            "Copy message",
            &plain,
        )
    });
    let meta = row()
        .key("sent")
        .h(24.0)
        .gap(8.0)
        .items_center()
        .group_opacity(0.0, 1.0)
        .children(item.started.or(item.completed).map(|at| {
            let time = text(talia_native_client::time::clock(at, shown.now))
                .font(TINY)
                .color(look.muted);
            match item.kind {
                Kind::User {
                    steer: Some(steer), ..
                } => time.help(events_view::steer_about(steer)),
                _ => time,
            }
        }))
        .children(copy);
    // A steer with no words has no bubble: its dots have a line of their own, under what was sent.
    let dots = events_view::pending(look, item, shown.links);
    let (bubble, bare) = match bubble {
        Some(bubble) => (Some(events_view::beside(bubble, dots, 44.0)), None),
        None => (None, dots.map(|dots| row().justify_end().child(dots))),
    };
    col()
        .hover_group()
        .pt(24.0)
        .gap(8.0)
        .items_end()
        .children(from.map(|from| text(from).font(TINY).color(look.muted)))
        .children(files)
        .children(bubble)
        .children(bare)
        .children(events_view::ended(look, item))
        .child(meta)
}

fn plan(shown: &Shown, item: &Item, words: &str, streaming: bool) -> El {
    let look = shown.look;
    let title = talia_native_client::turns::plan::title(words);
    let title = title.unwrap_or_else(|| "Proposed plan".to_owned());
    let long = talia_native_client::turns::plan::is_long(words);
    let cut = long && !shown.open;
    let body = markdown(shown, format!("text:{}", item.id), words, streaming);
    let body = match cut {
        true => col()
            .max_h(320.0)
            .clip_fade_linear(0.0, 0.0, 0.0, 48.0)
            .child(body),
        false => body,
    };
    let id = item.id.clone();
    let more = long.then(|| {
        let words = if shown.open {
            "Collapse plan"
        } else {
            "Expand plan"
        };
        row().justify_center().child(
            text(words)
                .key("full")
                .font(SMALL_MEDIUM)
                .color(look.muted)
                .role("button")
                .focusable(true)
                .expanded(shown.open)
                .on_press(move |app: &mut App, tx: &mut Tx| rows::toggle(app, tx, &id)),
        )
    });
    let head = row()
        .gap(8.0)
        .items_center()
        .child(text(title).font(SMALL_MEDIUM).color(look.text).grow(1.0))
        .child(rows::copy_button(
            look.muted,
            look.hover,
            "copy-plan",
            "Copy plan",
            words,
        ));
    let card = col()
        .role("article")
        .label("Plan")
        .padding(14.0)
        .gap(8.0)
        .radius(14.0)
        .border(1.0, look.line)
        .child(head)
        .child(body)
        .children(more);
    el().pb(12.0).child(card)
}
