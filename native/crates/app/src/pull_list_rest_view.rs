//! The list of pull requests while it loads, where it cannot be read and where it ends, a row's
//! labels and its menu.

use rune::{El, Tx, col, el, row, text};
use rune_kit::{Menu, MenuItem};
use talia_native_client::pull_list::Label;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::notices::Notice;
use crate::app::pages::Page;
use crate::app::{App, Main, settings};
use crate::issues_view::dot;
use crate::look::{Look, SMALL, TINY};

/// The most label chips a row lays out (`LABEL_SLOTS`); the rest only count toward its "+N".
const MOST_LABELS: usize = 3;
/// Rows narrower than these have room for one chip, or for two.
const ONE_LABEL: f32 = 576.0;
const TWO_LABELS: f32 = 768.0;

fn press(look: &Look, key: &str, words: &str, run: fn(&mut Main)) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                run(main);
            }
        })
        .key(key.to_owned())
}

/// The ways on from a read that failed.
fn ways(look: &Look, main: &Main) -> Vec<El> {
    let settings = main.pulls.asks_to_sign_in().then(|| {
        press(look, "pulls-error-settings", "Open settings", |main| {
            main.open_settings(settings::Page::SourceControl);
        })
    });
    let retry = press(look, "pulls-retry", "Retry", Main::refresh_pulls);
    settings.into_iter().chain([retry]).collect()
}

/// Nothing was read.
pub(crate) fn failed(look: &Look, main: &Main, error: &str) -> El {
    crate::pulls_empty_view::notice(
        look,
        "Could not load pull requests",
        Some(error),
        ways(look, main),
    )
}

/// Under rows that are of an earlier read.
pub(crate) fn stale(look: &Look, main: &Main, error: &str) -> El {
    col()
        .key("pull-stale")
        .padding(10.0)
        .gap(8.0)
        .radius(8.0)
        .border(1.0, look.failed)
        .child(
            text(format!("{error} Showing the last pull requests loaded."))
                .key("pull-error")
                .role("alert")
                .font(SMALL)
                .color(look.text)
                .wrap(),
        )
        .child(row().gap(8.0).children(ways(look, main)))
}

/// Where the list ends though there is more.
pub(crate) fn narrow_the_search(look: &Look) -> El {
    col().key("pull-at-most").items_center().py(12.0).child(
        text("Narrow your search to find more pull requests.")
            .font(SMALL)
            .color(look.muted)
            .wrap(),
    )
}

/// The labels of the row `key`: whole chips, and the rest folded into "+N" that says which.
pub(crate) fn labels(look: &Look, key: &str, labels: &[&Label], across: f32) -> Vec<El> {
    let room = match across {
        across if across < ONE_LABEL => 1,
        across if across < TWO_LABELS => 2,
        _ => MOST_LABELS,
    };
    let small = |words: String| text(words).font(TINY).color(look.muted).truncate();
    let mut chips: Vec<El> = { labels.iter() }
        .take(room)
        .map(|label| {
            row()
                .gap(4.0)
                .items_center()
                .child(dot(look, label.color.as_deref()))
                .child(small(label.name.clone()))
        })
        .collect();
    let folded: Vec<&str> = { labels.iter() }
        .skip(room)
        .map(|label| label.name.as_str())
        .collect();
    if !folded.is_empty() {
        let names = folded.join(", ");
        chips.push(
            row()
                .key(format!("pull-labels-more:{key}"))
                .role("img")
                .label(format!("{} more labels: {names}", folded.len()))
                .help(names)
                .child(small(format!("+{}", folded.len()))),
        );
    }
    chips
}

/// The shape of the rows before the first of them is here (`PullRequestListGhost`).
pub(crate) fn loading(look: &Look) -> El {
    let bar = |wide: f32| el().w(wide).h(10.0).radius(3.0).fill(look.hover);
    let widths = [330.0, 220.0, 280.0, 370.0, 220.0, 330.0, 280.0];
    let ghosts = widths.into_iter().enumerate().map(|(at, wide)| {
        row()
            .key(format!("pull-ghost:{at}"))
            .h(56.0)
            .px(10.0)
            .py(10.0)
            .gap(10.0)
            .child(el().size(16.0, 16.0).radius(8.0).fill(look.hover))
            .child(col().gap(8.0).child(bar(wide)).child(bar(wide * 0.6)))
    });
    col()
        .key("pull-loading")
        .role("status")
        .label("Loading pull requests")
        .child(
            text("Loading pull requests…")
                .font(TINY)
                .color(look.muted)
                .py(6.0)
                .px(36.0),
        )
        .children(ghosts)
}

/// What a host is called in "Open on …".
fn host_name(kind: &str, host: &str) -> String {
    let name = talia_native_client::pull_review::host_label(&[], host, kind);
    if name == "source control" {
        "host".to_owned()
    } else {
        name
    }
}

/// "Copy link" and "Open on GitHub" of the row that was right-clicked.
///
/// It is opened at the pointer, which is a place in the window: so it goes into `layer`, which is
/// the window's, not into the page, which starts beside the sidebar.
pub(crate) fn row_menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    if main.page() != Some(Page::Pulls) {
        return;
    }
    let Some(open) = main.pulls.row_menu() else {
        return;
    };
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.close_pull_row_menu();
        }
    };
    let copied = open.address.clone();
    let copy = MenuItem::new("Copy link")
        .key("pull-row-copy")
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            tx.copy(copied.clone());
            if let Some(main) = app.main_mut() {
                main.close_pull_row_menu();
                main.copied_reference("Link copied", &copied);
            }
        });
    let address = open.address.clone();
    let external = MenuItem::new(format!("Open on {}", host_name(&open.provider, &open.host)))
        .key("pull-row-open")
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            // The server names it; nothing but a web page is opened.
            let web = address.starts_with("https://") || address.starts_with("http://");
            let opened = web && tx.open_url(&address).is_ok();
            if let Some(main) = app.main_mut() {
                main.close_pull_row_menu();
                if !opened {
                    main.notify(Notice::error("Could not open the link"));
                }
            }
        });
    Menu::new("pull-row-menu")
        .label("Pull request link")
        .at(open.at.x, open.at.y)
        .open(true)
        .on_close(close)
        .item(copy)
        .item(external)
        .build_overlay(&app.look(dark).kit, layer);
}
