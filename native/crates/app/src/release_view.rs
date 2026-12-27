//! That a newer version of this app is out: the sign at the foot of the sidebar with its notice
//! (`ManualUpdateNotice` in `SidebarUpdatePill.tsx`) and the row of the About page
//! (`AboutVersionSection` in `SettingsPanels.tsx`). Both open the release's page and do no more.

use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::MissingImage;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::everything_view;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::pages_view;
use crate::tables;
use crate::updater_view;

pub(crate) const SIGN: &str = "release";
/// What the web app says where it cannot install an update itself, in talia's words.
const GET: &str = "Get the new version from its page and put it in place of this one.";

/// What goes at the right end of the sidebar's foot: the arrow, or for a copy that the app cannot
/// replace itself the sign of a newer version, with a notice.
pub fn sign(app: &App, main: &Main, look: &Look, wide: f32) -> Vec<El> {
    if let Some(capsule) = app.capsule() {
        let room = pages_view::foot_room(app, main, wide);
        return everything_view::capsule(app, look, &capsule, room);
    }

    let state = &app.releases;
    let by_hand = { state.told() }
        .filter(|_| app.updater.update().is_none())
        .filter(|_| app.everything.run().is_none() && !app.everything().has_others());
    let sign = match by_hand {
        Some(newer) => {
            let title = format!("Update {} available", newer.version);
            let button = foot_button(look, SIGN)
                .label("Manual update required")
                .help(title)
                .expanded(state.open)
                .child(icon(&icons::UPDATE, 16.0).color(look.waiting))
                .on_press(|app: &mut App| app.releases.open = !app.releases.open);
            Some(button)
        }
        None => everything_view::arrow(app, look),
    };
    let Some(sign) = sign else {
        return Vec::new();
    };
    // The row that goes back from a page fills the foot by itself.
    let gap = (!pages_view::covered(main)).then(|| el().key("release-gap").grow(1.0));
    gap.into_iter().chain([sign]).collect()
}

pub(crate) fn foot_button(look: &Look, key: &'static str) -> El {
    el().key(key)
        .size(32.0, 32.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .hover_fill(look.hover)
}

/// The notice of the sign, over everything beside the sidebar.
pub fn notice_layer(app: &App, main: &Main, look: &Look) -> Option<El> {
    // Without the sidebar there is no sign to open it from.
    let shown = app.releases.open && !main.sidebar_hidden && app.updater.update().is_none();
    let newer = app.releases.told().filter(|_| shown)?;
    let title = format!("Update {} available", newer.version);
    let guidance = guidance(app);
    Some(notice(
        look,
        title,
        guidance,
        &newer.notes,
        newer.page.clone(),
    ))
}

fn open_page(app: &mut App, page: &str, tx: &mut Tx) {
    app.releases.open = false;
    if let Some(main) = app.main_mut() {
        open_page_in(main, page, tx);
    }
}

pub(crate) fn open_page_in(main: &mut Main, page: &str, tx: &mut Tx) {
    if tx.open_url(page).is_err() {
        main.notify(Notice::error("Unable to open link").text(page.to_owned()));
    }
}

/// What the release's authors say of it. No picture is fetched and raw HTML is not drawn.
pub(crate) fn notes(look: &Look, words: &str) -> El {
    let markdown = look
        .typeset(tables::markdown(words, false), words)
        .key("release-notes-text")
        .style(look.markdown.clone())
        .missing_image(MissingImage::AltText)
        .selectable(true)
        .wrap_code(true)
        .on_link_tx(|app: &mut App, url: &str, tx: &mut Tx| {
            if !(url.starts_with("https://") && tx.open_url(url).is_ok())
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(url.to_owned()));
            }
        })
        .build(&look.kit);
    col()
        .gap(6.0)
        .child(text("What's changed").font(SMALL_MEDIUM).color(look.text))
        .child(
            col()
                .key("release-notes")
                .max_h(240.0)
                .scroll(ScrollSpec::default())
                .child(markdown),
        )
}

/// Why the app does not update itself, and what to do.
fn guidance(app: &App) -> String {
    match app.updater.refused() {
        Some(why) => format!("{why} {GET}"),
        None => format!("talia does not update itself. {GET}"),
    }
}

fn notice(look: &Look, title: String, guidance: String, words: &str, page: String) -> El {
    let dismiss = Button::new("Dismiss")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(App::dismiss_release)
        .key("release-dismiss")
        .press_on_return();
    let download = Button::new("Open downloads")
        .variant(Variant::Default)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| open_page(app, &page, tx))
        .key("release-open")
        .press_on_return()
        .autofocus();
    col()
        .key("release-notice")
        .role("dialog")
        .label(title.clone())
        .anchored_fit(SIGN, rune::Side::Top, rune::Align::End, 6.0)
        .w(320.0)
        .px(12.0)
        .py(12.0)
        .gap(8.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .hit()
        .modal(true, |app: &mut App| app.releases.open = false)
        .child(text(title).font(SMALL_MEDIUM).color(look.text))
        .child(text(guidance).font(SMALL).color(look.muted).wrap())
        .children((!words.trim().is_empty()).then(|| notes(look, words)))
        .child(
            row()
                .pt(4.0)
                .gap(8.0)
                .justify_end()
                .child(dismiss)
                .child(download),
        )
}

/// This app's version, and for a computer that has a download the press that looks for a newer
/// one. None for a build from source.
pub(crate) fn version_row(look: &Look, app: &App) -> Option<El> {
    let state = &app.releases;
    let version = state.this.clone()?;
    let copied = version.clone();
    let title = row()
        .h(20.0)
        .gap(8.0)
        .items_center()
        .child(text("Version").font(TITLE).color(look.text))
        .child(
            el().key("release-version")
                .px(4.0)
                .radius(4.0)
                .role("button")
                .focusable(true)
                .label(format!("Copy version {version}"))
                .help("Copy version")
                .hover_fill(look.hover)
                .child(text(version).font(SMALL).color(look.muted))
                .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(copied.clone())),
        );
    let update = { app.updater.update() }.map(|update| updater_view::about(app, update));
    let (words, next) = update.unwrap_or_default();
    let by_hand = state.newer().filter(|_| app.updater.update().is_none());
    let said = match (words, by_hand) {
        (Some(words), _) => words,
        (None, Some(newer)) => format!("Update {} available. {}", newer.version, guidance(app)),
        (None, None) => "Current version of the application.".to_owned(),
    };
    let open = by_hand.or_else(|| app.unfetched()).map(|newer| {
        let page = newer.page.clone();
        row().child(
            Button::new("Open downloads")
                .variant(Variant::Ghost)
                .size(Size::Xs)
                .build(look.paint())
                .on_press(move |app: &mut App, tx: &mut Tx| open_page(app, &page, tx))
                .key("release-downloads")
                .press_on_return(),
        )
    });
    let next = next.map(|next| {
        let downloads = app.updater.is_downloading();
        Button::new(next)
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .disabled(downloads)
            .build(look.paint())
            .on_press(App::press_update)
            .key("release-update")
            .press_on_return()
    });
    let check = state.download.filter(|_| next.is_none()).map(|_| {
        let words = if state.checking() {
            "Checking…"
        } else if state.current() {
            "Up to Date"
        } else {
            "Check for Updates"
        };
        Button::new(words)
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .disabled(state.checking())
            .build(look.paint())
            .on_press(App::check_releases)
            .key("release-check")
            .press_on_return()
    });
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(title)
        .children(state.halves.clone().map(|halves| {
            text(halves.clone())
                .key("release-halves")
                .label(halves)
                .font(TINY)
                .color(look.muted)
                .wrap()
        }))
        .child(
            text(said)
                .key("release-said")
                .role("status")
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap(),
        )
        .children(open);
    Some(
        row()
            .px(16.0)
            .py(14.0)
            .gap(16.0)
            .items_center()
            .child(words)
            .children(next)
            .children(check),
    )
}
