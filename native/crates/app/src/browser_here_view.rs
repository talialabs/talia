//! A browser's tab that runs in this computer's web engine: its page at its place, the bar that
//! finds words in it, and what stands there when it does not run.

use rune::{El, Key, KeyEvent, Tx, col, el, row, text};
use rune_kit::TextInput;
use talia_native_client::browser::Tab;
use talia_native_client::browser_settings::on_this_computer;
use talia_native_parts::button::{IconButton, Square};

use crate::app::browser::here::{ELSEWHERE, NO_WAY, STOPPED};
use crate::app::browser::{Live, PAGE};
use crate::app::{App, Main};
use crate::browser_view::{again, command_row, cover, line, title};
use crate::icons;
use crate::look::{Look, SMALL, TINY};
use crate::web_engine::tab::{Found, Tabs, Unfit};

/// The field of the find bar.
pub const FIND: &str = "browser-find";
/// The room around the page, which has the page's own key where the server draws it.
pub(crate) const ROOM: &str = "browser-room";

/// The page, in the middle of the room when it has a size of its own.
pub(crate) fn page(main: &Main, tab: &Tab) -> Option<El> {
    // Behind the words that a page failed the engine still has the one before: nothing goes to that.
    if tab.failure.is_some() {
        return None;
    }
    let (web, frame) = main.drawn_here(tab)?;
    let is_marked = is_marked(main);
    let place = if is_marked {
        el().key("browser-page-below")
    } else {
        with_keys(el().key(PAGE).role("document").label(tab.label()), main)
    };
    let draws = |place: El| {
        if is_marked {
            web.below(place)
        } else {
            web.draw(place)
        }
    };
    if tab.shown.viewport.size().is_none() {
        return Some(draws(place.absolute(0.0, 0.0).w_full().h_full()));
    }
    Some(
        col()
            .key("browser-device")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .child(draws(place.size(frame.width, frame.height))),
    )
}

/// Whether what is done on the page is for its marking: the page itself has none of it.
pub(crate) fn is_marked(main: &Main) -> bool {
    main.picking_element() || main.asked_to_pick()
}

/// The element that has the keyboard for the page.
pub(crate) fn with_keys(place: El, main: &Main) -> El {
    let pane = main.pane();
    place.on_focus_within_change(move |app: &mut App, within: bool, _: &mut Tx| {
        // Of the pane it is in, which need not be the one in front.
        if let Some(main) = app.main_mut() {
            main.in_pane(pane, |main| {
                if let Some(live) = &mut main.page.live {
                    live.has_keys = within;
                }
            });
        }
    })
}

/// The command that lets pages run here, where there is one, and a way to have that tried again.
pub(crate) fn can_be_done(look: &Look, unfit: &Unfit) -> Vec<El> {
    let command = { unfit.command.as_deref() }
        .map(|command| {
            [
                line(look, "Run this in a terminal once, then check again:"),
                command_row(look, command),
            ]
        })
        .into_iter()
        .flatten();
    let tries = again(look, "Check again", |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.tries_tabs_again();
        }
    })
    .key("browser-check-again");
    command.chain([tries]).collect()
}

/// Under what this computer's web engine has no sandbox for: `words` say what comes of it and why, then what the person can
/// do. Nothing where it has one.
pub(crate) fn boxless(look: &Look, tabs: &Tabs, words: impl Fn(&Unfit) -> String) -> Option<El> {
    let said = |words: String| text(words).font(SMALL).color(look.text).wrap();
    let children = match tabs {
        Tabs::Not(unfit) => {
            let mut all = vec![said(words(unfit))];
            all.extend(can_be_done(look, unfit));
            all
        }
        Tabs::Trying => vec![said("Checking…".to_owned())],
        Tabs::Untried | Tabs::Run => return None,
    };
    Some(
        col()
            .role("status")
            .gap(8.0)
            .items_start()
            .children(children),
    )
}

/// Under the setting that has pages run here: why they do not, and what the person can do.
pub(crate) fn under_setting(look: &Look, main: &Main) -> Option<El> {
    if !on_this_computer(main.device()) {
        return None;
    }
    let words = |unfit: &Unfit| {
        let why = unfit.of_websites();
        format!("New tabs open in the server's browser. {why}")
    };
    let note = boxless(look, &main.tabs_run_here(), words)?;
    Some(note.key("browser-why-not-here").pt(4.0))
}

/// Why there is no page to see, or none but the engine's own error page.
pub(crate) fn notice(look: &Look, main: &Main, tab: &Tab) -> Option<El> {
    let instead = |mut children: Vec<El>| {
        if main.server_draws_pages() {
            children.push(again(
                look,
                "Open in the server's browser",
                |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.goes_to_the_server(None);
                    }
                },
            ));
        }
        cover(look, children).key("browser-elsewhere")
    };
    if let Some(why) = main.why_not_here().filter(|_| !main.has_page_here(tab)) {
        let mut words = vec![
            title(look, "This page can't run on this computer."),
            line(look, why).max_w(460.0),
        ];
        if let Tabs::Not(unfit) = main.tabs_run_here() {
            words.extend(can_be_done(look, &unfit));
        }
        return Some(instead(words));
    }
    if let Some(failure) = { tab.failure.as_ref() }.filter(|failure| failure.code == STOPPED) {
        let reload = again(look, "Reload", |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.reload_browser();
            }
        });
        let words = vec![
            title(look, "This page stopped."),
            line(look, failure.description.clone()),
            reload,
        ];
        return Some(cover(look, words).key("browser-stopped"));
    }
    if let Some(failure) = { tab.failure.as_ref() }.filter(|failure| failure.code == NO_WAY) {
        let host = talia_native_client::browser::host(&tab.url).unwrap_or_else(|| tab.url.clone());
        return Some(instead(vec![
            title(look, format!("{host} isn’t responding")),
            line(look, failure.description.clone()),
            again(look, "Retry", |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.reload_browser();
                }
            })
            .key("browser-retry"),
        ]));
    }
    let is_elsewhere = match &tab.failure {
        Some(failure) => failure.code == ELSEWHERE,
        None => !tab.url.is_empty() && !main.runs_here(tab),
    };
    if is_elsewhere {
        return Some(instead(vec![
            title(look, "This address is on the server's computer."),
            line(
                look,
                if tab.url.starts_with("https:") {
                    "With https it can't be opened in this computer's web engine."
                } else {
                    "This computer's web engine can't reach it. On a Mac that takes macOS 14."
                },
            ),
        ]));
    }
    None
}

fn finds_on(app: &mut App, on: bool) {
    if let Some(main) = app.main_mut() {
        main.finds_on(on);
    }
}

/// Return goes to the next place, with Shift to the one before; Escape closes the bar.
fn keys(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if mods.alt {
        return false;
    }
    match &event.key {
        Key::Enter if !mods.cmd && !mods.ctrl => finds_on(app, !mods.shift),
        Key::Command(letter) if letter.eq_ignore_ascii_case(&'g') => finds_on(app, !mods.shift),
        Key::Escape => close(app, tx),
        _ => return false,
    }
    true
}

fn close(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut()
        && main.close_page_find()
    {
        tx.focus_in(main.pane_key(), PAGE, false);
    }
}

/// Above the page, which it does not cover.
pub(crate) fn find_bar(look: &Look, main: &Main, live: Option<&Live>) -> Option<El> {
    let find = live?.find.as_ref()?;
    let pane = main.pane();
    let field = TextInput::new(&find.text)
        .label("Find in page")
        .placeholder("Find in page")
        .width(None)
        .height(26.0)
        .text_style(SMALL)
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.finds_in_page();
            }
        })
        .on_edit(move |app: &mut App| {
            app.text_in(pane, |pane| {
                Some(&mut pane.page.live.as_mut()?.find.as_mut()?.text)
            })
        })
        .build(&look.kit)
        .key(FIND)
        .radius(7.0)
        .on_key_preview(keys);
    let words = match find.found {
        _ if find.text.text.is_empty() => String::new(),
        None => String::new(),
        Some(Found::Nowhere) => "Not found".to_owned(),
        Some(Found::In(1)) => "1 match".to_owned(),
        Some(Found::In(count)) => format!("{count} matches"),
        Some(Found::Somewhere) => String::new(),
    };
    let on = find.found.is_some_and(|found| found != Found::Nowhere);
    let button = |key: &'static str, label: &'static str, sign, on: bool| {
        IconButton::new(sign, label)
            .size(Square::Xs)
            .icon_size(14.0)
            .disabled(!on)
            .help(label)
            .build(look.paint())
            .key(key)
    };
    let previous = button(
        "browser-find-previous",
        "Previous match",
        &icons::CHEVRON_UP,
        on,
    )
    .on_press(|app: &mut App| finds_on(app, false));
    let next = button("browser-find-next", "Next match", &icons::CHEVRON_DOWN, on)
        .on_press(|app: &mut App| finds_on(app, true));
    let shut = button("browser-find-close", "Close find", &icons::CLOSE, true)
        .on_press(|app: &mut App, tx: &mut Tx| close(app, tx));
    Some(
        row()
            .key("browser-find-bar")
            .role("search")
            .px(8.0)
            .py(5.0)
            .gap(2.0)
            .items_center()
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .child(col().grow(1.0).min_w(0.0).child(field))
            .child(
                text(words)
                    .key("browser-find-count")
                    .font(TINY)
                    .color(look.muted)
                    .mx(4.0),
            )
            .child(previous)
            .child(next)
            .child(shut),
    )
}
