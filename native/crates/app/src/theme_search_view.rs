//! "Search community themes" of the dialog "Add a theme" (`ThemeSearchSection.tsx`).

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::themes;
use talia_native_client::themes::open_vsx::{self, Extension, SUGGESTED, Sort};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::appearance::Search;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};

fn button(words: &str, variant: Variant) -> Button {
    Button::new(words.to_owned())
        .variant(variant)
        .size(Size::Compact)
}

/// The empty, waiting and failed states, in one box so that the dialog keeps its shape.
fn state(look: &Look, title: &str, words: Option<&str>, action: Option<El>) -> El {
    let mut held = col()
        .key("theme-search-state")
        .role("status")
        .label(title.to_owned())
        .px(16.0)
        .py(24.0)
        .gap(6.0)
        .items_center()
        .radius(values::CARD)
        .border(1.0, look.line)
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.text));
    if let Some(words) = words {
        held = held.child(text(words.to_owned()).font(TINY).color(look.muted).wrap());
    }
    held.children(action)
}

fn result(look: &Look, search: &Search, extension: &Extension, installed: bool) -> El {
    let id = extension.id.clone();
    let installing = search.installing.as_deref() == Some(id.as_str());
    let words = match (installed, installing) {
        (false, false) => "Install",
        (false, true) => "Installing...",
        (true, false) => "Update",
        (true, true) => "Updating...",
    };
    let does = match (installed, installing) {
        (false, false) => "Install",
        (false, true) => "Installing",
        (true, false) => "Update",
        (true, true) => "Updating",
    };
    let chosen = extension.clone();
    let install = button(words, Variant::Secondary)
        .disabled(search.installing.is_some())
        .busy(installing)
        .build(look.paint())
        .on_press(move |app: &mut App| app.install_theme_extension(&chosen, false))
        .key(format!("theme-install-{id}"))
        .label(format!("{does} {}", extension.name));
    let source = extension.source.clone().map(|url| {
        let host = extension.source_host().unwrap_or_default();
        button("Source", Variant::Ghost)
            .help(format!("Opens {host}"))
            .build(look.paint())
            .on_press(move |_: &mut App, tx: &mut Tx| {
                // Nothing is said where the system opens no address: the web app has a plain link.
                let _ = tx.open_url(&url);
            })
            .key(format!("theme-source-{id}"))
            .label(format!("View source for {}", extension.name))
    });
    let downloads = open_vsx::downloads_words(extension.downloads);
    let plural = if extension.downloads == 1.0 { "" } else { "s" };
    let about = format!("{} · {downloads} download{plural}", extension.publisher);
    let description = (!extension.description.is_empty()).then(|| {
        text(extension.description.clone())
            .font(TINY)
            .color(look.muted)
            .truncate()
    });
    row()
        .key(format!("theme-result-{id}"))
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .child(
            el().w(32.0)
                .h(32.0)
                .radius(6.0)
                .fill(look.hover)
                .items_center()
                .justify_center()
                .child(icon(&icons::PALETTE, 16.0).color(look.muted)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(extension.name.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .child(text(about).font(TINY).color(look.muted).truncate())
                .children(description),
        )
        .children(source)
        .child(install)
}

fn question(look: &Look, extension: &Extension) -> El {
    let title = format!("Update “{}”?", extension.name);
    let chosen = extension.clone();
    col()
        .key("theme-update-question")
        .role("alert")
        .label(title.clone())
        .padding(12.0)
        .gap(6.0)
        .radius(values::CARD)
        .border(1.0, look.line)
        .child(text(title).font(SMALL_MEDIUM).color(look.text).wrap())
        .child(
            text(
                "This replaces its installed variants, including any local edits. Variants no \
                 longer in the extension will be removed.",
            )
            .font(TINY)
            .color(look.muted)
            .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .justify_end()
                .child(
                    button("Cancel", Variant::Secondary)
                        .build(look.paint())
                        .on_press(App::forget_theme_update)
                        .key("theme-update-no"),
                )
                .child(
                    button("Update theme", Variant::Default)
                        .build(look.paint())
                        .on_press(move |app: &mut App| app.install_theme_extension(&chosen, true))
                        .key("theme-update-yes"),
                ),
        )
}

/// What the dialog shows while it searches.
pub(crate) fn body(look: &Look, main: &Main, search: &Search) -> Vec<El> {
    let busy = search.installing.is_some();
    let field = TextInput::new(&search.query)
        .label("Search Open VSX themes")
        .placeholder("Search themes...")
        .width(None)
        .on_edit(App::theme_query_field)
        .on_change(|app: &mut App, _: &mut Tx| app.theme_query_typed())
        .on_submit(|app: &mut App, _: &mut Tx| app.search_themes_now())
        .build(&look.kit)
        .key("theme-query")
        .autofocus();
    let mut popular = row()
        .key("theme-popular")
        .gap(4.0)
        .flex_wrap()
        .items_center()
        .child(text("Popular").font(TINY).color(look.muted));
    for suggestion in SUGGESTED {
        popular = popular.child(
            button(suggestion, Variant::Ghost)
                .disabled(busy)
                .build(look.paint())
                .on_press(move |app: &mut App| app.search_themes_for(suggestion))
                .key(format!("theme-popular-{suggestion}")),
        );
    }
    let mut held = vec![
        col()
            .key("theme-search-head")
            .gap(2.0)
            .child(
                text("Search community themes")
                    .font(SMALL_MEDIUM)
                    .color(look.text),
            )
            .child(
                text("Find open-source themes from Open VSX.")
                    .font(TINY)
                    .color(look.muted),
            ),
        field,
        popular,
    ];
    let results = search.results.as_deref().unwrap_or_default();
    if !results.is_empty() {
        let mut sorts = row()
            .key("theme-sorts")
            .gap(4.0)
            .flex_wrap()
            .items_center()
            .child(text("Sort").font(TINY).color(look.muted));
        for sort in Sort::ALL {
            let on = search.sort == sort;
            let variant = if on {
                Variant::Secondary
            } else {
                Variant::Ghost
            };
            sorts = sorts.child(
                button(sort.words(), variant)
                    .disabled(busy)
                    .build(look.paint())
                    .on_press(move |app: &mut App| app.sort_themes(sort))
                    .key(format!("theme-sort-{}", sort.value()))
                    .checked(on),
            );
        }
        held.push(sorts);
    }
    if let Some(extension) = &search.updating {
        held.push(question(look, extension));
    }
    if let Some(words) = &search.error {
        held.push(
            row()
                .key("theme-search-error")
                .role("alert")
                .label(words.clone())
                .child(
                    text(words.clone())
                        .font(SMALL)
                        .color(look.failed)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }
    held.push(if let Some(failure) = &search.failure {
        let title = if failure.unreachable {
            "Can’t reach Open VSX"
        } else {
            "Search didn’t finish"
        };
        let words = if failure.unreachable {
            "Check your connection, then try again."
        } else {
            &failure.words
        };
        let again = button("Try again", Variant::Secondary)
            .build(look.paint())
            .on_press(App::search_themes_now)
            .key("theme-search-again");
        state(look, title, Some(words), Some(again))
    } else if search.searching && search.results.is_none() {
        state(look, "Searching Open VSX…", None, None)
    } else if search.results.is_none() {
        state(
            look,
            "Open-source VS Code themes",
            Some("Type a name or pick a popular one."),
            None,
        )
    } else if results.is_empty() {
        let title = format!("No themes match “{}”", search.asked);
        state(
            look,
            &title,
            Some("Only open-source color themes show up. Try a broader search."),
            None,
        )
    } else {
        let installed = themes::installed(main.device());
        let rows = results.iter().map(|one| {
            let has = !open_vsx::collection(&installed, &one.collection_id).is_empty();
            result(look, search, one, has)
        });
        col()
            .key("theme-results")
            .radius(values::CARD)
            .border(1.0, look.line)
            .children(rows)
    });
    if search.searching && search.results.is_some() {
        held.push(
            text("Searching themes...")
                .role("status")
                .font(TINY)
                .color(look.muted),
        );
    }
    held.push(
        row().key("theme-search-foot").justify_end().child(
            button("Back", Variant::Secondary)
                .build(look.paint())
                .on_press(App::close_theme_search)
                .key("theme-search-back"),
        ),
    );
    held
}
