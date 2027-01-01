//! The card's "Lineage": relatives, merging a fork back, disconnecting the agent's session.

use std::cell::Cell;
use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::forks::Agents;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, poll};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::connection::State as Connection;
use talia_native_client::forks::Origins;
use talia_native_client::forks::lineage::Sessions;
use talia_native_client::shell::ShellView;
use talia_native_client::tabs::Direction;
use talia_native_client::{Action, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use super::{answered, asked};
use crate::double_press::{middle, places, press, wait};
use crate::held_keys::tab_to;
use crate::server::{now, until};
use crate::window::{actions, main_of, stops_of, toast, toasted};
use crate::{FRAME, enter, scene, scene_timed, settle};

fn change(runtime: &mut Runtime<App>, run: impl FnOnce(&mut Main) + 'static) {
    runtime.update(move |app, _| run(app.main_mut().expect("the main screen")));
    settle(runtime);
}

fn refusal() -> Refusal {
    Refusal {
        tag: "OrchestrationV2DispatchCommandError".into(),
        text: "Thread t1 was deleted.".into(),
    }
}

#[test]
fn a_thread_lists_its_relatives_and_each_is_a_way_there() {
    let mut runtime = scene("lineage");
    let parent = runtime.find("relative-t2").expect("the parent");
    let fork = runtime.find("relative-t4").expect("the fork");
    assert!(parent.1 < fork.1, "the parent comes first");
    runtime.click("lineage-heading");
    settle(&mut runtime);
    assert!(runtime.find("relative-t2").is_none());
    runtime.click("lineage-heading");
    settle(&mut runtime);
    runtime.click("relative-t4");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
}

#[test]
fn a_fork_is_merged_back_and_a_failure_is_said() {
    let mut runtime = scene("lineage");
    runtime.click("merge-back");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime);
    assert_eq!(payload["type"], "thread.merge_back");
    assert_eq!(payload["sourceThreadId"], "t1");
    assert_eq!(payload["targetThreadId"], "t2");
    assert_eq!(
        payload["sourcePoint"],
        json!({"type": "run", "runId": "r1"})
    );
    // Under way, a second press asks nothing.
    let sent = actions(&runtime).len();
    runtime.click("merge-back");
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), sent);

    answered(&mut runtime, number, Err(refusal()));
    assert_eq!(toasted(&runtime), toast("Could not merge back", ""));
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    runtime.click("merge-back");
    settle(&mut runtime);
    let (number, _) = asked(&runtime);
    answered(&mut runtime, number, Ok(json!({"sequence": 2})));
    assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
}

#[test]
fn every_session_is_disconnected_in_turn() {
    let mut runtime = scene("lineage");
    runtime.click("lineage-actions");
    settle(&mut runtime);
    runtime.click("disconnect-session");
    settle(&mut runtime);
    let (first, payload) = asked(&runtime);
    assert_eq!(payload["type"], "provider-session.detach");
    assert_eq!(payload["providerSessionId"], "s0");
    assert_eq!(payload["reason"], "client-requested");
    answered(&mut runtime, first, Ok(json!({"sequence": 2})));
    let (second, payload) = asked(&runtime);
    assert_eq!(payload["providerSessionId"], "s1");
    answered(&mut runtime, second, Err(refusal()));
    let said = toast("Could not disconnect agent session", "");
    assert_eq!(toasted(&runtime), said);
}

/// The menu of "Lineage actions" stands over the card: no row of it gives way, and what a press
/// beside the menu was on is not pressed.
#[test]
fn the_menu_stands_over_the_card_and_a_press_beside_it_only_closes_it() {
    let mut runtime = scene("lineage");
    let before = runtime.find("relative-t4").expect("the fork");
    let asked = actions(&runtime).len();
    runtime.click("lineage-actions");
    settle(&mut runtime);
    assert!(runtime.find("disconnect-session").is_some());
    assert_eq!(runtime.find("relative-t4"), Some(before));
    let fork = middle(places(&runtime, "relative-t4")[0]);
    press(&mut runtime, fork);
    settle(&mut runtime);
    assert!(runtime.find("disconnect-session").is_none());
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert_eq!(actions(&runtime).len(), asked);
}

#[test]
fn the_second_of_two_quick_presses_does_not_disconnect() {
    let mut runtime = scene("lineage");
    let asked = actions(&runtime).len();
    wait(&mut runtime, 1.0);
    let dots = middle(places(&runtime, "lineage-actions")[0]);
    press(&mut runtime, dots);
    press(&mut runtime, dots);
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), asked);
}

/// And so does a second Return, though the first one has put the keyboard on the entry. Once the
/// menu has stood, Return chooses it.
#[test]
fn return_twice_on_the_dots_does_not_disconnect() {
    thread_local!(static PASSED: Cell<i64> = const { Cell::new(0) });
    let mut runtime = scene_timed("lineage", || scenes::NOW + PASSED.get());
    let asked = actions(&runtime).len();
    wait(&mut runtime, 1.0);
    tab_to(&mut runtime, "lineage-actions");
    for _ in 0..2 {
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
    }
    assert_eq!(actions(&runtime).len(), asked);
    assert!(runtime.find("disconnect-session").is_some());
    PASSED.set(1_000);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let (_, payload) = super::asked(&runtime);
    assert_eq!(payload["type"], "provider-session.detach");
    assert!(runtime.find("disconnect-session").is_none());
}

#[test]
fn the_menu_is_not_up_again_after_the_thread_was_left() {
    for away in [
        |runtime: &mut Runtime<App>| change(runtime, |main| main.open_thread("t4")),
        |runtime: &mut Runtime<App>| change(runtime, |main| main.open_thread("t2")),
    ] {
        let mut runtime = scene("lineage");
        runtime.click("lineage-actions");
        settle(&mut runtime);
        away(&mut runtime);
        assert!(runtime.find("disconnect-session").is_none());
        change(&mut runtime, |main| main.open_thread("t1"));
        assert!(runtime.find("lineage-actions").is_some());
        assert!(runtime.find("disconnect-session").is_none());
    }
}

/// The thread is taken away elsewhere while the menu is up with another conversation under it, and
/// its pane closes with it: what was in that pane says nothing more.
#[test]
fn the_menu_of_a_pane_that_closed_is_not_up_again() {
    let mut runtime = scene("lineage");
    // One above the other, where the card keeps its place beside them.
    change(&mut runtime, |main| main.open_beside("t4", Direction::Down));
    change(&mut runtime, |main| main.open_thread("t1"));
    let before = main_of(&runtime).view.clone();
    runtime.click("lineage-actions");
    settle(&mut runtime);
    assert!(runtime.find("disconnect-session").is_some());
    change(&mut runtime, |main| {
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        shell.threads.retain(|row| row.id != "t1");
        view.shell = Arc::new(shell);
        main.show_at_once(view);
    });
    assert!(main_of(&runtime).pane_of("t1").is_none(), "its pane stays");
    let back = before.clone();
    change(&mut runtime, move |main| {
        main.show_at_once(back);
        main.open_thread("t1");
    });
    change(&mut runtime, move |main| main.show_at_once(before));
    assert!(runtime.find("lineage-actions").is_some());
    assert!(runtime.find("disconnect-session").is_none());
}

/// The sessions end while the menu is up, and there are new ones later.
#[test]
fn the_menu_goes_with_the_sessions_and_stays_away() {
    let mut runtime = scene("lineage");
    let sessions = |main: &mut Main, ids: &[&str]| {
        let mut view = main.view.clone();
        let thread = Arc::make_mut(view.thread.as_mut().expect("a thread"));
        let open = ids.iter().map(|id| ((*id).to_owned(), "ready".to_owned()));
        thread.origins = Arc::new(Origins {
            sessions: Sessions {
                sessions: open.collect(),
                ..Sessions::default()
            },
            ..Origins::default()
        });
        main.show_at_once(view);
    };
    runtime.click("lineage-actions");
    settle(&mut runtime);
    change(&mut runtime, move |main| sessions(main, &[]));
    assert!(runtime.find("disconnect-session").is_none());
    assert!(runtime.find("lineage-actions").is_none());
    change(&mut runtime, move |main| sessions(main, &["s2"]));
    assert!(runtime.find("lineage-actions").is_some());
    assert!(runtime.find("disconnect-session").is_none());
}

#[test]
fn a_relative_the_list_does_not_have_is_asked_for() {
    for gone in [false, true] {
        let mut runtime = scene("lineage-unlisted");
        let (number, payload) = asked(&runtime);
        assert_eq!(payload, json!({"threadIds": ["put-away"]}));
        let titles = if gone {
            json!({})
        } else {
            json!({"put-away": "An archived thread"})
        };
        answered(&mut runtime, number, Ok(titles));
        assert_eq!(runtime.find("relative-put-away").is_none(), gone);
    }
}

#[test]
fn a_thread_lists_its_subagents_and_stops_one_of_them() {
    let mut runtime = scene("subagent-card");
    let row = |runtime: &Runtime<App>, key: &str| {
        let all = runtime.elements().into_iter();
        { all }.find(|one| one.key.as_deref() == Some(key))
    };
    let previous = row(&runtime, "lineage-previous").expect("the earlier ones");
    // Three of this server, and one that a linked server did.
    assert_eq!(previous.label.as_deref(), Some("4 previous agents"));
    // Those at work are there; the earlier ones, and one that a subagent started, are not.
    for (thread, shown) in [
        ("oil", true),
        ("wick", true),
        ("lamp", false),
        ("tank", false),
    ] {
        let key = format!("agent-open:thread:{thread}-thread");
        assert_eq!(runtime.find(&key).is_some(), shown, "{thread}");
    }

    runtime.click("agent-stop:thread:oil-thread");
    settle(&mut runtime);
    let told = actions(&runtime).iter().find_map(|action| match action {
        Action::Call { number, call } if call.payload["type"] == "subagent.stop" => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    let (number, payload) = told.expect("its run is told");
    assert_eq!(payload["threadId"], "t1");
    assert_eq!(payload["runId"], "r1");
    assert_eq!(payload["subagentId"], "oil");
    // The server runs it in a thread of its own, which is stopped too.
    assert_eq!(stops_of(&runtime, "oil-thread").len(), 1);
    // Until the server has answered, no other is stopped.
    let other = "agent-stop:thread:wick-thread";
    assert!(row(&runtime, other).expect("its Stop").disabled);
    answered(&mut runtime, number, Ok(json!({"sequence": 3})));
    assert!(!row(&runtime, other).expect("its Stop").disabled);

    runtime.click("lineage-previous");
    settle(&mut runtime);
    for thread in ["lamp", "glass", "log"] {
        let key = format!("agent-open:thread:{thread}-thread");
        assert!(runtime.find(&key).is_some(), "{thread}");
    }
    let rows = agents(&runtime).expect("the card").previous.rows;
    let far = rows.iter().filter(|one| one.remote.is_some());
    let far: Vec<&str> = far.map(|one| one.title.as_str()).collect();
    assert_eq!(far, ["Read the tide tables"]);
    runtime.click("agent-open:thread:wick-thread");
    settle(&mut runtime);
    let beside = Surface::Side("wick-thread".into());
    assert_eq!(main_of(&runtime).surface(), Some(&beside));
}

#[test]
fn a_title_that_could_not_be_read_without_a_connection_is_read_on_the_next() {
    let mut runtime = scene("lineage-unlisted");
    let reads = |runtime: &Runtime<App>| {
        let calls = actions(runtime).iter();
        let titles = calls.filter(|action| {
            matches!(action, Action::Call { call, .. }
                if call.method == "orchestration.getThreadTitles")
        });
        titles.count()
    };
    let (number, _) = asked(&runtime);
    let unread = Refusal {
        tag: NOT_REACHED.into(),
        text: "Not connected.".into(),
    };
    answered(&mut runtime, number, Err(unread));
    let show = |runtime: &mut Runtime<App>, connection: Connection| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        });
        settle(runtime);
    };
    show(
        &mut runtime,
        Connection::Waiting {
            failures: 1,
            reason: "It did not answer".into(),
        },
    );
    assert_eq!(reads(&runtime), 1);
    show(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(reads(&runtime), 2);
}

fn agents(runtime: &Runtime<App>) -> Option<Agents> {
    let section = runtime.state.main()?.lineage()?;
    Some(section.agents)
}

#[test]
fn the_cards_stop_ends_one_subagent_of_a_real_server_and_a_workflow() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().streaming();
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

    // Two subagents, each at work until its file is there.
    let (first, second) = (home.path().join("first"), home.path().join("second"));
    runtime.click("message");
    enter(
        &mut runtime,
        &format!(
            "hand out until {}; until {}",
            first.display(),
            second.display()
        ),
    );
    let stoppable = |runtime: &Runtime<App>| {
        agents(runtime).is_some_and(|agents| {
            agents.active.rows.len() == 2 && agents.active.rows.iter().all(|one| one.stop.is_some())
        })
    };
    until(&mut runtime, "both at work, each with its Stop", stoppable);
    let rows = agents(&runtime).expect("just seen").active.rows;
    let (stopped, going) = (rows[0].key.clone(), rows[1].key.clone());
    let key = format!("agent-stop:{stopped}");
    until(&mut runtime, "the Stop", |runtime| {
        runtime.find(&key).is_some()
    });
    runtime.click(&key);
    until(&mut runtime, "one of them over", |runtime| {
        agents(runtime).is_some_and(|agents| {
            let gone = &agents.previous.rows;
            gone.iter().any(|one| one.key == stopped) && agents.stopping.is_none()
        })
    });
    let after = agents(&runtime).expect("just seen");
    let at_work: Vec<&str> = (after.active.rows.iter())
        .map(|one| one.key.as_str())
        .collect();
    assert_eq!(at_work, [going.as_str()]);
    assert!(after.active.rows[0].running);
    std::fs::write(&first, "").expect("a file");
    std::fs::write(&second, "").expect("a file");
    until(&mut runtime, "the other has ended too", |runtime| {
        agents(runtime).is_some_and(|agents| agents.active.rows.is_empty())
    });

    // A workflow of the agent's own, stopped from its row.
    let workflow = |runtime: &Runtime<App>| {
        let thread = runtime.state.main()?.thread()?;
        thread.workflows.first().cloned()
    };
    runtime.click("message");
    enter(&mut runtime, "workflow of your own");
    until(&mut runtime, "the workflow", |runtime| {
        workflow(runtime).is_some_and(|one| one.stoppable())
    });
    let id = workflow(&runtime).expect("just seen").id.clone();
    let key = agents(&runtime)
        .and_then(|agents| {
            let mut rows = agents.active.rows.iter();
            let found = rows.find(|one| one.key.ends_with(&id) || one.stop.is_some())?;
            Some(format!("agent-stop:{}", found.key))
        })
        .unwrap_or_default();
    until(&mut runtime, "the workflow's row in the card", |runtime| {
        runtime.find(&key).is_some()
    });
    runtime.click(&key);
    until(&mut runtime, "the stop", |runtime| {
        workflow(runtime).is_some_and(|one| one.state.is_over())
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

thread_local! {
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

fn pass(runtime: &mut Runtime<App>, wait: i64) {
    PASSED.set(PASSED.get() + wait);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// The words of the hover card that is up; none where there is none.
fn about(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    (elements.iter())
        .filter(|one| one.path.contains("agent-about") && !one.exiting)
        .filter_map(|one| one.text.clone())
        .collect()
}

/// The list of threads without this one, and with what else `change` does to it.
fn relisted(runtime: &mut Runtime<App>, change: impl FnOnce(&mut ShellView)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        change(Arc::make_mut(&mut view.shell));
        main.show_at_once(view);
    });
    settle(runtime);
}

const OIL: &str = "agent-open:thread:oil-thread";

#[test]
fn a_subagents_row_has_a_card_under_a_resting_pointer_and_under_the_keys() {
    let mut runtime = scene_timed("subagent-card", || scenes::NOW + PASSED.get());
    relisted(&mut runtime, |shell| {
        for row in shell
            .threads
            .iter_mut()
            .filter(|row| row.id == "oil-thread")
        {
            let row = Arc::make_mut(row);
            row.cwd = "/work/oil".into();
            row.branch = Some("oil".into());
        }
    });
    let rest = |runtime: &mut Runtime<App>| {
        let (x, y) = runtime.find(OIL).expect("its row");
        runtime.pointer_move(x, y);
        settle(runtime);
    };
    rest(&mut runtime);
    pass(&mut runtime, 199);
    assert!(about(&runtime).is_empty());
    pass(&mut runtime, 1);
    let said = about(&runtime);
    for words in [
        "Measure the oil",
        "Running",
        "Branch: oil",
        "Reading the gauge",
    ] {
        assert!(
            said.iter().any(|one| one.contains(words)),
            "{words}: {said:?}"
        );
    }
    assert!(said.iter().any(|one| one.contains("5.5")), "{said:?}");
    // How hard it thinks, and the sign that it was asked to answer fast.
    assert!(said.iter().any(|one| one == "High"), "{said:?}");
    let fast = |runtime: &Runtime<App>| {
        (runtime.elements().iter()).any(|one| {
            one.path.contains("agent-about") && one.label.as_deref() == Some("Fast mode on")
        })
    };
    assert!(fast(&runtime));
    // The project of the thread above is not named.
    assert!(
        !said.iter().any(|one| one.starts_with("Project")),
        "{said:?}"
    );

    // It goes when the pointer leaves.
    runtime.pointer_move(5.0, 5.0);
    settle(&mut runtime);
    pass(&mut runtime, 500);
    assert!(about(&runtime).is_empty());

    // The keyboard's focus brings it too, and takes it along.
    let focused = |runtime: &mut Runtime<App>| {
        let mut key = String::new();
        runtime.update(|_, tx| key = tx.focused().unwrap_or_default().to_owned());
        key
    };
    for _ in 0..200 {
        if focused(&mut runtime).ends_with(OIL) {
            break;
        }
        runtime.key(KeyEvent::from(Key::Tab));
        settle(&mut runtime);
    }
    assert!(focused(&mut runtime).ends_with(OIL), "Tab reaches the row");
    pass(&mut runtime, 200);
    assert!(!about(&runtime).is_empty());
    runtime.key(KeyEvent::from(Key::Tab));
    settle(&mut runtime);
    pass(&mut runtime, 500);
    assert!(about(&runtime).is_empty());

    // A press takes it away, and it stays away while the pointer rests there.
    pass(&mut runtime, 1_000);
    rest(&mut runtime);
    pass(&mut runtime, 200);
    assert!(!about(&runtime).is_empty());
    runtime.click(OIL);
    settle(&mut runtime);
    pass(&mut runtime, 700);
    assert!(about(&runtime).is_empty());
}

#[test]
fn a_subagents_card_says_what_it_does_now_and_the_list_does_not_make_it() {
    let mut runtime = scene_timed("subagent-card", || scenes::NOW + PASSED.get());
    let rows = agents(&runtime).expect("the card").active.rows;
    let oil = { rows.iter() }.find(|one| one.key == "thread:oil-thread");
    assert!(oil.expect("its row").has_card);
    assert!(rows.iter().all(|one| one.card.is_none()));

    let (x, y) = runtime.find(OIL).expect("its row");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    pass(&mut runtime, 200);
    let says = |runtime: &Runtime<App>, words: &str| {
        let said = about(runtime);
        said.iter().any(|one| one.contains(words))
    };
    assert!(says(&runtime, "Reading the gauge"));
    change(&mut runtime, |main| {
        let mut view = main.view.clone();
        let mut thread = view.thread.as_deref().expect("a thread").clone();
        let records = thread.subagents.iter().map(|record| {
            let mut record = (**record).clone();
            if record.id == "oil" {
                record.progress = Some("Writing the **depth** down".into());
            }
            Arc::new(record)
        });
        thread.subagents = records.collect();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    assert!(says(&runtime, "Writing the depth down"));
    assert!(!says(&runtime, "Reading the gauge"));
}

#[test]
fn an_archived_subagent_is_listed_and_opens_its_thread() {
    let mut runtime = scene("subagent-card");
    relisted(&mut runtime, |shell| {
        shell.threads.retain(|row| row.id != "lamp-thread");
        shell.removals += 1;
    });
    let number = (actions(&runtime).iter().rev())
        .find_map(|action| match action {
            Action::Call { number, call }
                if call.method == "orchestration.getArchivedShellSnapshot" =>
            {
                Some(*number)
            }
            _ => None,
        })
        .expect("the archive is asked for");
    let archived = |id: &str, title: &str| {
        json!({"id": id, "projectId": "p1", "title": title, "status": "completed",
            "createdAt": "2026-12-20T08:00:00.000Z",
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "lineage": {"parentThreadId": "t1", "relationshipToParent": "subagent"}})
    };
    // One that the thread has a record of, and one that only the archive knows.
    let threads = [
        archived("lamp-thread", "Check the lamp"),
        archived("thread:subagent:buoy", "Paint the buoy"),
    ];
    answered(&mut runtime, number, Ok(json!({"threads": threads})));
    let gone = agents(&runtime).expect("the card").previous.rows;
    let keys: Vec<&str> = gone.iter().map(|one| one.key.as_str()).collect();
    for key in ["thread:lamp-thread", "thread:thread:subagent:buoy"] {
        assert!(keys.contains(&key), "{keys:?}");
    }
    runtime.click("lineage-previous");
    settle(&mut runtime);
    runtime.click("agent-open:thread:thread:subagent:buoy");
    settle(&mut runtime);
    let beside = Surface::Side("thread:subagent:buoy".into());
    assert_eq!(main_of(&runtime).surface(), Some(&beside));
}

#[test]
fn relatives_on_linked_machines_are_listed_and_each_opens_where_it_can() {
    let mut runtime = scene("lineage-remote");
    let label = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let one = elements.iter().find(|one| one.key.as_deref() == Some(key));
        one.expect(key).label.clone().expect("a label")
    };
    let parent = label(&runtime, "lineage-parent");
    assert_eq!(parent, "Plan the survey on Reef");
    // The paired machine's title for the thread it runs is the row's.
    let paired = "agent-open:remote:env-reef:reef-thread";
    assert!(label(&runtime, paired).starts_with("Sound the reef"));
    let other = "agent-open:remote:env-tide:tide-thread";
    let found = runtime.find("lineage-parent").expect("the parent");
    assert!(found.1 < runtime.find(paired).expect("a child").1);

    runtime.click("lineage-parent");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("reef-plan"));

    // One on a machine that is not paired is read in a tab beside the thread.
    let mut runtime = scene("lineage-remote");
    runtime.click("lineage-previous");
    settle(&mut runtime);
    runtime.click(other);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert!(matches!(
        main_of(&runtime).surface(),
        Some(Surface::Linked { .. })
    ));
}

#[test]
fn a_parent_on_a_machine_that_is_not_paired_is_named_and_not_opened() {
    let mut runtime = scene("lineage-remote-away");
    runtime.click("lineage-parent");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert_eq!(main_of(&runtime).notice, None);
}
