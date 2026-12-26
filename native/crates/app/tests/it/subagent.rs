//! A subagent's row under the turn that started it, its tab beside that thread, and its own thread,
//! against the real server.

use std::sync::Arc;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::preferences::setting;
use talia_native_client::thread::agent::{Agent, Record, State};
use talia_native_client::thread::{Kind, ThreadView};
use talia_native_client::timeline::Row;
use talia_native_client::workflows::tool;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::{FRAME, enter, scene};

/// The configuration of a server with Claude's first account and one called "Claude Work".
fn two_accounts_of_claude() -> Value {
    let one = |id: &str| {
        let model = json!({"slug": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5"});
        json!({"instanceId": id, "driver": "claudeAgent", "enabled": true, "models": [model]})
    };
    let mut work = one("claude_work");
    work["displayName"] = "Claude Work".into();
    json!({"providers": [one("claudeAgent"), work]})
}

/// The scene with a second account of Claude, `claude_work`, on which every thread and every
/// subagent that the panel knows of ran. `thread` is one that takes no messages.
fn on_a_second_account(scene_name: &str, thread: &str) -> Runtime<App> {
    let mut runtime = scene(scene_name);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        main.set_config(&two_accounts_of_claude());
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        for row in &mut shell.threads {
            let row = Arc::make_mut(row);
            row.provider = "claude_work".into();
            row.selection.instance_id = "claude_work".into();
            if row.id == thread {
                // It takes no messages: its bar stands in place of the field.
                row.runs_under = Some("t2".into());
            }
        }
        view.shell = Arc::new(shell);
        let open = view.thread.as_deref().cloned().expect("a thread");
        let records = open.subagents.iter().map(|record| {
            Arc::new(Record {
                provider_instance_id: Some("claude_work".into()),
                ..(**record).clone()
            })
        });
        let subagents = records.collect();
        view.thread = Some(Arc::new(ThreadView { subagents, ..open }));
        main.show_at_once(view);
    });
    crate::settle(&mut runtime);
    runtime
}

/// How many signs of Claude, and how many general ones, stand inside the element keyed `place`.
fn signs(runtime: &Runtime<App>, place: &str) -> (usize, usize) {
    let count = |sign| drawn(runtime, place, sign);
    (count("sign-claude"), count("sign-agent"))
}

/// How often the sign keyed `sign` stands inside the element keyed `place`.
fn drawn(runtime: &Runtime<App>, place: &str, sign: &str) -> usize {
    let elements = runtime.elements();
    let inside = elements
        .iter()
        .filter(|one| one.path.split('/').any(|part| part == place));
    inside
        .filter(|one| one.key.as_deref() == Some(sign))
        .count()
}

#[test]
fn a_second_account_of_claude_has_claudes_logo_in_the_subagents_list() {
    // Six rows ran on that account, one of them of a subagent's own subagent. The last is a
    // linked machine's, whose accounts are not known here: it goes by its record's program.
    let runtime = on_a_second_account("subagent-panel", "t1");
    assert_eq!(signs(&runtime, "subagents-rows"), (6, 0));
    assert_eq!(drawn(&runtime, "subagents-rows", "sign-codex"), 1);
}

#[test]
fn a_second_account_of_claude_has_claudes_logo_on_a_subagents_tab_and_its_bar() {
    // The subagent's own thread.
    let runtime = on_a_second_account("subagent-thread", "t1");
    assert_eq!(signs(&runtime, "subagent-bar"), (1, 0));
    // Its tab beside the thread above: the header over it and the bar under it.
    let runtime = on_a_second_account("subagent-beside", "oil-thread");
    assert_eq!(signs(&runtime, "agent-header"), (1, 0));
    assert_eq!(signs(&runtime, "subagent-bar"), (1, 0));
}

/// The accounts that the tabs inside the element keyed `place` name, and the letters they show.
fn tabs(runtime: &Runtime<App>, place: &str) -> Vec<(String, String)> {
    let elements = runtime.elements();
    let inside = |one: &&rune::ElementInfo| one.path.split('/').any(|part| part == place);
    let tabs = { elements.iter() }
        .filter(inside)
        .filter(|one| one.key.as_deref() == Some("provider-badge"));
    let tabs = tabs.map(|tab| {
        let under = format!("{}/", tab.path);
        let letters = { elements.iter() }
            .filter(|one| one.path.starts_with(&under))
            .filter_map(|one| one.text.clone())
            .collect();
        (tab.label.clone().unwrap_or_default(), letters)
    });
    tabs.collect()
}

/// `count` tabs of the account called `name`.
fn all_of(name: &str, letters: &str, count: usize) -> Vec<(String, String)> {
    vec![(name.to_owned(), letters.to_owned()); count]
}

#[test]
fn each_subagent_of_the_panel_says_which_of_two_accounts_it_ran_on() {
    assert_eq!(tabs(&scene("subagent-panel"), "subagents-rows"), []);
    let runtime = on_a_second_account("subagent-panel", "t1");
    // The linked machine's row has none: its accounts are not known here.
    assert_eq!(
        tabs(&runtime, "subagents-rows"),
        all_of("Claude Work", "CW", 6)
    );
}

#[test]
fn a_subagents_bar_says_its_account_and_the_header_of_its_tab_does_not() {
    assert_eq!(tabs(&scene("subagent-thread"), "subagent-bar"), []);
    let runtime = on_a_second_account("subagent-thread", "t1");
    assert_eq!(
        tabs(&runtime, "subagent-bar"),
        all_of("Claude Work", "CW", 1)
    );
    let runtime = on_a_second_account("subagent-beside", "oil-thread");
    assert_eq!(
        tabs(&runtime, "subagent-bar"),
        all_of("Claude Work", "CW", 1)
    );
    // `SideThreadPane` has the logo alone.
    assert_eq!(tabs(&runtime, "agent-header"), []);
}

#[test]
fn a_delegated_task_says_its_account_on_its_line_and_under_the_pointer() {
    let lines = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let lines = elements
            .iter()
            .filter(|one| one.key.as_deref() == Some("subagent"));
        let helps = lines.map(|one| one.help.clone().unwrap_or_default());
        helps.collect::<Vec<_>>()
    };
    let mut runtime = scene("subagents");
    assert_eq!(tabs(&runtime, "subagent"), []);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        main.set_config(&two_accounts_of_claude());
        let view = main.view.clone();
        main.show_at_once(view);
    });
    crate::settle(&mut runtime);
    // They ran on the first account, which a second one now stands beside.
    let helps = lines(&runtime);
    assert!(!helps.is_empty());
    assert_eq!(
        tabs(&runtime, "subagent"),
        all_of("Claude", "CL", helps.len())
    );
    for help in helps {
        assert!(help.lines().any(|line| line == "Claude"), "{help}");
    }
}

#[test]
fn the_lineage_of_a_thread_says_which_account_each_is_on() {
    assert_eq!(tabs(&scene("subagent-card"), "lineage"), []);
    let runtime = on_a_second_account("subagent-card", "oil-thread");
    let shown = tabs(&runtime, "lineage");
    assert!(
        shown.iter().any(|(name, _)| name == "Claude Work"),
        "{shown:?}"
    );
}

/// The only subagent of the open thread.
fn agent(runtime: &Runtime<App>) -> Option<Agent> {
    let thread = runtime.state.main()?.thread()?;
    thread.items.iter().find_map(|item| match &item.kind {
        Kind::Agent(agent) => Some((**agent).clone()),
        _ => None,
    })
}

/// The path of the element whose label begins so.
fn labelled(runtime: &Runtime<App>, beginning: &str) -> Option<String> {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| {
        let label = one.label.as_deref();
        label.is_some_and(|label| label.starts_with(beginning))
    });
    found.map(|one| one.path.clone())
}

/// Presses it. A conversation follows its end, so what has gone out of sight above is brought in
/// with the wheel and pressed where it then stands: `click` settles the window first, which puts
/// the conversation back at its end. A working subagent's mark turns for ever, so nothing here
/// waits for the window to come to rest.
fn press(runtime: &mut Runtime<App>, beginning: &str) {
    until(runtime, beginning, |runtime| {
        labelled(runtime, beginning).is_some()
    });
    let path = labelled(runtime, beginning).expect("the element");
    if runtime.try_click(&path).is_ok() {
        runtime.frame(FRAME);
        return;
    }
    let rect = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let found = elements.iter().find(|one| one.path == path);
        found.expect("the element").rect
    };
    let [x, y, w, _] = rect(runtime);
    runtime.wheel(x + w / 2.0, SIZE.1 / 2.0, SIZE.1 / 2.0 - y);
    runtime.frame(FRAME);
    let [x, y, w, h] = rect(runtime);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    // Between the tab strip and the composer.
    assert!(
        (44.0..700.0).contains(&y),
        "{beginning:?} is out of sight, at {y}"
    );
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

fn open_thread(runtime: &Runtime<App>) -> Option<&str> {
    runtime.state.main().and_then(|main| main.thread_id())
}

#[test]
fn a_subagent_has_its_row_and_opens_beside_its_parent_from_it() {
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
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("message");
    enter(&mut runtime, "delegate wait for the tide");
    // The parent's turn is over once it has handed the task out; the subagent goes on.
    until(&mut runtime, "a subagent at work", |runtime| {
        let main = runtime.state.main();
        let done = main.is_some_and(|main| !main.is_running());
        let works = agent(runtime).is_some_and(|agent| agent.state == State::Running);
        done && works
    });
    let title = agent(&runtime).expect("the subagent").title;
    let open = format!("Open {title}");

    let child = agent(&runtime).and_then(|agent| agent.thread);
    let child = child.expect("the thread of the subagent");

    // From the panel "Subagents" it opens beside the thread, and leads back there.
    runtime.click("panel-toggle");
    runtime.frame(FRAME);
    runtime.click("open:a");
    runtime.frame(FRAME);
    let line = format!("subagent-open:thread:{child}");
    until(&mut runtime, "its line in the panel", |runtime| {
        runtime.find(&line).is_some()
    });
    runtime.click(&line);
    until(&mut runtime, "the way back to the panel", |runtime| {
        runtime.find("agent-back").is_some()
    });
    assert!(runtime.find(&line).is_none());
    runtime.click("agent-back");
    until(&mut runtime, "the panel again", |runtime| {
        runtime.find(&line).is_some()
    });
    assert_eq!(open_thread(&runtime), Some("one"));

    // The panel is a tab before the conversation, whose pill has it while it works.
    press(&mut runtime, "First thread");
    runtime.click("pill-line");
    press(&mut runtime, &open);
    until(&mut runtime, "it beside its parent", |runtime| {
        let chat = runtime.state.main().and_then(|main| main.side_chat(&child));
        let asked = chat.is_some_and(|chat| {
            chat.rows.iter().any(|row| {
                matches!(row, Row::Item(item) if matches!(
                    &item.kind,
                    Kind::User { text, .. } if text.contains("wait for the tide")
                ))
            })
        });
        asked && labelled(runtime, "Stop subagent").is_some()
    });
    assert_eq!(open_thread(&runtime), Some("one"));
    // A subagent the server itself started takes messages, unlike one of the agent's program.
    assert!(labelled(&runtime, "Subagent message").is_some());
    press(&mut runtime, "Stop subagent");
    until(&mut runtime, "the subagent stopped", |runtime| {
        agent(runtime).is_some_and(|agent| agent.state == State::Stopped)
    });
    press(&mut runtime, "Open in main view");
    until(&mut runtime, "its thread in the main view", |runtime| {
        open_thread(runtime) == Some(child.as_str()) && runtime.find("message").is_some()
    });

    runtime.click("one/card");
    runtime.frame(FRAME);
    // The parent answers the stopped task: with that the conversation is longer than its pane,
    // and what is pressed next stands above the window.
    until(
        &mut runtime,
        "the parent, with the subagent stopped and its answer to that",
        |runtime| {
            let stopped = agent(runtime).is_some_and(|agent| agent.state == State::Stopped);
            let done = runtime.state.main().is_some_and(|main| !main.is_running());
            let answered = runtime.elements().iter().any(|one| {
                let said = one.text.as_deref();
                said.is_some_and(|said| said.contains("Child task ended with status"))
            });
            open_thread(runtime) == Some("one") && stopped && done && answered
        },
    );
    // What is over goes under the fold of its turn, and is there once that is opened.
    until(&mut runtime, "the row folded away", |runtime| {
        labelled(runtime, &open).is_none()
    });
    press(&mut runtime, "Worked for");
    until(&mut runtime, "the row under the opened fold", |runtime| {
        labelled(runtime, &open).is_some()
    });
    assert!(labelled(&runtime, "Stopped").is_some());
    // Under the pointer: its whole title, what it ran on, how it ended and after how long.
    let elements = runtime.elements();
    let hover = elements.iter().find_map(|one| {
        let help = one.help.as_deref()?;
        help.starts_with(&title).then_some(help)
    });
    let hover = hover.expect("the hover text of the row");
    let ended = |word: &str| hover.lines().any(|line| line.starts_with(word));
    assert!(ended("Interrupted · ") || ended("Cancelled · "), "{hover}");
    // Where the settings say "Main view", the row opens the subagent in its parent's place.
    runtime.update(|app, _| {
        let target = setting("sideThreadOpenTarget").expect("the setting");
        app.set_setting(target, "main".into());
    });
    press(&mut runtime, &open);
    until(
        &mut runtime,
        "its thread in the main view again",
        |runtime| open_thread(runtime) == Some(child.as_str()),
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_subagent_that_waits_marks_its_parent_and_its_row_leads_to_the_answer() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let access = "approval-required";
        server
            .create_thread_in(&session, "one", "First thread", access)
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
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("message");
    enter(&mut runtime, "delegate need a permission");
    // The row of the parent says it in the list, and its thread says who asks.
    until(&mut runtime, "the parent marked", |runtime| {
        labelled(runtime, "First thread, pending approval").is_some()
    });
    let title = agent(&runtime).expect("the subagent").title;
    let open = format!("Open {title}");
    assert!(labelled(&runtime, &open).is_some());

    press(&mut runtime, &open);
    press(&mut runtime, "Open in main view");
    until(&mut runtime, "its thread", |runtime| {
        open_thread(runtime).is_some_and(|id| id != "one")
    });
    until(&mut runtime, "its approval", |runtime| {
        runtime.find("approve").is_some()
    });
    crate::stands(&mut runtime);
    runtime.click("approve");
    runtime.frame(FRAME);
    runtime.click("one/card");
    runtime.frame(FRAME);
    until(&mut runtime, "the parent, no longer marked", |runtime| {
        let marked = labelled(runtime, "First thread, pending approval").is_some();
        open_thread(runtime) == Some("one") && !marked
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_subagents_approval_is_answered_from_the_thread_above_it() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let access = "approval-required";
        server
            .create_thread_in(&session, "one", "First thread", access)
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
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("message");
    enter(&mut runtime, "delegate need a permission");
    until(&mut runtime, "the card of the subagent", |runtime| {
        labelled(runtime, "Approval from ").is_some() && runtime.find("approve").is_some()
    });
    assert!(labelled(&runtime, "Open subagent").is_some());
    crate::stands(&mut runtime);
    runtime.click("approve");
    runtime.frame(FRAME);
    until(&mut runtime, "the card gone, and the mark", |runtime| {
        let marked = labelled(runtime, "First thread, pending approval").is_some();
        labelled(runtime, "Approval from ").is_none() && !marked
    });
    assert_eq!(open_thread(&runtime), Some("one"));
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_subagents_row_says_that_it_is_the_one_shown_beside_the_conversation() {
    let selected = |name: &str| {
        let nodes = scene(name).accessibility_tree().nodes;
        let mut rows = nodes.iter().map(|(_, node)| node);
        let row = rows.find(|node| node.label() == Some("Open Measure the oil"));
        row.expect("its row").is_selected()
    };
    assert_eq!(selected("subagent-beside"), Some(true));
    // The same thread without the tab.
    assert_ne!(selected("subagent-approvals"), Some(true));
}

fn words(runtime: &Runtime<App>, key: &str) -> String {
    let all = runtime.elements();
    let line = all.iter().find(|one| one.path.ends_with(key));
    let line = line.expect(key).path.clone();
    let inside = all.into_iter();
    let inside = inside.filter(|one| one.path.starts_with(&line));
    inside
        .filter_map(|one| one.text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_row_of_the_panel_says_which_server_has_a_subagent_and_whether_it_is_beside() {
    let mut runtime = scene("subagent-panel");
    let far = words(&runtime, "subagent-line:remote:e2:far");
    assert!(far.contains("on harbour-box"), "{far}");

    // The dot of a thread that has a tab beside this one.
    let dot = "Open beside this thread";
    assert!(labelled(&runtime, dot).is_none());
    runtime.click("subagent-open:thread:lamp-thread");
    runtime.frame(FRAME);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::Subagents);
    });
    runtime.frame(FRAME);
    assert!(labelled(&runtime, dot).is_some());
}

#[test]
fn a_row_of_the_panel_names_its_branch_and_says_more_under_the_pointer() {
    let mut runtime = crate::scene("subagent-panel");
    let told = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let row = elements.iter().find(|one| {
            let key = one.key.as_deref();
            key == Some("subagent-open:thread:oil-thread")
        });
        row.and_then(|row| row.help.clone())
            .expect("the hover text")
    };
    let hover = told(&runtime);
    assert!(hover.starts_with("Measure the oil\n"), "{hover}");
    assert!(hover.contains("Reading the gauge of the tank"), "{hover}");
    // A row names its thread's branch only where that is not the one of the thread above.
    let work_on = |runtime: &mut Runtime<App>, branch: Option<&str>| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            let above = main.thread_row().and_then(|row| row.branch.clone());
            let shell = Arc::make_mut(&mut main.view.shell);
            let mut rows = shell.threads.iter_mut();
            let row = rows.find(|row| row.id == "oil-thread").expect("its thread");
            Arc::make_mut(row).branch = branch.map(str::to_owned).or(above);
        });
        runtime.frame(FRAME);
    };
    work_on(&mut runtime, None);
    assert!(runtime.find("subagent-branch:thread:oil-thread").is_none());
    work_on(&mut runtime, Some("lamp-oil"));
    assert!(runtime.find("subagent-branch:thread:oil-thread").is_some());
}

#[test]
fn a_workflows_row_of_the_panel_has_its_phases_and_agents() {
    let mut runtime = crate::scene("subagent-panel-workflow");
    let said = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let found = elements
            .iter()
            .find(|one| one.key.as_deref() == Some(key))?;
        found.label.clone()
    };
    let fold = "subagent-fold:subagent:node:review";
    let read = "subagent-phase:subagent:node:review:0";
    let tests = "subagent-member-open:subagent:node:review:1";
    let deeper = "subagent-line:thread:deeper";
    // A workflow at work is open, and so is a phase that is.
    assert_eq!(
        said(&runtime, fold).as_deref(),
        Some("Collapse signal-review")
    );
    assert_eq!(
        said(&runtime, read).as_deref(),
        Some("Collapse Read phase, running")
    );
    let sources = "subagent-member-open:subagent:node:review:0";
    assert_eq!(
        said(&runtime, sources).as_deref(),
        Some("read the sources, Done")
    );
    assert_eq!(
        said(&runtime, tests).as_deref(),
        Some("read the tests, Running")
    );
    // What an agent has started is under it.
    assert!(runtime.find(deeper).is_some());
    let hover = runtime.elements().iter().find_map(|one| {
        let help = one.help.clone();
        help.filter(|_| one.key.as_deref() == Some(sources))
    });
    let hover = hover.expect("the hover text");
    assert!(hover.contains("The sources read well."), "{hover}");

    runtime.click(read);
    runtime.frame(FRAME);
    assert!(runtime.find(tests).is_none());
    assert!(runtime.find(deeper).is_none());
    runtime.click(fold);
    runtime.frame(FRAME);
    assert!(runtime.find(read).is_none());
    assert_eq!(
        said(&runtime, fold).as_deref(),
        Some("Expand signal-review")
    );
    runtime.click(fold);
    runtime.frame(FRAME);
    assert_eq!(
        said(&runtime, read).as_deref(),
        Some("Expand Read phase, running")
    );

    // It does not close by itself when its work is done.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let open = Arc::make_mut(main.view.thread.as_mut().expect("its thread"));
        let mut workflows = open.workflows.to_vec();
        for workflow in &mut workflows {
            let workflow = Arc::make_mut(workflow);
            workflow.state = tool::State::Completed;
            for member in workflow.phases.iter_mut().flat_map(|one| &mut one.members) {
                member.state = tool::State::Completed;
            }
        }
        open.workflows = workflows.into();
    });
    runtime.frame(FRAME);
    assert_eq!(
        said(&runtime, fold).as_deref(),
        Some("Collapse signal-review")
    );

    runtime.click(read);
    runtime.frame(FRAME);
    runtime.click(tests);
    runtime.frame(FRAME);
    // The list does not have it: it opens beside, and the thread stays.
    assert_eq!(open_thread(&runtime), Some("t1"));
    let shown = runtime.state.main().and_then(|main| main.surface());
    assert_eq!(shown, Some(&Surface::Side("thread-tests".into())));
}

#[test]
fn a_subagent_on_a_linked_machine_has_its_rows_and_opens_there() {
    let mut runtime = crate::scene("subagent-panel-linked");
    let found = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let one = elements.iter().find(|one| one.key.as_deref() == Some(key));
        one.cloned().expect(key)
    };
    let said = |runtime: &Runtime<App>, words: &str| {
        let elements = runtime.elements();
        { elements.iter() }.any(|one| one.text.as_deref() == Some(words))
    };
    assert!(said(&runtime, "on Reef"));
    assert!(said(&runtime, "on Tide"));
    // The paired machine's title for the thread is the row's.
    let paired = "subagent-open:remote:env-reef:reef-thread";
    let words = found(&runtime, paired).label;
    assert_eq!(words.as_deref(), Some("Sound the reef"));
    let other = "subagent-open:remote:env-tide:tide-thread";
    runtime.click(other);
    runtime.frame(FRAME);
    // It is read in a tab beside the thread, which stays.
    assert_eq!(open_thread(&runtime), Some("t1"));
    press(&mut runtime, "Back to subagents");
    runtime.click(paired);
    runtime.frame(FRAME);
    assert_eq!(open_thread(&runtime), Some("reef-thread"));
}

/// The configuration comes by its own stream, at times after the list. Nothing else may move on
/// an idle server, so the families are read then too.
#[test]
fn an_open_thread_s_family_is_read_when_the_configuration_comes_after_the_list() {
    const FAMILY: &str = "orchestration.getThreadFamily";
    let mut runtime = scene("tools");
    let offered = |runtime: &mut Runtime<App>, offered: bool| {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("main");
            let mut config = main.server_config().value().clone();
            config["environment"]["capabilities"]["shellThreadFamilies"] = offered.into();
            main.set_config(&config);
        });
        crate::settle(runtime);
    };
    offered(&mut runtime, false);
    assert!(crate::threads::asked(&runtime, FAMILY).is_none());
    offered(&mut runtime, true);
    let (_, call) = crate::threads::asked(&runtime, FAMILY).expect("the family is asked for");
    let open = runtime.state.main().and_then(|main| main.thread_id());
    assert_eq!(call.payload["threadId"].as_str(), open);
}

/// The window as somebody has it who starts the app, on the store the last one left.
fn started(home: &Home) -> Runtime<App> {
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

/// The server's own list leaves a subagent at rest out, so its family is read.
#[test]
fn a_subagent_at_rest_is_still_there_after_the_app_starts_again() {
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
    let mut runtime = started(&home);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("message");
    enter(&mut runtime, "delegate wait for the tide");
    until(&mut runtime, "a subagent at work", |runtime| {
        let main = runtime.state.main();
        let done = main.is_some_and(|main| !main.is_running());
        done && agent(runtime).is_some_and(|agent| agent.state == State::Running)
    });
    let subagent = agent(&runtime).expect("the subagent");
    let child = subagent.thread.expect("its thread");
    // While it works its row is in the pill, not in the conversation.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.turn_pill(talia_native::app::pill::About::Work);
    });
    press(&mut runtime, &format!("Open {}", subagent.title));
    until(&mut runtime, "it beside its parent", |runtime| {
        labelled(runtime, "Stop subagent").is_some()
    });
    press(&mut runtime, "Stop subagent");
    until(&mut runtime, "the subagent stopped", |runtime| {
        agent(runtime).is_some_and(|agent| agent.state == State::Stopped)
    });
    drop(runtime);

    let mut runtime = started(&home);
    let gone = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        elements.iter().any(|one| {
            let said = one.text.as_deref().or(one.label.as_deref());
            said.is_some_and(|said| {
                said == "This thread is no longer available."
                    || said == "This side chat was deleted."
            })
        })
    };
    until(
        &mut runtime,
        "the subagent's row from its family",
        |runtime| {
            assert!(!gone(runtime), "it is called gone");
            let main = runtime.state.main();
            // The copy of the last list still has the row: wait for the server's own and the family.
            main.is_some_and(|main| {
                let shell = &main.view.shell;
                let read = !shell.copied && shell.settled.contains("one");
                read && shell.thread(&child).is_some_and(|row| row.kin.agent)
            })
        },
    );
    until(&mut runtime, "its tab, as before", |runtime| {
        labelled(runtime, "Subagent message").is_some()
    });
    assert!(!gone(&runtime));
    assert_eq!(open_thread(&runtime), Some("one"));

    // In its parent's place it stays too, though the list does not have it.
    press(&mut runtime, "Open in main view");
    until(&mut runtime, "its thread in the main view", |runtime| {
        open_thread(runtime) == Some(child.as_str()) && runtime.find("message").is_some()
    });
    drop(runtime);
    let mut runtime = started(&home);
    until(&mut runtime, "it again, where it was left", |runtime| {
        let main = runtime.state.main();
        let listed = main.is_some_and(|main| {
            !main.view.shell.copied && main.view.shell.thread(&child).is_some()
        });
        listed && open_thread(runtime) == Some(child.as_str())
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
