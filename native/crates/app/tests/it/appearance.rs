//! Fonts, sizes, themes, contrast, the width of the conversation.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native_client::appearance::{Face, Width, chat_width, size};

use crate::window::main_of;
use crate::{scene, settle};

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
    let mut runtime = scene("appearance");
    assert!(runtime.find("reset-word-wrap").is_none());
    click(&mut runtime, "word-wrap");
    assert!(!runtime.state.word_wrap());
    click(&mut runtime, "reset-word-wrap");
    assert!(runtime.state.word_wrap());
}
