//! The settings page Browser: what of it is not a row of the table.

use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Select, SelectOption, TextInput};
use talia_native_client::browser_extras::PRESETS;
use talia_native_client::browser_settings::profiles::{self, COUNT_MAX, INCOGNITO_ID, Profile};
use talia_native_client::browser_settings::{self, CUSTOM_URL, ENGINE};

use crate::app::browser_settings::Field;
use crate::app::browser_settings_profiles::Named;
use crate::app::settings::Choice;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::preferences_view::{marked, section, way_back};
use crate::settings_page::setting_noted;

const SIZE: &str = "browser-default-viewport";

pub(crate) fn page(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let agents = section(look, main, layer, "browser", "Agents", Vec::new());
    let size = size(look, main, layer);
    let profiles = profiles(look, main);
    question(look, main, layer);
    let defaults = section(
        look,
        main,
        layer,
        "browser",
        "Browser defaults",
        vec![profiles, size],
    );
    col()
        .key("settings-browser")
        .gap(16.0)
        .child(agents)
        .child(defaults)
}

/// The rows that stand after the table's in a section.
pub(crate) fn after(look: &Look, main: &Main, page: &str, section: &str) -> Option<El> {
    let custom = page == "browser"
        && section == "Browser defaults"
        && main.device().value(ENGINE) == "custom";
    custom.then(|| search_url(look, main))
}

fn search_url(look: &Look, main: &Main) -> El {
    let kept = main.device().value(CUSTOM_URL);
    let mut about = "Use %s where the search terms go.".to_owned();
    if !browser_settings::takes_search(kept.as_str().unwrap_or_default()) {
        about.push_str(
            " Enter an http or https URL containing %s. Searches use DuckDuckGo until then.",
        );
    }
    let field = field(look, main, Field::Url, "Custom search URL", 256.0).key("browser-search-url");
    setting_noted(look, "Custom search URL", &about, None, None, vec![field])
        .key("setting-browser-custom-search-url")
}

/// The size a new tab's page is given.
fn size(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let now = browser_settings::viewport(main.device());
    let chosen = browser_settings::choice_of(&now);
    let options = [
        SelectOption::new("fill", "Fill panel"),
        SelectOption::new("responsive", "Responsive"),
    ]
    .into_iter()
    .chain(PRESETS.iter().map(|(id, name, width, height)| {
        SelectOption::new(*id, *name).detail(format!("{width} × {height}"))
    }))
    .collect::<Vec<_>>();
    let choice = Choice::Setting(SIZE);
    let list = Select::options("set-browser-default-viewport", options)
        .label("Default browser viewport")
        .current(Some(chosen))
        .open(main.choosing() == Some(choice))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_choice(choice);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
        })
        .on_choose(|app: &mut App, id, _| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
                main.choose_browser_size(id);
            }
        })
        .build(&look.kit, layer);
    let mut controls = vec![list];
    if let (Some((width, height)), "responsive") = (now.size(), chosen) {
        let turn = if height >= width {
            "Rotate to landscape"
        } else {
            "Rotate to portrait"
        };
        let sizes = row()
            .key("browser-size-fields")
            .gap(6.0)
            .items_center()
            .child(
                field(look, main, Field::Width, "Default viewport width", 64.0)
                    .key("browser-width"),
            )
            .child(text("×").font(SMALL).color(look.muted))
            .child(
                field(look, main, Field::Height, "Default viewport height", 64.0)
                    .key("browser-height"),
            )
            .child(
                el().key("browser-size-turn")
                    .size(26.0, 26.0)
                    .radius(6.0)
                    .center()
                    .role("button")
                    .focusable(true)
                    .label(turn)
                    .help(turn)
                    .hover_fill(look.hover)
                    .child(icon(&icons::ROTATE, 14.0).color(look.muted))
                    .on_press(|app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.turn_browser_size();
                        }
                    }),
            );
        controls.push(sizes);
    }
    let back = way_back(
        look,
        main,
        SIZE,
        (
            browser_settings::VIEWPORT,
            "Reset default browser viewport to default",
        ),
        chosen != "fill",
        Main::reset_browser_size,
    );
    let words = setting_noted(
        look,
        "Default browser viewport",
        "Tab size for you and agents.",
        None,
        back,
        controls,
    );
    marked(look, main, SIZE, words)
}

fn field(look: &Look, main: &Main, which: Field, label: &'static str, width: f32) -> El {
    TextInput::new(main.browser_field(which))
        .label(label)
        .width(Some(width))
        .text_style(SMALL)
        .placeholder(if which == Field::Url {
            "https://example.com/search?q=%s"
        } else {
            ""
        })
        .on_edit(move |app: &mut App| edited(app, which))
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.browser_typed(which);
            }
        })
        .on_submit(move |app: &mut App, _: &mut Tx| commit(app, which))
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            // Escape drops what was typed, before it closes the page.
            event.key == Key::Escape
                && app
                    .main_mut()
                    .is_some_and(|main| main.revert_browser_field(which))
        })
        .build(&look.kit)
        .on_focus_change(move |app: &mut App, focused, _: &mut Tx| {
            if !focused {
                commit(app, which);
            }
        })
}

fn edited(app: &mut App, which: Field) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => main.browser_field_mut(which),
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn commit(app: &mut App, which: Field) {
    if let Some(main) = app.main_mut() {
        main.commit_browser_field(which);
    }
}

fn small(
    look: &Look,
    key: String,
    label: &str,
    name: String,
    off: bool,
    press: impl Fn(&mut App) + 'static,
) -> El {
    Button::new(label)
        .variant(ButtonVariant::Ghost)
        .disabled(off)
        .on_press(move |app: &mut App, _: &mut Tx| press(app))
        .build(&look.kit)
        .key(key)
        .label(name)
}

/// The list of profiles: the default one is marked, and each can be chosen, cleared or removed.
fn profiles(look: &Look, main: &Main) -> El {
    let device = main.device();
    let default = profiles::default_id(device);
    let all = profiles::all(device);
    let full = device
        .value(profiles::PROFILES)
        .as_array()
        .is_some_and(|made| made.len() >= COUNT_MAX);
    let add = Button::new("New profile")
        .variant(ButtonVariant::Neutral)
        .disabled(full)
        .on_press(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.new_profile();
            }
        })
        .build(&look.kit)
        .key("browser-profile-new");
    let head = setting_noted(
        look,
        "Browser profiles",
        "Separate cookies and logins. Incognito clears on quit.",
        full.then(|| {
            text("You\u{2019}ve reached the profile limit")
                .font(TINY)
                .color(look.faint)
        }),
        None,
        vec![add],
    );
    let listed = all
        .into_iter()
        .filter(|one| one.id != INCOGNITO_ID)
        .map(|one| profile(look, main, &one, one.id == default));
    let list = col()
        .key("browser-profile-list")
        .px(16.0)
        .pb(12.0)
        .gap(6.0)
        .children(listed);
    let note = (!main.clears_profiles()).then(|| {
        col().px(16.0).pb(12.0).child(
            text("Connect to an environment to clear profile data")
                .font(TINY)
                .color(look.faint),
        )
    });
    marked(
        look,
        main,
        "browser-profiles",
        col().child(head).child(list).children(note),
    )
}

fn name_field(look: &Look, edit: &TextEdit, one: &Profile) -> El {
    let id = || one.id.clone();
    let (edited, typed, submit, escape, left) = (id(), id(), id(), id(), id());
    TextInput::new(edit)
        .label(format!("Rename {}", one.name))
        .width(Some(200.0))
        .text_style(SMALL)
        .on_edit(move |app: &mut App| match &mut app.screen {
            Screen::Main(main) => main.profile_name_field_mut(&edited),
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.profile_name_typed(&typed);
            }
        })
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.commit_profile_name(&submit);
            }
        })
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            event.key == Key::Escape
                && app
                    .main_mut()
                    .is_some_and(|main| main.revert_profile_name(&escape))
        })
        .build(&look.kit)
        .key(format!("browser-profile-name:{}", one.id))
        .on_focus_change(move |app: &mut App, focused, _: &mut Tx| {
            if !focused && let Some(main) = app.main_mut() {
                main.commit_profile_name(&left);
            }
        })
}

fn profile(look: &Look, main: &Main, one: &Profile, default: bool) -> El {
    let id = one.id.clone();
    let name = match main.profile_name_field(&one.id) {
        Some(edit) => name_field(look, edit, one),
        None => row()
            .w(200.0)
            .child(text(one.name.clone()).font(SMALL).color(look.text)),
    };
    let badge = default.then(|| {
        text("Default")
            .key(format!("browser-profile-default:{id}"))
            .font(TINY)
            .color(look.muted)
    });
    let off = !main.clears_profiles() || main.removing_profile(&id);
    let (chosen, cleared, removed) = (id.clone(), id.clone(), id.clone());
    let choose = (!default).then(|| {
        small(
            look,
            format!("browser-profile-choose:{id}"),
            "Set as default",
            format!("Set {} as default", one.name),
            false,
            move |app| {
                if let Some(main) = app.main_mut() {
                    main.make_default_profile(&chosen);
                }
            },
        )
    });
    let clear = small(
        look,
        format!("browser-profile-clear:{id}"),
        "Clear data",
        format!("Clear cookies and cache of {}", one.name),
        off,
        move |app| app.ask_about_profile(&cleared, false),
    );
    let remove = (!one.built_in()).then(|| {
        small(
            look,
            format!("browser-profile-remove:{id}"),
            "Remove",
            format!("Remove profile {} and its data", one.name),
            off,
            move |app| app.ask_about_profile(&removed, true),
        )
    });
    // What a default profile has and another lacks keeps its place, so no button moves in the
    // tree when the default changes. Out of the flow, it takes no room.
    let nothing = || el().absolute(0.0, 0.0);
    let buttons = row()
        .key(format!("browser-profile-buttons:{id}"))
        .gap(8.0)
        .items_center()
        .child(choose.unwrap_or_else(nothing))
        .child(clear)
        .children(remove);
    // In a narrow window the buttons go under the name: none is pushed off the page.
    row()
        .key(format!("browser-profile:{id}"))
        .flex_wrap()
        .gap(8.0)
        .items_center()
        .child(name)
        .child(badge.unwrap_or_else(nothing))
        .child(el().grow(1.0))
        .child(buttons)
}

/// What is asked before a profile's data is deleted. Cancel has the keyboard, and no press
/// answers until a double click would be over.
fn question(look: &Look, main: &Main, layer: &mut Vec<El>) {
    let Some(asking) = main.profile_question() else {
        return;
    };
    let removing = main.removing_profile(&asking.id);
    let (title, said, yes) = if asking.remove {
        (
            format!("Remove \u{201c}{}\u{201d}?", asking.name),
            "Its cookies and logins are deleted. Server browser tabs in it close now.",
            if removing {
                "Removing\u{2026}"
            } else {
                "Remove profile"
            },
        )
    } else {
        (
            format!(
                "Clear \u{201c}{}\u{201d}\u{2019}s cookies and cache?",
                asking.name
            ),
            "You are signed out of its sites. Server browser tabs open in this profile close now.",
            "Clear data",
        )
    };
    let answer = |key: &str, label: &str, variant, off, press: fn(&mut App, f64)| {
        Button::new(label)
            .variant(variant)
            .disabled(off)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let (clock, double) = (tx.clock(), tx.double_click_interval());
                let takes = |main: &Main| main.takes_profile_answer(clock, double);
                if app.main().is_some_and(takes) {
                    press(app, clock);
                }
            })
            .build(&look.kit)
            .key(key.to_owned())
            .press_on_return()
    };
    let line = |key: &str, words: String| {
        text(words)
            .key(key.to_owned())
            .font(SMALL.lh(18.0))
            .color(look.muted)
            .wrap()
    };
    let names = |of: &[Named]| {
        let names = of.iter().map(|one| one.name.as_str());
        names.collect::<Vec<_>>().join(", ")
    };
    let also = (!asking.also.is_empty()).then(|| {
        let words = format!("Also on: {}.", names(&asking.also));
        line("browser-profile-also", words)
    });
    let unreached = (!asking.unreached.is_empty()).then(|| {
        let names = names(&asking.unreached);
        line(
            "browser-profile-unreached",
            format!("Not reached, so its data stays there: {names}."),
        )
    });
    // Why the answer that is asked for cannot be given.
    let lost = (!main.clears_profiles()).then(|| {
        let why = if asking.remove {
            "Connect to an environment to remove this profile and its data."
        } else {
            "Connect to an environment to clear profile data."
        };
        line("browser-profile-connect", why.to_owned())
    });
    let error = asking.error.clone().map(|error| {
        text(error)
            .key("browser-profile-error")
            .role("alert")
            .font(SMALL)
            .color(look.failed)
            .wrap()
    });
    let card = col()
        .key("browser-profile-question")
        .role("alertdialog")
        .label(title.clone())
        .w(420.0)
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.profile_question_shown(tx.clock());
            }
        })
        .modal(false, |app: &mut App| {
            // Escape does not take the question away while the data is being removed.
            if let Some(main) = app.main_mut() {
                let id = main.profile_question().map(|asking| asking.id.clone());
                if !id.is_some_and(|id| main.removing_profile(&id)) {
                    main.leave_profile_question();
                }
            }
        })
        .child(text(title).font(TITLE).color(look.text).wrap())
        .child(text(said).font(SMALL.lh(18.0)).color(look.muted).wrap())
        .children(also)
        .children(unreached)
        .children(lost)
        .children(error)
        .child(
            row()
                // The words of an error come before it.
                .key("browser-profile-answers")
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(
                    answer(
                        "browser-profile-cancel",
                        "Cancel",
                        ButtonVariant::Neutral,
                        removing,
                        |app, _| {
                            if let Some(main) = app.main_mut() {
                                main.leave_profile_question();
                            }
                        },
                    )
                    .autofocus(),
                )
                .child(answer(
                    "browser-profile-confirm",
                    yes,
                    ButtonVariant::Danger,
                    removing || !main.clears_profiles(),
                    App::clear_profile_confirmed,
                )),
        );
    layer.push(
        col()
            .key("browser-profile-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}
