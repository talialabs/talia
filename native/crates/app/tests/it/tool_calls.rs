//! Calls of the server's own tools are said in words, as the web app says them.

use crate::{scene, settle};

#[test]
fn a_call_of_the_servers_own_tools_is_said_in_words() {
    let mut runtime = scene("tool-calls");
    let shows = |runtime: &rune::Runtime<talia_native::app::App>, words: &str| {
        let elements = runtime.elements();
        { elements.iter() }
            .any(|one| one.label.as_deref() == Some(words) || one.text.as_deref() == Some(words))
    };
    for words in [
        "Scheduled a task",
        "Failed to link PR #12",
        "Declined to delegate a child task",
        "Stopped waiting for a talia thread",
        "Reading an issue",
        "mcp__harbour__schedule_task",
        "Reading a pull request",
    ] {
        assert!(shows(&runtime, words), "no line says {words:?}");
    }
    let elements = runtime.elements();
    let said = elements
        .iter()
        .filter_map(|one| one.text.as_deref())
        .filter(|words| words.contains("t3-code") || words.contains("T3"));
    assert_eq!(said.collect::<Vec<_>>(), Vec::<&str>::new());
    // Opened, a row still shows what it was called with and what it answered.
    let words = Some("Scheduled a task");
    let row = { elements.iter() }
        .find(|one| one.label.as_deref() == words || one.text.as_deref() == words)
        .map(|one| one.path.clone());
    runtime.click(&row.expect("the row of the schedule"));
    settle(&mut runtime);
    assert!(shows(&runtime, "say: Lamp checked."));
    assert!(shows(&runtime, "Scheduled for 07:00."));
}
