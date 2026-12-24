//! A thread's pull request: its row in the card and its page in the panel.

use crate::app::notices::Notice;
use crate::tables;
use rune::{El, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, Markdown, Spinner};
use talia_native_client::commits::pulls::{self, Detail, PullRef, checks_words};
use talia_native_client::pull_branch;
use talia_native_client::pullwork;
use talia_native_client::workflows::about;

use crate::app::commits::pulls::{Page, Stack};
use crate::app::{App, Main};
use crate::icons;
use crate::keys;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};

/// The colour a pull request's state is drawn in.
pub(crate) fn colour(look: &Look, state: Option<&str>) -> rune::Color {
    match state {
        Some("open") => look.done,
        Some("merged") => look.working,
        Some("closed") => look.failed,
        _ => look.muted,
    }
}

/// Whether an address the host sent is one for a browser; nothing else is handed to the system.
pub(crate) fn web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// The row of the thread's pull request, which opens the page. Once the request has been read,
/// its title is the request's, and what its checks came to stands under it.
pub fn card_row(look: &Look, pull: &PullRef, read: Option<&Detail>) -> El {
    let url = pull.url.clone();
    // A draft's checks and those of one in conflict are not what is to be done about it.
    let checks = read
        .filter(|detail| !detail.is_draft && !pullwork::conflicting(detail))
        .and_then(|detail| {
            let state = pull_branch::checks_state(&detail.checks)?;
            Some((state, checks_words(&detail.checks)))
        });
    let headed = read.filter(|detail| checks.is_some() || pullwork::action(detail).is_some());
    let label = headed.map_or_else(
        || pull.label(),
        |detail| format!("#{} {}", pull.number, detail.title),
    );
    let title = row()
        .h(if checks.is_some() { 20.0 } else { 28.0 })
        .gap(8.0)
        .items_center()
        .child(icon(&icons::PULL_REQUEST, 14.0).color(colour(look, pull.state.as_deref())))
        .child(
            text(label.clone())
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    let said = checks
        .as_ref()
        .map_or_else(|| label.clone(), |(_, words)| format!("{label}, {words}"));
    let checks = checks.map(|(state, words)| {
        let (sign, color) = match state {
            "passing" => (&icons::CIRCLE_CHECK, look.done),
            "failing" => (&icons::FAILED, look.failed),
            _ => (&icons::CIRCLE_DOT, look.waiting),
        };
        // Under the title, past the request's sign and its gap.
        row()
            .h(18.0)
            .pl(22.0)
            .gap(5.0)
            .items_center()
            .child(icon(sign, 13.0).color(color))
            .child(text(words).font(TINY).color(look.muted).truncate())
    });
    col()
        .key("thread-pull")
        .role("button")
        .focusable(true)
        .label(said)
        .px(8.0)
        .py(if checks.is_some() { 1.0 } else { 0.0 })
        .radius(7.0)
        .hover_fill(look.hover)
        .child(title)
        .children(checks)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let Some(main) = app.main_mut() else { return };
            if main.opens_pulls_here() {
                main.open_pull();
            } else if !crate::links_view::open_web(app, &url, tx)
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(url.clone()));
            }
        })
}

pub(crate) fn button(
    look: &Look,
    key: &str,
    words: &str,
    variant: ButtonVariant,
    run: fn(&mut Main),
) -> El {
    Button::new(words)
        .variant(variant)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                run(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
}

/// The words of this pull request as they are drawn, not yet built, so that a text can be given
/// its pictures: on GitHub its `:emoji:` names are pictures.
pub(crate) fn pulled_markdown(look: &Look, key: String, words: &str, provider: &str) -> Markdown {
    if provider == "github" {
        linked(look, key, &talia_native_client::emoji::markdown(words))
    } else {
        linked(look, key, words)
    }
}

pub(crate) fn built(look: &Look, markdown: Markdown) -> El {
    markdown.build(&look.kit).selection_group(false)
}

/// A press on an address in a text of the page. A link into the diff of the page shown is
/// followed here; only a web address is handed on.
pub(crate) fn follow(app: &mut App, url: &str, tx: &mut Tx) {
    if let Some(main) = app.main_mut()
        && main.reveal_pull_link(url)
    {
        main.answer_pull_reveal(tx);
        return;
    }
    if let Some(main) = app.main_mut()
        && main.reveal_pull_comment(url)
    {
        return;
    }
    if !(web(url) && crate::links_view::open_web(app, url, tx))
        && let Some(main) = app.main_mut()
    {
        main.notify(Notice::error("Unable to open link").text(url.to_string()));
    }
}

fn linked(look: &Look, key: String, words: &str) -> Markdown {
    look.typeset(tables::markdown(words, false), words)
        .key(key)
        .style(look.markdown.clone())
        .selectable(true)
        .on_link_tx(follow)
        .on_link_hover(crate::links_view::hover)
        .on_link_secondary(crate::links_view::secondary)
        .wrap_code(true)
}

pub(crate) fn card(look: &Look) -> El {
    col()
        .w_full()
        .radius(12.0)
        .border(1.0, look.line)
        .px(14.0)
        .py(10.0)
        .gap(6.0)
}

pub(crate) fn heading(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(SMALL_MEDIUM).color(look.title)
}

pub(crate) fn quiet(look: &Look, words: String) -> El {
    text(words).font(TINY).color(look.muted).wrap()
}

pub(crate) fn waiting(look: &Look, words: &str) -> El {
    row()
        .gap(8.0)
        .items_center()
        .child(Spinner::new().size(14.0).color(look.muted).build(&look.kit))
        .child(text(words.to_owned()).font(SMALL).color(look.muted))
}

/// The page of the tab that is shown.
pub fn view(app: &App, look: &Look, main: &Main) -> El {
    let body = match main.pull_page() {
        Some(
            page @ Page {
                detail: Some(detail),
                ..
            },
        ) => loaded(app, look, main, page, detail),
        Some(Page {
            error: Some(error), ..
        }) => col()
            .gap(10.0)
            .items_start()
            .child(
                text(error.clone())
                    .font(SMALL)
                    .color(look.failed)
                    .wrap()
                    .role("alert"),
            )
            .child(button(
                look,
                "pull-retry",
                "Retry",
                ButtonVariant::Neutral,
                Main::refresh_pull,
            )),
        _ => waiting(look, "Loading pull request…"),
    };
    let scroller = col()
        .key("pull-page")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // What is being read stays put when a comment arrives above it.
        .scroll_anchor()
        .child(col().w_full().px(20.0).py(16.0).child(body));
    crate::pull_head_view::framed(app, look, main, scroller)
}

fn loaded(app: &App, look: &Look, main: &Main, page: &Page, detail: &Detail) -> El {
    let head = crate::pull_head_view::head(app, look, main, page, detail);

    let description = card(look)
        .children(crate::pull_edit_view::description(look, main, detail))
        .children(page.talk.as_ref().and_then(|talk| {
            let can = detail.capabilities.reactions == Some(true) && main.pull_may_write();
            crate::pull_talk_view::reactions(look, main, "", &talk.reactions, can)
        }))
        .children(crate::pull_description_view::attachments(
            look, main, detail,
        ));

    // A read that failed leaves what was read before, which may no longer be so.
    let error = page.error.clone().map(|error| {
        text(error)
            .font(SMALL)
            .color(look.failed)
            .wrap()
            .role("alert")
    });

    col()
        .w_full()
        .gap(14.0)
        .children(error)
        .child(head.key("pull-head"))
        // By key: each of these appears above the ones below it.
        .children(merging(look, main, page, detail).map(|merging| merging.key("pull-merging")))
        .children(crate::pull_stack_view::card(look, main, page, detail))
        .children(crate::pull_edit_view::people(look, main, detail))
        .child(
            col()
                .key("pull-body")
                .children(runs(app, look, main, detail))
                .child(description.key("pull-description")),
        )
        .child(crate::pull_talk_view::conversation(
            app.time(),
            look,
            main,
            page,
            detail,
        ))
        .children(
            // Not twice: it is open at the button.
            crate::pull_talk_view::composer(look, main, detail)
                .filter(|_| !main.pull_review_at_button()),
        )
}

/// The workflow runs about it (`WorkflowRunsAbout`).
fn runs(app: &App, look: &Look, main: &Main, detail: &Detail) -> Option<El> {
    let shown = main.shown_pull()?;
    let number = shown.number;
    let of = |key: &str| shown.payload[key].as_str();
    let item = about::pull(
        of("projectId")?,
        of("host"),
        of("repository")?,
        number,
        &detail.url,
    );
    let section = crate::workflows_view::about::section;
    Some(section(app, main, look, item, (0.0, 14.0)))
}

/// Above the tabs, so that it is there whatever is shown below: says that there are commits a
/// merge or a review does not apply to, and takes them.
pub(crate) fn pushed(look: &Look, main: &Main) -> Option<El> {
    let page = main.pull_page()?;
    let head = page.unseen_head()?.to_owned();
    let seen = page.seen_head()?;
    let short = seen.get(..7).unwrap_or(seen);
    let words = format!("New commits were pushed. A merge or review still applies to {short}.");
    let key = main.shown_pull()?.key;
    let load = Button::new("Load new commits")
        .variant(ButtonVariant::Neutral)
        .disabled(page.reading || page.merging)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.load_pull_commits(&key, &head);
            }
        })
        .build(&look.kit)
        .key("pull-load");
    let words = text(words)
        .font(SMALL)
        .color(look.waiting)
        .wrap()
        .role("status");
    Some(
        col()
            .key("pull-pushed")
            .w_full()
            .px(20.0)
            .py(10.0)
            .gap(6.0)
            .child(words)
            .child(row().child(load)),
    )
}

/// Whether it can be merged, and the button that does it.
fn merging(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    let mut card = crate::pull_checks_view::card(look, main, page, detail);
    let finished = match detail.state.as_str() {
        "merged" => Some(format!("Merged into {}", detail.base_branch)),
        "closed" => Some("Closed without merging".to_owned()),
        _ => None,
    };
    if let Some(words) = finished {
        return Some(card.child(heading(look, &words)));
    }
    card = card.children(crate::pullwork_view::page(look, main));
    let waiting = detail.waiting_words();
    card = card.children(crate::pull_checks_view::waits(
        look,
        detail,
        waiting.as_deref(),
    ));
    card = card.children(crate::pull_branch_view::auto_merge(
        look, main, page, detail,
    ));
    if detail.merge_queue.is_some() {
        return Some(card);
    }
    let Some(chosen) = main.merge_method().filter(|_| main.pull_may_write()) else {
        return Some(card);
    };
    if !page.offers_merge() && !page.merging {
        // The host is asked about the stack after the pull request is read.
        let asked = match page.stack {
            _ if detail.head_sha.is_none() => Some(
                "The host did not say which commit is at its head, so it cannot be merged \
                 from here.",
            ),
            _ if !detail.may_be_stacked() => None,
            Stack::Unknown => Some("Checking stack membership…"),
            Stack::Failed => Some("Couldn't check stack membership"),
            Stack::Stacked if crate::app::pull_stack::OFFERED => {
                Some("It is part of a stack, which is merged as a whole.")
            }
            Stack::Stacked => Some("It is part of a stack; merge it in the browser."),
            Stack::Alone => None,
        };
        let asked = asked.filter(|_| page.fresh);
        return Some(card.children(asked.map(|words| quiet(look, words.to_owned()))));
    }
    let methods = detail.merge_methods();
    // Read again for auto-merge, which the merge button does not speak for.
    let enabling = main.pull_branch_running() == Some("enable-auto-merge");
    let words = if page.merging && !enabling {
        "Merging...".to_owned()
    } else if page.armed.is_some() {
        detail.merge_question()
    } else if waiting.is_some() || pull_branch::auto_merge_first(detail) {
        "Merge now".to_owned()
    } else {
        pulls::method_words(&chosen).to_owned()
    };
    let variant = if waiting.is_some() || pull_branch::auto_merge_first(detail) {
        ButtonVariant::Neutral
    } else {
        ButtonVariant::Contrast
    };
    let (pane, asked) = (main.keyboard_pane(), main.pull_key().unwrap_or_default());
    let merge = Button::new(words)
        .variant(variant)
        .disabled(page.merging || page.reading || main.pull_branch_running().is_some())
        .on_press(keys::confirms(
            Main::merge_asked,
            |app: &mut App, _: &mut Tx| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.merge_pull(now);
                }
            },
        ))
        .build(&look.kit)
        .key("pull-merge")
        // The question ends with a press anywhere else. That of a page of another server beside
        // this one is its own.
        .on_any_press(move |app: &mut App, _, at, _| {
            let outside = at.x < 0.0 || at.y < 0.0 || at.x > at.w || at.y > at.h;
            if let Some(main) = app.main_with_mut(pane).filter(|_| outside) {
                main.disarm_merge_of(&asked);
            }
        });
    // With one way of merging nothing else on the page says which it is.
    let merge = match methods[..] {
        [method] if !page.merging && page.armed.is_none() => {
            merge.label(format!("Merge now: {}", pulls::method_words(method)))
        }
        _ => merge,
    };
    let ways = (methods.len() > 1)
        .then(|| crate::pull_checks_view::methods_button(look, main, &chosen, page.merging));
    let merge = row()
        .key("pull-merge-row")
        .gap(4.0)
        .items_center()
        .child(merge)
        .children(ways);
    Some(card.child(merge))
}
