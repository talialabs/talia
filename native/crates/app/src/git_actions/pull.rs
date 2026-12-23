//! A thread's pull request: its row in the card and its page in the panel.

use crate::app::notices::Notice;
use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Markdown, Spinner};
use talia_native_client::commits::pulls::{self, Check, Detail, PullRef, Said};

use crate::app::commits::pulls::{Page, Stack};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};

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
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_pull();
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

fn markdown(look: &Look, key: String, words: &str) -> El {
    look.typeset(Markdown::new(words), words)
        .key(key)
        .style(look.markdown.clone())
        .selectable(true)
        .on_link_tx(|app: &mut App, url: &str, tx: &mut Tx| {
            if !(web(url) && tx.open_url(url).is_ok())
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(url.to_string()));
            }
        })
        .wrap_code(true)
        .build(&look.kit)
        .selection_group(false)
}

fn card(look: &Look) -> El {
    col()
        .w_full()
        .radius(12.0)
        .border(1.0, look.line)
        .px(14.0)
        .py(10.0)
        .gap(6.0)
}

fn heading(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(SMALL_MEDIUM).color(look.title)
}

fn quiet(look: &Look, words: String) -> El {
    text(words).font(TINY).color(look.muted).wrap()
}

fn waiting(look: &Look, words: &str) -> El {
    row()
        .gap(8.0)
        .items_center()
        .child(Spinner::new().size(14.0).color(look.muted).build(&look.kit))
        .child(text(words.to_owned()).font(SMALL).color(look.muted))
}

/// The page of the tab that is shown.
pub fn view(look: &Look, main: &Main) -> El {
    let body = match main.pull_page() {
        Some(
            page @ Page {
                detail: Some(detail),
                ..
            },
        ) => loaded(look, main, page, detail),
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
        .child(col().w_full().px(20.0).py(16.0).child(body))
}

fn loaded(look: &Look, main: &Main, page: &Page, detail: &Detail) -> El {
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
        .child(
            text(detail.title.clone())
                .font(TITLE)
                .color(look.title)
                .wrap(),
        )
        .child(quiet(
            look,
            format!("{author} · {} → {}", detail.head_branch, detail.base_branch),
        ))
        .child(quiet(
            look,
            format!("+{} −{} · {files}", detail.additions, detail.deletions),
        ));

    let description =
        card(look)
            .child(heading(look, "Description"))
            .child(if detail.body.trim().is_empty() {
                quiet(look, "No description provided.".to_owned())
            } else {
                markdown(look, "pull-body".to_owned(), &detail.body)
            });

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
        .children(page.pushed.then(|| {
            text("New commits were pushed.")
                .key("pull-pushed")
                .font(SMALL)
                .color(look.waiting)
                .wrap()
                .role("status")
        }))
        .children(merging(look, main, page, detail).map(|merging| merging.key("pull-merging")))
        .child(checks(look, &detail.checks).key("pull-checks"))
        .child(description.key("pull-description"))
        .child(conversation(look, page))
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
    card = card.children(crate::pullwork_view::page(look, main));
    if let Some(words) = detail.waiting_words() {
        return Some(card.child(heading(look, &words)));
    }
    let Some(chosen) = main.merge_method() else {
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
    let words = if page.merging {
        "Merging...".to_owned()
    } else if page.armed.is_some() {
        detail.merge_question()
    } else {
        pulls::method_words(&chosen).to_owned()
    };
    let merge = Button::new(words)
        .variant(ButtonVariant::Contrast)
        .disabled(page.merging || page.reading)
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
                main.disarm_pulls();
            }
        });
    Some(card.child(row().key("pull-merge-row").child(merge)))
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

fn conversation(look: &Look, page: &Page) -> El {
    let title = heading(look, "Conversation");
    let body = match (&page.said, &page.said_error) {
        (_, Some(error)) => col().child(quiet(look, error.clone()).color(look.failed)),
        (None, None) => col().child(waiting(look, "Loading comments…")),
        (Some(said), None) if said.is_empty() => {
            col().child(quiet(look, "No comments yet.".to_owned()))
        }
        (Some(said), None) => col().gap(10.0).children(
            said.iter()
                .enumerate()
                .map(|(index, said)| comment(look, index, said)),
        ),
    };
    card(look).key("pull-conversation").child(title).child(body)
}

fn comment(look: &Look, index: usize, said: &Said) -> El {
    let did = match said.review.as_deref().map(str::to_lowercase).as_deref() {
        Some("approved") => " approved",
        Some("changes_requested" | "changes-requested") => " requested changes",
        _ => "",
    };
    let day = said.at.split('T').next().unwrap_or_default();
    col()
        .key(format!("comment:{index}"))
        .gap(4.0)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(
                    text(format!("{}{did}", said.author))
                        .font(TINY_MEDIUM)
                        .color(look.title),
                )
                .child(text(day.to_owned()).font(TINY).color(look.faint)),
        )
        .children(
            said.path
                .clone()
                .map(|path| text(path).font(TINY.mono()).color(look.muted).truncate()),
        )
        .children(
            (!said.body.trim().is_empty())
                .then(|| markdown(look, format!("comment-body:{index}"), &said.body)),
        )
}
