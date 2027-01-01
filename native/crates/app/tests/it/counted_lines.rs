//! How many lines were added and removed is said in one way, and the order of a list is turned
//! round by one button.

use std::path::Path;

use rune::{ElementInfo, Runtime};
use talia_native::app::App;
use talia_native::look::TINY;

use crate::scene;

fn labelled(runtime: &Runtime<App>, label: &str) -> (ElementInfo, Vec<ElementInfo>) {
    let all = runtime.elements();
    let one = { all.iter() }.find(|one| one.label.as_deref() == Some(label));
    let one = one.unwrap_or_else(|| panic!("no {label}")).clone();
    let inside = format!("{}/", one.path);
    let under = all.into_iter().filter(|it| it.path.starts_with(&inside));
    (one, under.collect())
}

#[test]
fn a_turn_a_diff_and_a_pull_request_say_their_lines_alike() {
    for (name, label, words) in [
        ("tools", "9 additions, 4 deletions", ["+9", "−4"]),
        (
            "pulls-ready",
            "118 additions, 30 deletions",
            ["+118", "−30"],
        ),
    ] {
        let (_, under) = labelled(&scene(name), label);
        let said: Vec<_> = under.iter().filter(|one| one.text.is_some()).collect();
        let texts: Vec<_> = said.iter().filter_map(|one| one.text.as_deref()).collect();
        assert_eq!(texts, words, "{name}");
        for one in said {
            let style = one.text_style.as_ref().expect("its style");
            assert!((style.size - TINY.size).abs() < 0.01, "{name}");
        }
    }
}

/// A count with a sign of its own would be another look again, and mostly with a hyphen.
#[test]
fn only_one_place_writes_the_sign_of_removed_lines() {
    fn look(folder: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).expect("the sources") {
            let path = entry.expect("an entry").path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if path.is_dir() {
                look(&path, found);
            } else if name.ends_with(".rs")
                && !name.ends_with("scenes.rs")
                && name != "diff_stat.rs"
            {
                let text = std::fs::read_to_string(&path).expect("a source");
                for (at, line) in text.lines().enumerate() {
                    let signed = ["\"-{", "\"−{", "\"\\u{2212}{"];
                    if signed.iter().any(|sign| line.contains(sign)) {
                        found.push(format!("{name}:{}: {}", at + 1, line.trim()));
                    }
                }
            }
        }
    }
    let mut found = Vec::new();
    look(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(
        found.is_empty(),
        "use diff_stat::lines or signed: {found:#?}"
    );
}

#[test]
fn the_order_of_a_list_is_turned_round_by_one_quiet_button() {
    let of = |name: &str, key: &str| {
        let all = scene(name).elements();
        let one = all.iter().find(|one| one.key.as_deref() == Some(key));
        let one = one.unwrap_or_else(|| panic!("no {key}")).clone();
        let inside = format!("{}/", one.path);
        let words =
            { all.into_iter() }.find(|it| it.path.starts_with(&inside) && it.text.is_some());
        let words = words.expect("its words");
        let size = words.text_style.as_ref().expect("its style").size;
        (one.rect[2], one.rect[3], words.text, size, one.label)
    };
    let talk = of("pull-conversation", "pull-talk-order");
    let timeline = of("pull-timeline", "pull-timeline-order");
    assert_eq!(talk.2.as_deref(), Some("Newest first"));
    assert_eq!(
        (talk.0, talk.1, &talk.2, talk.3),
        (timeline.0, timeline.1, &timeline.2, timeline.3)
    );
    assert_eq!(talk.4.as_deref(), Some("Show oldest comments first"));
    assert_eq!(timeline.4.as_deref(), Some("Show oldest events first"));
}
