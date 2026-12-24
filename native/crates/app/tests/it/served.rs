//! What was built against made-up data, with the server's own answers: a GitLab issue's state from
//! a stand-in `glab`, the account a thread was handed off from after turns on two of them, and what
//! a screen reader is told of a turn with an approval.

use std::time::{Duration, Instant};

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::{Store, preferences};
use talia_native_testing::{Home, PATIENCE, PROJECT, Server, call};

use crate::issues::script;
use crate::server::{has_answer, now, until};
use crate::{FRAME, enter, settle};

const FIRST: &str = "Issue #7: The lamp flickers, Closed";
const SECOND: &str = "Issue #8: Trim the wick, Open";

fn issue(number: u64, title: &str, state: &str) -> Value {
    json!({"iid": number, "title": title, "state": state,
        "web_url": format!("https://gitlab.com/keeper/lamp/-/issues/{number}"),
        "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-02T00:00:00Z"})
}

/// Two accounts of the streaming agent, each with its own Claude home, so that neither can go on
/// with the other's session: `claudeAgent` and `nightShift`.
fn two_accounts(home: &Home) {
    let agent = home.path().join("claude.py").display().to_string();
    let night = home.path().join("night");
    std::fs::create_dir_all(&night).expect("a folder");
    let settings = json!({"providerInstances": {
        "claudeAgent": {"driver": "claudeAgent", "enabled": true,
            "config": {"binaryPath": agent}},
        "nightShift": {"driver": "claudeAgent", "enabled": true, "displayName": "Night shift",
            "config": {"binaryPath": agent, "homePath": night.display().to_string()}},
    }});
    let path = home.path().join("base/userdata/settings.json");
    std::fs::write(path, talia_json::stringify(&settings)).expect("the settings");
}

/// A `glab` that lists the project's two issues and writes down what else it is asked.
fn glab(home: &Home) {
    let listed = json!([
        issue(7, "The lamp flickers", "closed"),
        issue(8, "Trim the wick", "opened"),
    ]);
    let answer = home.path().join("issues.json");
    std::fs::write(&answer, talia_json::stringify(&listed)).expect("the answer");
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a folder");
    script(
        &bin.join("glab"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{asked}'\n\
             case \"$2\" in projects/keeper%2Flamp/issues\\?*) cat '{answer}' ;; *) exit 1 ;; esac\n",
            asked = home.path().join("asked").display(),
            answer = answer.display(),
        ),
    );
}

fn labelled(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| {
        let said = one.accessible_name.as_deref();
        one.label.as_deref() == Some(words) || said == Some(words)
    })
}

/// Everything on the screen, for a test that does not find what it looks for.
fn said(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let said = elements.iter().filter_map(|one| {
        let words = one.label.as_ref().or(one.accessible_name.as_ref());
        words.map(ToString::to_string)
    });
    said.collect()
}

fn idle(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main();
    main.is_some_and(|main| !main.is_running() && !main.sending_is_held())
}

fn ask(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("message");
    enter(runtime, words);
    let answer = format!("You said: {words}");
    until(runtime, "the answer", |runtime| {
        has_answer(runtime, &answer) && idle(runtime)
    });
}

#[test]
fn a_row_says_what_gitlab_and_the_accounts_of_its_thread_say() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().streaming();
    two_accounts(&home);
    glab(&home);
    let project = home.path().join("project");
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &[
            "remote",
            "add",
            "origin",
            "https://gitlab.com/keeper/lamp.git",
        ],
    ] {
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(&project)
            .env("HOME", home.path().join("home"))
            .status();
        assert!(done.is_ok_and(|status| status.success()), "git {args:?}");
    }
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        for (thread, title, number, words) in [
            ("one", "First thread", 7, "The lamp flickers"),
            ("two", "Second thread", 8, "Trim the wick"),
        ] {
            server.create_thread(&session, thread, title).await;
            let linked = json!({
                "type": "thread.issue.link", "commandId": format!("link-{thread}"),
                "threadId": thread, "projectId": PROJECT, "tracker": "gitlab",
                "host": "gitlab.com", "scope": "keeper/lamp", "key": number.to_string(),
                "url": format!("https://gitlab.com/keeper/lamp/-/issues/{number}"),
                "displayKey": format!("#{number}"), "title": words, "source": "manual",
            });
            call(&session, "orchestration.dispatchCommand", &linked).await;
        }
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "both issues' states", |runtime| {
        labelled(runtime, FIRST) && labelled(runtime, SECOND)
    });

    until(&mut runtime, "the first thread", |runtime| {
        runtime.find("one/card").is_some()
    });
    runtime.click("one/card");
    until(&mut runtime, "its message field", |runtime| {
        runtime.find("message").is_some() && idle(runtime)
    });
    ask(&mut runtime, "Is the lamp on?");
    // The person goes on with the other account.
    runtime.click("model");
    let other = |runtime: &Runtime<App>| {
        let mut paths = runtime.elements().into_iter().map(|one| one.path);
        paths.find(|path| path.contains("nightShift"))
    };
    until(&mut runtime, "the other account", |runtime| {
        other(runtime).is_some()
    });
    let row = other(&runtime).expect("found");
    runtime.click(&row);
    settle(&mut runtime);
    let sonnet = |runtime: &Runtime<App>| {
        let mut elements = runtime.elements().into_iter();
        elements.find(|one| {
            let said = one.label.as_deref().or(one.accessible_name.as_deref());
            said == Some("Claude Sonnet 5.5")
        })
    };
    let model = sonnet(&runtime).expect("its models");
    runtime.click(&model.path);
    until(&mut runtime, "the model of the other account", |runtime| {
        labelled(runtime, "Model: Sonnet 5.5, Night shift") && !labelled(runtime, "Search models")
    });
    ask(&mut runtime, "And now?");

    let (x, y) = runtime.find("one/card").expect("the row");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    until(&mut runtime, "the card", |runtime| {
        labelled(runtime, "About this thread")
    });
    until(&mut runtime, "what it was handed off from", |runtime| {
        labelled(runtime, "Handed off from Claude")
    });

    let (x, y) = runtime.find("one/card/row-issue").expect("the mark");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    until(&mut runtime, "the issues' card", |runtime| {
        labelled(runtime, "Linked issues")
    });
    assert!(
        labelled(&runtime, "#7 The lamp flickers"),
        "{:?}",
        said(&runtime)
    );

    // The rows' states came of one read of both, as the server says it can.
    let asked = std::fs::read_to_string(home.path().join("asked")).expect("glab ran");
    assert!(asked.contains("issues?scope=all"), "{asked}");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Draws for `time` or until `done` has been true that long, and keeps what is announced.
fn listen(
    runtime: &mut Runtime<App>,
    heard: &mut Vec<String>,
    what: &str,
    done: impl Fn(&Runtime<App>, &[String]) -> bool,
) {
    let start = Instant::now();
    let mut since = None;
    // What waits its turn to be said is out by then (`GAP`).
    while since.is_none_or(|since: Instant| since.elapsed() < Duration::from_millis(2_500)) {
        assert!(start.elapsed() < PATIENCE, "{what}: {heard:?}");
        runtime.frame(FRAME);
        let new = runtime.take_announcements();
        heard.extend(new.into_iter().map(|(words, _)| words));
        if since.is_none() && done(runtime, heard) {
            since = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_turn_with_an_approval_is_read_out_in_order() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server
            .create_thread_in(&session, "one", "First thread", "approval-required")
            .await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    // It is there before the list is, and takes nothing until a thread is open.
    until(&mut runtime, "the message field", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread_id().is_some())
            && runtime.find("message").is_some()
            && idle(runtime)
    });
    let setting = preferences::setting("screenReaderAnnouncements").expect("a setting");
    runtime.update(move |app, _| app.set_setting(setting, json!("everything")));
    settle(&mut runtime);
    runtime.take_announcements();

    let mut heard = Vec::new();
    runtime.click("message");
    enter(&mut runtime, "need a permission");
    listen(&mut runtime, &mut heard, "the question", |_, heard| {
        heard.iter().any(|one| one == "Needs approval")
    });
    let allow = |runtime: &Runtime<App>| {
        let mut elements = runtime.elements().into_iter();
        elements.find(|one| {
            let said = one.accessible_name.as_deref();
            matches!(said, Some("Approve" | "Allow")) && one.path.contains("approval")
        })
    };
    let button = allow(&runtime).unwrap_or_else(|| panic!("{:?}", said(&runtime)));
    runtime.click(&button.path);
    listen(&mut runtime, &mut heard, "the end", |runtime, heard| {
        heard.iter().any(|one| one.ends_with("Done")) && idle(runtime)
    });
    // As upstream has it, a turn's closing reply is never read out on its own, and the step
    // that the approval paused may be over before its turn to be said comes.
    heard.retain(|one| one != "Running \u{b7} Build");
    assert_eq!(heard, ["Working", "Needs approval", "Done"]);
    drop(runtime);
    tokio.block_on(server.kill());
}
