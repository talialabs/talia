//! That a newer version of this app is out: the sign at the foot of the sidebar with its notice
//! (`ManualUpdateNotice` in `SidebarUpdatePill.tsx`) and the row of the About page
//! (`AboutVersionSection` in `SettingsPanels.tsx`). Both open the release's page and do no more.

use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, MissingImage};

use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TITLE};
use crate::pages_view;
use crate::tables;
use crate::updater_view;

pub(crate) const SIGN: &str = "release";
/// What the web app says where it cannot install an update itself, in talia's words.
const GET: &str = "Get the new version from its page and put it in place of this one.";

/// What goes at the right end of the sidebar's foot: the sign of a newer version, or after a look
/// that failed the press that looks again (`canRetryUpdateCheck` in `SidebarUpdatePill.tsx`).
pub fn sign(app: &App, main: &Main, look: &Look) -> Vec<El> {
    let state = &app.releases;
    let update = updater_view::sign(app, look);
    // What the app can fetch itself has no notice.
    let told = state.told().filter(|_| app.updater.update().is_none());
    let sign = match (told, state.failed()) {
        _ if update.is_some() => update,
        (Some(newer), _) => {
            let title = format!("Update {} available", newer.version);
            let button = foot_button(look, SIGN)
                .label("Manual update required")
                .help(title)
                .expanded(state.open)
                .child(icon(&icons::UPDATE, 16.0).color(look.waiting))
                .on_press(|app: &mut App| app.releases.open = !app.releases.open);
            Some(button)
        }
        (None, Some(why)) => Some(retry(look, state.checking(), why)),
        (None, None) => None,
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

fn retry(look: &Look, checking: bool, why: &str) -> El {
    let words = if checking {
        "Checking for updates…".to_owned()
    } else {
        format!("Check for updates: {why}")
    };
    let button = foot_button(look, "release-retry")
        .label(words.clone())
        .help(words)
        .child(icon(&icons::SYNC, 16.0).color(look.muted));
    if checking {
        button.aria_disabled(true)
    } else {
        button.on_press(App::check_releases)
    }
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
        .variant(ButtonVariant::Ghost)
        .on_press(App::dismiss_release)
        .build(&look.kit)
        .key("release-dismiss")
        .press_on_return();
    let download = Button::new("Open downloads")
        .variant(ButtonVariant::Contrast)
        .on_press(move |app: &mut App, tx: &mut Tx| open_page(app, &page, tx))
        .build(&look.kit)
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
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(move |app: &mut App, tx: &mut Tx| open_page(app, &page, tx))
                .build(&look.kit)
                .key("release-downloads")
                .press_on_return(),
        )
    });
    let next = next.map(|next| {
        let downloads = app.updater.is_downloading();
        Button::new(next)
            .control_size(ControlSize::Regular)
            .disabled(downloads)
            .on_press(App::press_update)
            .build(&look.kit)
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
            .control_size(ControlSize::Regular)
            .disabled(state.checking())
            .on_press(App::check_releases)
            .build(&look.kit)
            .key("release-check")
            .press_on_return()
    });
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(title)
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
