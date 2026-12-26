//! Two pull requests' pages on the window: what is written in a field of one is that one's, also
//! when a field of the other had the caret before.

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::pull_code::Tab;
use talia_native::app::pull_edit::Part;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, PaneId, Server};
use talia_native::pull_code_scenes::{self, comment_on};
use talia_native::pull_review_scenes::{edit_detail, talk_activity};
use talia_native::{comment_help_scenes, host_with, issues_scenes, pull_head_scenes, scenes};
use talia_native_client::tabs::Where;
use talia_native_client::{Action, Store};

use crate::panes::both;
use crate::{scene_folder, scene_in, settle};

/// Room for two whole pages beside each other.
const ROOM: (f32, f32) = (2800.0, 2400.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    /// The comment under the conversation.
    Comment,
    Reply,
    /// A comment that is rewritten.
    Rewrite,
    /// The words written over a comment that was deleted meanwhile.
    Gone,
    Title,
    Description,
    /// A remark on a line of the diff.
    Line,
}

const FIELDS: [Field; 7] = [
    Field::Comment,
    Field::Reply,
    Field::Rewrite,
    Field::Gone,
    Field::Title,
    Field::Description,
    Field::Line,
];

impl Field {
    const fn key(self) -> &'static str {
        match self {
            Self::Comment => "pull-draft",
            Self::Reply => "pull-reply",
            Self::Rewrite => "pull-comment-edit",
            Self::Gone => "pull-comment-gone-field",
            Self::Title => "pull-title-field",
            Self::Description => "pull-body-field",
            Self::Line => "pull-line-comment",
        }
    }

    fn text(self, main: &Main) -> String {
        let text = match self {
            Self::Comment => Some(main.pull_draft()),
            Self::Reply => Some(main.pull_reply()),
            Self::Rewrite => main.pull_rewriting().map(|(_, text)| text),
            Self::Gone => main.pull_rewrite_gone().map(|(_, text)| text),
            Self::Title => main.pull_field(Part::Title),
            Self::Description => main.pull_field(Part::Body),
            Self::Line => main.pull_writing().map(|writing| &writing.text),
        };
        text.expect("the field is open").text.to_string()
    }

    fn open(self, main: &mut Main) {
        match self {
            Self::Comment => {}
            Self::Reply => main.toggle_pull_reply("t1"),
            Self::Rewrite => main.rewrite_pull_comment("c1", "Seen again tonight."),
            Self::Gone => {
                main.rewrite_pull_comment("c1", "Seen again tonight.");
                let mut without = talk_activity();
                let comments = without["comments"].as_array_mut();
                comments.expect("comments").remove(0);
                read(main, without);
            }
            Self::Title => main.edit_pull(Part::Title),
            Self::Description => main.edit_pull(Part::Body),
            Self::Line => {
                main.choose_pull_tab(Tab::Code);
                pull_code_scenes::answer(main);
                comment_on(main, 2, 2, "");
            }
        }
    }
}

/// One where everything can be written.
fn detail() -> Value {
    let mut detail = edit_detail();
    detail["headSha"] = "abc1234".into();
    detail["capabilities"]["diff"] = true.into();
    detail["capabilities"]["review"]["inlineComment"] = true.into();
    detail["capabilities"]["review"]["rangeComment"] = true.into();
    detail["capabilities"]["mentions"] = true.into();
    detail["capabilities"]["referenceSigils"] = json!(["#", "!"]);
    detail
}

/// Opens it for the pane's thread, and says in which pane it is.
fn show(main: &mut Main, number: u64) -> PaneId {
    main.keep_preference("diffFilesCollapsed", false.into());
    main.open_surface(Surface::PullRequest {
        project: Some("p1".into()),
        host: Some("github.com".into()),
        repository: "Harbour/Lighthouse".into(),
        number,
    });
    // The side panel is of one thread alone; among the tabs both are in sight.
    let panel = main.layout().and_then(|layout| layout.panel());
    let shown = panel.and_then(|panel| panel.active.clone());
    if let Some(shown) = shown {
        main.move_windows(&[shown], Where::Tabs);
    }
    let this = |main: &Main| {
        let shown = main.surface();
        matches!(shown, Some(Surface::PullRequest { number: one, .. }) if *one == number)
    };
    let mut panes = main.panes().into_iter();
    let pane = panes.find(|pane| main.with_pane(*pane, this) == Some(true));
    let pane = pane.expect("a pane with it");
    main.in_pane(pane, |main| read(main, talk_activity()));
    pane
}

/// The page reads itself again and hears this.
fn read(main: &mut Main, activity: Value) {
    main.refresh_pull();
    for (method, answer) in [
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.detail", detail()),
        ("pullRequests.activity", activity),
    ] {
        issues_scenes::answer(main, method, Ok(answer));
    }
}

/// Does something in a pane, whichever server it is of.
fn there<T>(runtime: &mut Runtime<App>, pane: PaneId, act: impl FnOnce(&mut Main) -> T) -> T {
    let main = runtime.state.main_with_mut(pane).expect("its server");
    main.in_pane(pane, act).expect("the pane")
}

/// Two pages beside each other, and their panes.
type Made = fn() -> (Runtime<App>, [PaneId; 2]);

/// #44 and #43 in two panes of one server.
fn of_one_server() -> (Runtime<App>, [PaneId; 2]) {
    let mut runtime = scene_in("beside-approval", ROOM, || scenes::NOW);
    let (left, right) = both(&runtime);
    let panes = [(left, 44), (right, 43)]
        .map(|(pane, number)| there(&mut runtime, pane, |main| show(main, number)));
    assert_ne!(panes[0], panes[1]);
    settle(&mut runtime);
    (runtime, panes)
}

/// #44 of two servers beside each other.
fn of_two_servers() -> (Runtime<App>, [PaneId; 2]) {
    let host = host_with(Store::new(scene_folder()), || scenes::NOW);
    let mut runtime = host.headless_runtime(ROOM, Env::new(false, 1.0));
    pull_head_scenes::on_two_servers(&mut runtime.state);
    let panes = ["env-desk", "env-tower"].map(|server| {
        let main = runtime.state.screen_of_mut(server).expect("the server");
        show(main, 44)
    });
    assert_ne!(panes[0], panes[1]);
    settle(&mut runtime);
    (runtime, panes)
}

fn press(runtime: &mut Runtime<App>, pane: PaneId, key: &str) {
    let place = there(runtime, pane, |main| main.pane_key());
    let (inside, end) = (format!("{place}/"), format!("/{key}"));
    let elements = runtime.elements();
    let mut paths = elements.iter().map(|one| &*one.path);
    let found = paths.find(|path| path.contains(&inside) && path.ends_with(&end));
    let found = found.unwrap_or_else(|| panic!("no {key} in {place}"));
    runtime.click(found);
    settle(runtime);
}

fn types(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// How often each of the letters typed below is in a text.
fn count(text: &str) -> [usize; 3] {
    ['7', '8', '9'].map(|letter| text.matches(letter).count())
}

fn sent(runtime: &mut Runtime<App>, pane: PaneId) -> Vec<Value> {
    there(runtime, pane, |main| {
        let Server::Scripted(actions) = &main.server else {
            panic!("a scene has no server");
        };
        let calls = actions.iter().filter_map(|action| match action {
            Action::Call { call, .. } if call.method == "pullRequests.comment" => {
                Some(call.payload.clone())
            }
            _ => None,
        });
        calls.collect()
    })
}

/// In a field of the first, then of the second, then of the first again.
fn written_in_turn(made: Made, first: Field, second: Field) {
    let (mut runtime, [a, b]) = made();
    there(&mut runtime, a, |main| first.open(main));
    there(&mut runtime, b, |main| second.open(main));
    settle(&mut runtime);
    press(&mut runtime, a, first.key());
    types(&mut runtime, "77");
    press(&mut runtime, b, second.key());
    types(&mut runtime, "88");
    press(&mut runtime, a, first.key());
    types(&mut runtime, "99");
    let texts = [(a, first), (b, second)]
        .map(|(pane, field)| there(&mut runtime, pane, |main| count(&field.text(main))));
    assert_eq!(texts, [[2, 0, 2], [0, 2, 0]], "{first:?}, {second:?}");
}

#[test]
fn what_is_written_beside_another_pull_request_is_its_own() {
    for field in FIELDS {
        written_in_turn(of_one_server, field, field);
    }
    // A field of another kind had the caret before.
    written_in_turn(of_one_server, Field::Line, Field::Comment);
    written_in_turn(of_one_server, Field::Comment, Field::Reply);
}

#[test]
fn what_is_written_beside_the_same_pull_request_of_another_server_is_its_own() {
    for field in FIELDS {
        written_in_turn(of_two_servers, field, field);
    }
    written_in_turn(of_two_servers, Field::Line, Field::Comment);
}

#[test]
fn a_comment_goes_to_the_page_it_stands_on() {
    let arrangements: [(Made, u64); 2] = [(of_one_server, 43), (of_two_servers, 44)];
    for (made, number) in arrangements {
        let (mut runtime, [a, b]) = made();
        press(&mut runtime, a, "pull-draft");
        types(&mut runtime, "77");
        press(&mut runtime, b, "pull-draft");
        types(&mut runtime, "88");
        press(&mut runtime, b, "pull-send");
        let sent = sent(&mut runtime, b);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["number"], json!(number));
        assert_eq!(sent[0]["body"], "88");
        let left = there(&mut runtime, a, |main| main.pull_draft().text.to_string());
        assert_eq!(left, "77");
        // Back in the first: its Comment posts all its words to its own pull request.
        press(&mut runtime, a, "pull-draft");
        types(&mut runtime, "99");
        press(&mut runtime, a, "pull-send");
        let all = self::sent(&mut runtime, a);
        let last = all.last().expect("the comment of the first");
        assert_eq!(
            [&last["number"], &last["body"]],
            [&json!(44), &json!("7799")]
        );
    }
}

#[test]
fn a_message_is_written_beside_an_open_comment() {
    let mut runtime = scene_in("beside-approval", ROOM, || scenes::NOW);
    let (left, b) = both(&runtime);
    let a = there(&mut runtime, left, |main| show(main, 44));
    settle(&mut runtime);
    press(&mut runtime, a, "pull-draft");
    types(&mut runtime, "77");
    press(&mut runtime, b, "message");
    types(&mut runtime, "88");
    let words = there(&mut runtime, a, |main| main.pull_draft().text.to_string());
    let message = there(&mut runtime, b, |main| main.draft.text.to_string());
    assert_eq!((words.as_str(), message.as_str()), ("77", "88"));
}

// Around the fields: the list after a sign, the keys, the buttons and the microphone. Always with
// the caret, and so the keyboard, in one page's field when the other page's thing is pressed.

/// The fields with a list after `@`.
const HELPED: [Field; 6] = [
    Field::Comment,
    Field::Reply,
    Field::Rewrite,
    Field::Gone,
    Field::Description,
    Field::Line,
];

/// Two pages of one server with the same field open in both.
fn both_open(field: Field) -> (Runtime<App>, [PaneId; 2]) {
    let (mut runtime, panes) = of_one_server();
    for pane in panes {
        there(&mut runtime, pane, |main| field.open(main));
    }
    settle(&mut runtime);
    (runtime, panes)
}

fn text_in(runtime: &mut Runtime<App>, pane: PaneId, field: Field) -> String {
    there(runtime, pane, |main| field.text(main))
}

fn hit(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn options_answered(runtime: &mut Runtime<App>, pane: PaneId) {
    there(runtime, pane, |main| {
        let answer = Ok(comment_help_scenes::options());
        issues_scenes::answer(main, "pullRequests.filterOptions", answer);
    });
    settle(runtime);
}

#[test]
fn the_list_after_a_sign_writes_into_the_field_it_was_typed_in() {
    for field in HELPED {
        let (mut runtime, [a, b]) = both_open(field);
        // What each had before is kept in mind: a rewrite and a description start with words.
        let was = [a, b].map(|pane| text_in(&mut runtime, pane, field));
        for (pane, other, at) in [(a, b, 0), (b, a, 1), (a, b, 0)] {
            let before = text_in(&mut runtime, pane, field);
            let beside = text_in(&mut runtime, other, field);
            press(&mut runtime, pane, field.key());
            // Not within a word, which goes on after the sign.
            hit(&mut runtime, Key::End, Mods::default());
            types(&mut runtime, " @");
            options_answered(&mut runtime, pane);
            let open = runtime.find("comment-suggestion:@mira").is_some();
            assert!(open, "{field:?} {at}: no list");
            // The arrows and Return.
            hit(&mut runtime, Key::Down, Mods::default());
            hit(&mut runtime, Key::Enter, Mods::default());
            let chosen = text_in(&mut runtime, pane, field);
            let names = |text: &str| {
                let names = ["@mira ", "@milo ", "@oskar "];
                names
                    .map(|name| text.matches(name).count())
                    .iter()
                    .sum::<usize>()
            };
            assert_eq!(
                names(&chosen),
                names(&before) + 1,
                "{field:?} {at}: arrows: {chosen:?}"
            );
            // A press on a row.
            types(&mut runtime, "@");
            runtime.click("comment-suggestion:@oskar");
            settle(&mut runtime);
            let pressed = text_in(&mut runtime, pane, field);
            assert_eq!(
                pressed.matches("@oskar ").count(),
                before.matches("@oskar ").count() + 1,
                "{field:?} {at}: press: {pressed:?}"
            );
            // The keyboard is still in the field.
            types(&mut runtime, "7");
            let after = text_in(&mut runtime, pane, field);
            assert_eq!(
                count(&after)[0],
                count(&pressed)[0] + 1,
                "{field:?} {at}: {after:?}"
            );
            assert_eq!(
                text_in(&mut runtime, other, field),
                beside,
                "{field:?} {at}"
            );
        }
        let now = [a, b].map(|pane| text_in(&mut runtime, pane, field));
        assert_ne!(now, was);
    }
}

/// The calls that change something on the host, of those made since `mark`.
fn writes(runtime: &mut Runtime<App>, pane: PaneId, mark: usize) -> Vec<(String, Value)> {
    there(runtime, pane, |main| {
        let Server::Scripted(actions) = &main.server else {
            panic!("a scene has no server");
        };
        let read = ["detail", "activity", "invalidate", "filterOptions", "diff"];
        let calls = actions.iter().skip(mark).filter_map(|action| match action {
            Action::Call { call, .. }
                if call.method.starts_with("pullRequests.")
                    && !read.iter().any(|one| call.method.ends_with(one)) =>
            {
                Some((call.method.to_string(), call.payload.clone()))
            }
            _ => None,
        });
        calls.collect()
    })
}

fn mark(runtime: &mut Runtime<App>, pane: PaneId) -> usize {
    there(runtime, pane, |main| {
        let Server::Scripted(actions) = &main.server else {
            panic!("a scene has no server");
        };
        actions.len()
    })
}

/// `88` is written in the field of #43, `77` in the one of #44, and then the command key and
/// Return are pressed in the field of #43.
#[test]
fn return_with_the_command_key_sends_the_field_it_was_typed_in() {
    let command = Mods {
        cmd: true,
        ..Mods::default()
    };
    let fields = [
        Field::Comment,
        Field::Reply,
        Field::Rewrite,
        Field::Description,
        Field::Line,
    ];
    for field in fields {
        let (mut runtime, [a, b]) = both_open(field);
        if field == Field::Rewrite {
            for pane in [a, b] {
                let body = talk_activity()["comments"][0]["body"].clone();
                let body = body.as_str().expect("its words").to_owned();
                there(&mut runtime, pane, |main| {
                    main.cancel_pull_rewrite(&main.pull_key().expect("a page"), "c1");
                    main.rewrite_pull_comment("c1", &body);
                });
            }
            settle(&mut runtime);
        }
        press(&mut runtime, b, field.key());
        types(&mut runtime, "88");
        press(&mut runtime, a, field.key());
        types(&mut runtime, "77");
        let kept = text_in(&mut runtime, a, field);
        press(&mut runtime, b, field.key());
        let from = mark(&mut runtime, b);
        hit(&mut runtime, Key::Enter, command);
        // Words that replace others are written once the host has been read again.
        if matches!(field, Field::Rewrite | Field::Description) {
            there(&mut runtime, b, |main| {
                for (method, answer) in [
                    ("pullRequests.invalidate", Value::Null),
                    ("pullRequests.detail", detail()),
                    ("pullRequests.activity", talk_activity()),
                ] {
                    issues_scenes::answer(main, method, Ok(answer));
                }
            });
            settle(&mut runtime);
        }
        let calls = writes(&mut runtime, b, from);
        assert_eq!(text_in(&mut runtime, a, field), kept, "{field:?}");
        // A remark on a line is kept for the review, not sent.
        if field == Field::Line {
            let held = |runtime: &mut Runtime<App>, pane| {
                there(runtime, pane, |main| main.pull_held().len())
            };
            let held = [held(&mut runtime, a), held(&mut runtime, b)];
            assert_eq!(held, [0, 1]);
            assert!(calls.is_empty(), "{calls:?}");
            continue;
        }
        assert_eq!(calls.len(), 1, "{field:?}: {calls:?}");
        let said = calls[0].1.to_string();
        assert_eq!(calls[0].1["number"], 43, "{field:?}: {said}");
        assert!(
            said.contains("88") && !said.contains("77"),
            "{field:?}: {said}"
        );
    }
}
