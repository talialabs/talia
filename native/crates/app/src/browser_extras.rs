//! Over a browser tab's page: the sign-in its server asks for, its file picker, the downloads it
//! made, and the agent's pointer (`ServerBrowserSurface.tsx`, `AgentBrowserCursor.tsx`).

use std::path::PathBuf;

use rune::{Color, El, FileDialogOptions, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::attached::bytes;
use talia_native_client::browser::{Tab, origin};
use talia_native_client::browser_extras::{Chooser, endings};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::browser_extras::{Asked, MOST_OFFERED, Offered, Saving};
use crate::app::{App, Main, PaneId};
use crate::dialogs;
use crate::icons;
use crate::look::{Look, SMALL, TINY};
use crate::web_engine::tab::Mark;

/// A card over the page, which takes the presses that fall on it.
fn card(look: &Look) -> El {
    col()
        .w_full()
        .max_w(360.0)
        .px(14.0)
        .py(12.0)
        .gap(10.0)
        .radius(values::CARD)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .hit()
        // It ends here: `hit` alone lets the pointer through to what is underneath.
        .preserve_focus_on_press(true)
        .on_press(|_: &mut App| {})
}

fn words(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(SMALL).color(look.text).wrap()
}

fn press(
    look: &Look,
    words: &'static str,
    key: String,
    variant: Variant,
    off: bool,
    then: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        .disabled(off)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                then(main);
            }
        })
        .key(key)
}

/// One of the two fields of a sign-in.
fn field(
    look: &Look,
    edit: &TextEdit,
    name: &'static str,
    key: &'static str,
    of: fn(&mut Asked) -> &mut TextEdit,
    challenge: String,
    pane: PaneId,
) -> El {
    let key = format!("{key}:{challenge}");
    let typed_for = challenge.clone();
    TextInput::new(edit)
        .label(name)
        .placeholder(name)
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .on_edit(move |app: &mut App| {
            app.text_in(pane, |pane| {
                let asked = pane.extras.sign_in_mut()?;
                (asked.challenge == typed_for).then(|| of(asked))
            })
        })
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.answer_browser_sign_in(&challenge, true);
            }
        })
        .build(&look.kit)
        .key(key)
}

/// The sign-in that the page's server asks for. `yours`: whether the page is yours to answer.
#[must_use]
pub fn sign_in(look: &Look, main: &Main, yours: bool) -> Option<El> {
    let asked = main.browser_sign_in()?;
    let challenge = asked.challenge.clone();
    let (dismissed, accepted) = (challenge.clone(), challenge.clone());
    let mut dialog = card(look)
        .key("browser-sign-in")
        .role("dialog")
        .label("Sign in")
        .child(words(look, asked.message.clone()));
    if yours {
        let password = field(
            look,
            &asked.password,
            "Password",
            "browser-password",
            |asked| &mut asked.password,
            challenge.clone(),
            main.pane(),
        );
        let username = field(
            look,
            &asked.username,
            "Username",
            "browser-username",
            |asked| &mut asked.username,
            challenge,
            main.pane(),
        );
        dialog = dialog.child(username).child(password).child(
            row()
                .gap(8.0)
                .justify_end()
                .child(press(
                    look,
                    "Dismiss",
                    "browser-sign-in:dismiss".into(),
                    Variant::Ghost,
                    false,
                    move |main| main.answer_browser_sign_in(&dismissed, false),
                ))
                .child(press(
                    look,
                    "Accept",
                    "browser-sign-in:accept".into(),
                    Variant::Default,
                    false,
                    move |main| main.answer_browser_sign_in(&accepted, true),
                )),
        );
    } else {
        dialog = dialog.child(
            text("Take control to respond.")
                .font(SMALL)
                .color(look.muted),
        );
    }
    Some(
        col()
            .key("browser-sign-in-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .px(20.0)
            .fill(Color::BLACK.alpha(0.25))
            .hit()
            // It ends here: `hit` alone lets the pointer through to what is underneath.
            .preserve_focus_on_press(true)
            .on_press(|_: &mut App| {})
            .child(dialog),
    )
}

/// Asks the person for files and gives them to the page.
fn choose(look: &Look, chooser: &Chooser, asked: (u64, String), off: bool) -> El {
    let multiple = chooser.multiple;
    let filters = endings(&chooser.accept).map(|endings| vec![("Files".to_owned(), endings)]);
    Button::new(if multiple {
        "Choose files"
    } else {
        "Choose file"
    })
    .variant(Variant::Default)
    .size(Size::Xs)
    .disabled(off)
    .build(look.paint())
    .on_press(move |app: &mut App, tx: &mut Tx| {
        let options = FileDialogOptions {
            filters: filters.clone().unwrap_or_default(),
            add_to_recent: true,
            ..FileDialogOptions::default()
        };
        // The files are chosen for this picker of this machine's thread.
        let (from, asked) = (app.place(), asked.clone());
        let pane = app.main().map(Main::pane);
        let give = move |app: &mut App, files: Vec<PathBuf>| {
            let Some(entered) = pane.and_then(|pane| app.enter_pane(pane)) else {
                if let Some(main) = app.main_mut() {
                    main.browser_files_chosen(&(0, String::new()), Vec::new());
                }
                return;
            };
            let elsewhere = app.place() != from;
            let Some(main) = app.main_mut() else {
                app.leave_pane(entered);
                return;
            };
            if elsewhere {
                // No picker's number is zero: these are dropped, and it is said.
                main.browser_files_chosen(&(0, String::new()), files);
            } else {
                main.browser_files_chosen(&asked, files);
            }
            app.leave_pane(entered);
        };
        if multiple {
            dialogs::open_several(tx, options, give);
        } else {
            dialogs::open_one(tx, options, move |app, file| give(app, vec![file]));
        }
    })
    .key("browser-files:choose")
}

/// The page's file picker, which the pictures do not show.
fn chooser(look: &Look, main: &Main, tab: &str) -> Option<El> {
    let open = main.browser_chooser()?;
    let asked = main.browser_picker()?;
    let page = main.browser_tab(tab);
    let from = page.map(|tab| origin(&tab.url));
    let title = page.map(|tab| tab.title.trim()).unwrap_or_default();
    let off = main.browser_sending();
    let dropped = asked.clone();
    Some(
        card(look)
            .key("browser-files")
            .role("dialog")
            .label("Choose files for the page")
            .on_drop_files(move |app: &mut App, paths, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.browser_files_dropped(&dropped, paths.to_vec());
                }
            })
            .child(words(
                look,
                // Which frame opened the picker the server does not say: it may be another site's.
                format!(
                    "{} asks for {}.",
                    from.as_deref()
                        .map_or_else(|| "The page".to_owned(), |from| format!("A page at {from}")),
                    if open.multiple { "files" } else { "a file" },
                ),
            ))
            .children((!open.accept.trim().is_empty()).then(|| {
                text(format!("Accepts {}", open.accept.trim()))
                    .key("browser-files:accepts")
                    .font(TINY)
                    .color(look.muted)
                    .truncate()
            }))
            .children((!title.is_empty()).then(|| {
                text(format!("“{title}”"))
                    .key("browser-files:title")
                    .font(TINY)
                    .color(look.muted)
                    .truncate()
            }))
            .child(
                row()
                    .key("browser-files:answers")
                    .gap(8.0)
                    .justify_end()
                    .child(press(
                        look,
                        "Cancel",
                        "browser-files:cancel".into(),
                        Variant::Ghost,
                        off,
                        |main| main.browser_answer_chooser(Vec::new()),
                    ))
                    .child(choose(look, open, asked, off)),
            ),
    )
}

/// A download of the tab, with where it went.
fn offered(look: &Look, offered: &Offered, can_save: bool) -> El {
    let id = offered.download.id.clone();
    let name = &offered.download.name;
    let (said, again) = match &offered.state {
        Saving::Offered => (bytes(offered.download.size), Some("Save")),
        Saving::Saving => ("Saving…".to_owned(), None),
        Saving::Saved(path) => (format!("Saved to {}", path.display()), None),
        Saving::Failed(why) => (why.clone(), Some("Try again")),
    };
    let dismiss = id.clone();
    let close = (offered.state != Saving::Saving).then(|| {
        el().key(format!("browser-download:dismiss:{id}"))
            .role("button")
            .label(format!("Dismiss {name}"))
            .focusable(true)
            .size(24.0, 24.0)
            .radius(7.0)
            .center()
            .hover_fill(look.hover)
            .child(icon(&icons::CLOSE, 13.0).color(look.muted))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.dismiss_browser_download(&dismiss);
                }
            })
    });
    let save = again.filter(|_| can_save).map(|words| {
        let id = id.clone();
        Button::new(words)
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(move |app: &mut App| {
                let Some(folder) = app.downloads.clone() else {
                    return;
                };
                if let Some(main) = app.main_mut() {
                    main.save_browser_download(&id, &folder);
                }
            })
            .key(format!("browser-download:save:{}", offered.download.id))
            .label(format!("{words} {name}"))
    });
    row()
        .key(format!("browser-download:{id}"))
        .role("status")
        .w_full()
        .max_w(360.0)
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .radius(values::ROW_CARD)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .hit()
        // It ends here: `hit` alone lets the pointer through to what is underneath.
        .preserve_focus_on_press(true)
        .on_press(|_: &mut App| {})
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(words_line(look, format!("Downloaded {name}")))
                .child(said_line(look, offered, said)),
        )
        .children(save)
        .children(close)
}

/// Where a download stands. Drawn with a path, it has been seen.
fn said_line(look: &Look, offered: &Offered, said: String) -> El {
    let line = text(said).font(TINY).color(look.muted).wrap();
    if offered.seen || !matches!(offered.state, Saving::Saved(_)) {
        return line;
    }
    let id = offered.download.id.clone();
    el().key(format!("browser-download:saved:{id}"))
        .on_layout_tx(move |app: &mut App, _: [f32; 4], _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.see_browser_download(&id);
            }
        })
        .child(line)
}

fn words_line(look: &Look, words: String) -> El {
    text(words).font(SMALL).color(look.text).truncate()
}

/// What lies over the page's top and bottom. `can_save`: there is a folder to save into.
#[must_use]
pub fn overlays(look: &Look, main: &Main, tab: &str, yours: bool, can_save: bool) -> Vec<El> {
    let mut over = Vec::new();
    if let Some(picker) = chooser(look, main, tab).filter(|_| yours) {
        over.push(
            col()
                .key("browser-files-room")
                .absolute(0.0, 8.0)
                .w_full()
                .px(8.0)
                .items_center()
                .child(picker),
        );
    }
    let thread = main.thread_id();
    let mut of_tab: Vec<&Offered> = (main.browser_extras.offered.iter())
        .filter(|one| Some(one.thread.as_str()) == thread && one.tab == tab)
        .collect();
    // What was pressed shows how it goes, wherever it stood.
    of_tab.sort_by_key(|one| match one.state {
        Saving::Saving | Saving::Failed(_) => 0,
        Saving::Saved(_) => 1,
        Saving::Offered => 2,
    });
    let mut downloads: Vec<El> = (of_tab.iter().take(MOST_OFFERED))
        .map(|one| offered(look, one, can_save))
        .collect();
    let more = of_tab.len().saturating_sub(MOST_OFFERED);
    if more > 0 {
        let words = format!("{more} more downloads wait behind these.");
        downloads.push(
            card(look)
                .key("browser-downloads:more")
                .child(self::words(look, words)),
        );
    }
    if !downloads.is_empty() {
        over.push(
            col()
                .key("browser-downloads")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .px(8.0)
                .py(8.0)
                .gap(6.0)
                .items_center()
                .justify_end()
                .children(downloads),
        );
    }
    over
}

/// Where the agent's pointer is, at a place in the room for the page. The person's presses go through
/// it to the page. None also where the page draws it itself.
#[must_use]
pub fn pointer(look: &Look, main: &Main, tab: &Tab, agent: bool) -> Option<El> {
    let here = main.drawn_here(tab);
    let Some(pointer) = main.browser_pointer() else {
        if let Some((web, _)) = here {
            web.marks(None);
        }
        return None;
    };
    // Bright while it moves; then it steps back.
    let opacity = match (pointer.active, agent) {
        (true, _) => 1.0,
        (false, true) => 0.35,
        (false, false) => 0.18,
    };
    let ring = pointer.click && pointer.active;
    if let Some((web, frame)) = here {
        let mark = Mark {
            at: (pointer.at.0 * frame.zoom, pointer.at.1 * frame.zoom),
            opacity,
            presses: ring,
            fill: look.panel,
            line: look.working,
        };
        if web.marks(Some(mark)) {
            return None;
        }
    }
    let (x, y) = main.browser_place(pointer.at.0, pointer.at.1)?;
    let mark = el()
        .key("browser-agent-pointer")
        .role("image")
        .label("Agent pointer")
        .absolute(x - 3.0, y - 3.0)
        .size(20.0, 20.0)
        .inert()
        .opacity(opacity)
        .children(ring.then(|| {
            el().absolute(-6.0, -6.0)
                .size(18.0, 18.0)
                .radius(9.0)
                .fill(look.working.alpha(0.25))
        }))
        .child(
            icon(&icons::POINTER_FILL, 18.0)
                .color(look.panel)
                .absolute(0.0, 0.0),
        )
        .child(
            icon(&icons::POINTER, 18.0)
                .color(look.working)
                .absolute(0.0, 0.0),
        );
    Some(mark)
}
