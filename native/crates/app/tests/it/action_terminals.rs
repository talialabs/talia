//! Which terminal a project action runs in, and that every terminal the server has of a thread can
//! be seen and ended.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::Server;
use talia_native_client::tabs::Content;
use talia_native_client::{Action, Call, News, Refusal};

use crate::terminal::{calls, nothing};
use crate::window::main_of;
use crate::{scene, settle};

/// What the server says of one terminal of the scene's thread.
fn listed(id: &str, running: bool) -> Value {
    json!({"threadId": "t1", "terminalId": id, "label": id, "status": "running",
        "hasRunningSubprocess": running})
}

fn hear(runtime: &mut Runtime<App>, event: &Value) {
    runtime.update(|app, _| app.main_mut().expect("main").hear_terminals(event));
    settle(runtime);
}

fn list_is(runtime: &mut Runtime<App>, terminals: &[Value]) {
    hear(
        runtime,
        &json!({"type": "snapshot", "terminals": terminals}),
    );
}

fn upsert(runtime: &mut Runtime<App>, terminal: &Value) {
    hear(runtime, &json!({"type": "upsert", "terminal": terminal}));
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

/// The terminals the actions were started in, and whether each was there before.
fn ran_in(runtime: &Runtime<App>) -> Vec<(String, bool)> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let run = |action: &Action| match action {
        Action::Run(script) => Some((script.terminal.clone(), script.reused)),
        _ => None,
    };
    actions.iter().filter_map(run).collect()
}

/// The one of the last press.
fn last(runtime: &Runtime<App>) -> (String, bool) {
    ran_in(runtime).pop().expect("a run")
}

/// The terminals that have a tab in some pane, and the keys of their tabs.
pub fn tabs(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let Some(main) = runtime.state.main() else {
        return Vec::new();
    };
    let panes = main.panes().into_iter();
    let of = panes.filter_map(|pane| {
        main.with_pane(pane, |main| {
            let tabs = main.tab_pane().map(|pane| pane.tabs.clone());
            let tabs = tabs.unwrap_or_default().into_iter();
            tabs.filter_map(|tab| match &tab.content {
                Content::Surface { surface, .. } => {
                    let id = surface.strip_prefix("terminal:")?;
                    Some((id.to_owned(), format!("thread-tab:{}", tab.id)))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
        })
    });
    let mut all: Vec<_> = of.flatten().collect();
    all.sort();
    all
}

fn ids(runtime: &Runtime<App>) -> Vec<String> {
    tabs(runtime).into_iter().map(|(id, _)| id).collect()
}

/// Presses the cross of a terminal's tab.
pub fn cross(runtime: &mut Runtime<App>, terminal: &str) {
    let of = tabs(runtime).into_iter().find(|(id, _)| id == terminal);
    let tab = format!("{}/", of.expect("a tab").1);
    let elements = runtime.elements();
    let mut paths = elements.iter().map(|one| one.path.to_string());
    let path = paths.find(|path| path.contains(&tab) && path.ends_with("/close"));
    runtime.click(&path.expect("a cross"));
}

/// Command J, and Control J off a Mac.
fn toggle(runtime: &mut Runtime<App>) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    let key = Key::Command('j');
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

/// The threads' own streams that were asked for, by terminal.
fn attached(runtime: &Runtime<App>) -> Vec<String> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let of = |action: &Action| match action {
        Action::Follow { follow, .. } if follow.method == "terminal.attach" => {
            let id = follow.payload["terminalId"].as_str();
            Some(id.expect("an id").to_owned())
        }
        _ => None,
    };
    actions.iter().filter_map(of).collect()
}

/// Answers the last call of a method.
fn answer(runtime: &mut Runtime<App>, method: &str) {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let is_it = |call: &Call| call.method == method;
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if is_it(call) => Some(*number),
        _ => None,
    });
    let number = number.expect("such a call");
    let answer = Ok(nothing(method));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.heard(talia_native_client::Event::Answered { number, answer });
    });
    settle(runtime);
}

#[test]
fn an_action_uses_the_idle_terminal_and_a_new_one_when_all_are_busy() {
    let mut runtime = scene("actions");
    list_is(&mut runtime, &[]);
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), ("term-1".to_owned(), false));
    // The terminal is shown, as in the web app.
    assert_eq!(main_of(&runtime).held_terminal(), Some("term-1"));
    upsert(&mut runtime, &listed("term-1", true));
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), ("term-2".to_owned(), false));
    upsert(&mut runtime, &listed("term-2", true));

    // The first one's command has ended. It is the one, although the other stands in front.
    upsert(&mut runtime, &listed("term-1", false));
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), ("term-1".to_owned(), true));
    // Both are idle: the one in front, which is the first now, and then the second.
    upsert(&mut runtime, &listed("term-2", false));
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), ("term-1".to_owned(), true));
    let second = tabs(&runtime).pop().expect("a tab").1;
    press(&mut runtime, &second);
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), ("term-2".to_owned(), true));
    // Also when it was put away.
    toggle(&mut runtime);
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), ("term-2".to_owned(), true));
    assert_eq!(ids(&runtime), ["term-1", "term-2"]);
    // It stands below the conversation again, not over it.
    assert_eq!(main_of(&runtime).panes().len(), 2);
    // Nobody but the actions opened or ended a shell of these.
    assert!(calls(&runtime, "terminal.close").is_empty());
}

/// Tells the last one that follows the list of terminals.
fn list_says(runtime: &mut Runtime<App>, news: News) {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "subscribeTerminalMetadata" => {
            Some(*number)
        }
        _ => None,
    });
    let number = number.expect("the list is followed");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.heard(talia_native_client::Event::Streamed { number, news });
    });
    settle(runtime);
}

/// On a slow line somebody presses again before the server has said which terminals there are.
#[test]
fn quick_presses_before_the_list_comes_share_a_terminal() {
    let mut runtime = scene("actions");
    press(&mut runtime, "run-action");
    let (one, was_there) = last(&runtime);
    assert!(!was_there);
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), (one.clone(), true));
    assert_eq!(ids(&runtime), std::slice::from_ref(&one));
    // Then the list says what it does.
    let busy = json!({"type": "snapshot", "terminals": [listed(&one, true)]});
    list_says(&mut runtime, News::Values(vec![busy]));
    press(&mut runtime, "run-action");
    let (two, was_there) = last(&runtime);
    assert!(!was_there && two != one, "{two}");
    // Over another connection the list before holds until the new one is there.
    list_says(&mut runtime, News::Again);
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), (two.clone(), true));
    let both = json!({"type": "snapshot", "terminals": [listed(&one, false), listed(&two, true)]});
    list_says(&mut runtime, News::Values(vec![both]));
    list_says(&mut runtime, News::Again);
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), (one, true));
}

/// A command typed into a server that runs is worse than one terminal more.
#[test]
fn before_the_list_comes_nothing_is_typed_into_what_may_run() {
    let run = |runtime: &mut Runtime<App>, action: &str| {
        press(runtime, "actions");
        press(runtime, action);
        last(runtime)
    };
    let mut runtime = scene("actions");
    // One that was opened by hand, where anything may have been typed.
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(&mut runtime);
    let by_hand = ids(&runtime);
    let (dev, was_there) = run(&mut runtime, "run-action-0");
    assert!(!was_there && !by_hand.contains(&dev), "{dev}");
    // Another action does not go where the first may still run, and each finds its own again.
    let (test, was_there) = run(&mut runtime, "run-action-1");
    assert!(!was_there && test != dev, "{test}");
    assert_eq!(run(&mut runtime, "run-action-0"), (dev.clone(), true));
    assert_eq!(run(&mut runtime, "run-action-1"), (test.clone(), true));

    // Then the person types into it.
    answer(&mut runtime, "terminal.open");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.terminal_paste(&test, "ssh beacon");
    });
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "terminal.write").len(), 1);
    let (other, was_there) = run(&mut runtime, "run-action-1");
    assert!(!was_there && other != test && other != dev, "{other}");

    // The list says that nothing runs there.
    let idle = json!({"type": "snapshot", "terminals": [listed(&dev, true), listed(&test, false),
        listed(&other, true), listed(&by_hand[0], true)]});
    list_says(&mut runtime, News::Values(vec![idle]));
    assert_eq!(run(&mut runtime, "run-action-0"), (test, true));
}

/// Nobody ever hears then whether a command still runs there.
#[test]
fn without_a_list_each_press_has_a_terminal_of_its_own() {
    let mut runtime = scene("actions");
    press(&mut runtime, "run-action");
    let (one, _) = last(&runtime);
    let refused = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "no".to_owned(),
    };
    list_says(&mut runtime, News::Ended(Some(refused)));
    press(&mut runtime, "run-action");
    let (two, was_there) = last(&runtime);
    assert!(!was_there && two != one, "{two}");
}

#[test]
fn two_actions_share_the_idle_terminal() {
    let mut runtime = scene("actions");
    list_is(&mut runtime, &[listed("term-1", false)]);
    press(&mut runtime, "actions");
    press(&mut runtime, "run-action-0");
    press(&mut runtime, "actions");
    press(&mut runtime, "run-action-1");
    let one = ("term-1".to_owned(), true);
    assert_eq!(ran_in(&runtime), [one.clone(), one]);
}

#[test]
fn an_action_that_ends_with_its_thread_has_a_terminal_of_its_own() {
    let mut runtime = scene("actions");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_config(&json!({"settings": {"projectSettingsOverrides": {"p1": {
            "defaultProjectScripts": [{"id": "dev", "name": "Dev", "command": "run dev",
                "icon": "play", "runOnWorktreeCreate": false, "stopOnSettle": true}],
        }}}}));
    });
    settle(&mut runtime);
    list_is(&mut runtime, &[listed("term-1", false)]);
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), ("term-2".to_owned(), false));
}

/// The shell of a setup script has surroundings of its own: opened for an action it would be
/// restarted.
#[test]
fn a_scripts_own_terminal_is_seen_but_not_used_by_an_action() {
    let mut runtime = scene("actions");
    list_is(&mut runtime, &[listed("setup-install", false)]);
    press(&mut runtime, "run-action");
    assert_eq!(last(&runtime), ("term-1".to_owned(), false));
    assert_eq!(ids(&runtime), ["setup-install", "term-1"]);
}

#[test]
fn what_runs_unseen_is_among_the_terminals_and_is_ended_there() {
    let mut runtime = scene("actions");
    let conversation = main_of(&runtime).panes().len();
    list_is(
        &mut runtime,
        &[listed("term-2", true), listed("term-3", true)],
    );
    // Their tabs stand behind the conversation, which stays as it is.
    assert_eq!(ids(&runtime), ["term-2", "term-3"]);
    assert_eq!(main_of(&runtime).panes().len(), conversation);
    assert_eq!(main_of(&runtime).held_terminal(), None);
    assert!(attached(&runtime).is_empty());

    // Looking at one takes what it prints and neither opens nor ends anything.
    toggle(&mut runtime);
    assert_eq!(main_of(&runtime).panes().len(), conversation + 1);
    assert_eq!(ids(&runtime), ["term-2", "term-3"]);
    let shown = main_of(&runtime).held_terminal().expect("one").to_owned();
    assert_eq!(attached(&runtime), std::slice::from_ref(&shown));
    assert!(calls(&runtime, "terminal.open").is_empty());
    assert!(calls(&runtime, "terminal.close").is_empty());

    // The cross of the other, which was never looked at, asks and ends it.
    let other = if shown == "term-2" {
        "term-3"
    } else {
        "term-2"
    };
    cross(&mut runtime, other);
    settle(&mut runtime);
    crate::threads::say_to(&mut runtime, "close-confirm");
    let closed = calls(&runtime, "terminal.close");
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert_eq!(closed[0]["terminalId"], other);
    // What the server still says of it does not bring it back.
    upsert(&mut runtime, &listed(other, true));
    assert_eq!(ids(&runtime), std::slice::from_ref(&shown));
    let gone = json!({"type": "remove", "threadId": "t1", "terminalId": other});
    hear(&mut runtime, &gone);
    answer(&mut runtime, "terminal.close");
    assert_eq!(ids(&runtime), std::slice::from_ref(&shown));
    // Another client opens one of that name: that is another terminal.
    upsert(&mut runtime, &listed(other, false));
    assert_eq!(ids(&runtime), ["term-2", "term-3"]);
    // And closes it.
    hear(&mut runtime, &gone);
    assert_eq!(ids(&runtime), [shown]);
    assert_eq!(calls(&runtime, "terminal.close").len(), 1);
}

/// The person goes to another thread and comes back: the terminals stand where they stood.
#[test]
fn what_stood_behind_the_conversation_comes_back_behind_it() {
    let mut runtime = scene("actions");
    list_is(&mut runtime, &[listed("term-1", true)]);
    let go = |runtime: &mut Runtime<App>, thread: &str| {
        runtime.update(|app, _| app.main_mut().expect("main").open_thread(thread));
        settle(runtime);
    };
    go(&mut runtime, "t2");
    assert!(ids(&runtime).is_empty());
    go(&mut runtime, "t1");
    assert_eq!(ids(&runtime), ["term-1"]);
    assert_eq!(main_of(&runtime).panes().len(), 1);
    assert_eq!(main_of(&runtime).held_terminal(), None);
    // Brought back beside it, it comes back there.
    toggle(&mut runtime);
    assert_eq!(main_of(&runtime).panes().len(), 2);
    go(&mut runtime, "t2");
    go(&mut runtime, "t1");
    assert_eq!(ids(&runtime), ["term-1"]);
    assert_eq!(main_of(&runtime).panes().len(), 2);
}

/// The cross of what an action printed puts the card away. The shell may have the person's own
/// program in it by now.
#[test]
fn the_card_of_an_action_goes_without_its_shell() {
    let mut runtime = scene("actions");
    list_is(&mut runtime, &[listed("term-1", true)]);
    press(&mut runtime, "close-run");
    assert_eq!(ids(&runtime), ["term-1"]);
    assert!(calls(&runtime, "terminal.close").is_empty());
}

/// One that could not start its shell is opened again when it is looked at.
#[test]
fn a_terminal_whose_shell_did_not_start_is_opened_again() {
    let mut runtime = scene("actions");
    list_is(&mut runtime, &[listed("term-1", false)]);
    let mut failed = listed("term-1", false);
    failed["status"] = json!("error");
    upsert(&mut runtime, &failed);
    toggle(&mut runtime);
    assert_eq!(calls(&runtime, "terminal.open").len(), 1);
}

/// Another terminal is opened while all stand behind the conversation.
#[test]
fn a_new_terminal_does_not_cover_the_conversation() {
    let mut runtime = scene("actions");
    list_is(&mut runtime, &[listed("term-1", true)]);
    assert_eq!(main_of(&runtime).panes().len(), 1);
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).panes().len(), 2);
    assert_eq!(ids(&runtime).len(), 2);
}

#[cfg(target_os = "linux")]
mod real {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use rune::Env;
    use talia_native::{SIZE, host_with};
    use talia_native_client::Session;
    use talia_native_client::Store;
    use talia_native_testing::{Home, PATIENCE, PROJECT, Server as Talia, call};

    use super::*;
    use crate::{FRAME, enter};

    /// The shells of terminals in this folder: each leads a session on a terminal.
    fn shells(folder: &Path) -> Vec<u32> {
        let folder = folder.canonicalize().expect("the folder");
        let mut found = Vec::new();
        for entry in std::fs::read_dir("/proc").expect("processes") {
            let entry = entry.expect("a process");
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
                continue;
            };
            if std::fs::read_link(entry.path().join("cwd")).ok().as_ref() != Some(&folder) {
                continue;
            }
            let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
            // After the name: state, parent, group, session, terminal.
            let after = stat.rsplit_once(") ").map_or("", |(_, after)| after);
            let fields: Vec<&str> = after.split(' ').collect();
            let leads = fields.get(3) == Some(&pid.to_string().as_str());
            if leads && fields.get(4).is_some_and(|tty| *tty != "0") {
                found.push(pid);
            }
        }
        found.sort_unstable();
        found
    }

    fn lines(file: &Path) -> Vec<String> {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    fn now() -> i64 {
        let since = std::time::UNIX_EPOCH.elapsed().expect("a time");
        i64::try_from(since.as_millis()).expect("a time")
    }

    fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
        let start = Instant::now();
        while !done(runtime) {
            assert!(start.elapsed() < PATIENCE, "no {what}: {:?}", ids(runtime));
            runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn start(home: &Home) -> Runtime<App> {
        let host = host_with(Store::in_home(&home.path().join("home")), now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        runtime
    }

    /// How many tabs say that something runs in their terminal.
    fn busy(runtime: &Runtime<App>) -> usize {
        let elements = runtime.elements().into_iter();
        let help = elements.filter(|one| one.role == "tab");
        help.filter(|one| {
            let words = one.help.as_deref();
            words.is_some_and(|words| words.ends_with("Process running"))
        })
        .count()
    }

    /// Presses an action by its place in the list.
    fn run(runtime: &mut Runtime<App>, at: usize) {
        until(runtime, "the actions", |runtime| {
            runtime.find("actions").is_some()
        });
        runtime.click("actions");
        let row = format!("run-action-{at}");
        until(runtime, "the row", |runtime| runtime.find(&row).is_some());
        runtime.click(&row);
        runtime.frame(FRAME);
    }

    async fn prepare(home: &Home, server: &Talia) -> (Session, String) {
        let session = server.pair().await;
        server.create_project(home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let action = |id: &str, command: &str| {
            json!({"id": id, "name": id, "command": command, "icon": "play",
                "runOnWorktreeCreate": false})
        };
        // The shell that ran it says so itself.
        let scripts = json!([
            action("note", "echo $$ >> noted"),
            action("serve", "echo $$ >> served; sleep 600"),
        ]);
        let mut patch = json!({"patch": {"projectSettingsOverrides": {}}});
        patch["patch"]["projectSettingsOverrides"][PROJECT] =
            json!({ "defaultProjectScripts": scripts });
        call(&session, "server.updateSettings", &patch).await;
        let link = server.new_pairing_url(&session).await;
        (session, link)
    }

    #[test]
    fn presses_share_a_shell_and_what_runs_is_seen_and_ended_after_restarts() {
        let tokio = tokio::runtime::Runtime::new().expect("a runtime");
        let home = Home::new();
        let project = home.path().join("project");
        let (noted, served) = (project.join("noted"), project.join("served"));
        let server = tokio.block_on(Talia::start(&home, 0));
        let (session, link) = tokio.block_on(prepare(&home, &server));
        let mut runtime = start(&home);
        runtime.click("link");
        enter(&mut runtime, &link);
        until(&mut runtime, "the thread", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| main.thread().is_some())
        });

        // Three presses, one after the other, are one shell.
        for times in 1..=3 {
            run(&mut runtime, 0);
            until(&mut runtime, "the note", |_| lines(&noted).len() == times);
        }
        let first = shells(&project);
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(lines(&noted), vec![first[0].to_string(); 3]);

        // So is the other action, once the list says that nothing runs there. While that runs, the
        // first gets a second shell, once.
        until(&mut runtime, "the list", |runtime| {
            main_of(runtime).knows_terminals()
        });
        run(&mut runtime, 1);
        until(&mut runtime, "the server", |runtime| busy(runtime) == 1);
        assert_eq!(lines(&served), [first[0].to_string()]);
        for times in 4..=5 {
            run(&mut runtime, 0);
            until(&mut runtime, "the note", |_| lines(&noted).len() == times);
        }
        let two = shells(&project);
        assert_eq!(two.len(), 2, "{two:?}");
        assert_eq!(lines(&noted)[3], lines(&noted)[4]);

        // One without a tab, as an earlier version of the app left them behind.
        let unseen = json!({"threadId": "one", "terminalId": "term-7", "cols": 120, "rows": 30,
            "cwd": project.display().to_string(), "worktreePath": null});
        tokio.block_on(call(&session, "terminal.open", &unseen));
        let all = |runtime: &Runtime<App>| ids(runtime).len() == 3;
        until(&mut runtime, "its tab", all);
        let three = shells(&project);
        assert_eq!(three.len(), 3, "{three:?}");

        // The app is started again: the same shells, each with its tab, and the server runs on.
        drop(runtime);
        let mut runtime = start(&home);
        until(&mut runtime, "the three tabs", all);
        until(&mut runtime, "the server", |runtime| busy(runtime) == 1);
        run(&mut runtime, 0);
        until(&mut runtime, "the note", |_| lines(&noted).len() == 6);
        assert_eq!(shells(&project), three);
        assert_ne!(lines(&noted)[5], first[0].to_string());

        // The server is started again: its shells ended with it, and the tabs are the same.
        let port = server.port();
        tokio.block_on(server.kill());
        until(&mut runtime, "the shells to end", |_| {
            shells(&project).is_empty()
        });
        let server = tokio.block_on(Talia::start(&home, port));
        until(&mut runtime, "the server again", |runtime| {
            main_of(runtime).view.shell.loaded && !shells(&project).is_empty()
        });
        for times in 7..=8 {
            run(&mut runtime, 0);
            until(&mut runtime, "the note", |_| lines(&noted).len() == times);
        }
        assert_eq!(ids(&runtime).len(), 3, "{:?}", ids(&runtime));
        let again = shells(&project);
        assert!((1..=3).contains(&again.len()), "{again:?}");
        assert_eq!(lines(&noted)[6], lines(&noted)[7]);

        // Each can be ended.
        for id in ids(&runtime) {
            cross(&mut runtime, &id);
            runtime.frame(FRAME);
            if runtime.find("close-confirm").is_some() {
                crate::double_press::wait(&mut runtime, 0.6);
                runtime.click("close-confirm");
            }
            until(&mut runtime, "the tab to go", |runtime| {
                !ids(runtime).contains(&id)
            });
        }
        until(&mut runtime, "the shells to end", |_| {
            shells(&project).is_empty()
        });
        drop(runtime);
        tokio.block_on(server.kill());
    }
}
