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

/// The fixer's reader has the same list, and knows it after the issue is
/// public.
const FORM: &str = include_str!("../../../../autofix/form.py");

/// The first and last of each group in `HIDDEN` of `form.py`.
fn hidden() -> Vec<(char, char)> {
    let line = { FORM.lines() }.find_map(|line| line.strip_prefix("HIDDEN = re.compile(\"["));
    let mut rest = line.unwrap().strip_suffix("]\")").unwrap();
    let mut groups = Vec::new();
    let letter = |rest: &mut &str| {
        let digits = if rest.starts_with("\\U") { 8 } else { 4 };
        let (code, left) = rest[2..].split_at(digits);
        *rest = left;
        char::from_u32(u32::from_str_radix(code, 16).unwrap()).unwrap()
    };
    while !rest.is_empty() {
        let first = letter(&mut rest);
        let last = match rest.strip_prefix('-') {
            None => first,
            Some(left) => {
                rest = left;
                letter(&mut rest)
            }
        };
        groups.push((first, last));
    }
    groups
}

#[test]
fn what_nobody_sees_is_not_filed() {
    let groups = hidden();
    assert!(groups.len() >= 9, "{groups:?}");
    let ends = groups.iter().flat_map(|(first, last)| [*first, *last]);
    for unseen in ends.chain("\u{0}\u{7}\u{b}\u{1b}\u{7f}\u{85}\u{e0041}".chars()) {
        let words = format!("It should{unseen} turn dark");
        assert!(saying(&words).stops().is_some(), "{unseen:?} in the text");
        let title = format!("The button{unseen} stays grey");
        assert!(checked(&title, MADE).stops().is_some(), "{unseen:?}");
        let version = MADE.replace("macos", &format!("mac{unseen}os"));
        assert!(checked("The button stays grey", &version).stops().is_some());
    }
    // Both read the same characters, group by group.
    for code in 0..=0xe_1000_u32 {
        let Some(c) = char::from_u32(code).filter(|c| !c.is_control()) else {
            continue;
        };
        let listed = groups
            .iter()
            .any(|(first, last)| (*first..=*last).contains(&c));
        assert_eq!(talia_reports::is_unseen(c), listed, "U+{code:04X}");
    }
    assert!(saying("It should\n\tturn dark").stops().is_none());
}

#[test]
fn an_unseen_character_hides_nothing_from_the_patterns() {
    for (words, private) in [
        (
            "With ghp_0123456789\u{200b}abcdefghijABCDEF it",
            "ghp_0123456789abcdefghijABCDEF",
        ),
        (
            "Write to ada\u{2060}@hooli.example for it",
            "ada@hooli.example",
        ),
        ("In Rocket Laun\u{ad}chpad it turns", "Rocket Launchpad"),
    ] {
        let found = saying(words);
        assert!(found.private.iter().any(|one| one == private), "{found:?}");
    }
}

#[test]
fn the_version_is_looked_at_as_the_rest() {
    let with = |version: &str| {
        let at = "### Version\n\n";
        let (before, after) = MADE.split_once(at).unwrap();
        let (_, after) = after.split_once('\n').unwrap();
        checked(
            "The button stays grey",
            &format!("{before}{at}{version}\n{after}"),
        )
    };
    for version in [
        "app 0.1.0-rehearsal.24, server 0.1.0-rehearsal.24 (3f2a9c1d), macos aarch64",
        "app built from source, server 0.0.28-nightly.20251201.123 (3f2a9c1d+), linux x86_64",
        "0.1.0",
        "unknown",
    ] {
        let found = with(version);
        assert_eq!((found.stops(), found.private), (None, vec![]), "{version}");
    }
    for version in [
        "ghp_0123456789abcdefghijABCDEF",
        "app 0.1.0 of Ada",
        "app of hooli.dev",
        "app 192.168.4.7",
    ] {
        assert!(!with(version).private.is_empty(), "{version}");
    }
}

/// talia itself gives that title to the project of threads without one.
#[test]
fn no_project_is_nobodys_name() {
    let issue = Issue {
        title: "A thread with no project does not open".to_owned(),
        body: MADE.to_owned(),
    };
    let names = [
        "No project".to_owned(),
        "/home/ada/.talia/scratch".to_owned(),
    ];
    assert_eq!(check(&issue, &names).stops(), None);
}

/// Each letter that is typed asks, on a server with thousands of threads.
#[test]
fn a_long_text_is_looked_at_soon_with_many_names() {
    let names: Vec<String> = (0..5000)
        .map(|at| format!("Orbital plan {at} of Zed"))
        .collect();
    let line = "It should turn dark when a word is in the message field. ";
    let issue = Issue {
        title: "The button stays grey".to_owned(),
        body: MADE.replace(
            "It should turn dark",
            &format!("{}orbitalplan17ofzed", line.repeat(45)),
        ),
    };
    let began = std::time::Instant::now();
    let found = check(&issue, &names);
    assert_eq!(found.private, ["orbitalplan17ofzed"]);
    assert!(began.elapsed().as_secs() < 5, "{:?}", began.elapsed());
}
