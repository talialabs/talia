//! Every program's logo is drawn in `agent_sign.rs`, where the account it stands for is known, so
//! that no place can show the plain agent's sign for an account it did not know.

use std::path::Path;

/// The places of the window that show the logo of a thread's, a model's or an account's program,
/// by the file that draws each.
const PLACES: &[(&str, &str)] = &[
    ("sidebar.rs", "a thread's row in the list"),
    ("glance_card_view.rs", "the card over a thread's row"),
    ("palette_view.rs", "a thread in the palette"),
    ("links_view.rs", "the card over a thread's name in a text"),
    ("linked_view/rows.rs", "a line of a linked thread"),
    ("choose.rs", "the model button, of one model and of several"),
    ("model_picker_view.rs", "the model picker and its rail"),
    ("mentions.rs", "a model in the message field's menu"),
    ("settings_page.rs", "a provider and a model in the settings"),
    ("providers_view.rs", "a provider that is added"),
    ("row_samples_view.rs", "the sample rows of the settings"),
    ("usage_view.rs", "the usage page"),
    ("usage_limits_view.rs", "the page of the limits"),
    (
        "subagent.rs",
        "a delegated task's line, its card and its bar",
    ),
    ("forks_view/subagents.rs", "the subagents list"),
    ("forks_view/side/agent.rs", "a subagent's tab"),
    ("forks_view/lineage.rs", "the lineage of a thread"),
    ("workflows_view/run.rs", "a workflow's agent"),
];

/// The only places that draw the plain agent's sign by hand, and how often: each says "an agent"
/// or "subagents" and no program's account.
const PLAIN_AGENT: &[(&str, usize)] = &[
    // A provider of the registry that has no icon of its own.
    ("acp_registry_view.rs", 1),
    // The count of the subagents that run.
    ("glance_view.rs", 1),
    // A subagent's tab among the tabs, where the web app has the sign of a conversation.
    ("tabs_view.rs", 1),
    // The empty subagents list.
    ("forks_view/subagents.rs", 1),
    // The menu's sign of a model, before its program is looked up.
    ("mentions.rs", 1),
    // The command "Subagents".
    ("palette_view.rs", 1),
    // The pill over the message field: "View all subagents", one that rests, and what a turn left.
    ("pill_view.rs", 3),
    // Which subagent asks.
    ("ask.rs", 1),
    // A subagent in the list of work.
    ("rows.rs", 1),
    // The page "Providers" in the settings' list of pages.
    ("settings_list_view.rs", 1),
    // The panel of the subagents and of a linked thread.
    ("surfaces.rs", 3),
    // "Subagent of" over a thread that an agent delegated.
    ("thread.rs", 1),
    // A step of a workflow whose thread is not on this machine.
    ("workflows_view/run.rs", 1),
];

/// Every source file, by its path below `src`, with its text.
fn sources(folder: &Path, below: &str, all: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(folder).expect("the sources") {
        let entry = entry.expect("an entry");
        let name = format!("{below}{}", entry.file_name().to_string_lossy());
        if entry.path().is_dir() {
            sources(&entry.path(), &format!("{name}/"), all);
        } else if name.ends_with(".rs") {
            let text = std::fs::read_to_string(entry.path()).expect("a source file");
            all.push((name, text));
        }
    }
}

#[test]
fn a_programs_logo_is_drawn_in_one_file_only() {
    let mut all = Vec::new();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    sources(&src, "", &mut all);
    all.sort();
    let mut plain = Vec::new();
    for (name, text) in all.iter().filter(|(name, _)| name != "agent_sign.rs") {
        assert!(
            !text.contains("icons::CLAUDE"),
            "{name} draws Claude's logo by hand: draw it with `agent_sign`"
        );
        let agents = text.matches("icons::AGENT").count();
        if agents > 0 {
            plain.push((name.as_str(), agents));
        }
    }
    let mut allowed = PLAIN_AGENT.to_vec();
    allowed.sort_unstable();
    assert_eq!(
        plain, allowed,
        "a thread's or an account's program is drawn with `agent_sign`"
    );
    for (name, place) in PLACES {
        let text = all.iter().find(|(file, _)| file == name);
        let draws = text.is_some_and(|(_, text)| text.contains("agent_sign::"));
        assert!(draws, "{place}: {name} does not draw it with `agent_sign`");
    }
}
