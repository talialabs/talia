//! The scales and roles of the design system (`docs/design/design-system.md`): how much of them each
//! file may still write out by hand. The sources are read.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::wake_keys::sources;

/// `kind file count`. Fewer is never red, so that changes which never met do not break each other;
/// `scripts/by-hand` lowers the numbers.
const LIST: &str = include_str!("by_hand.txt");

/// What is counted, in a source without its white space, and what to take instead.
/// `scripts/by-hand` has the same words. Buttons and menus have lists of their own.
const KINDS: &[(&str, &[&str], Next, &str)] = &[
    (
        "corner",
        &[".radius(", ".clip_rounded(", ".corners(["],
        Next::Digit,
        "take the corner by what has it, of talia_native_parts::values (CARD, CONTROL, BADGE ...). \
         A dot is `size / 2.0`",
    ),
    (
        "words",
        &["TextStyle::new("],
        Next::Digit,
        "take a style of look.rs (BODY, TITLE, SMALL, TINY ...)",
    ),
    (
        "colour",
        &["\"#", "Color::BLACK.alpha(", "Color::WHITE.alpha("],
        Next::Colour,
        "take a colour of `Look`, which follows light, dark and themes",
    ),
    (
        "dialog",
        &[
            ".role(\"dialog\")",
            ".role(\"alertdialog\")",
            "{\"dialog\"}",
            "{\"alertdialog\"}",
        ],
        Next::Any,
        "take the shared dialog of talia_native_parts, once it is there",
    ),
    (
        "choice",
        &[".role(\"radio\")", ".role(\"radiogroup\")", "{\"radio\"}"],
        Next::Any,
        "one of a few has no part yet: take one that is there (docs/design/design-system.md)",
    ),
];

/// What has to come after the words for them to count.
#[derive(Clone, Copy)]
enum Next {
    Any,
    /// A number that is typed.
    Digit,
    /// A number, or the six digits of a colour.
    Colour,
}

fn count(text: &str, words: &[&str], next: Next) -> usize {
    let counts = |word: &str, rest: &str| match next {
        Next::Any => true,
        Next::Colour if word == "\"#" => {
            rest.len() >= 6 && rest.bytes().take(6).all(|one| one.is_ascii_hexdigit())
        }
        Next::Digit | Next::Colour => rest.starts_with(|one: char| one.is_ascii_digit()),
    };
    words
        .iter()
        .map(|word| {
            let after = text.split(word).skip(1);
            after.filter(|rest| counts(word, rest)).count()
        })
        .sum()
}

/// The colours are made there, and the scenes are invented data.
fn is_free(kind: &str, name: &str) -> bool {
    name.ends_with("_scenes.rs") || (kind == "colour" && name == "look.rs")
}

#[test]
fn what_is_counted() {
    let of = |kind: &str, text: &str| {
        let (_, words, next, _) = KINDS.iter().find(|one| one.0 == kind).expect("a kind");
        count(text, words, *next)
    };
    assert_eq!(of("corner", "a.radius(8.0).clip_rounded(12.0)"), 2);
    assert_eq!(of("corner", "a.radius(values::CARD).radius(high/2.0)"), 0);
    assert_eq!(of("words", "TextStyle::new(11.0,500.0)"), 1);
    assert_eq!(of("words", "TextStyle::new(values::TEXT_META,500.0)"), 0);
    assert_eq!(of("colour", "hex(\"#ff0000\");Color::BLACK.alpha(0.35)"), 2);
    assert_eq!(
        of("colour", "\"#12\";\"#general\";Color::BLACK.alpha(ink)"),
        0
    );
    assert_eq!(of("dialog", ".role(\"dialog\")if ask{\"alertdialog\"}"), 2);
    assert_eq!(of("choice", ".role(\"radiogroup\").role(\"radio\")"), 2);
}

#[test]
fn no_file_writes_more_out_by_hand_than_before() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let listed: BTreeMap<(&str, &str), usize> = LIST
        .lines()
        .map(|line| {
            let mut words = line.split(' ');
            let mut next = || words.next().expect("a kind, a file and its number");
            let (kind, name, most) = (next(), next(), next());
            ((kind, name), most.parse().expect("a number"))
        })
        .collect();
    let mut wrong = String::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let text: String = text.split_whitespace().collect();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        for &(kind, words, next, instead) in KINDS {
            if is_free(kind, &name) {
                continue;
            }
            let now = count(&text, words, next);
            let before = listed.get(&(kind, name.as_str())).copied().unwrap_or(0);
            if now > before {
                writeln!(wrong, "{name}: {kind} {now}, {before} before: {instead}")
                    .expect("a line");
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "more by hand than before (a file that was renamed or split takes its numbers with it, in \
         tests/it/by_hand.txt):\n{wrong}"
    );
}
