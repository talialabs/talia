//! The style panel of a marking: what its controls send to the page's script.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native_client::Action;

use crate::{enter, scene, settle};

/// The properties that were set on the page, in the order they were sent.
fn sets(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let set = |action: &Action| {
        let Action::Tell { message, .. } = action else {
            return None;
        };
        let message: Value = serde_json::from_str(message).ok()?;
        let word = |name: &str| message[name].as_str().map(str::to_owned);
        (message["op"] == "style").then(|| word("property").zip(word("value")))?
    };
    actions.iter().filter_map(set).collect()
}

/// What the page was told of a press, the wheel or a key.
fn reached_the_page(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let input = |action: &Action| {
        let Action::Tell { message, .. } = action else {
            return None;
        };
        let said: Value = serde_json::from_str(message).ok()?;
        let pressed = said["type"] == "mouse" && said["action"] != "move";
        (pressed || said["type"] == "wheel" || said["type"] == "key").then(|| message.to_string())
    };
    actions.iter().filter_map(input).collect()
}

fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
    let one = |(property, value): &(&str, &str)| ((*property).to_owned(), (*value).to_owned());
    all.iter().map(one).collect()
}

fn place(runtime: &Runtime<App>, key: &str) -> Option<[f32; 4]> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .map(|one| one.rect)
}

/// Scrolls the panel until the whole control is in it, and presses it.
fn press(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..40 {
        let (Some(panel), Some(control)) = (place(runtime, "browser-style"), place(runtime, key))
        else {
            break;
        };
        let ([x, top, width, height], [_, y, _, tall]) = (panel, control);
        if y >= top && y + tall <= top + height {
            break;
        }
        let by = if y < top { 40.0 } else { -40.0 };
        runtime.wheel(x + width / 2.0, top + height / 2.0, by);
        settle(runtime);
    }
    runtime.click(key);
    settle(runtime);
}

#[test]
fn the_panels_controls_set_looks_on_the_page() {
    let mut runtime = scene("browser-style");
    settle(&mut runtime);
    assert_eq!(sets(&runtime), []);
    // A colour's words take the room beside their swatch.
    let width = |key: &str| place(&runtime, key).expect("on the screen")[2];
    assert!(width("browser-style-Text color") > width("browser-style-Font size") - 40.0);
    press(&mut runtime, "browser-style-Font weight-700");
    press(&mut runtime, "browser-style-Font-serif");
    assert_eq!(
        sets(&runtime),
        pairs(&[("font-weight", "700"), ("font-family", "serif")])
    );

    // The arrows of a number field step it; the ratio is held, so the height follows the width.
    press(&mut runtime, "browser-style-Width");
    runtime.key(KeyEvent::from(Key::Up));
    settle(&mut runtime);
    assert_eq!(
        sets(&runtime)[2..],
        pairs(&[("width", "201px"), ("height", "70px")])
    );

    // Words are set when Return is pressed, and leaving an untouched field sets nothing.
    press(&mut runtime, "browser-style-Margin");
    press(&mut runtime, "browser-style-Gap");
    assert_eq!(sets(&runtime).len(), 4);
    enter(&mut runtime, " 2px");
    settle(&mut runtime);
    assert_eq!(sets(&runtime)[4..], pairs(&[("gap", "0px 2px")]));

    // What is done in the panel stays in it.
    assert_eq!(reached_the_page(&runtime), Vec::<String>::new());

    // Folding the panel takes the controls away; Escape in a field ends the picking.
    press(&mut runtime, "browser-style-toggle");
    assert!(runtime.find("browser-style").is_none());
    press(&mut runtime, "browser-style-toggle");
    press(&mut runtime, "browser-style-Padding");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert!(!main.picking_element());
    assert!(runtime.find("browser-style").is_none());
    assert_eq!(sets(&runtime).len(), 5);
    let ended = json!({"type": "pick", "on": false}).to_string();
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    assert!(actions.iter().any(
        |action| matches!(action, Action::Tell { message, .. } if &**message == ended.as_str())
    ));
}
