//! Forking a thread, and quoting a selection into a reply.

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Event, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::answer_covered::over;
use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

mod lineage;
mod side;
mod side_choices;
pub(crate) mod side_command;
mod side_drafts;
pub(crate) mod side_faults;

/// The newest request of the app, by its number. What it follows is none.
pub(crate) fn asked(runtime: &Runtime<App>) -> (u64, Value) {
    let asked = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } => Some((*number, call.payload.clone())),
            _ => None,
        });
    asked.unwrap_or_else(|| panic!("{:?}", actions(runtime).last()))
}

pub(crate) fn answered(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn press_fork(runtime: &mut Runtime<App>) {
    runtime.click("fork-answer");
    settle(runtime);
}

/// The keyboard on the button behind an open menu forks nothing; with nothing open it does.
#[test]
fn space_behind_a_menu_forks_nothing() {
    for under in [true, false] {
        let mut runtime = scene("tools");
        if under {
            runtime.update(|app, _| {
                let main = app.main_mut().expect("a screen");
                main.open_menu(talia_native::field::Menu::Model);
            });
            settle(&mut runtime);
        }
        runtime.update(|_, tx| tx.focus("fork-answer", true));
        settle(&mut runtime);
        let at = runtime.elements().into_iter().find(|one| one.focused);
        let at = at.and_then(|one| one.key);
        assert_eq!(at.as_deref(), Some("fork-answer"), "under a menu: {under}");
        assert_eq!(over(&runtime), under);
        let sent = actions(&runtime).len();
        runtime.key(KeyEvent::from(Key::Text(" ".to_owned())));
        settle(&mut runtime);
        let forks = actions(&runtime)[sent..].iter();
        let forks = forks.filter(|one| match one {
            Action::Call { call, .. } => call.payload["type"] == "thread.fork",
            _ => false,
        });
        assert_eq!(forks.count(), usize::from(!under), "under a menu: {under}");
    }
}

#[test]
fn an_answer_is_forked_from_and_a_refusal_is_said() {
    let mut runtime = scene("tools");
    press_fork(&mut runtime);
    let (number, payload) = asked(&runtime);
    assert_eq!(payload["type"], "thread.fork");
    assert_eq!(payload["sourceThreadId"], "t1");
    assert_eq!(
        payload["sourcePoint"],
        json!({"type": "run", "runId": "r1"})
    );
    let title = main_of(&runtime).thread_row().expect("a row").title.clone();
    assert_eq!(payload["title"], format!("{title} fork"));

    // Under way, a second press asks nothing.
    let sent = actions(&runtime).len();
    press_fork(&mut runtime);
    assert_eq!(actions(&runtime).len(), sent);

    let refused = Refusal {
        tag: "OrchestrationV2DispatchCommandError".into(),
        text: "Thread t1 was deleted.".into(),
    };
    answered(&mut runtime, number, Err(refused));
    let notice = main_of(&runtime).notice.as_deref();
    assert_eq!(notice, Some("Thread t1 was deleted."));
    // Not as part of a double press.
    for _ in 0..60 {
        runtime.frame(FRAME);
    }
    press_fork(&mut runtime);
    assert_eq!(actions(&runtime).len(), sent + 1);
}

#[test]
fn a_fork_opens_once_it_is_listed_unless_the_user_has_gone_elsewhere() {
    for leaves in [false, true] {
        let mut runtime = scene("tools");
        press_fork(&mut runtime);
        let (number, payload) = asked(&runtime);
        let target = payload["targetThreadId"]
            .as_str()
            .expect("an id")
            .to_owned();
        answered(&mut runtime, number, Ok(json!({"sequence": 1})));
        assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            if leaves {
                main.open_thread("t2");
            }
            let mut view = main.view.clone();
            let mut shell = (*view.shell).clone();
            let mut row = (*shell.threads[0]).clone();
            row.id.clone_from(&target);
            shell.threads.push(row.into());
            view.shell = shell.into();
            main.show_at_once(view);
        });
        settle(&mut runtime);
        let open = if leaves { "t2" } else { target.as_str() };
        assert_eq!(main_of(&runtime).thread_id(), Some(open));
    }
}

#[test]
fn a_fork_says_where_it_came_from_and_forks_its_inherited_answers_there() {
    let mut runtime = scene("forked");
    // The first of the two is the one the thread has from its source.
    runtime.click("fork-answer");
    settle(&mut runtime);
    assert_eq!(asked(&runtime).1["sourceThreadId"], "t2");
    runtime.click("forked");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
}

#[test]
fn a_fork_whose_source_is_gone_from_the_list_opens_it_only_when_the_server_still_has_it() {
    for still in [false, true] {
        let mut runtime = scene("forked");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            let mut shell = (*view.shell).clone();
            shell.threads.retain(|row| row.id != "t2");
            view.shell = shell.into();
            main.show_at_once(view);
        });
        settle(&mut runtime);
        let open = main_of(&runtime).thread_id().map(str::to_owned);
        runtime.click("forked");
        settle(&mut runtime);
        let (number, payload) = asked(&runtime);
        assert_eq!(payload, json!({"threadIds": ["t2"]}));
        // Of a deleted thread the server says nothing.
        let found = json!({"t2": {"title": "The source", "projectId": "p1"}});
        let found = if still { found } else { json!({}) };
        answered(&mut runtime, number, Ok(found));
        let gone = (runtime.elements().into_iter()).any(|one| {
            let name = one.accessible_name.unwrap_or_default();
            name.contains("This thread is no longer available")
        });
        assert_eq!(gone, !still);
        let shown = main_of(&runtime).thread_id().map(str::to_owned);
        assert_eq!(shown, if still { Some("t2".to_owned()) } else { open });
    }
}

fn answers(runtime: &Runtime<App>) -> Vec<String> {
    let thread = runtime.state.main().and_then(|main| main.thread());
    let items = thread.iter().flat_map(|thread| thread.items.iter());
    let said = items.filter_map(|item| match &item.kind {
        Kind::Assistant {
            text,
            streaming: false,
        } => Some(text.clone()),
        _ => None,
    });
    said.collect()
}

#[test]
fn a_thread_is_forked_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "the answer and its button", |runtime| {
        runtime.find("fork-answer").is_some()
    });

    runtime.click("fork-answer");
    until(&mut runtime, "the fork", |runtime| {
        let main = runtime.state.main();
        let row = main.and_then(|main| main.thread_row());
        row.is_some_and(|row| row.title == "First thread fork") && runtime.find("forked").is_some()
    });
    assert_eq!(answers(&runtime), ["You said: Is the lamp on?"]);
    let fork = main_of(&runtime).thread_id().expect("the fork").to_owned();

    // It goes on by itself.
    runtime.click("message");
    enter(&mut runtime, "And the horn?");
    until(&mut runtime, "the fork's own answer", |runtime| {
        answers(runtime).len() == 2
    });
    let open = |runtime: &Runtime<App>, id: &str| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread_id() == Some(id))
    };
    runtime.click("forked");
    until(&mut runtime, "the source and its fork", |runtime| {
        open(runtime, "one")
            && answers(runtime) == ["You said: Is the lamp on?"]
            && runtime.find(&format!("relative-{fork}")).is_some()
    });

    // Back through the card, and what the fork did goes to the source.
    runtime.click(&format!("relative-{fork}"));
    until(&mut runtime, "the fork and its button", |runtime| {
        // Off until the fork's run has ended, which is told after its answer.
        let ready = { runtime.elements().into_iter() }
            .any(|one| one.key.as_deref() == Some("merge-back") && !one.disabled);
        open(runtime, &fork) && answers(runtime).len() == 2 && ready
    });
    runtime.click("merge-back");
    until(&mut runtime, "merged back", |runtime| open(runtime, "one"));
    assert_eq!(main_of(&runtime).notice, None);

    // The source's agent is let go, after which there is nothing to disconnect.
    until(&mut runtime, "the session", |runtime| {
        runtime.find("lineage-actions").is_some()
    });
    runtime.click("lineage-actions");
    settle(&mut runtime);
    runtime.click("disconnect-session");
    until(&mut runtime, "no session", |runtime| {
        runtime.find("lineage-actions").is_none()
    });
    assert_eq!(main_of(&runtime).notice, None);
    drop(runtime);
    tokio.block_on(server.kill());
}
