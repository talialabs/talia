//! The report box: a text belongs to the person once it is there, and only what was read and
//! checked is filed.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::report_box_scenes::{READY, checked, later, said as fields};
use talia_native_client::report_box::{CHECK, LOOK, SEND};
use talia_native_client::shell::{ThreadRow, ThreadState};
use talia_native_client::thread::RunStatus::{Completed, Failed};
use talia_native_client::{Action, Store};

use crate::report_box::{
    LAUNCH, WORDS, answer, asked, looked, press, said, there, type_in, writing,
};
use crate::window::{actions, main_of};
use crate::{scene, settle};

fn body(runtime: &Runtime<App>) -> String {
    main_of(runtime)
        .report_shown()
        .expect("a report")
        .public()
        .body
}

/// The person has stopped typing for a moment.
fn rest(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.report_tick(talia_native::scenes::NOW + 5_000);
    settle(runtime);
}

/// The thread of the report as it stands now: what was said in which turn, and how each ended.
fn goes_on(
    runtime: &mut Runtime<App>,
    said: &[(&str, &str)],
    runs: &[(&str, talia_native_client::thread::RunStatus)],
) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_report_thread_of(READY, later(said, runs));
    settle(runtime);
}

/// The caret stands in the text of the issue, after its last letter.
fn in_the_text(runtime: &mut Runtime<App>) {
    runtime.update(|_, tx| tx.focus("report-body", false));
    settle(runtime);
}

#[test]
fn a_turn_that_fails_after_an_answer_can_be_tried_again() {
    let question = "```json\n{\"question\": \"Which button?\"}\n```";
    let mut runtime = scene("report-asks");
    runtime.click("report-reply");
    type_in(&mut runtime, "The one that sends");
    press(&mut runtime, "report-answer");
    // What the thread said before the answer arrived changes nothing.
    goes_on(&mut runtime, &[("r1", question)], &[("r1", Completed)]);
    assert!(said(&runtime).contains("An agent is writing the issue."));
    goes_on(
        &mut runtime,
        &[("r1", question)],
        &[("r1", Completed), ("r2", Failed)],
    );
    assert!(!said(&runtime).contains("An agent is writing the issue."));
    press(&mut runtime, "report-again");
    assert!(said(&runtime).contains("An agent is writing the issue."));
    // And that one fails too.
    let runs = [("r1", Completed), ("r2", Failed), ("r3", Failed)];
    goes_on(&mut runtime, &[("r1", question)], &runs);
    assert!(there(&runtime, "report-again"));
}

#[test]
fn a_text_that_is_emptied_keeps_its_field() {
    let mut runtime = scene("report-ready");
    in_the_text(&mut runtime);
    runtime.key(KeyEvent {
        key: Key::Text("a".to_owned()),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    runtime.key(KeyEvent::from(Key::Backspace));
    settle(&mut runtime);
    assert_eq!(body(&runtime), "");
    assert!(there(&runtime, "report-body"), "{}", said(&runtime));
    type_in(&mut runtime, "New");
    assert_eq!(body(&runtime), "New");
}

#[test]
fn a_server_that_is_paired_again_leaves_the_changes() {
    let mut runtime = scene("report-ready");
    let mut view = main_of(&runtime).view.clone();
    let mut shell = (*view.shell).clone();
    let row = ThreadRow::sample(READY, "Report to talia", "scratch", ThreadState::Idle, 0);
    shell.threads.push(row.into());
    view.shell = shell.into();
    let show = |runtime: &mut Runtime<App>, view: &talia_native_client::View| {
        let view = view.clone();
        runtime.update(|app, tx| app.main_mut().expect("the main screen").show(view, tx));
        settle(runtime);
    };
    show(&mut runtime, &view);
    in_the_text(&mut runtime);
    type_in(&mut runtime, "Changed");
    let changed = body(&runtime);
    assert!(changed.contains("Changed"));
    runtime.update(|app, _| app.replace_scripted());
    settle(&mut runtime);
    // The copy of the list on this computer may be older than the report.
    let mut copy = view.clone();
    let mut shell = (*copy.shell).clone();
    shell.copied = true;
    shell.threads.retain(|row| row.id != READY);
    copy.shell = shell.into();
    show(&mut runtime, &copy);
    show(&mut runtime, &view);
    let reports = main_of(&runtime).reports_under_way();
    let report = reports.iter().find(|one| one.thread == READY);
    assert_eq!(report.expect("the report").public().body, changed);
    // The new connection looks at it once the thread is there again, and then it can be filed.
    press(&mut runtime, "report-file");
    assert!(asked(&runtime, SEND).is_empty());
    let said = fields("It stays grey.");
    goes_on(&mut runtime, &[("r1", &said)], &[("r1", Completed)]);
    answer(&mut runtime, CHECK, Ok(checked(&[], &[])));
    press(&mut runtime, "report-file");
    assert_eq!(asked(&runtime, SEND).len(), 1);
}

#[test]
fn a_later_answer_does_not_change_what_is_read() {
    let mut runtime = scene("report-ready");
    let before = main_of(&runtime).report_shown().expect("a report").public();
    let other = fields("Something else happens.");
    let runs = [("r1", Completed), ("r2", Completed)];
    goes_on(&mut runtime, &[("r1", "First"), ("r2", &other)], &runs);
    assert_eq!(
        main_of(&runtime).report_shown().expect("a report").public(),
        before
    );
    press(&mut runtime, "report-file");
    let sent = asked(&runtime, SEND);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.payload["body"], before.body);
}

#[test]
fn only_a_text_that_was_checked_as_it_stands_is_filed() {
    let mut runtime = scene("report-ready");
    in_the_text(&mut runtime);
    type_in(&mut runtime, "One");
    press(&mut runtime, "report-file");
    assert!(asked(&runtime, SEND).is_empty(), "nobody looked at it");
    rest(&mut runtime);
    press(&mut runtime, "report-file");
    assert!(asked(&runtime, SEND).is_empty(), "no answer yet");
    type_in(&mut runtime, "Two");
    answer(&mut runtime, CHECK, Ok(checked(&[], &[])));
    press(&mut runtime, "report-file");
    assert!(
        asked(&runtime, SEND).is_empty(),
        "the answer is about another text"
    );
    rest(&mut runtime);
    answer(&mut runtime, CHECK, Ok(checked(&[], &[])));
    press(&mut runtime, "report-file");
    let sent = asked(&runtime, SEND);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.payload["body"], body(&runtime));
}

#[test]
fn the_server_is_asked_once_when_the_typing_rests() {
    let mut runtime = scene("report-ready");
    let before = asked(&runtime, CHECK).len();
    in_the_text(&mut runtime);
    type_in(&mut runtime, "a few words");
    assert_eq!(asked(&runtime, CHECK).len(), before);
    rest(&mut runtime);
    assert_eq!(asked(&runtime, CHECK).len(), before + 1);
}

/// They come with words that were copied from a page.
#[test]
fn characters_that_nobody_sees_do_not_get_into_the_text() {
    let mut runtime = scene("report-ready");
    in_the_text(&mut runtime);
    runtime.key(KeyEvent::from(Key::Text(
        "un\u{200b}se\u{202e}en\u{7}".to_owned(),
    )));
    settle(&mut runtime);
    assert!(body(&runtime).contains("unseen"), "{:?}", body(&runtime));
    let said = fields("It st\u{200b}ays\u{e0041} grey.");
    let mut runtime = scene("report-working");
    goes_on(&mut runtime, &[("r1", &said)], &[("r1", Completed)]);
    assert!(
        body(&runtime).contains("It stays grey."),
        "{:?}",
        body(&runtime)
    );
}

fn launched(config: &Value) -> Runtime<App> {
    let mut runtime = writing();
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(config);
    settle(&mut runtime);
    press(&mut runtime, "report-send");
    answer(&mut runtime, LOOK, Ok(looked()));
    if !asked(&runtime, "projects.ensureScratch").is_empty() {
        let scratch = json!({"projectId": "scratch"});
        answer(&mut runtime, "projects.ensureScratch", Ok(scratch));
    }
    if !asked(&runtime, "assets.persistChatAttachments").is_empty() {
        let none = json!({"attachments": []});
        answer(&mut runtime, "assets.persistChatAttachments", Ok(none));
    }
    runtime
}

/// No other agent can be kept to its reading tools.
#[test]
fn only_claude_writes_a_report() {
    let provider = |id: &str, driver: &str, model: &str| json!({"instanceId": id, "driver": driver, "models": [{"slug": model}]});
    let codex = provider("codex", "codex", "gpt-5.5");
    let chosen = json!({"defaultModelSelection": {"instanceId": "codex", "model": "gpt-5.5"}});
    let runtime = launched(&json!({"settings": chosen, "providers": [codex,
        provider("claude_work", "claudeAgent", "claude-opus-5-5")]}));
    let launches = asked(&runtime, LAUNCH);
    assert_eq!(launches.len(), 1);
    let model = &launches[0].1.payload["modelSelection"];
    assert_eq!(
        model["instanceId"], "claude_work",
        "{:?}",
        launches[0].1.payload
    );

    let mut runtime = launched(&json!({"settings": chosen, "providers": [codex]}));
    assert!(asked(&runtime, LAUNCH).is_empty());
    press(&mut runtime, "report-button");
    assert!(said(&runtime).contains("Claude"), "{}", said(&runtime));
    assert_eq!(main_of(&runtime).report_words().text, WORDS);
}

#[test]
fn what_was_on_its_way_when_the_app_closed_may_have_arrived() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    let mut runtime = writing();
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", false);
    press(&mut runtime, "report-send");
    let main = runtime.state.main_mut().expect("the main screen");
    main.flush_unsent();
    drop(runtime);

    let mut runtime = scene("light");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", true);
    settle(&mut runtime);
    press(&mut runtime, "report-button");
    assert_eq!(main_of(&runtime).report_words().text, WORDS);
    assert!(
        said(&runtime).contains("may have been sent"),
        "{}",
        said(&runtime)
    );
    // It is about these words: with others it is not said.
    press(&mut runtime, "remove-picture");
    let main = runtime.state.main_mut().expect("the main screen");
    main.write_report("");
    main.write_report("Another");
    settle(&mut runtime);
    press(&mut runtime, "report-button");
    press(&mut runtime, "report-button");
    assert!(!said(&runtime).contains("may have been sent"));
    let sends = |action: &Action| matches!(action, Action::Send { .. });
    assert!(!actions(&runtime).iter().any(sends));
}

#[test]
fn words_on_an_older_server_do_not_keep_the_box_there() {
    let mut runtime = writing();
    let main = runtime.state.main_mut().expect("the main screen");
    main.put_report_away("report-box:2");
    press(&mut runtime, "report-send");
    answer(&mut runtime, LOOK, Ok(json!("<html>")));
    press(&mut runtime, "report-button");
    assert!(said(&runtime).contains("Update it."));
    press(&mut runtime, "report-button");
    // Then somebody goes to another server.
    runtime.update(|app, _| {
        app.put_aside_scripted("env-old");
        let mut all = talia_native::scenes::ALL.iter();
        let (_, fill) = all.find(|(name, _)| *name == "light").expect("the scene");
        fill(app);
        app.name_scripted("env-new");
    });
    settle(&mut runtime);
    press(&mut runtime, "report-button");
    assert!(main_of(&runtime).report_box_open());
    let old = runtime.state.scripted_aside("env-old").expect("put aside");
    assert!(!old.report_box_open());
    assert_eq!(old.report_words().text, WORDS, "they are still there");
}
