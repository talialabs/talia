//! Fonts, sizes, themes, contrast, the width of the conversation.

use rune::text::FontSmoothing;
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime, hex};
use rune_kit::syntax::Syntax;
use serde_json::json;
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::look::{Look, painted};
use talia_native_client::appearance::{
    CONTRAST, Face, Style, Width, black_chrome, chat_width, contrast, size, style,
};
use talia_native_client::layout_prefs::SHARED_WIDTH;
use talia_native_client::preferences::{Device, HIDE_WINDOW_CONTROLS, effort_bars};
use talia_native_client::settings::{Appearance, UPDATE, text_generation_default};
use talia_native_client::themes::open_vsx::Extension;
use talia_native_client::themes::{self, Mode, color};

use crate::threads::wait_out_a_double_click;
use crate::window::main_of;
use crate::workflows::calls;
use crate::{FRAME, scene, scene_with, settle};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;

/// The page with files of its own: the appearance and the word wrap are kept in the folder that
/// all other scenes share.
fn alone() -> (tempfile::TempDir, Runtime<App>) {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().to_path_buf();
    let runtime = scene_with(folder, "appearance", SIZE, || scenes::NOW);
    (home, runtime)
}

/// Scrolls the settings page until what has this key is on the sheet, then presses it.
pub fn click(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..8 {
        let ending = format!("/{key}");
        let elements = runtime.elements();
        let Some(found) = elements
            .iter()
            .find(|one| &*one.path == key || one.path.ends_with(&ending))
        else {
            break;
        };
        let middle = found.rect[1] + found.rect[3] / 2.0;
        // A list that is open lies over the page and is not the page's to scroll.
        if (130.0..=760.0).contains(&middle) || key.contains("-option-") {
            break;
        }
        let by = 450.0 - middle;
        runtime.wheel(800.0, 450.0, by);
        settle(runtime);
    }
    runtime.click(key);
    settle(runtime);
}

/// Opens this page of the settings. What puts the device's settings back stands on General alone.
fn to_page(runtime: &mut Runtime<App>, page: Page) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(page);
    settle(runtime);
}

/// Takes the first or last of an open list with the keyboard, as a long one scrolls.
fn take(runtime: &mut Runtime<App>, end: Key) {
    runtime.key(KeyEvent::from(end));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

/// How wide the element with this key is.
fn width(runtime: &Runtime<App>, path: &str) -> f32 {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(path));
    found.unwrap_or_else(|| panic!("no {path}")).rect[2]
}

#[test]
fn a_larger_interface_size_draws_everything_larger_and_goes_back() {
    let mut runtime = scene("appearance");
    assert!((runtime.zoom() - 1.0).abs() < 1e-3);
    click(&mut runtime, "size-interface-font-trigger");
    take(&mut runtime, Key::End);
    assert_eq!(size(main_of(&runtime).device(), Face::Interface), 20);
    assert!((runtime.zoom() - 1.25).abs() < 1e-3);
    click(&mut runtime, "reset-interface-font");
    assert_eq!(size(main_of(&runtime).device(), Face::Interface), 16);
    assert!((runtime.zoom() - 1.0).abs() < 1e-3);
}

#[test]
fn a_wider_chat_widens_the_message_field() {
    let mut runtime = crate::scene_in("appearance", (1440.0, 900.0), || scenes::NOW);
    click(&mut runtime, "chat-width-trigger");
    click(&mut runtime, "chat-width-option-full");
    assert_eq!(chat_width(main_of(&runtime).device()), Width::Full);
    click(&mut runtime, "close-settings");
    let full = width(&runtime, "composer");
    runtime.state.set_look("chatWidth", serde_json::Value::Null);
    settle(&mut runtime);
    assert!(full > width(&runtime, "composer") + 30.0, "{full}");
}

#[test]
fn fonts_of_their_own_are_set_one_by_one() {
    let mut runtime = scene("appearance");
    assert!(runtime.find("setting-prompt-font").is_none());
    assert!(runtime.find("setting-terminal-font").is_none());
    click(&mut runtime, "typography-advanced");
    click(&mut runtime, "set-separate-fonts");
    assert!(runtime.find("setting-prompt-font").is_some());
    click(&mut runtime, "size-prompt-font-trigger");
    take(&mut runtime, Key::End);
    click(&mut runtime, "size-terminal-font-trigger");
    take(&mut runtime, Key::Home);
    let look = runtime.state.look(false);
    let written = look.field.metrics.text_area.expect("a field").style.size;
    assert!((written - 20.0).abs() < 1e-3);
    assert!((look.terminal_font.size - 8.0).abs() < 1e-3);
    // Code has its own, and the pixels are not scaled with the interface.
    click(&mut runtime, "size-code-font-trigger");
    take(&mut runtime, Key::End);
    assert!((runtime.state.look(false).code_font.size - 18.0).abs() < 1e-3);
}

#[test]
fn contrast_moves_the_colours_and_goes_back() {
    let mut runtime = scene("appearance");
    let normal = runtime.state.look(false).muted;
    click(&mut runtime, "contrast");
    for _ in 0..3 {
        runtime.key(KeyEvent::from(Key::Right));
    }
    settle(&mut runtime);
    let more = runtime.state.look(false).muted;
    assert!(more.luminance() < normal.luminance(), "{more:?} {normal:?}");
    click(&mut runtime, "reset-contrast");
    assert_eq!(runtime.state.look(false).muted, normal);
}

/// What a control is drawn with on a theme, for the light and the dark screen.
fn worn_by(colors: [themes::Colors; 2]) -> [Look; 2] {
    Look::preview(&Device::default(), &colors, None, None)
}

#[test]
fn the_apps_own_themes_draw_controls_with_their_own_lines() {
    for theme in themes::built_in() {
        let both = Mode::BOTH.map(|mode| theme.colors(mode).expect("both").clone());
        for (look, colors) in worn_by(both.clone()).iter().zip(&both) {
            let (paint, name) = (look.paint(), &theme.id);
            let [line, input] = ["border", "input"].map(|role| painted(colors, role));
            assert_eq!(
                [paint.line, paint.edge, paint.input],
                [line, line, input],
                "{name}"
            );
            let kit = paint.kit;
            assert_eq!(
                [kit.c.border_base, kit.c.border_strong],
                [line, input],
                "{name}"
            );
        }
    }
}

#[test]
fn an_empty_box_and_a_card_can_be_seen_on_a_theme_from_elsewhere() {
    let theme = |appearance: &str, canvas: &str| {
        let text = format!(
            r#"{{"version":1,"name":"Reef","appearance":"{appearance}","colors":{{"canvas":"{canvas}"}}}}"#
        );
        themes::parse_import(&text).expect("a theme").colors
    };
    let both = [theme("light", "#eef8ff"), theme("dark", "#00140c")];
    let against = |ink: rune::Color, ground: rune::Color| {
        let (a, b) = (ink.luminance(), ground.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    };
    for (look, colors) in worn_by(both.clone()).iter().zip(&both) {
        let paint = look.paint();
        for ground in [paint.ground, paint.raised] {
            let (empty, card) = (against(paint.input, ground), against(paint.edge, ground));
            assert!(empty > 1.34 && card > 1.17, "{empty} {card}");
        }
        // What only divides stays as quiet as the theme has it.
        assert_eq!(paint.line, painted(colors, "border"));
    }
}

#[test]
fn word_wrap_is_turned_off_and_reset() {
    let (_home, mut runtime) = alone();
    assert!(runtime.find("reset-word-wrap").is_none());
    click(&mut runtime, "word-wrap");
    assert!(!runtime.state.word_wrap());
    click(&mut runtime, "reset-word-wrap");
    assert!(runtime.state.word_wrap());
}

#[test]
fn the_shared_panel_width_is_turned_on_listed_and_reset() {
    let (_home, mut runtime) = alone();
    assert!(runtime.find("reset-shared-panel-width").is_none());
    click(&mut runtime, "set-shared-panel-width");
    assert!(main_of(&runtime).device().on(SHARED_WIDTH));
    let listed = runtime.state.restore_lines(main_of(&runtime));
    assert!(listed.iter().any(|(name, _)| *name == "Shared panel width"));
    click(&mut runtime, "reset-shared-panel-width");
    assert!(!main_of(&runtime).device().on(SHARED_WIDTH));
}

#[test]
fn the_window_buttons_leave_with_a_collapsed_sidebar() {
    let (_home, mut runtime) = alone();
    let button = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let found = elements
            .iter()
            .find(|one| one.path.ends_with("/show-sidebar"));
        found.expect("the rail").rect[1]
    };
    click(&mut runtime, "close-settings");
    runtime.update(|app, _| app.main_mut().expect("main").sidebar_hidden = true);
    settle(&mut runtime);
    let below = button(&runtime);
    assert!(!main_of(&runtime).window_controls_hidden());
    // Its row is only on a Mac; what it does is the same wherever it is turned on.
    runtime.update(|app, _| app.set_look(HIDE_WINDOW_CONTROLS, true.into()));
    settle(&mut runtime);
    assert!(main_of(&runtime).window_controls_hidden());
    assert!(button(&runtime) < below, "nothing to stand below");
    let listed = runtime.state.restore_lines(main_of(&runtime));
    assert!(
        listed
            .iter()
            .any(|(name, _)| *name == "Hide window controls")
    );
    // With the sidebar open the buttons are there.
    runtime.update(|app, _| app.main_mut().expect("main").sidebar_hidden = false);
    assert!(!main_of(&runtime).window_controls_hidden());
}

#[test]
fn the_effort_is_drawn_as_bars_and_goes_back() {
    let (_home, mut runtime) = alone();
    click(&mut runtime, "set-effort-display-trigger");
    click(&mut runtime, "set-effort-display-option-1");
    assert!(effort_bars(main_of(&runtime).device()));
    click(&mut runtime, "close-settings");
    assert!(runtime.find("effort-bars").is_some());
    // What a screen reader hears still names the level.
    let elements = runtime.elements();
    let part = elements.iter().find(|one| one.path.ends_with("/effort"));
    let label = part.and_then(|one| one.label.clone()).expect("the part");
    assert!(label.starts_with("Effort: ") && label.len() > 8, "{label}");
    // Kept: the settings opened again still say it, and the arrow takes it back.
    runtime.update(|app, _| {
        app.main_mut()
            .expect("main")
            .open_settings(Page::Appearance);
    });
    settle(&mut runtime);
    click(&mut runtime, "reset-effort-display");
    assert!(!effort_bars(main_of(&runtime).device()));
    click(&mut runtime, "close-settings");
    assert!(runtime.find("effort-bars").is_none());
}

/// ⌘ on a Mac and Ctrl elsewhere, with a key and perhaps Alt or Shift.
fn chord(key: char, alt: bool, shift: bool) -> KeyEvent {
    let mac = cfg!(target_os = "macos");
    KeyEvent {
        key: Key::Command(key),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            alt,
            shift,
        },
    }
}

/// Types in place of what the field holds.
fn write(runtime: &mut Runtime<App>, key: &str, words: &str) {
    click(runtime, key);
    let all = Mods {
        cmd: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Text("a".to_owned()),
        mods: all,
    });
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The colour a theme holds for a role, as the screen shows it.
fn shown(id: &str, mode: Mode, role: &str) -> rune::Color {
    let theme = themes::built_in().iter().find(|one| one.id == id);
    let colors = theme.and_then(|one| one.colors(mode)).expect("the theme");
    let shares = color::painted(color::parse(colors.get(role)).expect("a colour"));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "shares of a channel"
    )]
    let [r, g, b, _] = shares.map(|share| (share * 255.0).round() as u8);
    rune::Color::srgb_u8(r, g, b)
}

fn worn(runtime: &Runtime<App>, mode: Mode) -> String {
    let held = main_of(runtime).device().value(themes::half(mode));
    held.as_str().unwrap_or_default().to_owned()
}

#[test]
fn a_chosen_theme_colours_the_app_until_the_own_look_is_chosen_again() {
    let mut runtime = scene("appearance");
    let own = runtime.state.look(false).panel;
    click(&mut runtime, "theme-card-grove");
    assert_eq!(worn(&runtime, Mode::Light), "grove");
    assert_eq!(worn(&runtime, Mode::Dark), "grove");
    for (dark, mode) in [(false, Mode::Light), (true, Mode::Dark)] {
        let look = runtime.state.look(dark);
        assert_eq!(look.panel, shown("grove", mode, "canvas"));
        assert_eq!(look.window, shown("grove", mode, "sidebar"));
        assert_eq!(look.bubble, shown("grove", mode, "messageSurface"));
        assert_eq!(
            look.terminal_back,
            shown("grove", mode, "terminalBackground")
        );
    }
    assert_eq!(runtime.state.look(false).panel.hex(), "#f3f7f4ff");
    click(&mut runtime, "theme-card-t3-code");
    assert_eq!(worn(&runtime, Mode::Light), "");
    assert_eq!(runtime.state.look(false).panel, own);
}

/// Whether the card of a theme is seen to be a chosen one: not like one that is not.
fn is_chosen(runtime: &Runtime<App>, key: &str) -> bool {
    let elements = runtime.elements();
    let ground = |key: &str| {
        let key = format!("theme-entry-{key}");
        let card = elements.iter().find(|one| one.key.as_ref() == Some(&key));
        card.expect("a card").effective_fill
    };
    ground(key) != ground("ocean")
}

#[test]
fn the_cards_of_the_themes_in_use_are_marked_a_packages_too() {
    let mut runtime = scene("appearance");
    reef(&mut runtime.state, "Reef Day", "light", "#f0f8ff");
    reef(&mut runtime.state, "Reef Night", "dark", "#001020");
    settle(&mut runtime);
    let all = ["t3-code", "grove", "collection-reef"];
    let chosen = |runtime: &Runtime<App>| all.map(|key| is_chosen(runtime, key));
    click(&mut runtime, "theme-card-grove");
    assert_eq!(chosen(&runtime), [false, true, false]);
    // A theme for one mode leaves the other mode to the one before, so two are in use.
    let id = "reef-night".to_owned();
    runtime.update(move |app, _| app.choose_variant("reef", &id, Mode::Dark));
    settle(&mut runtime);
    assert_eq!(chosen(&runtime), [false, true, true]);
    click(&mut runtime, "theme-card-t3-code");
    assert_eq!(chosen(&runtime), [true, false, false]);
}

/// In half of a narrow page its circles and buttons stood out of it, and the tick lay on a circle.
#[test]
fn a_package_in_use_has_room_in_a_narrow_window() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().to_path_buf();
    let size = (400.0, 2600.0);
    let runtime = crate::scene_with(folder, "appearance-package", size, || scenes::NOW);
    let all = runtime.elements();
    let rect = |key: &str| {
        let one = all.iter().find(|one| one.key.as_deref() == Some(key));
        one.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let [x, _, wide, _] = rect("theme-entry-collection-reef");
    for (key, clear) in [
        ("theme-fan-root-reef-light", 0.0),
        // The tick and its place.
        ("theme-fan-root-reef-dark", 27.0),
        ("theme-remove-collection-reef", 0.0),
    ] {
        let one = rect(key);
        assert!(
            one[0] >= x && one[0] + one[2] + clear <= x + wide,
            "{key}: {one:?}"
        );
    }
}

#[test]
fn a_pasted_theme_is_installed_worn_asked_about_and_removed() {
    let mut runtime = scene("appearance");
    click(&mut runtime, "theme-bring");
    write(&mut runtime, "theme-pasted", "not a theme");
    click(&mut runtime, "theme-add");
    assert!(runtime.find("theme-refused").is_some());
    assert!(themes::installed(main_of(&runtime).device()).is_empty());

    let file = r##"{"version":1,"name":"Sea","appearance":"dark","colors":{"canvas":"#001020"}}"##;
    write(&mut runtime, "theme-pasted", file);
    assert!(runtime.find("theme-refused").is_none());
    click(&mut runtime, "theme-add");
    assert!(runtime.find("add-theme").is_none());
    // Added is worn, by the appearance it is for.
    assert_eq!(worn(&runtime, Mode::Dark), "sea");
    assert_eq!(worn(&runtime, Mode::Light), "");
    assert_eq!(runtime.state.look(true).panel, rune::Color::srgb(0x00_1020));

    click(&mut runtime, "theme-bring");
    write(&mut runtime, "theme-pasted", file);
    click(&mut runtime, "theme-add");
    assert!(runtime.find("theme-taken").is_some());
    click(&mut runtime, "theme-back");
    assert!(runtime.find("theme-taken").is_none());
    click(&mut runtime, "theme-add");
    click(&mut runtime, "theme-keep-both");
    let names: Vec<String> = (themes::installed(main_of(&runtime).device()).iter())
        .map(|one| one.label.clone())
        .collect();
    assert_eq!(names, ["Sea", "Sea (1)"]);

    // Replacing changes what is installed under the id.
    click(&mut runtime, "theme-bring");
    write(
        &mut runtime,
        "theme-pasted",
        &file.replace("#001020", "#002040"),
    );
    click(&mut runtime, "theme-add");
    click(&mut runtime, "theme-replace");
    assert!(runtime.find("add-theme").is_none());
    assert_eq!(themes::installed(main_of(&runtime).device()).len(), 2);
    assert_eq!(runtime.state.look(true).panel, rune::Color::srgb(0x00_2040));

    // The question names the theme, and gives the keyboard back to the button it came from.
    let focused = |runtime: &Runtime<App>| {
        let found = { runtime.elements().into_iter() }.find(|one| one.focused);
        found.and_then(|one| one.key)
    };
    click(&mut runtime, "theme-remove-sea");
    assert_eq!(focused(&runtime).as_deref(), Some("theme-remove-no"));
    let titled = |one: &ElementInfo| {
        one.role == "alertdialog" && one.accessible_name.as_deref() == Some("Remove “Sea”?")
    };
    assert!(runtime.elements().iter().any(titled));
    click(&mut runtime, "theme-remove-no");
    assert_eq!(focused(&runtime).as_deref(), Some("theme-remove-sea"));
    click(&mut runtime, "theme-remove-sea");
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "theme-remove-yes-sea");
    assert_eq!(themes::installed(main_of(&runtime).device()).len(), 1);
    assert_eq!(worn(&runtime, Mode::Dark), "");
}

#[test]
fn the_buttons_of_an_added_theme_stay_on_its_card_in_a_narrow_window() {
    let runtime = crate::scene_in("appearance-theme-remove", (400.0, SIZE.1), || scenes::NOW);
    let elements = runtime.elements();
    let button = |one: &&ElementInfo| {
        let key = one.key.as_deref().unwrap_or_default();
        key.starts_with("theme-remove-")
            && !key.starts_with("theme-remove-no")
            && !key.starts_with("theme-remove-yes")
    };
    let button = elements.iter().find(button).expect("the button that asks");
    let id = button.key.as_deref().unwrap_or_default();
    let entry = id.replace("theme-remove-", "theme-entry-");
    let card = { elements.iter() }.find(|one| one.key.as_deref() == Some(&entry));
    let card = card.expect("its card").rect;
    assert!(
        button.rect[0] + button.rect[2] <= card[0] + card[2],
        "{:?} {card:?}",
        button.rect
    );
}

#[test]
fn theme_files_are_checked_before_they_are_taken() {
    let mut runtime = scene("appearance");
    let folder = tempfile::tempdir().expect("a folder");
    let file = |name: &str, content: &str| {
        let path = folder.path().join(name);
        std::fs::write(&path, content).expect("a file");
        path
    };
    let good = file(
        "good.json",
        r##"{"version":1,"name":"Good","appearance":"light","colors":{"canvas":"#fafafa"},"css":"*{}"}"##,
    );
    let other = file(
        "other.json",
        r##"{"version":1,"name":"Other","appearance":"dark","colors":{"canvas":"#000000"}}"##,
    );
    let long = file("long.json", &" ".repeat(themes::LARGEST_FILE + 1));
    let bad = file("bad.json", "{}");
    let deep = file("deep.json", &"[".repeat(100_000));

    // One file is shown, and added when asked for.
    click(&mut runtime, "theme-bring");
    runtime
        .state
        .import_theme_files(std::slice::from_ref(&long));
    settle(&mut runtime);
    assert!(runtime.find("theme-refused").is_some());
    runtime
        .state
        .import_theme_files(std::slice::from_ref(&good));
    settle(&mut runtime);
    assert!(runtime.find("theme-refused").is_none());
    assert!(themes::installed(main_of(&runtime).device()).is_empty());

    // Several are added at once, and what was not is named.
    let paths = [good, long, bad, deep, folder.path().to_path_buf(), other];
    runtime.state.import_theme_files(&paths);
    settle(&mut runtime);
    let installed = themes::installed(main_of(&runtime).device());
    let names: Vec<&str> = installed.iter().map(|one| &*one.label).collect();
    assert_eq!(names, ["Good", "Other"]);
    let adding = main_of(&runtime).theme_imports().adding.as_ref();
    let error = adding.and_then(|adding| adding.error.as_deref());
    let error = error.expect("what was not taken");
    assert_eq!(error.split("; ").count(), 4, "{error}");
    for name in ["long.json", "bad.json", "deep.json"] {
        assert!(error.contains(name), "{error}");
    }

    // What is exported is what is read again.
    let out = folder.path().join("out.json");
    runtime.state.export_theme("good", &out);
    let written = std::fs::read_to_string(&out).expect("the file");
    assert_eq!(
        themes::parse_import(&written).expect("a theme"),
        installed[0]
    );

    // Over a file it is replaced, and what somebody has beside it stays.
    let beside = folder.path().join("out.json.talia-new");
    std::fs::write(&beside, "theirs").expect("made");
    runtime.state.export_theme("other", &out);
    let written = std::fs::read_to_string(&out).expect("the file");
    assert_eq!(
        themes::parse_import(&written).expect("a theme"),
        installed[1]
    );
    assert_eq!(std::fs::read_to_string(&beside).expect("kept"), "theirs");

    // One that cannot be written is told.
    let blocked = folder.path().join("a-folder.json");
    std::fs::create_dir(&blocked).expect("made");
    runtime.state.export_theme("other", &blocked);
    assert!(blocked.is_dir());
    let said = main_of(&runtime).notices_said();
    assert!(
        said.iter().any(|one| one.1 == "Theme not exported"),
        "{said:?}"
    );
}

#[test]
fn a_theme_is_made_in_the_editor_from_two_colours() {
    let mut runtime = scene("appearance");
    click(&mut runtime, "theme-new");
    write(&mut runtime, "theme-name", "Plum");
    let name = runtime
        .state
        .theme_editor
        .as_ref()
        .expect("the editor")
        .name
        .text
        .clone();
    assert_eq!(name, "Plum", "the editor is reached over the settings");
    let before = runtime.state.look(false).panel;
    write(&mut runtime, "theme-color-light-canvas", "#f0e0f0");
    // The app wears the draft at once.
    assert_ne!(runtime.state.look(false).panel, before);
    click(&mut runtime, "theme-save");
    assert!(runtime.find("theme-editor").is_none());
    assert_eq!(worn(&runtime, Mode::Light), "plum");
    assert_eq!(
        runtime.state.look(false).panel,
        rune::Color::srgb(0xf0_e0f0)
    );
    // A new theme of a name that is taken gives that theme the appearance it lacks, and the
    // button says which of the three it will do.
    let save_words = |runtime: &Runtime<App>| {
        let found =
            { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some("theme-save"));
        found.and_then(|one| one.accessible_name)
    };
    click(&mut runtime, "theme-new");
    assert_eq!(save_words(&runtime).as_deref(), Some("Create theme"));
    let asks = |runtime: &Runtime<App>, words: &str| {
        let mut fields = runtime.accessibility_tree().nodes.into_iter();
        fields.any(|(_, node)| node.placeholder() == Some(words))
    };
    assert!(asks(&runtime, "e.g. Rosewood"));
    write(&mut runtime, "theme-name", "plum");
    click(&mut runtime, "theme-mode-dark");
    assert_eq!(save_words(&runtime).as_deref(), Some("Add dark palette"));
    click(&mut runtime, "theme-editor-close");
    // An edit that is given up leaves the theme as it was.
    click(&mut runtime, "theme-edit-plum");
    assert_eq!(save_words(&runtime).as_deref(), Some("Save changes"));
    assert!(asks(&runtime, "Theme name"));
    write(&mut runtime, "theme-color-light-canvas", "#000000");
    click(&mut runtime, "theme-editor-close");
    assert_eq!(
        runtime.state.look(false).panel,
        rune::Color::srgb(0xf0_e0f0)
    );
}

#[test]
fn the_advanced_colours_are_filtered_by_name() {
    let mut runtime = scene("appearance");
    click(&mut runtime, "theme-new");
    assert!(runtime.find("theme-filter").is_none());
    click(&mut runtime, "theme-advanced-switch");
    let shown = |runtime: &Runtime<App>, role: &str| {
        let key = format!("theme-color-light-{role}");
        runtime.find(&key).is_some()
    };
    assert!(shown(&runtime, "canvas"));
    write(&mut runtime, "theme-filter", "SIDEBAR");
    assert!(shown(&runtime, "sidebar"));
    assert!(!shown(&runtime, "canvas"));
    write(&mut runtime, "theme-filter", "nothing at all");
    assert!(runtime.find("theme-filter-none").is_some());
    // Escape empties the filter first, and only then closes the editor.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("theme-editor").is_some());
    assert!(shown(&runtime, "canvas"));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("theme-editor").is_none());
}

#[test]
fn the_keys_of_the_theme_commands_open_the_list_and_the_editor() {
    let mut runtime = scene("appearance");
    runtime.key(chord('t', true, true));
    settle(&mut runtime);
    assert!(runtime.find("theme-editor").is_some());
    runtime.key(chord('t', true, true));
    settle(&mut runtime);
    assert!(runtime.find("theme-editor").is_none());
    runtime.key(chord('a', true, false));
    settle(&mut runtime);
    assert!(main_of(&runtime).palette().is_some());
    for letter in "ocean".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(worn(&runtime, Mode::Light), "ocean");
}

#[test]
fn restoring_the_defaults_names_what_was_changed_asks_and_puts_it_back() {
    let (_home, mut runtime) = alone();
    to_page(&mut runtime, Page::General);
    let tell = |runtime: &mut Runtime<App>, checks: bool| {
        let mut settings = main_of(runtime).server_config().settings().clone();
        settings["textGenerationModelSelection"] = text_generation_default();
        settings["enableProviderUpdateChecks"] = checks.into();
        let main = runtime.state.main_mut().expect("the main screen");
        main.configured(&json!({"type": "settingsUpdated", "payload": {"settings": settings}}));
        settle(runtime);
    };
    // The scene chose a look and its server a model of its own: put both as they start.
    runtime.state.set_appearance(Appearance::System);
    tell(&mut runtime, true);
    click(&mut runtime, "restore-defaults");
    assert!(
        runtime.find("restore-question").is_none(),
        "nothing was changed"
    );

    tell(&mut runtime, false);
    runtime.state.set_look(CONTRAST, json!(120));
    runtime.state.set_word_wrap(false);
    settle(&mut runtime);

    click(&mut runtime, "restore-defaults");
    let said = format!("{:?}", runtime.elements());
    let listed = "This will reset: Contrast, Word wrap, Provider update checks.";
    assert!(said.contains(listed), "{said}");
    wait_out_a_double_click(&mut runtime);
    runtime.click("restore-cancel");
    settle(&mut runtime);
    assert!(runtime.find("restore-question").is_none());
    assert!(!runtime.state.word_wrap());
    assert!(calls(&runtime, UPDATE).is_empty());

    // A quick second press restores nothing, though the question would take an answer by then.
    runtime.click("restore-defaults");
    runtime.frame(FRAME);
    for pause in [0.1, 0.45] {
        crate::double_press::wait(&mut runtime, pause);
        runtime.click("restore-confirm");
    }
    settle(&mut runtime);
    assert!(runtime.find("restore-question").is_some() && !runtime.state.word_wrap());
    wait_out_a_double_click(&mut runtime);
    runtime.click("restore-confirm");
    settle(&mut runtime);
    assert!(runtime.find("restore-question").is_none());
    assert_eq!(contrast(main_of(&runtime).device()), 100);
    assert!(runtime.state.word_wrap());
    let sent: Vec<_> = calls(&runtime, UPDATE)
        .into_iter()
        .map(|call| call.1)
        .collect();
    assert_eq!(
        sent,
        [json!({"patch": {"enableProviderUpdateChecks": true}})]
    );
}

#[test]
fn every_choice_of_this_device_that_is_turned_over_is_named_and_put_back() {
    let (_home, mut runtime) = alone();
    to_page(&mut runtime, Page::General);
    // The scene chose a look: put it as it starts, and the server's model with it.
    runtime.state.set_appearance(Appearance::System);
    let mut settings = main_of(&runtime).server_config().settings().clone();
    settings["textGenerationModelSelection"] = text_generation_default();
    let main = runtime.state.main_mut().expect("the main screen");
    main.configured(&json!({"type": "settingsUpdated", "payload": {"settings": settings}}));
    settle(&mut runtime);
    assert!(runtime.state.restore_lines(main_of(&runtime)).is_empty());
    let turned = [
        ("usageLimitsShowUsed", json!(true)),
        ("timestampFormat", json!("24-hour")),
        ("sidebarProjectGroupingMode", json!("separate")),
        ("sidebarProjectSortOrder", json!("manual")),
        ("proactivePanelsEnabled", json!(true)),
        ("resizeImageAttachments", json!(false)),
        ("toolCallVisibility", json!("zen")),
        ("oneFoldPerTurn", json!(false)),
        ("openThreadsAtLastUserMessage", json!(true)),
        ("screenReaderAnnouncements", json!("everything")),
        ("screenReaderWindowTitle", json!(true)),
        ("confirmThreadArchive", json!(true)),
        // Put back with the others, and not named, as in the web app.
        ("browserDefaultZoomFactor", json!(1.25)),
    ];
    let main = runtime.state.main_mut().expect("the main screen");
    let starts: Vec<_> = { turned.iter() }
        .map(|(key, _)| main.device().value(key))
        .collect();
    for ((key, value), start) in turned.iter().zip(&starts) {
        assert_ne!(start, value, "{key} is not turned over");
        main.keep_preference(key, value.clone());
    }
    settle(&mut runtime);

    click(&mut runtime, "restore-defaults");
    let said = format!("{:?}", runtime.elements());
    let listed = "This will reset: Show usage consumed, Time format, Project Grouping, Project \
        order, Open subagents, pull requests, and changes panels proactively, Resize image \
        attachments, Tool calls in chat, One line per finished turn, Open threads at your last message, Screen reader \
        announcements, Screen reader window title, Archive confirmation.";
    assert!(said.contains(listed), "{said}");
    wait_out_a_double_click(&mut runtime);
    runtime.click("restore-confirm");
    settle(&mut runtime);

    let left = runtime.state.restore_lines(main_of(&runtime));
    assert!(left.is_empty(), "{left:?}");
    for ((key, _), start) in turned.iter().zip(&starts) {
        assert_eq!(&main_of(&runtime).device().value(key), start, "{key}");
    }
}

#[test]
fn the_row_thread_details_counts_the_card_and_has_the_cards_menu() {
    let (_home, mut runtime) = alone();
    let said = |runtime: &Runtime<App>, words: &str| {
        let elements = runtime.elements();
        let mut names = elements
            .iter()
            .filter_map(|one| one.accessible_name.clone());
        names.any(|name| name.contains(words))
    };
    click(&mut runtime, "thread-details-menu-trigger");
    assert!(said(&runtime, "Thread details: 13 of 16 on"));
    assert!(runtime.find("reset-thread-details").is_none());

    // The menu stays for the next choice.
    runtime.click("card-item-environment");
    settle(&mut runtime);
    runtime.click("card-item-gitActions");
    runtime.click("card-item-tasks");
    settle(&mut runtime);
    assert!(!main_of(&runtime).card_shows("environment"));
    assert!(said(&runtime, "Thread details: 14 of 16 on"));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("card-item-environment").is_none());
    let lines = runtime.state.restore_lines(main_of(&runtime));
    assert!(lines.iter().any(|(label, _)| *label == "Thread details"));

    click(&mut runtime, "reset-thread-details");
    assert!(said(&runtime, "Thread details: 13 of 16 on"));
    assert!(main_of(&runtime).card_is_first());

    // The way back that the menu has closes it, as on the card.
    click(&mut runtime, "thread-details-menu-trigger");
    runtime.click("card-item-usage");
    settle(&mut runtime);
    // The last of the menu, which is longer than the room it has.
    take(&mut runtime, Key::End);
    assert!(runtime.find("card-items-reset").is_none());
    assert!(main_of(&runtime).card_is_first());
}

#[test]
fn black_chrome_is_the_light_appearance_with_a_dark_window() {
    let (_home, mut runtime) = alone();
    runtime.state.set_appearance(Appearance::Light);
    settle(&mut runtime);
    let light = runtime.state.look(false).window;
    let panel = runtime.state.look(false).panel;
    let scrim = runtime.state.look(false).kit.c.scrim;
    assert!(!runtime.state.black_chrome());

    click(&mut runtime, "light-options");
    let said = format!("{:?}", runtime.elements());
    assert!(said.contains("Light chrome"), "{said}");
    click(&mut runtime, "black-chrome");
    assert!(runtime.state.black_chrome());
    assert_eq!(runtime.state.appearance(), Appearance::Light);
    let chrome = runtime.state.look(runtime.state.chrome_dark(false));
    assert!(chrome.window.luminance() < light.luminance() / 4.0);
    assert_eq!(runtime.state.look(false).panel, panel);
    assert!(black_chrome(main_of(&runtime).device()));
    // What lies behind a dialog is as dark as over a dark window.
    let behind = |app: &App| app.look(false).kit.c.scrim;
    assert_eq!(behind(&runtime.state), chrome.kit.c.scrim);
    assert_ne!(behind(&runtime.state), scrim);

    // It is one of the lines that "Restore device defaults" names and takes back.
    to_page(&mut runtime, Page::General);
    click(&mut runtime, "restore-defaults");
    let said = format!("{:?}", runtime.elements());
    let listed = said
        .split("This will reset: ")
        .nth(1)
        .expect("the question");
    let listed = listed.split('.').next().expect("its list");
    assert!(listed.contains("Black chrome"), "{listed}");
    wait_out_a_double_click(&mut runtime);
    runtime.click("restore-cancel");
    settle(&mut runtime);

    // Every other choice takes it back.
    to_page(&mut runtime, Page::Appearance);
    click(&mut runtime, "theme-dark");
    assert!(!runtime.state.black_chrome());
    assert!(!black_chrome(main_of(&runtime).device()));
}

#[test]
fn black_chrome_is_in_the_cycle_between_light_and_dark() {
    let (_home, mut runtime) = alone();
    runtime.state.set_appearance(Appearance::Light);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(
            &json!({"keybindings": [{"command": "appearance.cycle", "shortcut": {
            "key": "f9", "metaKey": false, "ctrlKey": false, "shiftKey": false,
            "altKey": false, "modKey": false}}]}),
        );
    });
    settle(&mut runtime);
    let next = |runtime: &mut Runtime<App>| {
        runtime.key(KeyEvent::from(Key::Function(9)));
        settle(runtime);
        (runtime.state.appearance(), runtime.state.black_chrome())
    };
    assert_eq!(next(&mut runtime), (Appearance::Light, true));
    assert_eq!(next(&mut runtime), (Appearance::Dark, false));
    assert_eq!(next(&mut runtime), (Appearance::System, false));
    assert_eq!(next(&mut runtime), (Appearance::Light, false));
}

#[test]
fn font_smoothing_is_a_switch_on_a_mac_only() {
    let (_home, mut runtime) = alone();
    click(&mut runtime, "typography-advanced");
    if !cfg!(target_os = "macos") {
        assert!(runtime.find("set-font-smoothing").is_none());
        return;
    }
    assert_eq!(runtime.font_smoothing(), FontSmoothing::Off);
    click(&mut runtime, "set-font-smoothing");
    assert_eq!(runtime.font_smoothing(), FontSmoothing::On);
    click(&mut runtime, "reset-font-smoothing");
    assert_eq!(runtime.font_smoothing(), FontSmoothing::Off);
}

#[test]
fn a_style_is_chosen_by_its_picture_and_restored_with_the_rest() {
    let (_home, mut runtime) = alone();
    let standard = runtime.state.look(false).raised;
    click(&mut runtime, "style-flat");
    assert_eq!(style(main_of(&runtime).device()), Style::Flat);
    assert_ne!(runtime.state.look(false).raised, standard);
    to_page(&mut runtime, Page::General);
    click(&mut runtime, "restore-defaults");
    let said = format!("{:?}", runtime.elements());
    let listed = said
        .split("This will reset: ")
        .nth(1)
        .expect("the question");
    assert!(
        listed
            .split('.')
            .next()
            .expect("its list")
            .contains("Style")
    );
    wait_out_a_double_click(&mut runtime);
    runtime.click("restore-confirm");
    settle(&mut runtime);
    assert_eq!(style(main_of(&runtime).device()), Style::Standard);
    assert_eq!(runtime.state.look(false).raised, standard);
}

#[test]
fn a_circle_of_a_theme_chooses_it_for_one_appearance() {
    let mut runtime = scene("appearance");
    click(&mut runtime, "theme-half-grove-dark");
    assert_eq!(worn(&runtime, Mode::Dark), "grove");
    assert_eq!(worn(&runtime, Mode::Light), "");
    click(&mut runtime, "theme-half-ocean-light");
    assert_eq!(worn(&runtime, Mode::Dark), "grove");
    assert_eq!(worn(&runtime, Mode::Light), "ocean");
    click(&mut runtime, "theme-half-t3-code-dark");
    assert_eq!(worn(&runtime, Mode::Dark), "");
    assert_eq!(worn(&runtime, Mode::Light), "ocean");
}

#[test]
fn the_own_looks_card_turns_to_the_classic_colours_and_back() {
    let mut runtime = scene("appearance");
    // Not a card of its own.
    assert!(runtime.find("theme-card-t3-code-classic").is_none());
    click(&mut runtime, "theme-classic");
    assert_eq!(worn(&runtime, Mode::Light), "t3-code-classic");
    assert_eq!(worn(&runtime, Mode::Dark), "t3-code-classic");
    click(&mut runtime, "theme-classic");
    assert_eq!(worn(&runtime, Mode::Light), "");
    assert_eq!(worn(&runtime, Mode::Dark), "");

    // Another theme's appearance stays as it is.
    click(&mut runtime, "theme-half-grove-light");
    click(&mut runtime, "theme-classic");
    assert_eq!(worn(&runtime, Mode::Light), "grove");
    assert_eq!(worn(&runtime, Mode::Dark), "t3-code-classic");

    // With neither worn, it only shows the other colours.
    click(&mut runtime, "theme-card-ocean");
    click(&mut runtime, "theme-classic");
    assert_eq!(worn(&runtime, Mode::Light), "ocean");
    assert_eq!(worn(&runtime, Mode::Dark), "ocean");
}

#[test]
fn a_pasted_theme_shows_its_colours_before_it_is_added() {
    let mut runtime = scene("appearance");
    click(&mut runtime, "theme-bring");
    write(&mut runtime, "theme-pasted", "not a theme");
    assert!(runtime.find("theme-staged").is_none());
    let file = r##"{"version":1,"name":"Sea","appearance":"dark","colors":{"canvas":"#001020"}}"##;
    write(&mut runtime, "theme-pasted", file);
    assert!(runtime.find("theme-staged").is_some());
    assert!(themes::installed(main_of(&runtime).device()).is_empty());
}

/// A theme of the package "Reef", as a file the web app exports names it.
fn reef(app: &mut App, name: &str, appearance: &str, canvas: &str) {
    app.add_theme();
    app.theme_paste_field().replace_text(format!(
        r##"{{"version":1,"name":"{name}","appearance":"{appearance}",
            "colors":{{"canvas":"{canvas}"}},"collection":{{"id":"reef","label":"Reef"}}}}"##
    ));
    app.import_pasted_theme();
    app.close_add_theme();
}

#[test]
fn a_packages_themes_share_a_card_with_a_fan_of_variants() {
    let mut runtime = scene("appearance");
    reef(&mut runtime.state, "Reef Day", "light", "#f0f8ff");
    reef(&mut runtime.state, "Reef Night", "dark", "#001020");
    reef(&mut runtime.state, "Reef Dusk", "dark", "#201030");
    settle(&mut runtime);
    assert!(runtime.find("theme-card-reef-day").is_none());
    assert!(runtime.find("theme-fan-reef-dusk-dark").is_none());

    click(&mut runtime, "theme-card-collection-reef");
    assert_eq!(worn(&runtime, Mode::Light), "reef-day");
    assert_eq!(worn(&runtime, Mode::Dark), "reef-night");

    // Over the dark circle the package's dark themes fan out, and one of them is taken.
    let elements = runtime.elements();
    let root = elements
        .iter()
        .find(|one| one.path.ends_with("theme-fan-root-reef-dark"))
        .expect("the dark circle");
    let [x, y, w, h] = root.rect;
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    assert!(runtime.find("theme-fan-reef-night-dark").is_some());
    runtime.click("theme-fan-reef-dusk-dark");
    settle(&mut runtime);
    assert_eq!(worn(&runtime, Mode::Dark), "reef-dusk");
    assert_eq!(worn(&runtime, Mode::Light), "reef-day");
    // The pointer leaves the circles and the fan is gone.
    runtime.pointer_move(400.0, 300.0);
    settle(&mut runtime);
    assert!(runtime.find("theme-fan-reef-dusk-dark").is_none());

    // The keyboard opens it too, goes into it, and Escape brings it back to the circle.
    let circle = "Choose dark variant, 2 options, currently Dusk";
    runtime.focus_by_role("button", circle);
    settle(&mut runtime);
    runtime.focus_by_role("button", "Use Night for dark mode");
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("theme-fan-reef-night-dark").is_none());
    let elements = runtime.elements();
    let focused = elements.iter().find(|one| one.focused).expect("a focus");
    assert!(
        focused.path.ends_with("theme-fan-root-reef-dark"),
        "{}",
        focused.path
    );
    // And it closes when the keyboard leaves the package's circles.
    runtime.focus_by_role("button", "Use light variant, currently Day");
    settle(&mut runtime);
    runtime.focus_by_role("button", circle);
    settle(&mut runtime);
    assert!(runtime.find("theme-fan-reef-night-dark").is_some());
    runtime.focus_by_role("button", "Duplicate Reef Dusk");
    settle(&mut runtime);
    assert!(runtime.find("theme-fan-reef-night-dark").is_none());

    click(&mut runtime, "theme-remove-collection-reef");
    // A press at once on the button, which the tick has just made one. Not by `click`: that waits until
    // all is at rest, and by then it may be pressed.
    runtime.click("theme-leaving-reef-dusk");
    runtime.frame(FRAME);
    runtime.click("theme-leaving-remove");
    runtime.frame(FRAME);
    assert_eq!(themes::installed(main_of(&runtime).device()).len(), 3);
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "theme-leaving-remove");
    let left: Vec<String> = (themes::installed(main_of(&runtime).device()).iter())
        .map(|one| one.id.clone())
        .collect();
    assert_eq!(left, ["reef-day", "reef-night"]);
    assert_eq!(worn(&runtime, Mode::Dark), "");
}

#[test]
fn a_wide_html_preview_reaches_past_the_messages_and_goes_back() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().to_path_buf();
    let mut runtime = scene_with(folder, "html-page", SIZE, || scenes::NOW);
    settle(&mut runtime);
    let page = width(&runtime, "own-page");
    let messages = width(&runtime, "composer");
    runtime.state.set_look("htmlPreviewWidth", json!("full"));
    settle(&mut runtime);
    let wide = width(&runtime, "own-page");
    // With the details' column beside it there is not much more room than that.
    assert!(wide > page + 40.0, "{wide} {page}");
    // The messages and the field stay as wide as they were.
    assert!((width(&runtime, "composer") - messages).abs() < 1.0);
    runtime.state.set_look("htmlPreviewWidth", json!("chat"));
    settle(&mut runtime);
    assert!((width(&runtime, "own-page") - page).abs() < 1.0);
}

#[test]
fn panels_open_and_close_in_the_chosen_time_and_at_once_at_zero() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().to_path_buf();
    let mut runtime = scene_with(folder, "html-page", SIZE, || scenes::NOW);
    settle(&mut runtime);
    let open = width(&runtime, "/sidebar");
    // One frame after the press, the sidebar is as wide as it will be, or on its way there.
    let press = |runtime: &mut Runtime<App>, key: &str| {
        runtime.click(key);
        runtime.update(|_, _| ());
        runtime.frame(FRAME);
        let first = width(runtime, "/sidebar");
        settle(runtime);
        (first, width(runtime, "/sidebar"))
    };

    runtime.state.set_look("panelAnimationDurationMs", json!(0));
    let (first, rest) = press(&mut runtime, "hide-sidebar");
    assert!(rest < open && (first - rest).abs() < 0.5, "{first} {rest}");

    runtime
        .state
        .set_look("panelAnimationDurationMs", json!(400));
    let (first, rest) = press(&mut runtime, "show-sidebar");
    assert!(
        (rest - open).abs() < 0.5 && first < rest - 1.0,
        "{first} {rest}"
    );

    runtime.set_system_reduced_motion(true);
    let (first, rest) = press(&mut runtime, "hide-sidebar");
    assert!(rest < open && (first - rest).abs() < 0.5, "{first} {rest}");
}

#[test]
fn themes_are_searched_for_from_the_dialog_that_adds_one() {
    let mut runtime = scene("appearance");
    click(&mut runtime, "theme-bring");
    click(&mut runtime, "theme-search-open");
    assert!(runtime.find("theme-query").is_some());
    assert!(runtime.find("theme-popular-Nord").is_some());
    assert!(runtime.find("theme-pasted").is_none());
    assert!(runtime.find("theme-sorts").is_none());
    click(&mut runtime, "theme-search-back");
    assert!(runtime.find("theme-pasted").is_some());
}

#[test]
fn an_installed_extension_is_replaced_only_after_a_question() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().to_path_buf();
    let mut runtime = scene_with(folder, "appearance", SIZE, || scenes::NOW);
    let held = r##"{"version":1,"name":"Harbour","appearance":"dark","colors":{"canvas":"#001020"},
        "collection":{"id":"open-vsx:keeper.harbour-night","label":"Harbour Night"}}"##;
    click(&mut runtime, "theme-bring");
    write(&mut runtime, "theme-pasted", held);
    click(&mut runtime, "theme-add");
    click(&mut runtime, "theme-bring");
    let found = vec![Extension::made_up("keeper", "Harbour Night", "", 12.0)];
    runtime.state.open_theme_search();
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_theme_results("harbour", found);
    settle(&mut runtime);
    click(&mut runtime, "theme-install-keeper.harbour-night");
    assert!(runtime.find("theme-update-question").is_some());
    click(&mut runtime, "theme-update-no");
    assert!(runtime.find("theme-update-question").is_none());
    assert_eq!(themes::installed(main_of(&runtime).device()).len(), 1);
}

#[test]
fn code_has_the_colours_the_theme_brings_and_the_apps_own_without_it() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().to_path_buf();
    let mut runtime = scene_with(folder, "code-colours", SIZE, || scenes::NOW);
    let of = |runtime: &Runtime<App>, dark: bool, kind: Syntax| {
        runtime.state.look(dark).syntax_theme().color(kind)
    };
    let is = |color: &str| hex(color).expect("a colour");
    assert_eq!(of(&runtime, false, Syntax::Keyword), is("#9a3412"));
    assert_eq!(of(&runtime, true, Syntax::Keyword), is("#ffb703"));
    assert_eq!(
        runtime
            .state
            .look(true)
            .syntax_theme()
            .weight(Syntax::Keyword),
        Some(700.0)
    );
    // What the theme does not name is its plain colour.
    assert_eq!(of(&runtime, true, Syntax::Function), is("#e0e1dd"));
    // The editor's preview has the edited theme's, and a new theme the app's own.
    runtime.state.edit_theme(Some("harbour"));
    assert_eq!(of(&runtime, false, Syntax::Keyword), is("#9a3412"));
    assert_eq!(of(&runtime, true, Syntax::Keyword), is("#ffb703"));
    runtime.state.edit_theme(None);
    assert_eq!(of(&runtime, true, Syntax::Keyword), is("#ff678d"));
    runtime.state.close_theme_editor();
    runtime.state.choose_theme("");
    assert_eq!(of(&runtime, false, Syntax::Keyword), is("#b12251"));
    assert_eq!(of(&runtime, true, Syntax::Function), is("#9d6afb"));
}

#[test]
fn the_library_is_read_once_for_each_change_of_it() {
    let (_home, mut runtime) = alone();
    let add = |runtime: &mut Runtime<App>, name: &str| {
        let theme = format!(
            r##"{{"version":1,"name":"{name}","appearance":"dark","colors":{{"canvas":"#001020"}}}}"##
        );
        click(runtime, "theme-bring");
        write(runtime, "theme-pasted", &theme);
        click(runtime, "theme-add");
    };
    for name in ["Harbour", "Lantern", "Quay"] {
        add(&mut runtime, name);
    }
    assert_eq!(themes::installed(main_of(&runtime).device()).len(), 3);
    let read = themes::reads();
    assert!(read > 0);

    // Every card asks which themes are worn, and the search which are installed.
    click(&mut runtime, "theme-bring");
    runtime.state.open_theme_search();
    let main = runtime.state.main_mut().expect("the main screen");
    let found = vec![Extension::made_up("keeper", "Harbour Night", "", 12.0)];
    main.show_theme_results("harbour", found);
    settle(&mut runtime);
    assert!(runtime.find("theme-install-keeper.harbour-night").is_some());
    let elements = runtime.elements();
    let source = { elements.iter() }
        .find(|one| one.key.as_deref() == Some("theme-source-keeper.harbour-night"));
    assert_eq!(
        source.expect("a source").help.as_deref(),
        Some("Opens github.com")
    );
    click(&mut runtime, "theme-search-back");
    click(&mut runtime, "theme-cancel");
    assert_eq!(themes::reads(), read);

    add(&mut runtime, "Skiff");
    assert_eq!(themes::reads(), read + 1);
}

/// A window on the thread of `appearance-thread`, with `choose` made before anything was drawn.
fn thread_window(choose: impl FnOnce(&mut App)) -> (tempfile::TempDir, Runtime<App>) {
    let home = tempfile::tempdir().expect("a folder");
    let host = host_with(Store::new(home.path().to_path_buf()), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "appearance-thread")
        .expect("a scene");
    fill(&mut runtime.state);
    choose(&mut runtime.state);
    settle(&mut runtime);
    (home, runtime)
}

/// Where everything painted over the thread's rows is, and its colours.
fn painted_thread(runtime: &Runtime<App>) -> Vec<String> {
    let rows = { runtime.elements().into_iter() }
        .find(|one| one.role == "log")
        .expect("the thread");
    let [x, y, wide, high] = rows.rect;
    let within =
        |[left, top, ..]: [f32; 4]| left >= x && left < x + wide && top >= y && top < y + high;
    let mut painted: Vec<String> = { runtime.instances().iter() }
        .filter(|one| within(one.rect))
        .map(|one| format!("{:?} {:?} {:?}", one.rect, one.fill, one.border))
        .collect();
    painted.sort();
    painted
}

/// A choice of this device, by what it is called.
type Choice = (&'static str, fn(&mut App));

/// What is drawn keeps no colour of what was chosen before: a thread that is on screen when the
/// colours change looks as it does in a window that had them from its start.
#[test]
fn a_change_of_colours_reaches_a_thread_that_is_already_drawn() {
    let theme = |app: &mut App| {
        let [light, dark] = [Mode::Light, Mode::Dark].map(themes::half);
        app.set_looks([(light, json!("grove")), (dark, json!("grove"))]);
    };
    let dark = |app: &mut App| app.set_appearance(Appearance::Dark);
    let choices: [Choice; 2] = [("a theme", theme), ("dark", dark)];
    let mut wrong = Vec::new();
    for (name, choose) in choices {
        let (_home, mut runtime) = thread_window(|_| ());
        let before = painted_thread(&runtime);
        runtime.update(|app, _| choose(app));
        settle(&mut runtime);
        let after = painted_thread(&runtime);
        let (_fresh_home, fresh) = thread_window(choose);
        let fresh = painted_thread(&fresh);
        assert_ne!(before, fresh, "{name} changes nothing in the thread");
        let stale = after.iter().filter(|one| !fresh.contains(one)).count();
        if after != fresh {
            wrong.push(format!(
                "{name}: {stale} of {} shapes are not as in a new window of {}",
                after.len(),
                fresh.len()
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
