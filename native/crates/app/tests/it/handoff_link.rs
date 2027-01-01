//! "Link and move" of the card of a move, with two made-up servers: the thread's, shown, and one
//! this app is connected to and the thread's server is not linked with.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::handoff_request::List;
use talia_native::app::notices::Notice;
use talia_native::app::{App, Server};
use talia_native::scenes;
use talia_native_client::access::{Ask, Reply, Secret};
use talia_native_client::client::Event;
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::mcp_sign_in::{heard, on_screen, press, sent};
use crate::window::main_of;
use crate::{scene, settle};

const LINK: &str = "peerLinks.link";
const START: &str = "threadHandoff.start";
const CANCEL: &str = "threadHandoff.cancel";

/// The card on the thread's server, with the server "Far" connected beside it.
fn two_servers() -> Runtime<App> {
    let mut runtime = scene("handoff-card");
    runtime.update(|app, _| {
        app.put_aside_scripted("env-far");
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == "handoff-card")
            .expect("the scene");
        fill(app);
        app.main_mut()
            .expect("the thread's server")
            .handoff
            .may_link = Some(true);
        let far = app.scripted_aside("env-far").expect("Far");
        far.environment = "Far".into();
        far.origin = "https://far.example.test".into();
        far.set_config(&json!({"environment": {"label": "Far", "capabilities":
            {"peerLinks": true, "peerLinkPairingCodes": true}}, "settings": {}}));
        far.handoff.may_link = Some(true);
    });
    settle(&mut runtime);
    runtime
}

/// The question about a thread of another server lies over the window, which stays as it is.
#[test]
fn a_move_from_another_server_is_asked_about_without_going_there() {
    let mut runtime = two_servers();
    let here = main_of(&runtime).environment.clone();
    // The scene names no server for the window, and a press in the question of another one is
    // lent that server's place: the window has to have its own.
    runtime.state.name_scripted("env-near");
    let far = runtime.state.scripted_aside("env-far").expect("Far");
    let thread = far.view.shell.threads[0].id.clone();
    far.ask_move(&thread);
    settle(&mut runtime);
    assert!(runtime.find("handoff-dialog").is_some());
    // By its key: the button is named "Cancel", and `press` goes by the name.
    runtime.click("handoff-cancel");
    settle(&mut runtime);
    assert!(runtime.find("handoff-dialog").is_none());
    assert_eq!(main_of(&runtime).environment, here);
}

/// Puts the card on "Far" and picks a project there.
fn choose_far(runtime: &mut Runtime<App>) -> String {
    let project = runtime.state.scripted_aside("env-far").expect("Far");
    let project = project.view.shell.projects[0].id.clone();
    let chosen = project.clone();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.choose_handoff("waits", List::Machine, "env-far");
        main.choose_handoff("waits", List::Project, &chosen);
    });
    settle(runtime);
    project
}

/// The code "Far" was asked for, and at what level.
fn asked_code(runtime: &mut Runtime<App>) -> Option<(u64, Ask)> {
    let far = runtime.state.scripted_aside("env-far").expect("Far");
    let Server::Scripted(actions) = &far.server else {
        panic!("a scripted server");
    };
    actions.iter().rev().find_map(|action| match action {
        Action::Access { number, ask } => Some((*number, ask.clone())),
        _ => None,
    })
}

fn make_code(runtime: &mut Runtime<App>, answer: Result<Reply, Refusal>) {
    let (number, _) = asked_code(runtime).expect("a code asked for");
    runtime.update(|app, _| {
        let far = app.scripted_aside("env-far").expect("Far");
        far.heard(Event::Access { number, answer });
    });
    settle(runtime);
}

fn code() -> Result<Reply, Refusal> {
    Ok(Reply::PeerCode {
        id: "made-1".to_owned(),
        code: Secret::new("SECRET-CODE"),
    })
}

fn lost() -> Refusal {
    Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "socket closed".to_owned(),
    }
}

#[test]
fn a_machine_that_is_not_linked_is_linked_with_its_own_code_and_the_thread_moved() {
    let mut runtime = two_servers();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.toggle_handoff_list("waits", List::Machine);
    });
    settle(&mut runtime);
    assert!(on_screen(&runtime, "Far (not linked yet)"));
    let project = choose_far(&mut runtime);
    assert!(on_screen(
        &runtime,
        "This machine is not linked to Far yet."
    ));
    assert_eq!(asked_code(&mut runtime), None, "nothing before the press");
    // The list of what may be done there, without the level that could not take the work.
    runtime.click("handoff-access-waits-trigger");
    settle(&mut runtime);
    assert!(runtime.find("handoff-access-waits-option-auto").is_some());
    assert!(
        runtime
            .find("handoff-access-waits-option-read-only")
            .is_none()
    );
    runtime.click("handoff-access-waits-option-auto");
    settle(&mut runtime);

    press(&mut runtime, "Link and move");
    let (_, ask) = asked_code(&mut runtime).expect("a code asked for");
    let access = "auto".to_owned();
    assert_eq!(ask, Ask::PeerCode { access });
    assert_eq!(sent(&runtime, LINK).len(), 0);
    // While it is on its way nothing else is sent.
    press(&mut runtime, "Not now");
    assert_eq!(sent(&runtime, CANCEL).len(), 0);

    make_code(&mut runtime, code());
    let calls = sent(&runtime, LINK);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"url": "https://far.example.test", "pairingCode": "SECRET-CODE",
            "access": "auto", "expectedEnvironmentId": "env-far",
            "expectedLabel": "Far"})
    );
    assert!(!on_screen(&runtime, "SECRET-CODE"));
    assert_eq!(sent(&runtime, START).len(), 0, "not before the link");
    heard(&mut runtime, LINK, Ok(json!({})));
    let calls = sent(&runtime, START);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"threadId": "t1", "turnItemId": "waits", "environmentId": "env-far",
            "projectId": project})
    );
    assert_eq!(sent(&runtime, LINK).len(), 1);
}

#[test]
fn what_limits_the_agents_there_can_be_read_to_its_end() {
    for size in [(400.0, 860.0), (1100.0, 860.0)] {
        let mut runtime = crate::scene_in("handoff-card-links", size, || scenes::NOW);
        settle(&mut runtime);
        let all = runtime.elements();
        let card = all
            .iter()
            .find(|one| one.key.as_deref() == Some("link-first"));
        let [left, _, wide, _] = card.expect("what is said before a link").rect;
        let words: Vec<[f32; 4]> = { all.iter() }
            .filter(|one| one.path.contains("access-meaning"))
            .map(|one| one.rect)
            .collect();
        assert!(!words.is_empty(), "{size:?}");
        for [x, _, long, _] in words {
            assert!(x + long <= left + wide + 0.5, "{size:?}: {x} and {long}");
        }
    }
}

/// Neither the thread's repository nor a copy of it on "Far" is known to the servers.
fn wants_a_project() -> Value {
    json!({"options": [{"environmentId": "env-far", "label": "Far", "projectId": null,
        "reason": "Choose the destination project for this thread.",
        "projectSelectionRequired": true}]})
}

#[test]
fn the_question_offers_the_projects_there_when_the_servers_find_none() {
    let mut runtime = two_servers();
    runtime.update(|app, _| app.main_mut().expect("the screen").ask_move("t1"));
    heard(&mut runtime, "threadHandoff.options", Ok(wants_a_project()));
    let status = json!({"isRepo": true});
    heard(&mut runtime, "vcs.refreshStatus", Ok(status));
    let project = runtime.state.scripted_aside("env-far").expect("Far");
    let project = &project.view.shell.projects[0];
    let words = format!("{} · {}", project.title, project.workspace_root);
    let project = project.id.clone();
    let go = format!("handoff-move:t1:env-far:{project}");
    assert!(on_screen(&runtime, "Move to Far"));
    assert!(runtime.find("handoff-move").is_some(), "nothing chosen yet");

    let line = format!("handoff-project-option-{project}");
    runtime.click("handoff-project-trigger");
    settle(&mut runtime);
    assert!(runtime.find(&line).is_some(), "the projects there");
    assert!(on_screen(&runtime, &words), "each with its folder");
    // Nothing is chosen: the first Down comes to the first of the two, not past it.
    runtime.key(KeyEvent::from(Key::Down));
    settle(&mut runtime);
    let all = runtime.elements();
    let options = all.iter().filter(|one| {
        let key = one.key.as_deref().unwrap_or_default();
        key.starts_with("handoff-project-option-")
    });
    let marked: Vec<bool> = options.map(|one| one.focused).collect();
    assert_eq!(marked, [true, false]);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find(&line).is_none());
    assert!(
        runtime.find("handoff-dialog").is_some(),
        "only the list closes"
    );

    runtime.click("handoff-project-trigger");
    settle(&mut runtime);
    runtime.click(&line);
    settle(&mut runtime);
    assert_eq!(sent(&runtime, START).len(), 0, "not before the button");
    runtime.click(&go);
    settle(&mut runtime);
    let calls = sent(&runtime, START);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"threadId": "t1", "environmentId": "env-far", "projectId": project})
    );
}

#[test]
fn a_card_offers_the_projects_there_when_the_servers_find_none() {
    let mut runtime = two_servers();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.toggle_handoff_list("waits", List::Machine);
    });
    heard(&mut runtime, "threadHandoff.options", Ok(wants_a_project()));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.choose_handoff("waits", List::Machine, "env-far");
    });
    settle(&mut runtime);
    assert!(on_screen(&runtime, "Choose a project"));
    press(&mut runtime, "Move");
    assert_eq!(sent(&runtime, START).len(), 0, "nothing chosen yet");
    let project = choose_far(&mut runtime);
    press(&mut runtime, "Move");
    let calls = sent(&runtime, START);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"threadId": "t1", "turnItemId": "waits", "environmentId": "env-far",
            "projectId": project})
    );
}

/// Answers what "Far" asked its server last.
fn far_heard(runtime: &mut Runtime<App>, method: &str, answer: Value) {
    runtime.update(|app, _| {
        let far = app.scripted_aside("env-far").expect("Far");
        let Server::Scripted(actions) = &far.server else {
            panic!("a scripted server");
        };
        let number = actions.iter().rev().find_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some(*number),
            _ => None,
        });
        if let Some(number) = number {
            let answer = Ok(answer);
            far.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

#[test]
fn a_thread_of_another_server_can_go_into_a_project_of_the_shown_one() {
    let mut runtime = two_servers();
    runtime.update(|app, _| app.name_scripted("env"));
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    let far = runtime.state.scripted_aside("env-far").expect("Far");
    far.ask_move("t1");
    let mut options = wants_a_project();
    options["options"][0]["environmentId"] = json!("env");
    far_heard(&mut runtime, "threadHandoff.options", options);
    far_heard(&mut runtime, "vcs.refreshStatus", json!({"isRepo": true}));
    runtime.click("handoff-project-trigger");
    settle(&mut runtime);
    runtime.click(&format!("handoff-project-option-{project}"));
    settle(&mut runtime);
    runtime.click(&format!("handoff-move:t1:env:{project}"));
    settle(&mut runtime);
    assert_eq!(sent(&runtime, START).len(), 0, "not this server's thread");
    let far = runtime.state.scripted_aside("env-far").expect("Far");
    let Server::Scripted(actions) = &far.server else {
        panic!("a scripted server");
    };
    let moved = actions.iter().find_map(|action| match action {
        Action::Call { call, .. } if call.method == START => Some(call.payload.clone()),
        _ => None,
    });
    let asked = json!({"threadId": "t1", "environmentId": "env", "projectId": project});
    assert_eq!(moved, Some(asked));
}

#[test]
fn a_link_that_was_not_confirmed_is_not_followed_by_a_move_nor_sent_again() {
    let mut runtime = two_servers();
    choose_far(&mut runtime);
    press(&mut runtime, "Link and move");
    make_code(&mut runtime, code());
    heard(&mut runtime, LINK, Err(lost()));
    assert!(on_screen(
        &runtime,
        "Could not answer the request. Try again."
    ));
    assert!(!on_screen(&runtime, "socket closed"));
    assert_eq!(sent(&runtime, START).len(), 0);
    assert_eq!(sent(&runtime, LINK).len(), 1);
    // The linked machines are asked again, in case it was made.
    assert!(!sent(&runtime, "peerLinks.list").is_empty());
    // The card can be answered again.
    press(&mut runtime, "Not now");
    assert_eq!(sent(&runtime, CANCEL).len(), 1);
}

#[test]
fn a_code_that_is_not_made_links_nothing() {
    let mut runtime = two_servers();
    choose_far(&mut runtime);
    press(&mut runtime, "Link and move");
    let refused = Refusal {
        tag: "Refused".to_owned(),
        text: talia_native_client::access::NOT_ALLOWED.to_owned(),
    };
    make_code(&mut runtime, Err(refused));
    assert!(on_screen(&runtime, "cannot create pairing codes"));
    assert_eq!(sent(&runtime, LINK).len(), 0);
    assert_eq!(sent(&runtime, START).len(), 0);
}

#[test]
fn a_move_that_arrives_is_taken_over_where_it_landed() {
    let mut runtime = two_servers();
    choose_far(&mut runtime);
    press(&mut runtime, "Link and move");
    make_code(&mut runtime, code());
    heard(&mut runtime, LINK, Ok(json!({})));
    let departed = json!({"state": "departed", "environmentId": "env-far",
        "threadId": "thread:import:t1"});
    heard(&mut runtime, START, Ok(departed));
    let far = runtime.state.scripted_aside("env-far").expect("Far");
    let Server::Scripted(actions) = &far.server else {
        panic!("a scripted server");
    };
    let taken: Vec<&Value> = (actions.iter())
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == "threadHandoff.adopt" => {
                Some(&call.payload)
            }
            _ => None,
        })
        .collect();
    assert_eq!(taken, [&json!({"threadId": "thread:import:t1"})]);
}

#[test]
fn a_move_that_may_not_be_taken_over_says_why_where_the_person_is() {
    let mut runtime = two_servers();
    choose_far(&mut runtime);
    press(&mut runtime, "Link and move");
    make_code(&mut runtime, code());
    heard(&mut runtime, LINK, Ok(json!({})));
    let departed = json!({"state": "departed", "environmentId": "env-far",
        "threadId": "thread:import:t1"});
    heard(&mut runtime, START, Ok(departed));
    let why = "The authenticated token is missing required scope: orchestration:operate.";
    runtime.update(|app, _| {
        let far = app.scripted_aside("env-far").expect("Far");
        let Server::Scripted(actions) = &far.server else {
            panic!("a scripted server");
        };
        let number = actions.iter().find_map(|action| match action {
            Action::Call { number, call } if call.method == "threadHandoff.adopt" => Some(*number),
            _ => None,
        });
        let number = number.expect("taken over");
        let answer = Err(Refusal {
            tag: "EnvironmentAuthorizationError".to_owned(),
            text: why.to_owned(),
        });
        far.heard(Event::Answered { number, answer });
    });
    runtime.frame(crate::FRAME);
    settle(&mut runtime);
    let said = runtime.state.main().expect("the screen").notices_said();
    let text = format!("Far: {why}");
    assert!(
        said.iter().any(|(_, title, words)| {
            title == "Could not make it a normal thread" && words.as_deref() == Some(&text)
        }),
        "{said:?}"
    );
}

#[test]
fn a_message_with_a_button_stays_in_sight_when_its_server_is_left() {
    let mut runtime = two_servers();
    runtime.update(|app, _| {
        app.name_scripted("env");
        let far = app.scripted_aside("env-far").expect("Far");
        far.notify(Notice::info("Archived there").action("Undo", |main| {
            main.notify(Notice::success("Back again"));
        }));
    });
    settle(&mut runtime);
    runtime.click("action");
    settle(&mut runtime);
    // Done on its own server, and the window stays where it is.
    let said = main_of(&runtime).notices_said();
    let back = |one: &(_, String, Option<String>)| {
        one.1 == "Back again" && one.2.as_deref() == Some("Far")
    };
    assert!(said.iter().any(back), "{said:?}");
    assert_ne!(main_of(&runtime).environment, "Far");

    // The button says whether it goes somewhere, whatever its words.
    runtime.update(|app, _| {
        let far = app.scripted_aside("env-far").expect("Far");
        far.notify(Notice::info("Done there").action("Open it", |_| {}));
    });
    settle(&mut runtime);
    runtime.click("action");
    settle(&mut runtime);
    assert_ne!(main_of(&runtime).environment, "Far");

    runtime.update(|app, _| {
        let far = app.scripted_aside("env-far").expect("Far");
        far.notify(
            Notice::info("Not there")
                .action("Clone it", |_| {})
                .action_goes(),
        );
    });
    settle(&mut runtime);
    runtime.click("action");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).environment, "Far");
}

#[test]
fn a_message_whose_buttons_stay_or_come_second_runs_them_on_its_own_server() {
    let mut runtime = two_servers();
    let ran = Rc::new(RefCell::new(Vec::new()));
    let (stays, second) = (Rc::clone(&ran), Rc::clone(&ran));
    runtime.update(|app, _| {
        app.name_scripted("env");
        let far = app.scripted_aside("env-far").expect("Far");
        far.notify(Notice::info("It stays").keeping("Try", move |main, _| {
            stays.borrow_mut().push(main.environment.clone());
        }));
        far.notify(Notice::info("A second one").other("Look", move |main| {
            second.borrow_mut().push(main.environment.clone());
        }));
    });
    settle(&mut runtime);
    // The newer message lies over the other one.
    runtime.click("actions/other");
    settle(&mut runtime);
    runtime.frame(1.0);
    runtime.click("action:Try");
    settle(&mut runtime);
    assert_eq!(*ran.borrow(), ["Far", "Far"]);
}

#[test]
fn of_two_buttons_that_stay_only_the_one_that_goes_brings_its_server_over() {
    let mut runtime = two_servers();
    let ran = Rc::new(RefCell::new(Vec::new()));
    let (tried, looked) = (Rc::clone(&ran), Rc::clone(&ran));
    runtime.update(|app, _| {
        app.name_scripted("env");
        let far = app.scripted_aside("env-far").expect("Far");
        far.notify(
            Notice::info("Two ways")
                .keeping("Try", move |main, _| {
                    tried.borrow_mut().push(main.environment.clone());
                })
                .keeping("Look", move |main, _| {
                    looked.borrow_mut().push(main.environment.clone());
                })
                .kept_goes(),
        );
    });
    settle(&mut runtime);
    runtime.click("action:Try");
    settle(&mut runtime);
    assert_eq!(*ran.borrow(), ["Far"]);
    assert_ne!(main_of(&runtime).environment, "Far");
    runtime.click("action:Look");
    settle(&mut runtime);
    assert_eq!(*ran.borrow(), ["Far", "Far"]);
    assert_eq!(main_of(&runtime).environment, "Far");
}
