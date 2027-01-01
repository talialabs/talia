//! The scales and roles of the design system (`docs/design/design-system.md`): how much of them each
//! file may still write out by hand. The sources are read.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::parts_only::{BUTTONS, MENUS};
use crate::wake_keys::sources;

/// Fewer is never red, so that changes which never met do not break each other; `scripts/by-hand`
/// lowers the numbers.
const LIST: &str = include_str!("by_hand.txt");

/// What a list says: how many of a kind a file may have, by the file and the kind. The name of a file
/// stands alone, and further in under it `kind number`. So a line that nobody changes is always
/// between two files, and git puts changes of both together. Behind the number it may say why what is
/// left stays.
pub fn listed(list: &str) -> BTreeMap<(&str, &str), usize> {
    let mut all = BTreeMap::new();
    let mut name = None;
    for line in list.lines() {
        let Some(number) = line.strip_prefix("  ") else {
            name = Some(line);
            continue;
        };
        let (kind, most) = number.split_once(' ').expect("a kind and its number");
        let most = most.split(' ').next().unwrap_or(most);
        let name = name.expect("the name of a file before its numbers");
        let before = all.insert((name, kind), most.parse().expect("a number"));
        assert!(before.is_none(), "{name} has two numbers for {kind}");
    }
    all
}

/// Its name, how it is counted in a source without its white space, and what to take instead.
type Kind = (&'static str, fn(&str) -> usize, &'static str);

/// What is counted, in a source without its white space, and what to take instead.
/// `scripts/by-hand` counts the same. Buttons and menus have lists of their own (`parts_only.rs`).
const KINDS: &[Kind] = &[
    (
        "corner",
        corners,
        "take the corner by what has it, of talia_native_parts::values (CARD, CONTROL, BADGE ...). \
         A dot is `size / 2.0`",
    ),
    (
        "badge",
        |text| text.matches(".radius(values::BADGE)").count(),
        "take talia_native_parts::badge, or ::keys if it is a key",
    ),
    (
        "keys",
        |text| text.matches(".radius(values::KBD)").count(),
        "take talia_native_parts::keys",
    ),
    (
        "words",
        |text| after(text, "TextStyle::new(", starts_with_digit),
        "take a style of look.rs (BODY, TITLE, SMALL, TINY ...)",
    ),
    (
        "colour",
        colours,
        "take a colour of `Look`, which follows light, dark and themes",
    ),
    (
        "dialog",
        |text| {
            text.matches(".role(\"dialog\")").count()
                + text.matches(".role(\"alertdialog\")").count()
                + text.matches("{\"dialog\"}").count()
                + text.matches("{\"alertdialog\"}").count()
        },
        "take Dialog or Question of talia_native_parts::dialog",
    ),
    (
        "choice",
        choices,
        "take Segmented or Chips of talia_native_parts::choices, or ChoiceCard of \
         talia_native_parts::choice_card",
    ),
    (
        "small",
        |text| text.matches("Size::Micro").count(),
        "take Size::Compact. Words of 11 points in a button are for a line of text and a toolbar: where \
         it is one, add it to by_hand.txt with the reason in the pull request",
    ),
    (
        "between",
        |text| text.matches("Size::Xs").count(),
        "take Size::Compact. A button of 24 is for a dense line and a toolbar whose neighbours are not \
         higher: where it is one, add it to by_hand.txt with the reason in the pull request",
    ),
    (
        "row",
        row_looks,
        "what can be done with a row of the settings, or with a group beside its heading, is grey and \
         of one size: take row_button of settings_page.rs, or row_action of \
         talia_native_parts::group. For the main button of a dialog or a form in the same file add to \
         by_hand.txt, with the reason in the pull request",
    ),
];

/// How often `word` comes with something behind it that `counts`.
fn after(text: &str, word: &str, counts: impl Fn(&str) -> bool) -> usize {
    text.split(word).skip(1).filter(|rest| counts(rest)).count()
}

fn starts_with_digit(rest: &str) -> bool {
    rest.starts_with(|one: char| one.is_ascii_digit())
}

/// Whether it is a number alone, and not nought: one that is reckoned with is not typed.
fn is_typed(number: &str) -> bool {
    number.parse::<f32>().is_ok_and(|number| number != 0.0)
}

fn corners(text: &str) -> usize {
    let one = |rest: &str| rest.split(')').next().is_some_and(is_typed);
    let any = |rest: &str| {
        let four = rest.split(']').next().unwrap_or(rest);
        four.split(',').any(is_typed)
    };
    after(text, ".radius(", one)
        + after(text, ".clip_rounded(", one)
        + after(text, ".corners([", any)
}

fn colours(text: &str) -> usize {
    let six =
        |rest: &str| rest.len() >= 6 && rest.bytes().take(6).all(|one| one.is_ascii_hexdigit());
    after(text, "\"#", six)
        + after(text, "Color::BLACK.alpha(", starts_with_digit)
        + after(text, "Color::WHITE.alpha(", starts_with_digit)
}

/// In a file of the settings, which one knows by what it takes from there: the looks that no button of
/// a row has, and the buttons that name none and so are black.
fn row_looks(text: &str) -> usize {
    let settings = ["settings_page::", "row_action", "Group::new("];
    if !settings.iter().any(|one| text.contains(one)) {
        return 0;
    }
    let named = text.replace("badge::Variant::", "");
    let looks = ["Outline", "Ghost", "GhostMuted", "Default", "Contrast"];
    let other = after(&named, "Variant::", |rest| {
        let word = rest.split(|one: char| !one.is_alphanumeric()).next();
        word.is_some_and(|word| looks.contains(&word))
    });
    let black = after(text, "Button::new(", |rest| {
        let chain = rest.split(".build(").next().unwrap_or(rest);
        !chain.contains(".variant(")
    });
    let black = black
        - after(text, "IconButton::new(", |rest| {
            let chain = rest.split(".build(").next().unwrap_or(rest);
            !chain.contains(".variant(")
        });
    other + black + after(text, "Size::Xs", |_| true)
}

/// Radios, and buttons by hand that say whether they are on.
fn choices(text: &str) -> usize {
    let stays = |rest: &str| {
        let own = rest.split(".child").next().unwrap_or(rest);
        own.split(';')
            .next()
            .is_some_and(|own| own.contains(".checked("))
    };
    text.matches(".role(\"radio\")").count()
        + text.matches(".role(\"radiogroup\")").count()
        + text.matches("{\"radio\"}").count()
        + after(text, ".role(\"button\")", stays)
}

/// The colours are made there, and the scenes are invented data.
fn is_free(kind: &str, name: &str) -> bool {
    name.ends_with("_scenes.rs") || (kind == "colour" && name == "look.rs")
}

#[test]
fn a_number_may_be_followed_by_why_it_stays() {
    let all = listed("one.rs\n  dialog 2 it stands beside the page\ntwo.rs\n  corner 1\n");
    assert_eq!(all[&("one.rs", "dialog")], 2);
    assert_eq!(all[&("two.rs", "corner")], 1);
}

#[test]
fn what_is_counted() {
    let of = |kind: &str, text: &str| {
        let (_, count, _) = KINDS.iter().find(|one| one.0 == kind).expect("a kind");
        count(text)
    };
    assert_eq!(of("corner", "a.radius(8.0).clip_rounded(12.0)"), 2);
    assert_eq!(of("corner", "a.radius(values::CARD).radius(high/2.0)"), 0);
    assert_eq!(
        of("corner", "a.radius(6.0/2.0).radius(2.0*k).radius(0.0)"),
        0
    );
    assert_eq!(of("corner", "a.corners([0.0,12.0,12.0,0.0])"), 1);
    assert_eq!(of("corner", "a.corners([ROUND,round,0.0,4.0*k])"), 0);
    assert_eq!(
        of("badge", "a.radius(values::BADGE).radius(values::CARD)"),
        1
    );
    assert_eq!(of("keys", "a.radius(values::KBD).radius(values::BADGE)"), 1);
    assert_eq!(of("words", "TextStyle::new(11.0,500.0)"), 1);
    assert_eq!(of("words", "TextStyle::new(values::TEXT_META,500.0)"), 0);
    assert_eq!(of("colour", "hex(\"#ff0000\");Color::BLACK.alpha(0.35)"), 2);
    assert_eq!(
        of("colour", "\"#12\";\"#general\";Color::BLACK.alpha(ink)"),
        0
    );
    assert_eq!(of("dialog", ".role(\"dialog\")if ask{\"alertdialog\"}"), 2);
    assert_eq!(of("choice", ".role(\"radiogroup\").role(\"radio\")"), 2);
    assert_eq!(of("choice", ".role(\"button\").label(x).checked(on)"), 1);
    assert_eq!(of("choice", ".role(\"button\").child(a.checked(on))"), 0);
    assert_eq!(of("choice", ".role(\"button\");b.checked(on)"), 0);
    let page = "usecrate::settings_page::card;";
    let row = |text: &str| of("row", &format!("{page}{text}"));
    assert_eq!(row("Button::new(a).variant(Variant::Ghost).build(x)"), 1);
    assert_eq!(
        row("Button::new(a).variant(Variant::Outline).size(Size::Xs).build(x)"),
        2
    );
    assert_eq!(row("button(look,a,b,ButtonVariant::Contrast,off,press)"), 1);
    assert_eq!(
        row("Button::new(a).build(x).b(Button::new(c).variant(v).build(x))"),
        1
    );
    assert_eq!(row("IconButton::new(a).build(x)"), 0);
    assert_eq!(
        row("row_action(a).variant(Variant::DestructiveOutline).build(x)"),
        0
    );
    assert_eq!(row("badge::Variant::Outline;Square::Xs"), 0);
    assert_eq!(
        of("row", "Button::new(a).variant(Variant::Ghost).build(x)"),
        0
    );
    assert_eq!(of("small", "a.size(Size::Micro).size(Square::Micro)"), 1);
    assert_eq!(of("between", "a.size(Size::Xs).size(Square::Xs)"), 1);
}

#[test]
fn every_file_in_a_list_is_there_once() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    for list in [LIST, BUTTONS, MENUS] {
        let mut names: Vec<_> = { list.lines() }
            .filter(|line| !line.starts_with(' '))
            .collect();
        names.sort_unstable();
        let twice = names.windows(2).find(|two| two[0] == two[1]);
        assert_eq!(twice, None, "run scripts/by-hand");
        let gone = names.iter().find(|name| !folder.join(name).is_file());
        assert_eq!(gone, None, "a renamed file takes its name there with it");
    }
}

#[test]
fn no_file_writes_more_out_by_hand_than_before() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let listed = listed(LIST);
    let mut wrong = String::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        let text: String = text.split_whitespace().collect();
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        for &(kind, count, instead) in KINDS {
            if is_free(kind, &name) {
                continue;
            }
            let now = count(&text);
            let before = listed.get(&(name.as_str(), kind)).copied().unwrap_or(0);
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
