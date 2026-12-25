//! "Open in …" of a folder that is on another computer. Nothing is started: the program that
//! would open the link is the test's own.

use std::cell::RefCell;
use std::ffi::OsString;
use std::rc::Rc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::open_in::EditorsHere;
use talia_native::app::{App, Server};
use talia_native_client::Action;

use crate::pulls::{press, says};
use crate::window::main_of;
use crate::{scene, settle};

type Started = Rc<RefCell<Vec<(&'static str, Vec<OsString>)>>>;

/// The open thread's folder on "Tower", a machine that says it is reached at `targets`, with Zed
/// and VS Code on this computer.
fn on_tower(targets: &Value) -> (Runtime<App>, Started) {
    of_tower("git", targets)
}

fn of_tower(shown: &str, targets: &Value) -> (Runtime<App>, Started) {
    let mut runtime = scene(shown);
    let started = Started::default();
    let kept = started.clone();
    let launch = move |program, arguments| {
        kept.borrow_mut().push((program, arguments));
        Ok(())
    };
    let installed = vec![("vscode", "VS Code"), ("zed", "Zed")];
    let here = Rc::new(EditorsHere::new(installed, Rc::new(launch)));
    let targets = targets.clone();
    runtime.update(move |app, _| {
        app.give_editors_here(here);
        let main = app.main_mut().expect("the main screen");
        main.origin = "https://tower.example.test".to_owned();
        main.environment = "Tower".to_owned();
        main.set_config(&json!({"availableEditors": [], "remoteOpenTargets": targets}));
    });
    settle(&mut runtime);
    (runtime, started)
}

/// Whether the server was asked to start an editor on its own machine.
fn server_asked(runtime: &Runtime<App>) -> bool {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    actions.iter().any(
        |action| matches!(action, Action::Call { call, .. } if call.method == "shell.openInEditor"),
    )
}

/// The one argument of the one program that was started.
fn link(started: &Started) -> String {
    let started = started.borrow();
    let [(program, arguments)] = started.as_slice() else {
        panic!("{started:?}");
    };
    let expected = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    assert_eq!(*program, expected);
    let [link] = arguments.as_slice() else {
        panic!("{arguments:?}");
    };
    link.to_str().expect("text").to_owned()
}

#[test]
fn a_folder_of_another_computer_is_opened_by_an_editor_here_over_ssh() {
    let targets = json!([{"host": "tower.example.test", "username": "keeper"}]);
    let (mut runtime, started) = on_tower(&targets);
    press(&mut runtime, "environment");
    assert!(says(&runtime, "Opens over SSH. Needs your key on Tower"));
    press(&mut runtime, "open-in:zed");
    assert_eq!(
        link(&started),
        "zed://ssh/keeper@tower.example.test/work/lighthouse"
    );
    // The server is not asked to start anything on its own machine.
    assert!(!server_asked(&runtime));
    // Once one was opened the hint has been read, and that editor is taken first.
    press(&mut runtime, "environment");
    assert!(!says(&runtime, "Needs your key"));
    started.borrow_mut().clear();
    press(&mut runtime, "open-preferred");
    assert!(link(&started).starts_with("zed://"));
    assert_eq!(
        main_of(&runtime).thread_row().map(|row| &*row.cwd),
        Some("/work/lighthouse")
    );
}

#[test]
fn a_computer_with_no_way_to_it_by_ssh_says_so_and_nothing_is_started() {
    let (mut runtime, started) = on_tower(&json!([]));
    press(&mut runtime, "environment");
    assert!(says(&runtime, "No SSH route to Tower"));
    assert!(runtime.find("open-in:zed").is_none());
    assert!(runtime.find("open-preferred").is_none());
    assert!(started.borrow().is_empty());
    assert!(!server_asked(&runtime));
}

#[test]
fn a_host_name_that_ssh_would_take_for_an_option_is_given_to_nothing() {
    let targets = json!([{"host": "-oProxyCommand=true"}]);
    let (mut runtime, started) = on_tower(&targets);
    press(&mut runtime, "environment");
    press(&mut runtime, "open-in:vscode");
    assert!(started.borrow().is_empty());
    assert!(says(&runtime, "is not a name that can be given to ssh"));
    assert!(!server_asked(&runtime));
}

#[test]
fn a_file_of_another_computer_is_opened_the_same_way() {
    let targets = json!([{"host": "tower.example.test", "username": "keeper"}]);
    let (mut runtime, started) = of_tower("file-open", &targets);
    press(&mut runtime, "file-open");
    let link = link(&started);
    assert!(
        link.starts_with("vscode://vscode-remote/ssh-remote+keeper%40tower.example.test/work/"),
        "{link}"
    );
    assert!(link.ends_with(":1:1"), "{link}");
    assert!(!server_asked(&runtime));

    // One outside the folder keeps its path.
    let main = main_of(&runtime);
    assert_eq!(main.absolute("/etc/hosts").as_deref(), Some("/etc/hosts"));
    let inside = main.absolute("src/a.rs");
    assert!(inside.is_some_and(|path| path.starts_with("/work/") && path.ends_with("/src/a.rs")));

    // With no way there the button does nothing, and the list says why.
    let (mut runtime, started) = of_tower("file-open", &json!([]));
    assert!(runtime.find("file-open").is_some());
    press(&mut runtime, "file-open-choose");
    assert!(says(&runtime, "No SSH route to Tower"));
    assert!(started.borrow().is_empty());
    assert!(!server_asked(&runtime));
}
