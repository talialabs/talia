//! Fonts, sizes, themes, contrast, the width of the conversation.

use rune::text::FontSmoothing;
use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native_client::appearance::{
    CONTRAST, Face, Width, black_chrome, chat_width, contrast, size,
};
use talia_native_client::settings::{Appearance, UPDATE, text_generation_default};
use talia_native_client::themes::open_vsx::Extension;
use talia_native_client::themes::{self, Mode, color};

use crate::threads::wait_out_a_double_click;
use crate::window::main_of;
use crate::workflows::calls;
use crate::{scene, scene_with, settle};
use talia_native::{SIZE, scenes};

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
    let mut runtime = scene("appearance");
    click(&mut runtime, "chat-width-trigger");
    click(&mut runtime, "chat-width-option-full");
    assert_eq!(chat_width(main_of(&runtime).device()), Width::Full);
    click(&mut runtime, "close-settings");
    let full = width(&runtime, "composer");
    runtime.state.set_look("chatWidth", serde_json::Value::Null);
    settle(&mut runtime);
    assert!(full > width(&runtime, "composer") + 40.0, "{full}");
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

#[test]
fn word_wrap_is_turned_off_and_reset() {
    let (_home, mut runtime) = alone();
    assert!(runtime.find("reset-word-wrap").is_none());
    click(&mut runtime, "word-wrap");
    assert!(!runtime.state.word_wrap());
    click(&mut runtime, "reset-word-wrap");
    assert!(runtime.state.word_wrap());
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

    // The question and the button it stands for hand the keyboard to each other.
    let focused = |runtime: &Runtime<App>| {
        let found = { runtime.elements().into_iter() }.find(|one| one.focused);
        found.and_then(|one| one.key)
    };
    click(&mut runtime, "theme-remove-sea");
    assert_eq!(focused(&runtime).as_deref(), Some("theme-remove-no-sea"));
    click(&mut runtime, "theme-remove-no-sea");
    assert_eq!(focused(&runtime).as_deref(), Some("theme-remove-sea"));
    click(&mut runtime, "theme-remove-sea");
    click(&mut runtime, "theme-remove-yes-sea");
    assert_eq!(themes::installed(main_of(&runtime).device()).len(), 1);
    assert_eq!(worn(&runtime, Mode::Dark), "");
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

    // A full disk, which a file beside it that leads to `/dev/full` stands for, leaves the file
    // whole.
    #[cfg(target_os = "linux")]
    {
        let beside = folder.path().join("out.json.talia-new");
        std::os::unix::fs::symlink("/dev/full", &beside).expect("a link");
        runtime.state.export_theme("other", &out);
        assert_eq!(std::fs::read_to_string(&out).expect("the file"), written);
        assert!(std::fs::symlink_metadata(beside).is_err());
        let said = main_of(&runtime).notices_said();
        assert!(
            said.iter().any(|one| one.1 == "Theme not exported"),
            "{said:?}"
        );
    }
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

fn named(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let found = { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some(key));
    found.and_then(|one| one.accessible_name)
}

/// Makes a theme of one appearance in the editor.
fn make(runtime: &mut Runtime<App>, name: &str, appearance: &str) {
    click(runtime, "theme-new");
    click(runtime, &format!("theme-mode-{appearance}"));
    write(runtime, "theme-name", name);
    click(runtime, "theme-save");
}

fn installed(runtime: &Runtime<App>, id: &str) -> Option<themes::Theme> {
    themes::find(main_of(runtime).device(), id)
}

#[test]
fn a_theme_renamed_to_a_taken_name_goes_into_that_theme() {
    let mut runtime = scene("appearance");
    make(&mut runtime, "Plum", "light");
    make(&mut runtime, "Ash", "dark");
    make(&mut runtime, "Fig", "light");
    // Two light palettes do not go into one theme.
    click(&mut runtime, "theme-edit-fig");
    write(&mut runtime, "theme-name", "plum");
    assert_eq!(
        named(&runtime, "theme-save").as_deref(),
        Some("Merge into “Plum”")
    );
    click(&mut runtime, "theme-save");
    assert_eq!(
        named(&runtime, "theme-problem").as_deref(),
        Some("“Plum” already has a light palette. Pick another name.")
    );
    assert!(installed(&runtime, "fig").is_some());
    click(&mut runtime, "theme-editor-close");
    // A theme that is not worn is changed without being put on.
    let before = worn(&runtime, Mode::Light);
    click(&mut runtime, "theme-edit-plum");
    assert_eq!(
        named(&runtime, "theme-mode-why").as_deref(),
        Some("“Plum” has no dark palette. Create a theme with the same name to add one.")
    );
    write(&mut runtime, "theme-color-light-canvas", "#f0e0f0");
    click(&mut runtime, "theme-save");
    assert_eq!(worn(&runtime, Mode::Light), before);
    // Ash has only a dark palette, which Plum lacks.
    click(&mut runtime, "theme-edit-ash");
    write(&mut runtime, "theme-name", "Plum");
    click(&mut runtime, "theme-save");
    assert!(runtime.find("theme-editor").is_none());
    assert!(installed(&runtime, "ash").is_none());
    let joined = installed(&runtime, "plum").expect("Plum");
    assert!(joined.colors(Mode::Dark).is_some());
    assert_eq!(worn(&runtime, Mode::Light), "plum");
    assert_eq!(worn(&runtime, Mode::Dark), "plum");
}

#[test]
fn a_new_theme_of_a_taken_name_shows_the_appearance_that_is_free() {
    let mut runtime = scene("appearance");
    make(&mut runtime, "Plum", "light");
    click(&mut runtime, "theme-new");
    assert!(runtime.find("theme-mode-why").is_none());
    write(&mut runtime, "theme-name", "plum");
    assert_eq!(
        named(&runtime, "theme-mode-why").as_deref(),
        Some("“Plum” already has a light palette.")
    );
    assert_eq!(
        named(&runtime, "theme-save").as_deref(),
        Some("Add dark palette")
    );
    assert!(runtime.find("theme-color-dark-canvas").is_some());
    click(&mut runtime, "theme-save");
    click(&mut runtime, "theme-new");
    write(&mut runtime, "theme-name", "plum");
    assert_eq!(
        named(&runtime, "theme-mode-why").as_deref(),
        Some("“Plum” already has light and dark palettes. Pick another name.")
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

    click(&mut runtime, "restore-defaults");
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
fn black_chrome_is_the_light_appearance_with_a_dark_window() {
    let (_home, mut runtime) = alone();
    runtime.state.set_appearance(Appearance::Light);
    settle(&mut runtime);
    let light = runtime.state.look(false).window;
    let panel = runtime.state.look(false).panel;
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

    // It is one of the lines that "Restore device defaults" names and takes back.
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
fn themes_of_a_package_are_removed_by_ticking_them() {
    let mut runtime = scene("appearance");
    let one = |name: &str| {
        format!(
            r##"{{"version":1,"name":"{name}","appearance":"dark","colors":{{"canvas":"#001020"}},
            "collection":{{"id":"open-vsx:keeper.tides","label":"Tides"}}}}"##
        )
    };
    for name in ["Ebb", "Flow"] {
        click(&mut runtime, "theme-bring");
        write(&mut runtime, "theme-pasted", &one(name));
        click(&mut runtime, "theme-add");
    }
    click(&mut runtime, "theme-remove-ebb");
    assert!(runtime.find("theme-remove-yes-ebb").is_none());
    let words = |runtime: &Runtime<App>| named(runtime, "theme-remove-selected");
    assert_eq!(words(&runtime).as_deref(), Some("Remove selected"));
    click(&mut runtime, "theme-tick-flow");
    assert_eq!(words(&runtime).as_deref(), Some("Remove selected (1)"));
    click(&mut runtime, "theme-remove-selected");
    assert!(runtime.find("remove-themes").is_none());
    assert!(installed(&runtime, "flow").is_none());
    assert!(installed(&runtime, "ebb").is_some());
    // The one that is left is asked about as any other.
    click(&mut runtime, "theme-remove-ebb");
    assert!(runtime.find("theme-remove-yes-ebb").is_some());
}

#[test]
fn the_editor_is_minimized_and_points_out_where_a_colour_is_used() {
    let mut runtime = scene("appearance");
    click(&mut runtime, "theme-new");
    let before = runtime.state.look(false).panel;
    click(&mut runtime, "theme-usage-canvas");
    assert_eq!(
        named(&runtime, "theme-usage-canvas").as_deref(),
        Some("Hide Background usage")
    );
    // The colours worn to find them are taken off again, and every outline is over something.
    assert_eq!(runtime.state.look(false).panel, before);
    let words = named(&runtime, "theme-uses").expect("the uses are counted");
    let count = outlined(&runtime);
    assert!(count > 0, "{words}");
    assert!(
        words.starts_with(&format!("Background · {count} use")),
        "{words}"
    );
    click(&mut runtime, "theme-usage-canvas");
    assert_eq!(outlined(&runtime), 0);
    assert!(runtime.find("theme-uses").is_none());
    // Typing a colour ends it.
    click(&mut runtime, "theme-usage-canvas");
    write(&mut runtime, "theme-color-light-canvas", "#f0e0f0");
    assert_eq!(
        named(&runtime, "theme-usage-canvas").as_deref(),
        Some("Show Background usage")
    );
    assert_eq!(outlined(&runtime), 0);
    click(&mut runtime, "theme-editor-minimize");
    assert!(runtime.find("theme-editor").is_some());
    assert!(runtime.find("theme-name").is_none());
    assert!(runtime.find("theme-save").is_none());
    click(&mut runtime, "theme-editor-minimize");
    assert!(runtime.find("theme-name").is_some());
}

/// Outlines of the uses of a colour on the screen.
fn outlined(runtime: &Runtime<App>) -> usize {
    let elements = runtime.elements().into_iter();
    elements
        .filter(|one| {
            one.key
                .as_deref()
                .is_some_and(|key| key.starts_with("theme-use-"))
        })
        .count()
}

#[test]
fn a_press_on_the_app_opens_the_colour_it_is_painted_with() {
    let mut runtime = scene("appearance");
    click(&mut runtime, "theme-new");
    let before = runtime.state.look(false).panel;
    click(&mut runtime, "theme-inspect");
    assert!(runtime.find("theme-editor").is_none());
    assert_eq!(
        named(&runtime, "theme-pick").as_deref(),
        Some("Select an element · Esc to cancel")
    );
    // The save button of the settings behind is the app's to draw; a press there saves nothing
    // and names its colour.
    let sidebar = runtime
        .elements()
        .into_iter()
        .find(|one| one.key.as_deref() == Some("sidebar"))
        .expect("a sidebar");
    let [left, top, width, height] = sidebar.visible;
    let (x, y) = (left + width / 2.0, top + height - 30.0);
    for one in runtime.elements() {
        let [l, t, w, h] = one.visible;
        if x >= l && x < l + w && y >= t && y < t + h {
            eprintln!(
                "DBG {} fill={:?} eff={:?} border={:?}",
                one.path, one.fill, one.effective_fill, one.border_color
            );
        }
    }
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert!(runtime.find("theme-pick").is_none());
    assert_eq!(runtime.state.look(false).panel, before);
    let words = named(&runtime, "theme-uses").expect("its uses are counted");
    assert!(words.starts_with("Sidebar"), "{words}");
    // Escape and Cancel leave the editor as it was.
    click(&mut runtime, "theme-inspect");
    click(&mut runtime, "theme-pick-cancel");
    assert!(runtime.find("theme-editor").is_some());
}
