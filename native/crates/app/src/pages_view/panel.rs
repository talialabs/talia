//! The row of tabs over what stands beside the list of a page (`RightPanelTabs` of the web app).
//! A tab's sign gives way to a cross under the pointer, and the middle button closes it too.

use rune::{El, Icon, Tx, col, el, icon, row, text};

use crate::app::pages::Page;
use crate::app::pages::panel::Item;
use crate::app::{App, Main};
use crate::icons;
use crate::issues_view::state_sign;
use crate::look::{Look, SMALL_MEDIUM};

/// How wide the words of a tab get: of one that is not shown, and of the shown one.
const TITLES: (f32, f32) = (104.0, 220.0);

/// What a tab says: `#44` of a pull request and of an issue of a git host, else the issue's key.
fn words(item: &Item) -> String {
    match item {
        Item::Pull(one) => format!("#{}", one.number),
        Item::Issue(one) if one.key.chars().all(|letter| letter.is_ascii_digit()) => {
            format!("#{}", one.key)
        }
        Item::Issue(one) => one.key.clone(),
    }
}

/// The sign of its state, as far as that is known.
fn sign(look: &Look, main: &Main, item: &Item) -> El {
    let (sign, color): (&'static Icon, _) = match item {
        Item::Pull(one) => match main.read_pull_state(one) {
            Some(("merged", _)) => (&icons::MERGE, look.project(13)),
            Some(("closed", _)) => (&icons::PULL_REQUEST, look.failed),
            Some((_, false)) => (&icons::PULL_REQUEST, look.done),
            Some((_, true)) | None => (&icons::PULL_REQUEST, look.muted),
        },
        Item::Issue(_) => {
            let opened = main.issues.opened(&item.id());
            let entry = opened.and_then(|opened| {
                let read = opened.detail.as_ref().map(|detail| &detail.entry);
                read.or(opened.seed.as_ref())
            });
            match entry {
                Some(entry) => state_sign(look, &entry.state),
                None => (&icons::CIRCLE_DOT, look.muted),
            }
        }
    };
    icon(sign, 14.0).color(color)
}

/// The tabs of the page's panel. `title` is what the shown one says, and `close` the key and the
/// words of its cross where no other button closes it.
pub(super) fn tabs(
    look: &Look,
    main: &Main,
    page: Page,
    title: &str,
    close: Option<(&'static str, &'static str, &'static str)>,
) -> El {
    let shown = main.panel_shown(page).map(|one| one.id());
    let tabs = main.panel_tabs(page).iter().map(|item| {
        let id = item.id();
        let is_shown = shown.as_ref() == Some(&id);
        let words = match is_shown {
            true if !title.is_empty() => title.to_owned(),
            _ => words(item),
        };
        let (cross_key, cross_words) = match close {
            Some((key, _, words)) if is_shown => (key.to_owned(), words.to_owned()),
            _ => (format!("panel-close:{id}"), format!("Close {words}")),
        };
        tab(look, main, page, item, &words, is_shown, (cross_key, cross_words))
    });
    row()
        .key("panel-tabs")
        .role("tablist")
        .label("Open in this panel")
        .min_w(0.0)
        .shrink()
        .h(36.0)
        .scroll_x()
        .children(tabs)
}

fn tab(
    look: &Look,
    main: &Main,
    page: Page,
    item: &Item,
    words: &str,
    shown: bool,
    (cross_key, cross_words): (String, String),
) -> El {
    let id = item.id();
    let [by_cross, by_button] = std::array::from_fn(|_| id.clone());
    let cross = el()
        .key(cross_key)
        .role("button")
        .focusable(true)
        .label(cross_words)
        .absolute(0.0, 0.0)
        .size(16.0, 16.0)
        .radius(4.0)
        .center()
        .group_opacity(0.0, 1.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_panel_tab_of(page, &by_cross);
            }
        })
        .child(icon(&icons::CLOSE, 12.0).color(look.muted));
    let ink = if shown { look.text } else { look.muted };
    let face = row()
        .h(36.0)
        .px(10.0)
        .gap(7.0)
        .items_center()
        .corners([9.0, 9.0, 0.0, 0.0])
        .child(
            el().size(16.0, 16.0)
                .child(
                    col()
                        .absolute(0.0, 0.0)
                        .size(16.0, 16.0)
                        .center()
                        .group_opacity(1.0, 0.0)
                        .child(sign(look, main, item)),
                )
                .child(cross),
        )
        .child(
            text(words.to_owned())
                .font(SMALL_MEDIUM)
                .color(ink)
                .max_w(if shown { TITLES.1 } else { TITLES.0 })
                .truncate(),
        );
    let item = item.clone();
    row()
        .key(format!("panel-tab:{id}"))
        .role("tab")
        .focusable(true)
        .label(words.to_owned())
        .a11y_selected(shown)
        .hover_group()
        .on_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.show_in_panel(page, item.clone());
            }
        })
        .on_middle_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_panel_tab_of(page, &by_button);
            }
        })
        .child(if shown {
            face.key("panel-shown").fill(look.panel)
        } else {
            face.hover_fill(look.hover)
        })
}
