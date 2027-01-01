//! Fonts, sizes, themes, contrast, the width of the conversation: made-up data for its pictures.

use talia_native_client::appearance::{
    BLACK_CHROME, CONTRAST, Face, HTML_PREVIEW_WIDTH, SEPARATE, SURFACE_STYLE, Style,
};
use talia_native_client::themes::Mode;
use talia_native_client::themes::open_vsx::Extension;
use talia_native_client::thread::RunStatus;

use crate::app::App;
use crate::app::appearance::Open;
use crate::app::palette::Page as Palette;
use crate::app::settings::Page;
use crate::code_blocks_scenes;
use crate::diff_scenes;
use crate::scenes::{self, Scene};
use crate::{html_scenes, palette_scenes, settings_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("appearance", |app| {
        settings_scenes::page(app, false, Page::Appearance)
    }),
    ("appearance-dark", |app| {
        settings_scenes::page(app, true, Page::Appearance)
    }),
    ("appearance-fonts", |app| fonts(app, false)),
    ("appearance-fonts-dark", |app| fonts(app, true)),
    ("appearance-thread", thread),
    ("appearance-theme", |app| themed(app, false)),
    ("appearance-theme-dark", |app| themed(app, true)),
    ("appearance-import", |app| import(app, false)),
    ("appearance-import-dark", |app| import(app, true)),
    ("appearance-package", |app| package(app, false)),
    ("appearance-package-dark", |app| package(app, true)),
    ("appearance-package-remove", |app| package_asked(app, false)),
    ("appearance-package-remove-dark", |app| {
        package_asked(app, true)
    }),
    ("appearance-theme-remove", |app| theme_asked(app, false)),
    ("appearance-theme-remove-dark", |app| theme_asked(app, true)),
    ("appearance-html-wide", |app| wide_page(app, false)),
    ("appearance-html-wide-dark", |app| wide_page(app, true)),
    ("appearance-palette", |app| themes_of_palette(app, false)),
    ("appearance-palette-dark", |app| {
        themes_of_palette(app, true)
    }),
    ("appearance-thread-details", |app| {
        thread_details(app, false)
    }),
    ("appearance-thread-details-dark", |app| {
        thread_details(app, true)
    }),
    ("appearance-theme-search", |app| search(app, false)),
    ("appearance-theme-search-dark", |app| search(app, true)),
    ("appearance-editor", |app| editor(app, false)),
    ("appearance-editor-dark", |app| editor(app, true)),
    ("appearance-large", |app| large(app, false)),
    ("appearance-large-dark", |app| large(app, true)),
    ("code-colours", |app| coloured(app, false)),
    ("code-colours-dark", |app| coloured(app, true)),
    ("appearance-elsewhere", |app| general(app, false)),
    ("appearance-elsewhere-dark", |app| general(app, true)),
    ("code-colours-diff", |app| coloured_diff(app, false)),
    ("code-colours-diff-dark", |app| coloured_diff(app, true)),
    ("appearance-restore", |app| restore(app, false)),
    ("appearance-restore-dark", |app| restore(app, true)),
    ("appearance-black", |app| {
        settings_scenes::page(app, false, Page::Appearance);
        black(app);
    }),
    ("appearance-black-options", |app| {
        settings_scenes::page(app, false, Page::Appearance);
        black(app);
        if let Some(main) = app.main_mut() {
            main.toggle_appearance_list(Open::LightChrome);
        }
    }),
    ("appearance-black-thread", |app| {
        scenes::tools(app, false);
        black(app);
    }),
    ("style-flat", |app| styled(app, false, Style::Flat)),
    ("style-flat-dark", |app| styled(app, true, Style::Flat)),
    ("style-soft", |app| styled(app, false, Style::Soft)),
    ("style-soft-dark", |app| styled(app, true, Style::Soft)),
    ("style-gloss", |app| styled(app, false, Style::Gloss)),
    ("style-gloss-dark", |app| styled(app, true, Style::Gloss)),
    ("style-accent", |app| styled(app, false, Style::AccentGloss)),
    ("style-accent-dark", |app| {
        styled(app, true, Style::AccentGloss)
    }),
    ("style-outline", |app| styled(app, false, Style::Outline)),
    ("style-outline-dark", |app| {
        styled(app, true, Style::Outline)
    }),
    ("style-page", |app| {
        settings_scenes::page(app, false, Page::Appearance);
        wear(app, Style::Gloss);
    }),
    ("style-page-dark", |app| {
        settings_scenes::page(app, true, Page::Appearance);
        wear(app, Style::Gloss);
    }),
    ("style-dialog", |app| {
        restore(app, false);
        wear(app, Style::AccentGloss);
    }),
    ("style-dialog-dark", |app| {
        restore(app, true);
        wear(app, Style::AccentGloss);
    }),
];

/// A thread with a sent message and an answer that both hold code, which a change of the
/// colours has to reach.
fn thread(app: &mut App) {
    let items = vec![
        scenes::user("ask", "r1", "Run this:\n\n```sh\necho \"lamp\" 12\n```"),
        scenes::answer(
            "answer",
            "r1",
            "It prints **lamp**.\n\n```rs\nlet lamp = \"on\"; // 12\n```\n\n\
             ```diff\n-off\n+on\n```",
        ),
    ];
    let thread = scenes::thread_of(items, &[("r1", RunStatus::Completed)]);
    scenes::show(app, false, thread);
}

/// Black chrome, without keeping it: all scenes of a test run share the device's file.
fn black(app: &mut App) {
    let Some(main) = app.main() else { return };
    let mut device = main.device().clone();
    device.set(BLACK_CHROME, true.into());
    app.restyle(&device);
}

/// A style, without keeping it either.
fn wear(app: &mut App, style: Style) {
    let Some(main) = app.main() else { return };
    let mut device = main.device().clone();
    device.set(SURFACE_STYLE, style.value().into());
    app.restyle(&device);
}

/// A thread in a style.
fn styled(app: &mut App, dark: bool, style: Style) {
    scenes::tools(app, dark);
    wear(app, style);
}

/// The page with every font of its own, and "Advanced" unfolded.
fn fonts(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.set_look(SEPARATE, true.into());
    if let Some(main) = app.main_mut() {
        main.unfold_typography();
    }
}

/// What the scene changed, and "Restore device defaults" asking about it. The word wrap stays: it is
/// a file of the folder that all scenes share.
fn restore(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.set_look(CONTRAST, 120.into());
    app.ask_to_restore();
}

/// A thread with the interface's text at its largest.
fn large(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    app.set_look(Face::Interface.size_key(), Face::Interface.sizes().1.into());
}

/// A thread in one of the themes the app ships.
fn themed(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    app.choose_theme("grove");
}

/// "Add theme" with a theme's text in its field.
fn import(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.add_theme();
    app.theme_paste_field().replace_text(
        r##"{"version":1,"name":"Rosewood","appearance":"light",
"colors":{"canvas":"#fbf3f0","accent":"#a8384f","sidebar":"#f3e4df","warning":"#b86e1f"}}"##
            .to_owned(),
    );
    app.theme_paste_typed();
}

/// The same, with "Remove" pressed and one of its themes ticked.
fn package_asked(app: &mut App, dark: bool) {
    package(app, dark);
    app.ask_to_remove_collection("reef");
    app.check_leaving_theme("reef-dusk");
}

/// A theme that was added, with "Remove" pressed.
fn theme_asked(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.add_theme();
    app.theme_paste_field().replace_text(
        r##"{"version":1,"name":"Rosewood","appearance":"light","colors":{"canvas":"#fbf3f0"}}"##
            .to_owned(),
    );
    app.import_pasted_theme();
    app.close_add_theme();
    if let Some(main) = app.main_mut() {
        main.ask_to_remove_theme(Some("rosewood"));
    }
}

/// A package's themes on one card, its dark fan open.
fn package(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    for (name, appearance, canvas, accent) in [
        ("Reef Day", "light", "#eef8ff", "#0077aa"),
        ("Reef Night", "dark", "#001828", "#22aadd"),
        ("Reef Dusk", "dark", "#201030", "#cc66aa"),
        ("Reef Deep", "dark", "#00140c", "#33cc88"),
    ] {
        app.add_theme();
        app.theme_paste_field().replace_text(format!(
            r##"{{"version":1,"name":"{name}","appearance":"{appearance}",
"colors":{{"canvas":"{canvas}","accent":"{accent}"}},"collection":{{"id":"reef","label":"Reef"}}}}"##
        ));
        app.import_pasted_theme();
        app.close_add_theme();
    }
    if let Some(main) = app.main_mut() {
        main.open_fan("reef", Mode::Dark);
    }
}

/// A page in a conversation that lets it be as wide as there is room.
fn wide_page(app: &mut App, dark: bool) {
    html_scenes::page(app, dark);
    app.set_look(HTML_PREVIEW_WIDTH, "full".into());
}

/// The palette's list of themes.
fn themes_of_palette(app: &mut App, dark: bool) {
    palette_scenes::open(app, dark, "");
    if let Some(main) = app.main_mut() {
        main.palette_enter(Palette::Theme);
    }
}

/// The row "Thread details" with the card's menu open.
fn thread_details(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    if let Some(main) = app.main_mut() {
        main.toggle_appearance_list(Open::ThreadDetails);
    }
}

/// "Add theme" searching Open VSX, with made-up results.
fn search(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.add_theme();
    app.open_theme_search();
    let night = "A calm dark theme with warm accents and quiet comments.";
    let found = vec![
        Extension::made_up("keeper", "Harbour Night", night, 128_000.0),
        Extension::made_up("lantern", "Paper Day", "Black on warm white.", 940.0),
    ];
    if let Some(main) = app.main_mut() {
        main.show_theme_results("harbour", found);
    }
}

/// A theme with colours of code of its own, on both screens.
const HARBOUR: &str = r##"{"version": 1, "name": "Harbour", "appearance": "light",
    "colors": {"canvas": "#fdf6e3"}, "variants": {"dark": {"canvas": "#0d1b2a"}},
    "syntax": {
        "light": {"foreground": {"color": "#1b263b"}, "keyword": {"color": "#9a3412", "font_weight": 700},
            "string": {"color": "#0f766e"}, "comment": {"color": "#64748b"},
            "number": {"color": "#7c2d12"}, "type": {"color": "#3f6212"}},
        "dark": {"foreground": {"color": "#e0e1dd"}, "keyword": {"color": "#ffb703", "font_weight": 700},
            "string": {"color": "#8ecae6"}, "comment": {"color": "#778da9"},
            "number": {"color": "#fb8500"}, "type": {"color": "#90be6d"}}}}"##;

/// Code blocks in a theme that was added with its colours of code.
fn coloured(app: &mut App, dark: bool) {
    code_blocks_scenes::code(app, dark);
    wear_harbour(app);
}

/// The switches and lists of the settings in that theme.
fn general(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::General);
    wear_harbour(app);
}

/// The diff in that theme.
fn coloured_diff(app: &mut App, dark: bool) {
    scenes::diff(app, dark, diff_scenes::opened);
    wear_harbour(app);
}

fn wear_harbour(app: &mut App) {
    app.add_theme();
    app.theme_paste_field().replace_text(HARBOUR.to_owned());
    app.import_pasted_theme();
    // It is there already where the folder of the device's settings has been here before.
    app.close_add_theme();
    app.choose_theme("harbour");
}

/// The theme editor over the page, on a new theme with all its colours.
fn editor(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Appearance);
    app.edit_theme(None);
    app.theme_editor_advanced();
}
