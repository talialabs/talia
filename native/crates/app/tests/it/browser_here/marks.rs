//! Marking a page of this computer's web engine: what the engine is asked for, and that the panel and the
//! message have what they have for a tab of the server's.

use rune::{Key, KeyEvent};
use serde_json::{Value, json};
use talia_native::app::Main;
use talia_native::app::browser::PAGE;
use talia_native::web_engine::Lost;
use talia_native::web_engine::tab::{Does, News};
use talia_native_client::browser::marks::Script;

use super::{Trial, on, place};
use crate::{beside, later, settle};

const AT: &str = "https://a.example/";

fn shown() -> Trial {
    let mut trial = on();
    trial.opens(Some(AT), "tab_5");
    trial.says(0, vec![place(1, AT, "A")]);
    trial.did(0);
    trial
}

fn scripts(did: Vec<Does>) -> Vec<Script> {
    let looks = did.into_iter().filter_map(|one| match one {
        Does::Look(script) => Some(script),
        _ => None,
    });
    looks.collect()
}

fn frame() -> News {
    let News::Frame(frame) = super::frame(90) else {
        panic!("a frame")
    };
    News::Shot(frame)
}

impl Trial {
    fn clicks(&mut self, key: &str) {
        // The panel's buttons take no press right after it came.
        later(0.5);
        self.tick();
        self.runtime.click(key);
        settle(&mut self.runtime);
    }

    pub(super) fn looks(&self) -> Vec<Script> {
        scripts(self.did(0))
    }

    /// The page answers all it was asked, each with what `said` has for it.
    fn answers(&mut self, said: impl Fn(&str) -> Value) {
        let news = { self.looks().into_iter() }
            .map(|one| News::Looked(one.number, Ok(said(&one.body).to_string())));
        self.says(0, news.collect());
    }

    fn begins(&mut self) {
        self.clicks("browser-pick");
        assert!(!self.main().picking_element());
        self.answers(|body| {
            assert!(body.contains("pick(\"start\")"));
            json!(true)
        });
        assert!(self.main().picking_element());
    }

    fn main(&self) -> &Main {
        self.runtime.state.main().expect("the main screen")
    }

    fn words(&self) -> String {
        beside::talk(&self.runtime, Main::draft_words)
    }

    /// From one point of the page to another.
    fn drags(&mut self, from: (f32, f32), to: (f32, f32)) {
        let [x, y, ..] = self.rect(PAGE);
        self.runtime.pointer_down(x + from.0, y + from.1);
        settle(&mut self.runtime);
        self.runtime.pointer_move(x + to.0, y + to.1);
        settle(&mut self.runtime);
        self.runtime.pointer_up(x + to.0, y + to.1);
        settle(&mut self.runtime);
    }
}

fn selected() -> Value {
    json!({"elements": [{"id": "e1", "rect": {"x": 10, "y": 10, "width": 20, "height": 12}}],
        "view": [64, 48], "changes": 0})
}

#[test]
fn an_element_and_a_line_go_into_the_message_with_the_pages_picture() {
    let mut trial = shown();
    trial.begins();
    // The page is drawn below what the app draws, and hears nothing itself.
    assert!(trial.runtime.find("browser-page-below").is_some());
    assert!(trial.has_keys(PAGE), "{:?}", trial.focused());

    trial.drags((40.0, 30.0), (40.0, 30.0));
    let looks = trial.looks();
    let press = looks.iter().find(|one| one.body.contains("\"press\""));
    let press = press.expect("a press");
    assert!(press.is_apart);
    assert!(
        press.body.contains("\"x\":40.0,\"y\":30.0"),
        "{}",
        press.body
    );
    // What was pressed is said once the button is let go.
    let state = looks.last().expect("asked for what is selected");
    assert!(state.body.contains("\"state\""));
    let state = News::Looked(state.number, Ok(selected().to_string()));
    trial.says(0, vec![state]);
    assert_eq!(trial.main().marked_elements(), 1);
    assert!(trial.named("1 element"));

    trial.clicks("browser-mark-tool:Draw");
    trial.answers(|_| selected());
    trial.drags((30.0, 200.0), (60.0, 230.0));
    assert!(trial.looks().is_empty(), "a line is the app's alone");
    assert_eq!(trial.main().marked(), 2);

    trial.clicks("browser-mark-comment");
    trial.runtime.key(KeyEvent::from(Key::Text("Big".into())));
    trial.clicks("browser-mark-add");
    trial.answers(|body| {
        assert!(body.contains("\"submit\""), "{body}");
        let mut all = selected();
        all["elements"][0]["element"] = json!({"pageUrl": AT, "pageTitle": "A", "tagName": "p",
            "selector": "p", "htmlPreview": "<p></p>", "styles": ""});
        all["styleChanges"] = json!([]);
        all
    });
    // Its component is looked for among the page's own scripts, which the picture waits for.
    let asked = trial.looks();
    assert_eq!(asked.iter().filter(|one| !one.is_apart).count(), 1);
    let news = { asked.iter() }.map(|one| {
        let said = if one.is_apart {
            json!(true)
        } else {
            json!([{"componentName": "Buoy"}])
        };
        News::Looked(one.number, Ok(said.to_string()))
    });
    trial.says(0, news.collect());
    later(0.2);
    trial.tick();
    assert_eq!(trial.did(0), [Does::Shot]);
    assert!(trial.main().picking_element());
    trial.says(0, vec![frame()]);

    assert!(!trial.main().picking_element());
    let words = trial.words();
    assert!(words.starts_with("[Big](t3-context://"), "{words}");
    assert_eq!(
        beside::talk(&trial.runtime, |main| main.pictures().len()),
        1
    );
    let ends = trial.looks();
    assert!(matches!(&ends[..], [end] if end.body.contains("\"stop\"")));
    assert!(trial.runtime.find("browser-page-below").is_none());
}

#[test]
fn a_page_that_can_not_be_looked_into_is_drawn_on_all_the_same() {
    let mut trial = shown();
    trial.clicks("browser-pick");
    let start = trial.looks().remove(0);
    trial.says(0, vec![News::Looked(start.number, Err("no".to_owned()))]);
    assert!(trial.main().picking_element() && !trial.main().mark_selects());
    trial.did(0);
    trial.drags((30.0, 200.0), (60.0, 230.0));
    assert_eq!(trial.main().marked(), 1);

    trial.clicks("browser-mark-add");
    assert_eq!(trial.did(0), [Does::Shot]);
    trial.says(0, vec![News::Shot(None)]);
    assert!(trial.main().mark_going());
    later(6.0);
    trial.tick();
    assert!(!trial.main().mark_going() && trial.named("Nothing was added"));
    // One that comes late is of no use.
    trial.says(0, vec![frame()]);
    assert!(trial.words().is_empty() && trial.main().picking_element());

    trial.clicks("browser-mark-add");
    assert_eq!(trial.did(0), [Does::Shot]);
    trial.says(0, vec![frame()]);
    assert!(trial.words().contains("preview-annotation"));
    assert!(!trial.main().picking_element());
}

#[test]
fn the_marking_ends_with_its_page() {
    let gone = |_: &str| json!({"gone": true});
    let marks = |trial: &mut Trial| {
        trial.begins();
        trial.clicks("browser-mark-tool:Draw");
        trial.answers(|_| selected());
        trial.drags((30.0, 200.0), (60.0, 230.0));
        trial.did(0);
    };
    // It went on to another page, which has nothing of ours.
    let mut trial = shown();
    marks(&mut trial);
    trial.says(0, vec![place(2, "https://a.example/two", "Two")]);
    trial.answers(gone);
    assert!(!trial.main().picking_element() && trial.named("What you marked is gone"));

    // The same address anew.
    let mut trial = shown();
    marks(&mut trial);
    trial.runtime.click("browser:Refresh");
    let mut again = place(2, AT, "A");
    if let News::At(at) = &mut again {
        at.loading = true;
    }
    trial.says(0, vec![again, place(2, AT, "A")]);
    trial.answers(gone);
    assert!(!trial.main().picking_element());

    // It ended by itself.
    let mut trial = shown();
    marks(&mut trial);
    *trial.page(0).ends.borrow_mut() = Some(Lost::Page("It ended.".to_owned()));
    trial.tick();
    trial.tick();
    assert!(!trial.main().picking_element() && trial.named("This page stopped."));

    // It does not answer.
    let mut trial = shown();
    marks(&mut trial);
    trial.runtime.click("browser-mark-tool:Select");
    trial.drags((40.0, 30.0), (40.0, 30.0));
    later(3.0);
    trial.tick();
    assert!(!trial.main().picking_element());
}

#[test]
fn a_page_that_is_left_or_let_go_is_put_back() {
    let mut trial = shown();
    trial.runtime.click(PAGE);
    settle(&mut trial.runtime);
    trial.begins();
    // The keyboard is the marking's: a letter takes a tool, and Escape ends it.
    trial.runtime.key(KeyEvent::from(Key::Text("d".into())));
    settle(&mut trial.runtime);
    assert!(
        trial
            .main()
            .mark_tool()
            .is_some_and(|tool| tool != Default::default())
    );
    trial.answers(|_| selected());
    // With something marked the keyboard is in the field for the comment.
    settle(&mut trial.runtime);
    assert!(!trial.has_keys(PAGE), "{:?}", trial.focused());
    trial.runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut trial.runtime);
    trial.tick();
    trial.tick();
    assert!(!trial.main().picking_element());
    let ends = trial.looks();
    assert!(matches!(&ends[..], [end] if end.body.contains("\"stop\"")));
    // And is the page's again.
    assert!(trial.has_keys(PAGE), "{:?}", trial.focused());

    trial.begins();
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(talia_native::app::right::Surface::Diff);
    });
    trial.tick();
    let ends = trial.looks();
    assert!(
        ends.iter().any(|end| end.body.contains("\"stop\"")),
        "{ends:?}"
    );
}

#[test]
fn each_way_out_gives_the_page_its_keys() {
    type Way = (&'static str, fn(&mut Trial));
    let ways: [Way; 3] = [
        ("the button that began it", |trial| {
            trial.clicks("browser-pick");
        }),
        ("Cancel", |trial| trial.clicks("browser-mark-cancel")),
        ("Escape in a field of its looks", |trial| {
            trial.clicks("browser-style-toggle");
            trial.clicks("browser-style-Font size");
            assert!(!trial.has_keys(PAGE), "{:?}", trial.focused());
            trial.runtime.key(KeyEvent::from(Key::Escape));
            settle(&mut trial.runtime);
        }),
    ];
    for (way, ends) in ways {
        let mut trial = shown();
        trial.begins();
        trial.drags((40.0, 30.0), (40.0, 30.0));
        trial.answers(|_| {
            let mut all = selected();
            all["styles"] = json!({"font-size": "14px", "rectWidth": 20, "rectHeight": 12});
            all
        });
        settle(&mut trial.runtime);
        assert_eq!(trial.main().marked_elements(), 1);
        assert!(!trial.has_keys(PAGE), "{way}: {:?}", trial.focused());
        ends(&mut trial);
        trial.tick();
        assert!(!trial.main().picking_element(), "{way}");
        assert!(trial.has_keys(PAGE), "{way}: {:?}", trial.focused());
    }
}
