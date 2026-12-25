use talia_prims::DateTimeUtc;
use talia_reports::{BOXED_PER_DAY, Checked, Folder, Issue, check};

/// What the app makes of an agent's answer (`report_box.rs` in `native`), and
/// `autofix/test_autofix.py` reads it with the form's own reader.
const MADE: &str = include_str!("../../../../autofix/testdata/report-box.md");
const NOW: i64 = 1_767_323_045_006;

fn checked(title: &str, body: &str) -> Checked {
    let issue = Issue {
        title: title.to_owned(),
        body: body.to_owned(),
    };
    check(&issue, &["Rocket Launchpad".to_owned(), "Ada".to_owned()])
}

fn saying(words: &str) -> Checked {
    checked(
        "The button stays grey",
        &MADE.replace("It should turn dark", words),
    )
}

#[test]
fn what_the_app_makes_can_be_filed() {
    let found = checked("The send button stays grey", MADE);
    assert_eq!((found.stops(), found.private), (None, vec![]));
}

#[test]
fn what_is_private_is_named_as_it_stands_there_and_stops_it() {
    for (words, private) in [
        ("Write to ada@hooli.example for it", "ada@hooli.example"),
        ("In rocketLaunchpad it turns dark", "rocketLaunchpad"),
        (
            "In R0cket or RocketLaunchpad it turns dark",
            "RocketLaunchpad",
        ),
        ("As Ada says it turns dark", "Ada"),
        (
            "With ghp_0123456789abcdefghijABCDEF it turns dark",
            "ghp_0123456789abcdefghijABCDEF",
        ),
        (
            "See https://hooli.example/a?b=c for it",
            "https://hooli.example/a?b=c",
        ),
        ("The host is 192.168.4.7 there", "192.168.4.7"),
        ("Ask @somebody of them", "@somebody"),
    ] {
        let found = saying(words);
        assert!(
            found.private.iter().any(|one| one == private),
            "{words}: {found:?}"
        );
        assert!(found.stops().is_some());
        assert!(saying("It turns dark").stops().is_none());
    }
    // The rest of a path's line goes with it, and the line stands in the text.
    let found = saying("It is in /Users/someone/secret plans/x");
    assert!(
        found.private[0].starts_with("/Users/someone/secret plans/x"),
        "{found:?}"
    );
    assert!(
        MADE.replace(
            "It should turn dark",
            "It is in /Users/someone/secret plans/x"
        )
        .contains(&found.private[0])
    );
    let found = checked("Ada sees a grey button", MADE);
    assert_eq!(found.private, ["Ada"]);
}

#[test]
fn a_word_that_may_be_a_name_is_shown_and_stops_nothing() {
    let found = saying("Then Zorblatt turns dark");
    assert!(
        found.doubtful.iter().any(|it| it == "Zorblatt"),
        "{found:?}"
    );
    assert_eq!(found.stops(), None);
}

#[test]
fn what_the_reader_of_the_form_refuses_is_said() {
    let without = |from: &str, to: &str| checked("A title", &MADE.replace(from, to)).problem;
    assert_eq!(checked("A title", MADE).problem, None);
    for (from, to) in [
        ("### Where", "### Place"),
        ("### Kind", "Kind"),
        ("Something is wrong", "Something"),
        ("Mac app", "Phone"),
        ("macos aarch64", "macos/aarch64"),
        (
            "1. Open a thread.\n2. Paste a picture and write nothing.",
            "",
        ),
        (
            "1. Open a thread.\n2. Paste a picture and write nothing.",
            "<!-- 1 -->",
        ),
        ("1. Open", &"a ".repeat(1600)),
        (
            "### Anything else\n\nA thread was in front, beside a terminal.",
            "",
        ),
    ] {
        assert!(without(from, to).is_some(), "{from} -> {to:.20}");
    }
    // Nothing else to say is fine.
    assert_eq!(
        without("A thread was in front, beside a terminal.", ""),
        None
    );
    for title in ["", "  ", &"a".repeat(101)] {
        assert!(checked(title, MADE).problem.is_some(), "{title:.20}");
    }
}

#[test]
fn an_issue_of_the_box_is_filed_once() {
    let place = tempfile::tempdir().unwrap();
    let folder = Folder::of(place.path());
    let now = DateTimeUtc::from_millis(NOW).unwrap();
    assert!(folder.boxed("one").unwrap().is_none());
    assert!(folder.begin_box("../one", now).is_err());
    folder.begin_box("one", now).unwrap();
    // It may have arrived: nobody knows until the address is here.
    assert!(folder.begin_box("one", now).is_err());
    folder
        .end_box("one", Some("https://github.example/1"))
        .unwrap();
    assert_eq!(
        folder.boxed("one").unwrap().unwrap()["issue"],
        "https://github.example/1"
    );
    assert!(
        folder
            .begin_box("one", now)
            .unwrap_err()
            .to_string()
            .contains("on GitHub already")
    );
    // GitHub did not take it: it may be sent again.
    folder.begin_box("two", now).unwrap();
    folder.end_box("two", None).unwrap();
    folder.begin_box("two", now).unwrap();
    // The reports of the settings are others.
    assert!(folder.list().unwrap().reports.is_empty());
    for number in 2..BOXED_PER_DAY {
        folder.begin_box(&format!("more-{number}"), now).unwrap();
    }
    assert!(folder.begin_box("late", now).is_err());
    let tomorrow = now.checked_add_millis(25 * 3_600_000).unwrap();
    folder.begin_box("late", tomorrow).unwrap();
}
