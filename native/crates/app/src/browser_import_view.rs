//! "Add profile" on the settings page Browser: a blank profile, or one with the cookies of another
//! browser, whose steps a dialog shows (`IntegrationsSettings.tsx`, `BrowserImportWizard.tsx`).

use rune::{Color, El, ScrollSpec, col, icon, row, text};
use rune_kit::{Menu, MenuItem};
use talia_native_client::browser_import::SourceId;
use talia_native_client::browser_import::wizard::{Check, Step, count_label, hosts_in_words};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::App;
use crate::app::browser_import::{NO_LONGER, Offer, Target, Wizard};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::sign_in_view::{alert, strong, words};

/// That the person pressed one of the buttons here. Only this file can make one, so nothing else can
/// look at the browsers of this computer or take cookies from them.
pub(crate) struct Press(());

const WIDTH: f32 = 512.0;
/// Below this the two lists stand one below the other.
const NARROW: f32 = 560.0;

pub(crate) fn menu(look: &Look, app: &App, is_full: bool) -> Menu {
    let state = &app.browser_import;
    let trigger = Button::new("Add profile")
        .icon(&icons::PLUS)
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(state.is_importing())
        .build(look.paint())
        .key("browser-profile-new-trigger");
    let mut menu = Menu::new("browser-profile-new")
        .label("Add profile")
        .trigger(trigger)
        .open(state.adding)
        .max_width(320.0)
        .on_toggle(|app: &mut App| app.toggle_add_profile(Press(())))
        .on_close(App::close_add_profile)
        .item(
            MenuItem::new("Blank profile")
                .key("browser-profile-blank")
                .aria_disabled(is_full)
                .on_select(|app: &mut App| {
                    app.close_add_profile();
                    if let Some(main) = app.main_mut() {
                        main.new_profile();
                    }
                }),
        );
    if is_full {
        menu =
            menu.item(said("You\u{2019}ve reached the profile limit").key("browser-profile-full"));
    }
    menu = menu.separator().group_label("Import from");
    if !state.adding {
        return menu;
    }
    match app.import_offer() {
        Offer::Says(words) => menu.item(said(&words).key("browser-import-says")),
        Offer::Browsers(all, has_server) => {
            for id in all {
                menu = menu.item(browser(id, has_server));
            }
            if has_server {
                menu
            } else {
                menu.item(
                    said("Connect to an environment to import cookies").key("browser-import-says"),
                )
            }
        }
    }
}

/// A line of the menu that only says something.
fn said(words: &str) -> MenuItem {
    MenuItem::new(words).aria_disabled(true).wrap(true)
}

fn browser(id: SourceId, has_server: bool) -> MenuItem {
    MenuItem::new(id.name())
        .key(format!("browser-import-from:{}", id.name()))
        .aria_disabled(!has_server)
        .on_select(move |app: &mut App| app.import_from(Press(()), id))
}

pub(crate) fn dialog(look: &Look, app: &App, window: (f32, f32)) -> Option<El> {
    let wizard = app.browser_import.wizard.as_ref()?;
    let step = &wizard.step;
    let name = wizard.source.id.name();
    let title = step.title(name);
    let content = col()
        .gap(14.0)
        .child(
            col()
                .gap(4.0)
                .child(strong(look, title.clone()).key("browser-import-title"))
                .child(
                    words(look, step.about(name, &wizard.environment.1))
                        .key("browser-import-about"),
                ),
        )
        .children(panel(look, app, wizard, window))
        .children(foot(look, app, wizard));
    let card = col()
        .key("browser-import")
        .role("dialog")
        .label(title)
        .w(WIDTH)
        .max_w_full()
        .padding(20.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        // It stays while cookies are on their way.
        .modal(step.can_close(), App::leave_import)
        .child(content);
    let around = col()
        .key("browser-import-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .px(12.0)
        .items_center()
        .justify_center()
        .fill(Color::BLACK.alpha(0.35))
        .hit()
        .child(card);
    Some(around)
}

fn panel(look: &Look, app: &App, wizard: &Wizard, window: (f32, f32)) -> Option<El> {
    match &wizard.step {
        Step::Quit | Step::Blocked(_) => None,
        Step::FullDiskAccess { checked, .. } => Some(access(look, wizard, *checked)),
        Step::Configure => Some(configure(look, app, wizard, window)),
        Step::Checking(Check::Browser) => Some(waits(look, "Checking\u{2026}")),
        Step::Checking(Check::FullDiskAccess) => Some(waits(look, "Checking access\u{2026}")),
        Step::Importing => Some(waits(look, "Importing\u{2026}")),
        Step::Done { what, .. } => (!what.skipped_hosts.is_empty()).then(|| {
            let hosts = text(hosts_in_words(&what.skipped_hosts));
            col()
                .key("browser-import-skipped")
                .gap(4.0)
                .child(heading(look, "Skipped"))
                .child(hosts.font(SMALL.lh(18.0)).color(look.text).wrap())
        }),
    }
}

fn heading(look: &Look, words: &'static str) -> El {
    text(words).font(TINY_MEDIUM).color(look.muted)
}

fn waits(look: &Look, words: &'static str) -> El {
    row()
        .key("browser-import-waits")
        .role("status")
        .label(words)
        .gap(10.0)
        .py(6.0)
        .items_center()
        .child(look.spinner(16.0, look.muted))
        .child(text(words).font(SMALL).color(look.muted))
}

/// "Full Disk Access", which macOS gives only in its own settings.
fn access(look: &Look, wizard: &Wizard, is_checked: bool) -> El {
    let about = format!(
        "Read {}'s cookies for this import.",
        wizard.source.id.name()
    );
    let state = if wizard.is_granted {
        row()
            .key("browser-import-allowed")
            .role("status")
            .label("Allowed")
            .gap(4.0)
            .items_center()
            .child(icon(&icons::CIRCLE_CHECK, 14.0).color(look.done))
            .child(text("Allowed").font(TINY).color(look.done))
    } else {
        Button::new("Allow")
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| app.import_asks_access(Press(())))
            .key("browser-import-allow")
    };
    let note = |words: &'static str| text(words).font(TINY.lh(16.0)).color(look.muted).wrap();
    let not_opened = wizard
        .not_opened
        .then(|| note("Could not open System Settings. Try Allow again.").role("status"));
    let reopen = (!wizard.is_granted).then(|| {
        note(if is_checked {
            "Access is still required. Quit and reopen talia if you just allowed it, then retry the \
             import."
        } else {
            "If access doesn't update after you allow it, quit and reopen talia, then retry the \
             import."
        })
        .key("browser-import-reopen")
    });
    col()
        .gap(10.0)
        .child(
            row()
                .gap(12.0)
                .px(12.0)
                .py(8.0)
                .radius(8.0)
                .border(1.0, look.line)
                .items_center()
                .child(icon(&icons::HARD_DRIVE, 24.0).color(look.muted))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text("Full Disk Access").font(SMALL_MEDIUM).color(look.text))
                        .child(text(about).font(TINY.lh(16.0)).color(look.muted).wrap()),
                )
                .child(state),
        )
        .children(not_opened)
        .children(reopen)
}

/// Why nothing can go into what is chosen.
fn in_the_way(app: &App, wizard: &Wizard) -> Option<&'static str> {
    match &wizard.into {
        Target::New => (!app.can_add_profile()).then_some(
            "You've reached the profile limit. Choose an existing profile to import into.",
        ),
        Target::Existing(id) => {
            let is_there = app.import_targets().iter().any(|one| one.id == *id);
            (!is_there).then_some(NO_LONGER)
        }
    }
}

/// Which profile they are taken from, and which one gets them.
fn configure(look: &Look, app: &App, wizard: &Wizard, window: (f32, f32)) -> El {
    let from = wizard.source.profiles.iter().flatten().map(|one| {
        let directory = one.directory.clone();
        let about = count_label(one);
        let key = format!("browser-import-source:{directory}");
        let is_on = wizard.from == directory;
        tile(look, key, &one.name, about.as_deref(), is_on, move |app| {
            app.choose_import_from(&directory);
        })
    });
    let new = app.can_add_profile().then(|| {
        let is_on = wizard.into == Target::New;
        let about = Some("Created for these cookies");
        let key = "browser-import-into-new".to_owned();
        tile(look, key, "New profile", about, is_on, |app| {
            app.choose_import_into(Target::New);
        })
    });
    let into = app.import_targets().into_iter().map(|one| {
        let target = Target::Existing(one.id.clone());
        let is_on = wizard.into == target;
        let about = Some("Existing profile");
        let key = format!("browser-import-into:{}", one.id);
        tile(look, key, &one.name, about, is_on, move |app| {
            app.choose_import_into(target.clone());
        })
    });
    let list = |label: &'static str, tiles: Vec<El>| {
        col().gap(8.0).child(heading(look, label)).child(
            col()
                .role("radiogroup")
                .label(label)
                .gap(8.0)
                .children(tiles),
        )
    };
    let from = list("From", from.collect());
    let into = list("Into", new.into_iter().chain(into).collect());
    let both = if window.0 < NARROW {
        let arrow = icon(&icons::ARROW_DOWN, 16.0).color(look.muted);
        col()
            .gap(12.0)
            .child(from)
            .child(row().justify_center().child(arrow))
            .child(into)
    } else {
        // What the card's own room, the arrow and the gaps beside it leave.
        let half = (WIDTH.min(window.0 - 24.0) - 42.0 - 48.0) / 2.0;
        row()
            .gap(16.0)
            .items_center()
            .child(from.w(half))
            .child(icon(&icons::ARROW_RIGHT, 16.0).color(look.muted))
            .child(into.w(half))
    };
    let why = wizard.error.or_else(|| in_the_way(app, wizard));
    col()
        .gap(10.0)
        .child(
            col()
                .key("browser-import-choice")
                .max_h((window.1 - 220.0).max(120.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(both),
        )
        .children(why.map(|why| alert(look, why).key("browser-import-problem")))
}

fn tile(
    look: &Look,
    key: String,
    name: &str,
    about: Option<&str>,
    is_on: bool,
    choose: impl Fn(&mut App) + 'static,
) -> El {
    let label = about.map_or_else(|| name.to_owned(), |about| format!("{name}, {about}"));
    let about = about.map(|about| {
        text(about.to_owned())
            .font(TINY)
            .color(look.muted)
            .truncate()
    });
    row()
        .key(key)
        .role("radio")
        .label(label)
        .checked(is_on)
        .px(12.0)
        .py(8.0)
        .gap(12.0)
        .radius(8.0)
        .items_center()
        .border(1.0, if is_on { look.link } else { look.line })
        .focusable(true)
        .hover_fill(look.hover)
        .on_press(choose)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(name.to_owned())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .children(about),
        )
        .children(is_on.then(|| icon(&icons::CHECK, 14.0).color(look.link)))
}

fn foot(look: &Look, app: &App, wizard: &Wizard) -> Option<El> {
    let step = &wizard.step;
    let button = |key: &'static str, words: &'static str, off: bool, press: fn(&mut App)| {
        Button::new(words)
            .variant(Variant::Default)
            .size(Size::Xs)
            .disabled(off)
            .build(look.paint())
            .on_press(move |app: &mut App| press(app))
            .key(key)
    };
    let leave = |words: &'static str| {
        Button::new(words)
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(App::leave_import)
            .key("browser-import-leave")
    };
    let checks: fn(&mut App) = |app| app.import_checks(Press(()));
    let imports: fn(&mut App) = |app| app.import(Press(()));
    let buttons = match step {
        Step::Checking(_) | Step::Importing => return None,
        Step::Quit => vec![
            leave("Cancel"),
            button("browser-import-quit", "I\u{2019}ve quit it", false, checks),
        ],
        Step::FullDiskAccess { .. } => vec![
            leave("Cancel"),
            button(
                "browser-import-continue",
                "Continue",
                !wizard.is_granted,
                checks,
            ),
        ],
        Step::Configure => {
            let is_off = wizard.from.is_empty() || in_the_way(app, wizard).is_some();
            vec![
                leave("Cancel"),
                button("browser-import-start", "Import", is_off, imports),
            ]
        }
        Step::Done { .. } => vec![button(
            "browser-import-done",
            "Done",
            false,
            App::leave_import,
        )],
        Step::Blocked(_) => std::iter::once(leave("Close"))
            .chain(
                step.can_retry()
                    .then(|| button("browser-import-again", "Try again", false, imports)),
            )
            .collect(),
    };
    // What stands above it comes and goes.
    let foot = row().key("browser-import-foot").gap(8.0);
    Some(foot.justify_end().children(buttons))
}
