//! The card of a picked element's chip in the message field: the page, and unfolded what the
//! agent gets. The picture is not held here: the scripted server decodes none.

use rune::Runtime;
use serde_json::json;
use talia_native::app::{App, Main};

use crate::beside;
use crate::browser_pick::{asked, marking_scene, press_panel, say, start};
use crate::settle;

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().into_iter().any(|element| {
        [element.text.as_deref(), element.label.as_deref()]
            .into_iter()
            .flatten()
            .any(|one| one.contains(words))
    })
}

/// Presses along the field's lines until the press lands on the chip and its card opens: where
/// the chip stands is the text's layout, which nothing tells.
fn press_the_chip(runtime: &mut Runtime<App>) {
    let [left, top, wide, high] = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("message"))
        .expect("the field")
        .rect;
    let mut y = top + 8.0;
    while y < top + high {
        let mut x = left + 6.0;
        while x < left + wide {
            runtime.pointer_move(x, y);
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            settle(runtime);
            if runtime.find("annotation-fold").is_some() {
                return;
            }
            x += 12.0;
        }
        y += 10.0;
    }
    panic!("no press on the field opened a card: {left} {top} {wide} {high}");
}

#[test]
fn a_press_on_a_picked_elements_chip_shows_its_card_and_what_the_agent_gets() {
    let mut runtime = marking_scene();
    settle(&mut runtime);
    start(&mut runtime);
    say(
        &mut runtime,
        json!({"type": "selection", "elements": [{"id": "e0"}],
        "view": [500, 600], "changes": 0}),
    );
    press_panel(&mut runtime, "browser-mark-add");
    let attempt = asked(&runtime).last().map(|one| one["try"].clone());
    let element = json!({"id": "e0", "rect": {"x": 10, "y": 10, "width": 80, "height": 30},
        "element": {"pageUrl": "http://localhost:5173/", "pageTitle": "Harbour",
            "tagName": "button", "selector": "#go", "htmlPreview": "<button>Unseen</button>",
            "styles": "display: block;"}});
    say(
        &mut runtime,
        json!({"type": "picked", "try": attempt, "view": [500, 600],
        "elements": [element], "styleChanges": []}),
    );
    let written = beside::talk(&runtime, Main::draft_words);
    assert!(
        written.contains("preview-annotation"),
        "no chip: {written:?}"
    );

    press_the_chip(&mut runtime);
    assert!(says(&runtime, "Harbour") && says(&runtime, "1 selected element"));
    assert!(!says(&runtime, "<button>Unseen</button>"));
    runtime.click("annotation-fold");
    settle(&mut runtime);
    assert!(says(&runtime, "<button>Unseen</button>"));
    assert!(says(&runtime, "display: block;"));
}
