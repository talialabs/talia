//! Two pull requests' pages on the window: what is written in a field of one is that one's, also
//! when a field of the other had the caret before.

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::pull_code::Tab;
use talia_native::app::pull_edit::Part;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, PaneId, Server};
use talia_native::pull_code_scenes::{self, comment_on};
use talia_native::pull_review_scenes::{edit_detail, talk_activity};
use talia_native::{host_with, issues_scenes, pull_head_scenes, scenes};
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
    }
}

#[test]
fn a_message_is_written_beside_an_open_comment() {
    let (mut runtime, [a, _]) = of_one_server();
    let main = runtime.state.main_mut().expect("the main screen");
    let b = main.pane_of("t3").expect("the pane of a conversation");
    press(&mut runtime, a, "pull-draft");
    types(&mut runtime, "77");
    press(&mut runtime, b, "message");
    types(&mut runtime, "88");
    let words = there(&mut runtime, a, |main| main.pull_draft().text.to_string());
    let message = there(&mut runtime, b, |main| main.draft.text.to_string());
    assert_eq!((words.as_str(), message.as_str()), ("77", "88"));
}
