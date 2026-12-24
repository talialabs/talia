use serde_json::{Value, json};

use super::*;
use crate::attached::words;

/// `tests/upstream/browser_draw.mjs`.
#[test]
fn a_drawing_is_said_as_the_web_app_says_an_annotation() {
    let recorded = include_str!("../../tests/upstream/expected/browser_draw.json");
    let cases: Vec<Value> = serde_json::from_str(recorded).expect("recorded");
    for case in &cases {
        let text = |name: &str| case[name].as_str().map(str::to_owned);
        let count = |name: &str| case[name].as_u64().expect("a count") as usize;
        let long = text("url");
        let annotation = Annotation {
            id: if long.is_some() {
                "annotation-2".into()
            } else {
                "annotation-1".into()
            },
            page_url: long.unwrap_or_else(|| "http://localhost:5173/a?b=1".into()),
            page_title: text("title"),
            comment: text("comment").expect("a comment"),
            regions: count("regions"),
            strokes: count("strokes"),
            elements: Vec::new(),
            selected: 0,
            changes: Vec::new(),
        };
        let made = record(&annotation);
        assert_eq!(made, case["record"], "{}", case["comment"]);
        assert_eq!(link(&made), case["link"].as_str().expect("a link"));
    }
}

#[test]
fn selected_elements_and_their_changes_are_said_as_the_web_app_says_them() {
    let recorded = include_str!("../../tests/upstream/expected/browser_mark.json");
    let case: Value = serde_json::from_str(recorded).expect("recorded");
    let sent = picked::submitted(&case["sent"]);
    let annotation = Annotation {
        id: "annotation-3".into(),
        page_url: "http://localhost:5173/".into(),
        page_title: Some("Harbour".into()),
        comment: "Bluer".into(),
        regions: 0,
        strokes: 0,
        selected: sent.selected,
        elements: sent.elements,
        changes: sent.changes,
    };
    assert_eq!(record(&annotation), case["record"]);
}

#[test]
fn a_long_font_name_leaves_room_for_what_it_became() {
    let change = json!({"targetId": "element_a", "property": "font-family",
        "previousValue": "a".repeat(5_000), "value": "serif"});
    let sent = picked::submitted(&json!({"elements": [], "styleChanges": [change]}));
    let made = record(&Annotation {
        id: "a1".into(),
        page_url: "http://localhost/".into(),
        page_title: None,
        comment: String::new(),
        regions: 0,
        strokes: 0,
        elements: Vec::new(),
        selected: 0,
        changes: sent.changes,
    });
    let line = made["styleChanges"][0].as_str().expect("a line");
    assert!(line.ends_with("…\" → serif"), "{line}");
    assert!(line.len() < 300, "{line}");
}

#[test]
fn the_pictures_record_is_named_once_the_server_has_it() {
    let drawing = record(&Annotation {
        id: "a1".into(),
        page_url: "http://localhost/".into(),
        page_title: None,
        comment: "Higher".into(),
        regions: 1,
        strokes: 0,
        elements: Vec::new(),
        selected: 0,
        changes: Vec::new(),
    });
    let taken = json!({"version": 1, "records": [drawing]});
    let png = |id: &str, name: &str| Picture {
        id: id.into(),
        ..Picture::new(name, vec![0x89, b'P', b'N', b'G']).expect("a png")
    };
    let pictures = [png("o1", "other.png"), png("a1", &picture_name("a1"))];
    let stored = json!([{"id": "stored-other"}, {"id": "stored-a1"}]);
    let taken = words::bound(Some(taken), &pictures, &stored, &[]).expect("a context");
    let records = &taken["records"];
    assert_eq!(records[0]["screenshotContextId"], "image_a1");
    // Every picture has its record, in the order they are attached.
    assert_eq!(records[1]["contextId"], "image_o1");
    assert_eq!(records[2]["contextId"], "image_a1");
    assert_eq!(records[2]["attachmentId"], "stored-a1");
    assert_eq!(records[2]["sizeBytes"], 4);
}

#[test]
fn the_ink_is_where_it_was_drawn() {
    let size = (40, 30);
    let mut rgba = vec![255; 40 * 30 * 4];
    let marks = [
        Mark::Region((5.0, 5.0), (30.0, 20.0)),
        Mark::Stroke(vec![(2.0, 27.0), (38.0, 27.0)]),
    ];
    paint(&mut rgba, size, &marks, 4.0);
    let at = |x: usize, y: usize| &rgba[(y * 40 + x) * 4..(y * 40 + x) * 4 + 3];
    assert_eq!(at(17, 5), INK);
    assert_eq!(at(5, 12), INK);
    assert_eq!(at(20, 27), INK);
    // Inside the box there is a little ink, outside it none.
    assert_eq!(at(17, 12), [242, 246, 254]);
    assert_eq!(at(35, 12), [255, 255, 255]);
    assert_eq!(at(20, 23), [255, 255, 255]);
    // What is drawn past the edge does nothing.
    paint(
        &mut rgba,
        size,
        &[Mark::Stroke(vec![(-50.0, -50.0), (90.0, 90.0)])],
        4.0,
    );
}

#[test]
fn no_word_of_the_page_keeps_a_hidden_letter() {
    let odd = "Lamp\u{E0052}";
    let made = record(&Annotation {
        id: "a1".into(),
        page_url: format!("http://localhost/{odd}"),
        page_title: Some(odd.into()),
        comment: String::new(),
        regions: 0,
        strokes: 0,
        elements: vec![(
            "e1".into(),
            json!({"tagName": odd, "source": {"fileName": odd}}),
        )],
        selected: 1,
        changes: vec![picked::StyleChange {
            target: "e1".into(),
            selector: Some(odd.into()),
            property: "color".into(),
            previous: odd.into(),
            value: odd.into(),
        }],
    });
    assert!(!made.to_string().contains('\u{E0052}'), "{made}");
    assert_eq!(made["label"], "Lamp");
}
