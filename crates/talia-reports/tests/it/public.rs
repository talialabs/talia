//! The exact text of a public issue, and what is held back.

use serde_json::{Map, Value, json};
use talia_reports::{Held, KINDS, PLACES, issue, page};

fn report(actual: &str) -> Map<String, Value> {
    let report = json!({
        "format": 1, "id": "one", "kind": "bug", "place": "conversation", "subject": null,
        "expected": "The view stays where I scrolled to.", "actual": actual,
        "steps": "1. Open a long thread.\n2. Scroll up while the agent writes.",
        "version": "0.1.0-rehearsal.10 (abcdef12)", "system": "linux x86_64",
        "agent": "claudeAgent",
    });
    match report {
        Value::Object(report) => report,
        _ => unreachable!("it is an object"),
    }
}

/// What the server knows is private. `Settings` is a plain word that somebody
/// called a project.
fn names() -> Vec<String> {
    [
        "Rocket Launchpad",
        "Quentin",
        "feat/secret-engine",
        "Café Lumière",
        "globex",
        "The Long Wait",
        "Settings",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[test]
fn an_issue_says_what_the_form_asks_and_nothing_else() {
    let made = issue(&report("The view jumps to the end at every new line."), &[]).unwrap();
    assert_eq!(
        made.title,
        "conversation: The view jumps to the end at every new line"
    );
    assert_eq!(
        made.body,
        "### Kind\n\nSomething is wrong\n\n### Where\n\nSomething else\n\n\
         ### Version\n\n0.1.0-rehearsal.10 (abcdef12), linux x86_64\n\n\
         ### What happens\n\n```text\nThe view jumps to the end at every new line.\n\n\
         What should have happened:\nThe view stays where I scrolled to.\n```\n\n\
         ### How to see it\n\n```text\n1. Open a long thread.\n2. Scroll up while the agent writes.\n```\n\n\
         ### Anything else\n\n```text\nKind: bug\nPlace: conversation\nAgent: claudeAgent\n```"
    );
}

/// The agent that repairs issues takes only what looks as if somebody filled in
/// the form on GitHub (`autofix/form.py`).
#[test]
fn every_issue_has_the_headings_and_choices_of_the_form() {
    let form = include_str!("../../../../.github/ISSUE_TEMPLATE/report.yml");
    let labels = form
        .lines()
        .filter_map(|it| it.strip_prefix("      label: "));
    let labels = labels.collect::<Vec<_>>();
    let choices = form.lines().filter_map(|it| {
        let list = it.strip_prefix("      options: [")?.strip_suffix(']')?;
        Some(list.split(", ").collect::<Vec<_>>())
    });
    let choices = choices.collect::<Vec<_>>();
    for kind in KINDS {
        for place in PLACES {
            let mut report = report("The view jumps.");
            for (key, value) in [("kind", *kind), ("place", *place), ("steps", "")] {
                report.insert(key.to_owned(), json!(value));
            }
            let body = issue(&report, &[]).unwrap().body;
            let parts = body.strip_prefix("### ").unwrap().split("\n\n### ");
            let parts = parts.map(|it| it.split_once("\n\n").unwrap());
            let (headings, values): (Vec<_>, Vec<_>) = parts.unzip();
            assert_eq!(headings, labels);
            assert!(choices[0].contains(&values[0]), "{}", values[0]);
            assert!(choices[1].contains(&values[1]), "{}", values[1]);
            assert!(values.iter().all(|it| !it.is_empty()));
        }
    }
}

/// The title is a whole sentence of the reporter's, or there is no issue.
#[test]
fn a_title_is_never_cut() {
    for (text, title) in [
        (
            "Now and then no picture comes for 20 seconds, then it says the page did not finish loading. The tab had crashed.",
            "Now and then no picture comes for 20 seconds, then it says the page did not finish loading",
        ),
        (
            "It waits 2.5 s\nfor nothing. Then it ends.",
            "It waits 2.5 s for nothing",
        ),
        (
            "Why does it wait? It has all it needs.",
            "Why does it wait?",
        ),
    ] {
        let made = issue(&report(text), &[]).unwrap();
        assert_eq!(made.title, format!("conversation: {title}"));
    }
    let long = format!(
        "The view jumps {}to the end. It is odd.",
        "again and ".repeat(9)
    );
    for text in [
        "The view jumps to the end",
        "Broken. The view jumps to the end.",
        long.as_str(),
    ] {
        assert_eq!(issue(&report(text), &[]), Err(Held::Untitled), "{text}");
    }
}

#[test]
fn a_fault_can_be_said_in_plain_words() {
    for text in [
        "A double click on Approve allowed both commands.",
        "At 12:30 the list was empty; after 2.5 s it came back (error 503).",
        "It doesn't open. I can't scroll, and the tab won't close!",
        "The tool t3_thread_send said the thread was not found, 3 of 4 times.",
        "Codex waits for an answer, but talia shows no question.",
        "The re-opened tab was blank at 40% zoom for 300ms.",
        "The page flickers when Chrome is resized.",
        "The page keeps the old look until talia is started again, as on other computers.",
        "If I locked a worktree myself, it says so and leaves it alone.",
    ] {
        assert_eq!(issue(&report(text), &names()).err(), None, "{text}");
    }
}

#[test]
fn a_known_name_is_held_back_however_it_is_written() {
    for text in [
        "The project rocket launchpad was gone.",
        "The project rocket-launchpad was gone.",
        "The project rocket_launchpad was gone.",
        "It opened RocketLaunchpadTwo instead.",
        "The project Rocket\nLaunchpad was gone.",
        "The project rocket%20launchpad was gone.",
        "The project cafe lumiere was gone.",
        "The project Cafe\u{301} Lumie\u{300}re was gone.",
        "Quentin saw an empty list.",
        "The app quentin_app was gone.",
        "The branch secret-engine was gone.",
        "It asked invoices.globex.com/secret-plan first.",
        "The thread the long wait was gone.",
        // Plain words alone, but the name of a project.
        "It opened the settings twice.",
        "It said [redacted] was gone.",
        "It wrote to jane@hooli.example twice.",
        "The password is hunter2 there.",
        "It sent Bearer abcDEF123456 there.",
        "The app src\\hooli\\plans.txt was gone.",
    ] {
        assert_eq!(issue(&report(text), &names()), Err(Held::Private), "{text}");
    }
}

/// No name is known here: each of these is held back for a word that is not
/// plain, and the answer says which.
#[test]
fn what_is_not_plain_is_held_back() {
    for (text, word) in [
        ("The client hooli was gone.", "hooli"),
        ("It lost hooli/invoices again.", "hooli/invoices"),
        ("It lost clients/hooli.csv again.", "clients/hooli.csv"),
        ("Then Fogg could not open it.", "Fogg"),
        // A plain word with a capital in a sentence is somebody's name.
        ("The project Bright was gone.", "Bright"),
        ("Mark saw an empty list.", "Mark"),
        ("It asked @jane for a review.", "@jane"),
        ("It opened ~plans again.", "~plans"),
        ("The thread “Bright” was gone.", "“Bright”"),
        ("It said \"wrong\" and ended.", "\"wrong\""),
        ("It ran `make` and ended.", "`make`"),
        ("It said <b> in the list.", "<b>"),
        ("The number 4711815 was missing.", "4711815"),
        ("It called 555 0134 again.", "0134"),
        ("It asked 17.23.4.5 first.", "17.23.4.5"),
        ("It lost 100%25 of the text.", "100%25"),
        ("It showed R&eacute;my instead.", "R&eacute;my"),
        (r"It showed \u0051uentin instead.", r"\u0051uentin"),
        ("It showed cXVlbnRpbg there.", "cXVlbnRpbg"),
        ("It showed Rémy instead.", "Rémy"),
        // A letter that only looks like one of ours.
        ("It lost the p\u{430}ge again.", "p\u{430}ge"),
        ("It lost the\u{200b}page again.", "the\u{200b}page"),
        ("It lost the\tpage again.", "the\tpage"),
        ("The password was wrong.", "password"),
        ("It lost one-two-three-four again.", "one-two-three-four"),
    ] {
        let held = issue(&report(text), &[]);
        match held {
            // One of the patterns for addresses found it first.
            Err(Held::Private) => {}
            Err(Held::Doubtful(words)) => assert_eq!(words, [word], "{text}"),
            other => panic!("{text}: {other:?}"),
        }
    }
}

/// A phone, a card or an address in groups, whatever is between them.
#[test]
fn numbers_in_a_row_are_held_back_over_dashes_and_lines() {
    for text in [
        "It called 555 - 123 - 4567 again.",
        "It showed 4111 - 1111 - 1111 - 1111 there.",
        "It showed this:\n4111\n1111\n1111\n1111",
        "It showed this:\n4111 -\n1111",
        "It showed this:\n\n4111\n\n1111",
        "It showed this:\n12. 34. 56.",
        "It called ( 555 ) ... 0134 again.",
        "It called 555 x 0134 again.",
    ] {
        let held = issue(&report(text), &[]);
        assert!(
            matches!(held, Err(Held::Doubtful(_) | Held::Private)),
            "{text}: {held:?}"
        );
    }
    for text in [
        "Steps:\n1. Wait until 20.\n2. Open it again.\n3. 5 tabs are open.",
        "It took 20 s - after 3 tries - to end.",
    ] {
        let mut report = report("The view jumps.");
        report.insert("steps".to_owned(), json!(text));
        let held = issue(&report, &[]).err();
        // Two numbers beside each other are one too many, also where they mean nothing.
        let expected = text
            .contains("3. 5")
            .then(|| Held::Doubtful(vec!["5".to_owned()]));
        assert_eq!(held, expected, "{text}");
    }
}

/// Also of a project that was deleted, whose address nobody knows any more, and
/// where every part of it is a plain word.
#[test]
fn an_address_of_a_repository_is_held_back_without_being_known() {
    for address in [
        "north/window",
        "github.com/north/window",
        "https://github.com/north/window",
        "https://github.com/north/window/issues/3",
        "git@github.com:north/window.git",
        "ssh://git@code.example/north/window",
        "north/window#3",
        "(north/window)",
    ] {
        let text = format!("The project {address} was gone.");
        let held = issue(&report(&text), &[]);
        assert!(
            matches!(held, Err(Held::Doubtful(_) | Held::Private)),
            "{text}: {held:?}"
        );
    }
}

/// Any program of the user can write a file into the folder.
#[test]
fn a_field_that_is_not_one_of_ours_is_held_back() {
    for (key, value) in [
        ("kind", "hooli"),
        ("place", "the hooli office"),
        ("subject", "rocket launchpad of quentin"),
        ("agent", "hooli helper"),
        ("version", "0.1.0-hooli"),
        ("version", "hooli"),
        ("version", "0.1.0 (hooli)"),
        ("system", "linux hooli"),
        ("system", "hooli"),
    ] {
        let mut report = report("The view jumps.");
        report.insert(key.to_owned(), json!(value));
        assert_eq!(issue(&report, &[]), Err(Held::Foreign), "{key}: {value}");
    }
    for key in ["expected", "steps"] {
        let mut report = report("The view jumps.");
        report.insert(key.to_owned(), json!("It lost hooli again."));
        assert!(
            matches!(issue(&report, &[]), Err(Held::Doubtful(_))),
            "{key}"
        );
    }
}

#[test]
fn the_page_on_github_has_the_same_text() {
    let made = issue(&report("The view jumps (and stays there)."), &[]).unwrap();
    let address = page(&made);
    let start = "https://github.com/talialabs/talia/issues/new?title=conversation%3A%20The%20view%20jumps%20%28and%20stays%20there%29&body=%23%23%23%20Kind";
    assert!(address.starts_with(start), "{address}");
    assert!(address.contains("%28abcdef12%29%2C%20linux%20x86_64%0A%0A%23%23%23%20What%20happens"));
}
