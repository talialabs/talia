//! What a person approves can be read to its end, shows the characters a screen would not draw,
//! and copies as it is.

use rune::clipboard;
use talia_native_client::output::Detail;
use talia_native_client::requests::{Approval, File};
use talia_native_client::thread::Kind;

use super::*;

/// Characters that would turn or hide what stands beside them.
const HIDDEN: [char; 3] = ['\u{202E}', '\u{2066}', '\u{200B}'];

/// The scene's waiting approval, changed.
fn asking(change: impl FnOnce(&mut Approval)) -> Runtime<App> {
    let mut runtime = scene("approval");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    let mut items = thread.items.to_vec();
    let last = std::sync::Arc::make_mut(items.last_mut().expect("the approval"));
    let Kind::Approval(approval) = &mut last.kind else {
        panic!("the last row asks");
    };
    change(approval);
    thread.items = items.into();
    view.thread = Some(thread.into());
    main.show_at_once(view);
    settle(&mut runtime);
    runtime
}

/// A script written in a heredoc, and what runs after it.
fn script(bytes: usize) -> String {
    let line = "echo a line of the script\n";
    let lines = line.repeat(bytes / line.len());
    format!("cat > run.sh <<'EOF'\n{lines}EOF\nrm -rf build/everything")
}

/// The words drawn on the card.
fn drawn(runtime: &Runtime<App>) -> Vec<String> {
    let all = runtime.elements();
    let card = all.iter().find(|one| one.path.ends_with("/approval"));
    let card = card.expect("the card").path.clone();
    let under = all
        .iter()
        .filter(|one| one.path.starts_with(&format!("{card}/")));
    under.filter_map(|one| one.text.clone()).collect()
}

fn in_sight(runtime: &Runtime<App>, key: &str) {
    let all = runtime.elements();
    let button = all
        .iter()
        .find(|one| one.path.ends_with(&format!("/{key}")) && one.path.contains("/approval/"));
    let [_, y, _, h] = button.expect("a button").rect;
    assert!(y >= 0.0 && y + h <= SIZE.1, "{key} is at {y}");
}

#[test]
fn a_long_command_can_be_read_to_its_end_on_the_card() {
    for bytes in [30_000, 200_000] {
        let command = script(bytes);
        let runtime = asking(|approval| approval.prompt = command.clone());
        let words = drawn(&runtime);
        assert!(
            words
                .iter()
                .any(|one| one.ends_with("rm -rf build/everything")),
            "{bytes}"
        );
        let all = words.concat();
        assert!(all.contains("Scroll"), "{bytes}");
        if bytes > 100_000 {
            assert!(
                all.contains("characters in the middle are not shown."),
                "{bytes}"
            );
        }
        in_sight(&runtime, "approve");
        in_sight(&runtime, "decline");
    }
}

#[test]
fn characters_a_screen_would_not_draw_are_named_wherever_the_card_shows_words() {
    let hidden: String = HIDDEN.iter().collect();
    let words = |start: &str| format!("{start}{hidden}end");
    for files in [false, true] {
        let runtime = asking(|approval| {
            approval.prompt = words("prompt ");
            approval.reason = words("reason ");
            approval.app = words("app ");
            if files {
                approval.what = "file-change".into();
                approval.files = vec![File {
                    item: "change".into(),
                    path: words("src/path "),
                    operation: "update".into(),
                    added: None,
                    removed: None,
                }];
            }
        });
        let shown = drawn(&runtime);
        let name = "U+202EU+2066U+200Bend";
        let mut wanted = vec!["prompt ", "reason ", "app "];
        if files {
            wanted.push("src/path ");
        }
        for start in wanted {
            let word = format!("{start}{name}");
            assert!(
                shown.iter().any(|one| one.contains(&word)),
                "{word}: {shown:?}"
            );
        }
        for one in &shown {
            assert!(!one.contains(HIDDEN), "{one:?}");
        }
    }
}

#[test]
fn what_is_copied_from_the_card_is_the_command_itself() {
    let command = format!(
        "echo ok \u{202E}\u{2066}# \u{200B}hidden\u{1B}[0m\r\n{}",
        "é"
    );
    let mut runtime = asking(|approval| approval.prompt = command.clone());
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    runtime.update(|_, tx| tx.select_all_text("approval-words"));
    settle(&mut runtime);
    let mut keys = KeyEvent::from(Key::Command('c'));
    keys.mods.cmd = true;
    runtime.key(keys);
    settle(&mut runtime);
    assert_eq!(board.text().map(|text| text.to_string()), Some(command));
}

#[test]
fn the_diff_beside_approve_is_drawn_to_its_last_line() {
    let lines = "+a line that the change adds to the file\n".repeat(2_600);
    for (bytes, diff) in [
        (
            100_000,
            format!("@@ -0,0 +1 @@\n{lines}+rm -rf build/everything\n"),
        ),
        (
            300_000,
            format!("@@ -0,0 +1 @@\n{lines}{lines}{lines}+rm -rf build/everything\n"),
        ),
    ] {
        assert!(diff.len() > bytes);
        let mut runtime = scene("approval-change");
        let main = runtime.state.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut details = (*view.details).clone();
        let answer = serde_json::json!({"item": {
            "id": "change", "type": "file_change", "diffStr": diff,
        }});
        details.insert("change".to_owned(), Detail::answered(answer).into());
        view.details = details.into();
        main.show_at_once(view);
        settle(&mut runtime);
        let words = drawn(&runtime);
        let last = "+rm -rf build/everything";
        assert!(
            words.iter().any(|one| one.trim_end().ends_with(last)),
            "{bytes}"
        );
        let cut = words
            .concat()
            .contains("characters in the middle are not shown.");
        // Past 100,000 characters the middle is left out, and said.
        assert_eq!(cut, diff.len() > 100_000, "{bytes}");
        in_sight(&runtime, "approve");
    }
}

/// Declining comes first and approving second, as large as each other in the pill, and what the
/// agent's program warns of is read aloud with the answer it is about.
#[test]
fn the_answers_stand_in_order_and_the_warning_is_read_aloud() {
    for (name, in_pill) in [("approval-warning", true), ("approval-warning-card", false)] {
        let runtime = scene(name);
        let at = |key: &str| {
            let mut all = runtime.elements().into_iter();
            let found = all.find(|one| one.key.as_deref() == Some(key));
            found.unwrap_or_else(|| panic!("no {key} in {name}")).rect
        };
        let [no, yes, more] = ["decline", "approve", "more"].map(at);
        assert!(no[0] + no[2] < yes[0], "{name}: {no:?} {yes:?}");
        let last = if in_pill {
            yes[0] < more[0]
        } else {
            more[0] < no[0]
        };
        assert!(last, "{name}: {more:?}");
        if in_pill {
            assert!((no[2] - yes[2]).abs() < 1.0, "{no:?} {yes:?}");
        }
        let nodes = runtime.accessibility_tree().nodes;
        let said = |label: &str| {
            let found = nodes.iter().find(|(_, node)| node.label() == Some(label));
            let (_, node) = found.unwrap_or_else(|| panic!("no {label} in {name}"));
            node.description().map(str::to_owned)
        };
        let warning = said("Approve").unwrap_or_default();
        assert_eq!(warning, "This deletes files for good.", "{name}");
        assert_eq!(said("Decline"), None, "{name}");
    }
}
