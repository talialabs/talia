//! Settings, Reports: the button can go and no report goes with it, and one chooses who writes.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::fault_reports_scenes::writers;
use talia_native::report_box_scenes::{READY, accounts, checked, later, said as fields};
use talia_native_client::report_box::{CHECK, LOOK, SEND, WRITE, WRITING, words};
use talia_native_client::thread::RunStatus::Completed;
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Refusal, Store};

use crate::report_box::{LAUNCH, WORDS, answer, asked, looked, press, said, there, writing};
use crate::window::main_of;
use crate::{scene, settle};

const SCRATCH: &str = "projects.ensureScratch";

/// The server can have one written without tools.
fn new_look() -> Value {
    let mut look = looked();
    look["writesAlone"] = true.into();
    look
}

fn codex() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-6-sol".into(),
        options: Vec::new(),
    }
}

/// Words are in the box, and Codex is chosen, with so much of its week used.
fn with_codex(used: u8) -> Runtime<App> {
    let mut runtime = writing();
    let mut config = writers();
    config["scratchWorkspaceRoot"] = "/home/keeper/scratch".into();
    config["providers"][1]["usageLimits"] = json!({"checkedAt": "2026-12-21T12:00:00.000Z",
        "windows": [{"id": "secondary", "kind": "weekly", "label": "Weekly", "usedPercent": used,
            "resetsAt": "2026-12-22T12:00:00.000Z"}]});
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    main.choose_report_writer(Some(&codex()));
    main.report_tick(talia_native::scenes::NOW);
    settle(&mut runtime);
    runtime
}

fn text() -> Value {
    json!({"answer": {"kind": "wrong", "place": "Mac app", "title": "The button stays grey",
        "happened": "It stays grey.", "steps": "Not known.", "more": "", "same_as": 12}})
}

/// The texts that wait, by their threads.
fn waiting(runtime: &Runtime<App>) -> Vec<String> {
    let all = main_of(runtime).reports_under_way().iter();
    all.map(|one| one.thread.clone()).collect()
}

#[test]
fn without_the_button_a_report_is_written_and_found_in_the_settings() {
    let mut runtime = scene("settings-reports-writer");
    press(&mut runtime, "report-button-shown");
    assert!(!main_of(&runtime).has_report_button());
    press(&mut runtime, "report-write");
    assert!(there(&runtime, "report-box") && there(&runtime, "report-words"));

    let mut runtime = scene("settings-reports-waiting");
    assert!(said(&runtime).contains("One needs you."));
    press(&mut runtime, "report-write");
    assert!(there(&runtime, "report-file"), "{}", said(&runtime));
    // Over a conversation it is gone, until one wants it back.
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_report_box();
    main.close_settings();
    settle(&mut runtime);
    assert!(!there(&runtime, "report-button"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Reports);
    settle(&mut runtime);
    press(&mut runtime, "report-button-shown");
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_settings();
    settle(&mut runtime);
    assert!(there(&runtime, "report-button"));
}

#[test]
fn the_page_says_who_writes_and_who_cannot() {
    let mut runtime = scene("settings-reports-writer");
    assert_eq!(main_of(&runtime).report_choice(), Some(codex()));
    assert!(said(&runtime).contains("Not offered: Muse."));
    press(&mut runtime, "report-writer-model-trigger");
    for offered in ["claudeAgent", "codex", "opencode"] {
        assert!(
            there(&runtime, &format!("models-tab:{offered}")),
            "{offered}"
        );
    }
    assert!(!there(&runtime, "models-tab:muse"));
    press(&mut runtime, "models-tab:opencode");
    press(&mut runtime, "model:opencode:acme/swift");
    let chosen = main_of(&runtime).report_choice().expect("a writer");
    assert_eq!(
        (chosen.instance_id.as_str(), chosen.model.as_str()),
        ("opencode", "acme/swift")
    );

    // The way back stands before the models of every account, for the keys too.
    press(&mut runtime, "report-writer-model-trigger");
    assert!(said(&runtime).contains("Any with usage left"));
    runtime.key(KeyEvent::from(Key::Down));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(!there(&runtime, "model-search"), "it closes");
    assert_eq!(main_of(&runtime).report_choice(), None);
    assert!(said(&runtime).contains("Any with usage left"), "the button");

    // One that was chosen and cannot write any more is not offered, and still has its name.
    let main = runtime.state.main_mut().expect("the main screen");
    main.choose_report_writer(Some(&ModelSelection {
        instance_id: "muse".into(),
        model: "muse-1".into(),
        options: Vec::new(),
    }));
    settle(&mut runtime);
    assert!(said(&runtime).contains("Muse 1"));
}

#[test]
fn the_chosen_one_writes_from_the_words_alone_and_a_person_files_it() {
    let mut runtime = with_codex(10);
    let shown = said(&runtime);
    assert!(shown.contains("Codex writes it from your words only."));
    assert!(
        !shown.contains("help the agent"),
        "it sees no picture: {shown}"
    );
    press(&mut runtime, "report-send");
    answer(&mut runtime, LOOK, Ok(new_look()));
    let written = asked(&runtime, WRITE);
    let [(_, call)] = &written[..] else {
        panic!("one call, not {}", written.len());
    };
    assert_eq!(call.payload["selection"]["instanceId"], "codex");
    let prompt = call.payload["prompt"].as_str().expect("a prompt");
    assert_eq!(words(prompt), Some(WORDS));
    assert!(prompt.contains("You have no tools"));
    assert!(prompt.contains("They added a picture or file that you cannot see."));
    assert!(asked(&runtime, LAUNCH).is_empty() && asked(&runtime, SCRATCH).is_empty());

    answer(&mut runtime, WRITE, Ok(text()));
    assert!(asked(&runtime, SEND).is_empty(), "nothing goes by itself");
    let store_folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(store_folder.path().join("app"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", false);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.flush_unsent();
    drop(runtime);

    // After a restart it is there, and is filed by one press.
    let mut runtime = scene("light");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", true);
    main.view.shell = {
        let mut shell = (*main.view.shell).clone();
        (shell.loaded, shell.copied) = (true, false);
        shell.into()
    };
    let view = main.view.clone();
    main.show_at_once(view);
    settle(&mut runtime);
    let all = waiting(&runtime);
    let [thread] = &all[..] else {
        panic!("one text, not {all:?}");
    };
    let thread = thread.clone();
    press(&mut runtime, "report-button");
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_checked(&thread, Ok(checked(&[], &[])));
    settle(&mut runtime);
    assert!(said(&runtime).contains("The button stays grey"));
    assert!(!there(&runtime, "report-thread"), "it has none");
    press(&mut runtime, "report-file");
    press(&mut runtime, "report-file");
    assert_eq!(asked(&runtime, SEND).len(), 1);
}

/// The model that was chosen, or that would be taken by itself, writes no text: another one does.
#[test]
fn a_model_that_writes_no_text_writes_no_report() {
    for chosen in [true, false] {
        let mut runtime = with_codex(10);
        let main = runtime.state.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["providers"][1]["models"] = json!([
            {"slug": "gpt-6-sol", "name": "GPT-6 Sol", "isDefault": true,
                "supportsTextGeneration": false},
            {"slug": "gpt-6-luna", "name": "GPT-6 Luna"}]);
        if !chosen {
            // No Claude can.
            config["providers"][0]["enabled"] = false.into();
            main.choose_report_writer(None);
        }
        main.set_config(&config);
        settle(&mut runtime);
        press(&mut runtime, "report-send");
        answer(&mut runtime, LOOK, Ok(new_look()));
        let (_, call) = asked(&runtime, WRITE).pop().expect("a writer");
        assert_eq!(call.payload["selection"]["model"], "gpt-6-luna", "{chosen}");
        assert_eq!(call.payload["selection"]["instanceId"], "codex");
    }
}

#[test]
fn what_could_not_be_written_is_in_the_box_again() {
    for refused in [
        Ok(json!({"why": "It could act."})),
        Err(Refusal {
            tag: "Failed".into(),
            text: "It could act.".into(),
        }),
    ] {
        let mut runtime = with_codex(10);
        press(&mut runtime, "report-send");
        answer(&mut runtime, LOOK, Ok(new_look()));
        answer(&mut runtime, WRITE, refused);
        press(&mut runtime, "report-button");
        assert!(said(&runtime).contains("Not sent. It could act."));
        assert_eq!(main_of(&runtime).report_words().text, WORDS);
        assert_eq!(main_of(&runtime).pictures_for(WRITING).len(), 1);
    }
}

/// An older server knows only Claude: that one does not write in the place of what was chosen.
#[test]
fn an_older_server_writes_nothing_with_another_than_was_chosen() {
    let mut runtime = with_codex(10);
    press(&mut runtime, "report-send");
    answer(&mut runtime, LOOK, Ok(looked()));
    if !asked(&runtime, SCRATCH).is_empty() {
        answer(&mut runtime, SCRATCH, Ok(json!({"projectId": "scratch"})));
    }
    assert!(asked(&runtime, LAUNCH).is_empty() && asked(&runtime, WRITE).is_empty());
    press(&mut runtime, "report-button");
    let words = said(&runtime);
    assert!(
        words.contains("This server can have only Claude write reports, not Codex. Update it."),
        "{words}"
    );
    assert_eq!(main_of(&runtime).report_words().text, WORDS);
}

#[test]
fn at_its_limit_another_one_writes_only_after_a_press() {
    let mut runtime = with_codex(100);
    let words = said(&runtime);
    assert!(
        words.contains("Codex is at its usage limit. It resets tomorrow at"),
        "{words}"
    );
    press(&mut runtime, "report-send");
    assert!(asked(&runtime, LOOK).is_empty());
    press(&mut runtime, "report-instead");
    assert!(said(&runtime).contains("Claude writes this one."));
    press(&mut runtime, "report-send");
    answer(&mut runtime, LOOK, Ok(new_look()));
    answer(&mut runtime, SCRATCH, Ok(json!({"projectId": "scratch"})));
    answer(
        &mut runtime,
        "assets.persistChatAttachments",
        Ok(json!({"attachments": []})),
    );
    let (_, call) = asked(&runtime, LAUNCH).pop().expect("a launch");
    assert_eq!(call.payload["modelSelection"]["instanceId"], "claudeAgent");
    assert_eq!(call.payload["runtimeMode"], "approval-required");
    answer(&mut runtime, LAUNCH, Ok(json!({})));
    // That was for this one report.
    assert_eq!(main_of(&runtime).report_choice(), Some(codex()));
    press(&mut runtime, "report-button");
    assert!(said(&runtime).contains("Codex is at its usage limit."));
}

/// A report that stopped, with every Claude at its limit and room for Codex.
fn stopped() -> Runtime<App> {
    let mut runtime = scene("report-no-room");
    let mut config = accounts(100);
    let codex = writers()["providers"][1].clone();
    let providers = config["providers"].as_array_mut().expect("the accounts");
    providers.push(codex);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    settle(&mut runtime);
    runtime
}

#[test]
fn a_report_that_was_thrown_away_stays_away() {
    // While the server is asked how: the words go nowhere.
    let mut runtime = stopped();
    press(&mut runtime, "report-again");
    press(&mut runtime, "report-discard");
    answer(&mut runtime, LOOK, Ok(new_look()));
    assert!(asked(&runtime, WRITE).is_empty());

    // While Codex writes: its text is not shown.
    let mut runtime = stopped();
    press(&mut runtime, "report-again");
    answer(&mut runtime, LOOK, Ok(new_look()));
    press(&mut runtime, "report-discard");
    answer(&mut runtime, WRITE, Ok(text()));
    assert_eq!(waiting(&runtime), Vec::<String>::new());
}

/// Nobody threw away what was typed in the field of its thread.
#[test]
fn words_in_the_thread_of_a_report_outlast_it() {
    let mut runtime = stopped();
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_draft(READY, "My own words".into());
    press(&mut runtime, "report-again");
    answer(&mut runtime, LOOK, Ok(new_look()));
    answer(&mut runtime, WRITE, Ok(text()));
    assert!(said(&runtime).contains("The button stays grey"));
    assert_eq!(main_of(&runtime).kept_draft(READY), Some("My own words"));
}

#[test]
fn a_report_without_words_says_why_it_is_not_written() {
    let mut runtime = stopped();
    let main = runtime.state.main_mut().expect("the main screen");
    let mut unread = later(&[], &[]);
    unread.items = Default::default();
    unread.loaded = false;
    unread.problem = Some("It could not be loaded.".into());
    main.show_report_thread_of(READY, unread);
    settle(&mut runtime);
    press(&mut runtime, "report-again");
    assert!(asked(&runtime, LOOK).is_empty());
    let shown = said(&runtime);
    assert!(
        shown.contains("The words of this report could not be read."),
        "{shown}"
    );
}

/// Every Claude is at its limit while one of them writes: the words go to another program, after a
/// press that says so.
#[test]
fn a_report_that_stopped_is_written_by_another_program() {
    let mut runtime = stopped();
    let shown = said(&runtime);
    assert!(
        shown.contains("“Try again” has Codex write it, from your words only."),
        "{shown}"
    );
    press(&mut runtime, "report-again");
    answer(&mut runtime, LOOK, Ok(new_look()));
    let (_, call) = asked(&runtime, WRITE).pop().expect("a call");
    let prompt = call.payload["prompt"].as_str().expect("a prompt");
    assert_eq!(words(prompt), Some(WORDS));
    // It fails, and the report is there as before.
    answer(&mut runtime, WRITE, Ok(json!({"why": "It is busy."})));
    assert!(said(&runtime).contains("Not written. It is busy."));
    press(&mut runtime, "report-again");
    answer(&mut runtime, LOOK, Ok(new_look()));
    answer(&mut runtime, WRITE, Ok(text()));
    assert!(!waiting(&runtime).iter().any(|one| one == READY));
    assert!(said(&runtime).contains("The button stays grey"));
    assert_eq!(asked(&runtime, CHECK).len(), 1);
    assert!(asked(&runtime, SEND).is_empty());
}

/// The settings are of one server, and the report waits on the other.
#[test]
fn a_report_of_another_server_is_found_there_too() {
    let mut runtime = scene("settings-everywhere-threads");
    let text = fields("It stays grey.");
    runtime.update(|app, _| {
        let tower = app.scripted_aside("env-tower").expect("the tower");
        let ready = later(&[("r1", &text)], &[("r1", Completed)]);
        tower.show_report_thread_of(READY, ready);
        let main = app.main_mut().expect("the main screen");
        main.show_report_button(false);
        main.open_settings(Page::Reports);
    });
    settle(&mut runtime);
    assert!(said(&runtime).contains("One needs you."));
    press(&mut runtime, "report-write");
    assert!(there(&runtime, "report-file"), "{}", said(&runtime));
}

/// The connection is replaced while another program writes: no answer comes, so it can be tried
/// again, and only then.
#[test]
fn a_replaced_connection_ends_the_wait_for_another_program() {
    let mut runtime = stopped();
    let main = runtime.state.main_mut().expect("the main screen");
    // Words in the message field of the thread itself end no wait.
    main.keep_draft(READY, "My own words".into());
    settle(&mut runtime);
    press(&mut runtime, "report-again");
    let main = runtime.state.main_mut().expect("the main screen");
    main.report_tick(talia_native::scenes::NOW);
    settle(&mut runtime);
    assert!(said(&runtime).contains("An agent is writing the issue."));
    runtime.update(|app, _| app.replace_scripted());
    settle(&mut runtime);
    assert!(!said(&runtime).contains("An agent is writing the issue."));
}

/// "Any" does not ask the same one again that has just written nothing.
#[test]
fn any_goes_on_with_another_one_after_a_refusal() {
    let mut runtime = with_codex(10);
    let mut config = main_of(&runtime).server_config().value().clone();
    let all = config["providers"].as_array_mut().expect("providers");
    all.retain(|one| one["driver"] != "claudeAgent");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    main.choose_report_writer(None);
    settle(&mut runtime);
    press(&mut runtime, "report-send");
    answer(&mut runtime, LOOK, Ok(new_look()));
    answer(&mut runtime, WRITE, Ok(json!({"why": "It could act."})));
    press(&mut runtime, "report-button");
    assert!(said(&runtime).contains("OpenCode writes it from your words only."));
    press(&mut runtime, "report-send");
    answer(&mut runtime, LOOK, Ok(new_look()));
    let (_, call) = asked(&runtime, WRITE).pop().expect("a call");
    assert_eq!(call.payload["selection"]["instanceId"], "opencode");
}
