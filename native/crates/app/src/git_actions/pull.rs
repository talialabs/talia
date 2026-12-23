//! A thread's pull request: its row in the card and its page in the panel.

use crate::app::notices::Notice;
use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Markdown, Spinner};
use talia_native_client::commits::pulls::{self, Check, Detail, PullRef};
use talia_native_client::pull_branch;
use talia_native_client::pull_reviews;
use talia_native_client::workflows::about;

use crate::app::commits::pulls::{Page, Stack};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};

/// The colour a pull request's state is drawn in.
fn colour(look: &Look, state: Option<&str>) -> rune::Color {
    match state {
        Some("open") => look.done,
        Some("merged") => look.working,
        Some("closed") => look.failed,
        _ => look.muted,
    }
}

/// Whether an address the host sent is one for a browser; nothing else is handed to the system.
fn web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// `#12: Title`, which opens the page.
pub fn card_row(look: &Look, pull: &PullRef) -> El {
    let url = pull.url.clone();
    let label = pull.label();
    row()
        .key("thread-pull")
        .role("button")
        .focusable(true)
        .label(label.clone())
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(&icons::PULL_REQUEST, 14.0).color(colour(look, pull.state.as_deref())))
        .child(
            text(label)
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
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

fn button(look: &Look, key: &str, words: &str, variant: ButtonVariant, run: fn(&mut Main)) -> El {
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

/// The words of this pull request as they are drawn: on GitHub its `:emoji:` names are pictures.
pub(crate) fn pulled(look: &Look, key: String, words: &str, provider: &str) -> El {
    built(look, pulled_markdown(look, key, words, provider))
}

/// The same before it is built, so that a text can be given its pictures.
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
    look.typeset(Markdown::new(words), words)
        .key(key)
        .style(look.markdown.clone())
        .selectable(true)
        .on_link_tx(follow)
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
    col()
        .key("pull-page")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // What is being read stays put when a comment arrives above it.
        .scroll_anchor()
        .child(col().w_full().px(20.0).py(16.0).child(body))
}

fn loaded(app: &App, look: &Look, main: &Main, page: &Page, detail: &Detail) -> El {
    let author = detail
        .author
        .as_ref()
        .map_or("ghost", |author| author.login.as_str());
    let files = if detail.changed_files == 1 {
        "1 file".to_owned()
    } else {
        format!("{} files", detail.changed_files)
    };
    let url = detail.url.clone();
    let head = col()
        .gap(8.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(
                    icon(&icons::PULL_REQUEST, 14.0)
                        .color(colour(look, Some(detail.state.as_str()))),
                )
                .child(
                    text(detail.state_words())
                        .font(TINY_MEDIUM)
                        .color(colour(look, Some(detail.state.as_str()))),
                )
                .child(el().grow(1.0))
                .child(button(
                    look,
                    "pull-refresh",
                    "Refresh",
                    ButtonVariant::Ghost,
                    Main::refresh_pull,
                ))
                .child(
                    Button::new("Open in browser")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |app: &mut App, tx: &mut Tx| {
                            if !(web(&url) && tx.open_url(&url).is_ok())
                                && let Some(main) = app.main_mut()
                            {
                                main.notify(
                                    Notice::error("Unable to open link").text(url.to_string()),
                                );
                            }
                        })
                        .build(&look.kit)
                        .key("pull-browser"),
                ),
        )
        .child(crate::pull_edit_view::title(look, main, detail))
        .child(quiet(
            look,
            format!("{author} · {} → {}", detail.head_branch, detail.base_branch),
        ))
        .child(quiet(
            look,
            format!("+{} −{} · {files}", detail.additions, detail.deletions),
        ))
        .children(crate::pull_ask_view::actions(look, main, detail))
        .children(crate::pull_branch_view::more(look, main, page, detail));

    let description = card(look)
        .children(crate::pull_edit_view::description(look, main, detail))
        .children(page.talk.as_ref().and_then(|talk| {
            let can = detail.capabilities.reactions == Some(true) && main.pull_may_write();
            crate::pull_talk_view::reactions(look, main, "", &talk.reactions, can)
        }));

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
        .children(pushed(look, main, page))
        .children(merging(look, main, page, detail).map(|merging| merging.key("pull-merging")))
        .child(checks(look, &detail.checks).key("pull-checks"))
        .child(reviews(look, page, detail))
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
        .children(crate::pull_talk_view::composer(look, main, detail))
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

/// Says that there are commits a merge or a review does not apply to, and takes them.
fn pushed(look: &Look, main: &Main, page: &Page) -> Option<El> {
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
            .gap(6.0)
            .child(words)
            .child(row().child(load)),
    )
}

/// Whether it can be merged, and the button that does it.
fn merging(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    let finished = match detail.state.as_str() {
        "merged" => Some(format!("Merged into {}", detail.base_branch)),
        "closed" => Some("Closed without merging".to_owned()),
        _ => None,
    };
    if let Some(words) = finished {
        return Some(card(look).child(heading(look, &words)));
    }
    let conflicting = detail.mergeability == "conflicting";
    let mut card = card(look).child(
        text(detail.conflicts_words())
            .font(SMALL_MEDIUM)
            .color(if conflicting { look.failed } else { look.title }),
    );
    card = card.children(crate::pull_branch_view::behind(look, main, page, detail));
    card = card.children(crate::pullwork_view::page(look, main));
    let waiting = detail.waiting_words();
    card = card.children(waiting.as_deref().map(|words| heading(look, words)));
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
            Stack::Stacked => Some("It is part of a stack; merge it in the browser."),
            Stack::Alone => None,
        };
        let asked = asked.filter(|_| page.fresh);
        return Some(card.children(asked.map(|words| quiet(look, words.to_owned()))));
    }
    let methods = detail.merge_methods();
    if methods.len() > 1 {
        // By key: the methods come once the stack is known, above the button.
        card = card.child(
            row()
                .key("pull-methods")
                .role("radiogroup")
                .label("Merge method")
                .gap(6.0)
                .children(methods.iter().map(|method| {
                    let method = (*method).to_owned();
                    let words = pulls::method_words(&method);
                    let on = method == chosen;
                    let choice = row()
                        .key(format!("pull-method:{method}"))
                        .role("radio")
                        .checked(on)
                        .focusable(true)
                        .label(words)
                        .h(26.0)
                        .px(10.0)
                        .radius(7.0)
                        .items_center()
                        .border(1.0, look.line)
                        .hover_fill(look.hover)
                        .children(on.then(|| icon(&icons::CHECK, 12.0).color(look.text).mr(6.0)))
                        .child(text(words).font(TINY_MEDIUM).color(look.text));
                    // What was confirmed is what stays chosen while it is sent.
                    if page.merging {
                        return choice.aria_disabled(true);
                    }
                    choice.on_press(move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.choose_merge_method(&method);
                        }
                    })
                })),
        );
    }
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
    let merge = Button::new(words)
        .variant(variant)
        .disabled(page.merging || page.reading || main.pull_branch_running().is_some())
        .on_press(|app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.merge_pull(now);
            }
        })
        .build(&look.kit)
        .key("pull-merge")
        // The question ends with a press anywhere else.
        .on_any_press(|app: &mut App, _, at, _| {
            let outside = at.x < 0.0 || at.y < 0.0 || at.x > at.w || at.y > at.h;
            if let Some(main) = app.main_mut().filter(|_| outside) {
                main.disarm_merge();
            }
        });
    // With one way of merging nothing else on the page says which it is.
    let merge = match methods[..] {
        [method] if !page.merging && page.armed.is_none() => {
            merge.label(format!("Merge now: {}", pulls::method_words(method)))
        }
        _ => merge,
    };
    Some(card.child(row().key("pull-merge-row").child(merge)))
}

/// Where it stands with its reviewers, and what each said.
fn reviews(look: &Look, page: &Page, detail: &Detail) -> El {
    let asked: Vec<&str> = { detail.reviewers.iter() }
        .map(|one| one.login.as_str())
        .collect();
    let talk = page.talk.as_ref();
    let standing = pull_reviews::standing(
        &asked,
        detail.review_decision.as_deref(),
        talk.map(|talk| talk.outcomes.as_slice()),
    );
    let mark = |outcome: Option<&str>| match outcome {
        Some("approved") => (&icons::CHECK, look.done),
        Some(_) => (&icons::CLOSE, look.failed),
        None => (&icons::TIMER, look.muted),
    };
    let (sign, color) = mark(standing.outcome);
    let meta = standing.meta.clone();
    let said = match &meta {
        Some(meta) => format!("{}, {meta}", standing.label),
        None => standing.label.clone(),
    };
    let head = row()
        .key("pull-standing")
        .label(said)
        .gap(8.0)
        .items_center()
        .child(icon(sign, 12.0).color(color))
        .child(
            text(standing.label.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(meta.map(|meta| text(meta).font(TINY).color(look.muted)));
    let reviewers = standing.reviewers.iter().map(|one| {
        let (sign, color) = mark(one.outcome);
        row()
            .key(format!("reviewer:{}", one.login))
            .label(format!("{}, {}", one.login, one.verdict))
            .h(22.0)
            .gap(8.0)
            .items_center()
            .child(icon(sign, 12.0).color(color))
            .child(
                text(one.login.clone())
                    .font(SMALL)
                    .color(look.text)
                    .truncate(),
            )
            .child(text(one.verdict).font(TINY).color(look.muted))
    });
    card(look)
        .key("pull-reviews")
        .child(head)
        .children((!standing.reviewers.is_empty()).then(|| col().children(reviewers)))
        .children(talk.is_some_and(|talk| talk.truncated).then(|| {
            quiet(
                look,
                "Only the recent conversation was read, so older reviews may be missing here."
                    .to_owned(),
            )
        }))
}

fn checks(look: &Look, checks: &[Check]) -> El {
    let lines = checks.iter().enumerate().map(|(index, check)| {
        let (sign, color, state) = match check.status.as_str() {
            "success" => (&icons::CHECK, look.done, "passed"),
            "failure" | "cancelled" => (&icons::CLOSE, look.failed, "failed"),
            "pending" => (&icons::TIMER, look.waiting, "running"),
            "action-required" => (&icons::TIMER, look.waiting, "awaiting action"),
            _ => (&icons::CHECK, look.muted, "skipped"),
        };
        let link = check.url.clone();
        let line = row()
            .key(format!("check:{index}"))
            .label(format!("{}, {state}", check.name))
            .h(26.0)
            .gap(8.0)
            .items_center()
            .child(icon(sign, 12.0).color(color))
            .child(
                text(check.name.clone())
                    .font(SMALL)
                    .color(look.text)
                    .truncate(),
            )
            .child(
                text(check.description.clone().unwrap_or_default())
                    .font(TINY)
                    .color(look.muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            );
        match link {
            Some(url) if web(&url) => line
                .role("link")
                .focusable(true)
                .hover_fill(look.hover)
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    if tx.open_url(&url).is_err()
                        && let Some(main) = app.main_mut()
                    {
                        main.notify(Notice::error("Unable to open link").text(url.to_string()));
                    }
                }),
            _ => line,
        }
    });
    card(look)
        .key("pull-checks")
        .child(heading(look, &pulls::checks_words(checks)))
        .children((!checks.is_empty()).then(|| col().children(lines)))
}
