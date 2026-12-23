//! The settings page Browser: what of it is not a row of the table.

use rune::{El, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Select, SelectOption, TextInput};
use talia_native_client::browser_extras::PRESETS;
use talia_native_client::browser_settings::{self, CUSTOM_URL, ENGINE};

use crate::app::browser_settings::Field;
use crate::app::settings::Choice;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL};
use crate::preferences_view::{marked, section, way_back};
use crate::settings_page::setting_noted;

const SIZE: &str = "browser-default-viewport";

pub(crate) fn page(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let agents = section(look, main, layer, "browser", "Agents", Vec::new());
    let size = size(look, main, layer);
    let defaults = section(look, main, layer, "browser", "Browser defaults", vec![size]);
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

fn edited<'a>(app: &'a mut App, which: Field) -> &'a mut TextEdit {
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
