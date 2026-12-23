//! A pull request's description: its heading that folds, a long one cut short, and the row of its
//! pictures (`PullRequestSummaryTab`: "Description" and "Attachments").

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::{emoji, pictures, pull_comment, pull_media};

use crate::app::pull_description::Drawn;
use crate::app::{App, Main};
use crate::git_actions::pull::{heading, quiet};
use crate::icons;
use crate::look::{Look, TINY};
use crate::pull_media_view;

/// What a fold is kept as: a part is open until its heading is pressed.
const SHUT: &str = "shut:description";
const SHUT_ATTACHMENTS: &str = "shut:attachments";
const FULL: &str = "full:description";

/// One picture of the row.
const WIDTH: f32 = 176.0;
const HEIGHT: f32 = 112.0;
/// How many stand in one line.
const ACROSS: usize = 3;

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// A heading that folds what stands under it.
fn fold(look: &Look, main: &Main, key: &str, name: &str, words: &str, kept: &'static str) -> El {
    let shut = main.pull_unfolded(kept);
    let sign = if shut {
        &icons::CHEVRON
    } else {
        &icons::CHEVRON_DOWN
    };
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(name.to_owned())
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .child(heading(look, words))
        .child(icon(sign, 14.0).color(look.faint))
        .on_press(move |app: &mut App| act(app, |main| main.toggle_pull_unfolded(kept)))
}

pub(crate) fn title(look: &Look, main: &Main) -> El {
    fold(
        look,
        main,
        "pull-body-fold",
        "Description",
        "Description",
        SHUT,
    )
}

pub(crate) fn shut(main: &Main) -> bool {
    main.pull_unfolded(SHUT)
}

/// The words that are read, not being rewritten.
pub(crate) fn words(look: &Look, main: &Main, detail: &Detail) -> El {
    if detail.body.trim().is_empty() {
        return quiet(look, "No description provided.".to_owned()).key("pull-body-none");
    }
    let open = main.pull_unfolded(FULL);
    let short = pull_comment::cut(&detail.body, pull_comment::CUT_LINES);
    let shown = match &short {
        Some(short) if !open => short.as_str(),
        _ => detail.body.as_str(),
    };
    let open_tasks = main.pull_tasks_open().then(|| main.pull_key()).flatten();
    let body = detail.body.clone();
    let github = detail.provider == "github";
    let drawn = pull_media_view::pulled_tuned(
        look,
        main,
        detail,
        "pull-body".to_owned(),
        shown,
        |markdown, written| {
            let Some(page) = open_tasks else {
                return markdown;
            };
            // What the markdown was given, which the place of a box is counted in.
            let given = if github {
                emoji::markdown(written).to_string()
            } else {
                written.to_owned()
            };
            let drawn = Drawn {
                page,
                body,
                words: given,
            };
            markdown.on_task_tx(
                move |app: &mut App, _: &str, at: usize, checked: bool, _: &mut Tx| {
                    let now = app.time();
                    act(app, |main| main.tick_pull_task(&drawn, at, checked, now));
                },
            )
        },
    );
    if short.is_none() {
        return drawn;
    }
    let said = if open { "Show less" } else { "Read more" };
    let more = Button::new(said)
        .variant(ButtonVariant::Ghost)
        .on_press(|app: &mut App| act(app, |main| main.toggle_pull_unfolded(FULL)))
        .build(&look.kit)
        .key("pull-body-more");
    col().gap(2.0).child(drawn).child(row().child(more))
}

/// The pictures of the description, side by side under a heading of their own.
pub(crate) fn attachments(look: &Look, main: &Main, detail: &Detail) -> Option<El> {
    let body = detail.body.as_str();
    if !body.contains("![") && !body.contains("<img") && !body.contains("<IMG") {
        return None;
    }
    let mut found: Vec<String> = Vec::new();
    for source in pictures::sources(&pull_media::shown(body, |_| false)) {
        let web = source.starts_with("http://") || source.starts_with("https://");
        if web && !found.contains(&source) {
            found.push(source);
        }
    }
    if found.is_empty() {
        return None;
    }
    let count = found.len();
    let head = fold(
        look,
        main,
        "pull-attachments-fold",
        &format!("Attachments {count}"),
        &format!("Attachments {count}"),
        SHUT_ATTACHMENTS,
    );
    let block = col().key("pull-attachments").gap(8.0).child(head);
    if main.pull_unfolded(SHUT_ATTACHMENTS) {
        return Some(block);
    }
    let pictures = found.iter().enumerate().map(|(index, source)| {
        let written = format!("![](<{source}>)");
        let key = format!("pull-attachment-picture:{index}");
        col()
            .key(format!("pull-attachment:{index}"))
            .w(WIDTH)
            .gap(6.0)
            .child(
                el().w(WIDTH)
                    .h(HEIGHT)
                    .border(1.0, look.line)
                    .clip_rounded(12.0)
                    .child(pull_media_view::pulled(look, main, detail, key, &written)),
            )
            .child(
                text(format!("Image {}", index + 1))
                    .font(TINY)
                    .color(look.muted)
                    .truncate(),
            )
    });
    let mut pictures: Vec<El> = pictures.collect();
    let mut block = block;
    let mut line = 0;
    while !pictures.is_empty() {
        let rest = pictures.split_off(pictures.len().min(ACROSS));
        block = block.child(
            row()
                .key(format!("pull-attachments-line:{line}"))
                .gap(12.0)
                .children(pictures),
        );
        pictures = rest;
        line += 1;
    }
    Some(block)
}
