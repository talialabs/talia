//! Changed files, their diffs, commits and pull requests.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::clipboard::{self, MemoryClipboard};
use rune::{Env, Key, KeyEvent, Runtime};
use rune_kit::diff::{LineRange, LineRef, Side};
use serde_json::{Value, json};
use talia_native::app::changes::{Phase, Scope};
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};
use talia_native::{SIZE, diff_scenes, host_with, issues_scenes};
use talia_native_client::changes::{Totals, Turn};
use talia_native_client::connection::State as Connection;
use talia_native_client::preferences;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, PATIENCE, Server};

use crate::server::{command_of, now, until};
use crate::sign_in::click;
use crate::{FRAME, beside, enter, enter_text, scene, settle};

fn says(runtime: &rune::Runtime<talia_native::app::App>, label: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| one.label.as_deref() == Some(label))
}

#[test]
fn a_finished_turn_says_how_many_lines_it_changed() {
    assert!(says(&scene("tools"), "9 additions, 4 deletions"));
    // A turn that only answered says nothing of lines.
    assert!(!says(&scene("long"), "0 additions, 0 deletions"));
}

#[test]
fn the_row_of_the_changes_opens_the_diff_beside_the_thread() {
    let mut runtime = scene("tools");
    assert!(beside::shown(&runtime).is_empty());
    runtime.click("changes");
    settle(&mut runtime);
    assert!(!beside::shown(&runtime).is_empty());
    assert!(beside::tab(&runtime, "diff").is_some());
    // It is where the card was.
    assert!(runtime.find("details").is_none());
    let tab = beside::tab(&runtime, "diff").expect("the tab");
    runtime.click(&format!("{tab}/tab/close"));
    settle(&mut runtime);
    assert!(beside::shown(&runtime).is_empty());
    assert!(runtime.find("details").is_some());
}

#[test]
fn tabs_are_switched_closed_and_kept_with_their_thread() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::Diff);
        main.open_surface(Surface::File("src/signal.rs".to_owned()));
        // Opening what is there only shows it.
        main.open_surface(Surface::Diff);
    });
    settle(&mut runtime);
    let tabs = |runtime: &rune::Runtime<App>| (beside::tabs(runtime), beside::shown(runtime));
    let (diff, file) = ("diff".to_owned(), "file:src/signal.rs".to_owned());
    let all = vec![diff.clone(), file.clone()];
    assert_eq!(tabs(&runtime), (all.clone(), vec![diff.clone()]));
    let tab = beside::tab(&runtime, &file).expect("the file's tab");
    runtime.click(&tab);
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), (all.clone(), vec![file.clone()]));

    // Another thread has its own, and these come back with theirs.
    runtime.click("t4/card");
    settle(&mut runtime);
    assert!(beside::shown(&runtime).is_empty());
    runtime.click("t1/card");
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), (all, vec![file]));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_surface("file:src/signal.rs");
    });
    assert_eq!(tabs(&runtime), (vec![diff.clone()], vec![diff]));
}

#[test]
fn keys_open_and_close_the_diff() {
    let mut runtime = scene("tools");
    let press = |runtime: &mut rune::Runtime<App>, letter: &str| {
        let mut event = KeyEvent::from(Key::Text(letter.to_owned()));
        // Ctrl, and ⌘ on a Mac.
        event.mods.cmd = true;
        runtime.key(event);
        settle(runtime);
    };
    press(&mut runtime, "d");
    assert!(beside::tab(&runtime, "diff").is_some());
    press(&mut runtime, "d");
    assert!(beside::shown(&runtime).is_empty());
    press(&mut runtime, "d");
    press(&mut runtime, "w");
    assert!(beside::shown(&runtime).is_empty());
}

/// Presses the element that says this.
fn press(runtime: &mut Runtime<App>, label: &str) {
    let elements = runtime.elements();
    let found = { elements.iter() }.find(|one| one.label.as_deref() == Some(label));
    let path = found.unwrap_or_else(|| panic!("{label}")).path.clone();
    runtime.click(&path);
    settle(runtime);
}

fn main_of(runtime: &Runtime<App>) -> &Main {
    runtime.state.main().expect("the main screen")
}

fn asked(runtime: &Runtime<App>, method: &str) -> Value {
    diff_scenes::asked(main_of(runtime), method)
        .unwrap_or_else(|| panic!("{method}"))
        .1
}

fn answer(runtime: &mut Runtime<App>, method: &str, answer: Value) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        diff_scenes::answer(main, method, answer);
    });
    settle(runtime);
}

fn paths(runtime: &Runtime<App>) -> Vec<&str> {
    let files = main_of(runtime).diff_files();
    files.iter().map(|file| file.entry.path.as_str()).collect()
}

/// As [`until`], and says on failure what the Diff tab shows.
fn until_shown(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(
            start.elapsed() < PATIENCE,
            "{what} did not happen: {:?} {:?}, files {:?}, turns {:?}",
            main_of(runtime).diff_scope(),
            main_of(runtime).diff_phase(),
            paths(runtime),
            main_of(runtime).diff_turns(),
        );
        runtime.frame(FRAME);
        crate::still::watch(runtime);
        std::thread::sleep(Duration::from_millis(5));
    }
}

const PREVIEW: &str = "review.getDiffPreview";
const PATCH: &str = "diff --git a/notes.txt b/notes.txt\nnew file mode 100644\n--- /dev/null\n\
                     +++ b/notes.txt\n@@ -0,0 +1 @@\n+trim the wick\n";

#[test]
fn a_file_of_the_diff_is_asked_for_when_it_is_opened() {
    let mut runtime = scene("panel");
    assert_eq!(paths(&runtime), ["notes.txt", "README.md", "src/signal.rs"]);
    assert!(says(&runtime, "Expand src/signal.rs"));

    press(&mut runtime, "Expand notes.txt");
    let payload = asked(&runtime, PREVIEW);
    assert_eq!(payload["file"]["path"], "notes.txt");
    assert_eq!(payload["file"]["sourceKind"], "branch-range");
    assert_eq!(payload["baseRef"], "main");
    answer(
        &mut runtime,
        PREVIEW,
        json!({"sources": [{"kind": "branch-range", "diff": PATCH}]}),
    );
    let patch = main_of(&runtime).diff_files()[0].patch();
    assert_eq!(patch.map(rune_kit::diff::FileDiff::additions), Some(1));

    // The checkout changes: the list is read again, and what was open stays open.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.changes.as_mut().expect("a repository").revision = "later".to_owned();
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(asked(&runtime, PREVIEW)["metadataOnly"], true);
    assert!(says(&runtime, "Collapse notes.txt"));
    answer(&mut runtime, PREVIEW, diff_scenes::listed());
    assert!(says(&runtime, "Collapse notes.txt"));
    assert_eq!(asked(&runtime, PREVIEW)["file"]["path"], "notes.txt");
}

/// Scrolls `list` down and looks at the header that stays at its top: something opaque of its
/// size lies under its words, with the pointer on it and away from it.
pub(crate) fn a_stuck_header_covers_the_lines(runtime: &mut Runtime<App>, list: &str) {
    let (x, y) = runtime.find(list).expect("the list");
    runtime.wheel(x, y, -200.0);
    settle(runtime);
    let stuck = |runtime: &Runtime<App>| {
        let mut all = runtime.elements();
        all.retain(|one| one.path.split('/').any(|part| part == "sticky"));
        all
    };
    let all = stuck(runtime);
    let header = all.iter().find(|one| one.role == "heading");
    let whole = header.expect("a header that stayed").rect;
    let on_it = (whole[0] + whole[2] / 2.0, whole[1] + whole[3] / 2.0);
    for (at, hovered) in [((0.0, 0.0), false), (on_it, true)] {
        runtime.pointer_move(at.0, at.1);
        settle(runtime);
        let covered = stuck(runtime).iter().any(|one| {
            let opaque = one.effective_fill.is_some_and(|fill| fill.a >= 1.0);
            opaque && one.rect == whole
        });
        assert!(covered, "the lines show through, hovered: {hovered}");
    }
}

#[test]
fn a_file_name_that_stays_at_the_top_has_no_lines_drawn_through_it() {
    for name in ["diff-long", "diff-long-split"] {
        a_stuck_header_covers_the_lines(&mut scene(name), "diff-files");
    }
}

#[test]
fn a_read_that_overtakes_another_waits_for_answers_of_its_own() {
    let mut runtime = scene("panel");
    let number = |runtime: &Runtime<App>| {
        let asked = diff_scenes::asked(main_of(runtime), PREVIEW);
        asked.expect("a request").0
    };
    let patch = || json!({"sources": [{"kind": "branch-range", "diff": PATCH}]});
    let late = |runtime: &mut Runtime<App>, number: u64| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let answer = Ok(patch());
            main.heard(Event::Answered { number, answer });
        });
        settle(runtime);
    };
    press(&mut runtime, "Expand notes.txt");
    let first = number(&runtime);
    press(&mut runtime, "Expand README.md");
    let second = number(&runtime);
    assert_eq!(main_of(&runtime).diff_waits(), 2);

    // Read again before either patch has arrived: the list, and after it both patches anew.
    press(&mut runtime, "Refresh diff");
    late(&mut runtime, first);
    late(&mut runtime, second);
    assert_eq!(main_of(&runtime).diff_waits(), 3);
    answer(&mut runtime, PREVIEW, diff_scenes::listed());
    assert_eq!(main_of(&runtime).diff_waits(), 2);
    // The two were asked for one after the other.
    let last = number(&runtime);
    late(&mut runtime, last - 1);
    late(&mut runtime, last);
    assert!(main_of(&runtime).diff_is_settled());
}

#[test]
fn the_scope_is_chosen_from_a_list() {
    let mut runtime = scene("panel");
    press(&mut runtime, "Diff scope: Branch changes");
    // A thread without a finished turn offers none.
    assert!(!says(&runtime, "Latest turn"));
    press(&mut runtime, "Working tree");
    assert!(runtime.find("diff-menu").is_none());
    assert_eq!(asked(&runtime, PREVIEW)["sourceKind"], "working-tree");
    assert!(paths(&runtime).is_empty());
    let empty = json!({"sources": [{"kind": "working-tree", "files": []}]});
    answer(&mut runtime, PREVIEW, empty);
    assert_eq!(main_of(&runtime).diff_phase(), Some(&Phase::Ready));
    assert!(paths(&runtime).is_empty());
}

/// Whether these words stand somewhere as text.
fn reads(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| one.text.as_deref() == Some(words))
}

#[test]
fn a_folder_of_repositories_shows_a_turns_patches_of_all_of_them_or_of_one() {
    let mut runtime = scene("diff-repositories");
    let (api, web) = ("services/api/src/signal.rs", "web/README.md");
    assert!(!reads(&runtime, "Not a git repository"));
    // Each file is named from the project's folder.
    assert_eq!(paths(&runtime), [api, web]);
    runtime.click("section:1");
    settle(&mut runtime);
    assert_eq!(paths(&runtime), [web]);
    press(&mut runtime, "Repository: web");
    runtime.click("section:all");
    settle(&mut runtime);
    assert_eq!(paths(&runtime), [api, web]);
}

#[test]
fn the_changes_of_a_repository_are_read_in_its_folder() {
    let mut runtime = scene("diff-repository");
    // A folder that is none reads the first of them, and offers no branch of its own.
    assert!(says(&runtime, "Repository: api"));
    assert_eq!(asked(&runtime, PREVIEW)["cwd"], "/work/api");
    assert!(runtime.find("repository:folder").is_none());
    assert!(runtime.find("repository:2").is_none());
    runtime.click("repository:1");
    settle(&mut runtime);
    assert!(says(&runtime, "Repository: web"));
    // It is read once the server has said what the folder is like.
    assert_eq!(main_of(&runtime).diff_phase(), None);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        diff_scenes::status(main, "/work/web");
    });
    settle(&mut runtime);
    assert_eq!(asked(&runtime, PREVIEW)["cwd"], "/work/web");
}

/// A repository's changes are named from its own folder: pressing one opens that file, not the
/// file of the thread's folder with the same name.
#[test]
fn a_changed_file_of_a_picked_repository_is_opened_in_that_repository() {
    let mut runtime = scene("diff-repository");
    // The thread stands in the folder that holds its repositories.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        for row in &mut shell.threads {
            Arc::make_mut(row).cwd = "/work".into();
        }
        view.shell = Arc::new(shell);
        main.show_at_once(view);
    });
    settle(&mut runtime);
    let folder =
        |name: &str| json!({"name": name, "path": format!("/work/{name}"), "state": "git"});
    let folders = json!({"folders": [folder("api"), folder("web")]});
    answer(&mut runtime, "workspace.listFolders", folders);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        diff_scenes::status(main, "/work/api");
    });
    settle(&mut runtime);
    assert_eq!(asked(&runtime, PREVIEW)["cwd"], "/work/api");
    answer(&mut runtime, PREVIEW, diff_scenes::listed());
    // The scene's list is open: a press beside it would only close it.
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    press(&mut runtime, "Open README.md");
    assert_eq!(beside::tabs(&runtime), ["diff", "file:api/README.md"]);
}

/// Of a repository outside the thread's folder there is no file tab to open: the folder's own
/// file of that name is another file.
#[test]
fn a_changed_file_of_a_repository_elsewhere_is_not_taken_for_the_folders_own() {
    let mut runtime = scene("diff-repository");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"availableEditors": ["zed"], "settings": {}}));
    });
    settle(&mut runtime);
    // The scene's list is open: a press beside it would only close it.
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    press(&mut runtime, "Open README.md");
    // It is opened in the editor, where it is.
    let opened = asked(&runtime, "shell.openInEditor");
    assert_eq!(opened["cwd"], "/work/api/README.md");
    assert_eq!(beside::tabs(&runtime), ["diff"]);
}

/// A turn names a repository beside the thread's folder through the parent: the folder's file
/// tab is not for it.
#[test]
fn a_turns_file_of_a_repository_beside_the_folder_has_no_tab_in_it() {
    let mut runtime = scene("diff-repositories");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.refresh_diff();
    });
    settle(&mut runtime);
    let beside_it = json!({"diff": "", "repositories": [
        {"repositoryPath": "/work/api", "name": "api", "relativePath": "../api",
         "diff": "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n\
                  @@ -1 +1 @@\n-a\n+b\n"},
    ]});
    answer(&mut runtime, "orchestration.getTurnDiff", beside_it);
    assert_eq!(paths(&runtime), ["../api/src/a.rs"]);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_changed_page("../api/src/a.rs");
    });
    settle(&mut runtime);
    assert_eq!(beside::tabs(&runtime), ["diff"]);
}

#[test]
fn test_files_are_hidden_counted_and_brought_back() {
    // So wide that the switch is a button; in a narrower one it is a row of "Diff options".
    let mut runtime = crate::scene_in("diff-tests", ROOMY, || talia_native::scenes::NOW);
    settle(&mut runtime);
    let shown = ["README.md", "src/signal.rs"];
    assert_eq!(paths(&runtime), shown);
    assert_eq!(main_of(&runtime).diff_tests(), 2);
    // The switch is the pull requests' own setting.
    press(&mut runtime, "Hide test files");
    assert_eq!(paths(&runtime).len(), 4);
    press(&mut runtime, "Hide test files");
    assert_eq!(paths(&runtime), shown);

    // Of a diff of tests alone, only that they are hidden is said.
    let only = json!({"sources": [{"kind": "branch-range", "baseRef": "main", "files": [
        {"path": "tests/fog.rs", "changeType": "new", "additions": 1, "deletions": 0}]}]});
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").refresh_diff();
    });
    answer(&mut runtime, PREVIEW, only);
    assert!(paths(&runtime).is_empty());
    assert!(reads(&runtime, "1 test file hidden"));
    press(&mut runtime, "Show test files");
    assert_eq!(paths(&runtime), ["tests/fog.rs"]);
}

/// The server answers no source at all for a folder that is gone, as for a repository that was
/// chosen and then removed. The web app shows an empty panel, not a failure.
#[test]
fn a_folder_that_is_gone_shows_an_empty_panel() {
    let mut runtime = scene("diff");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").refresh_diff();
    });
    answer(&mut runtime, PREVIEW, json!({"sources": []}));
    assert!(reads(&runtime, "No patch available"));
    assert!(!reads(&runtime, "Couldn't load this diff"));
}

/// The web app keeps the switch in the browser's storage: it is as it was left after a restart.
#[test]
fn the_switch_for_test_files_is_kept_after_a_restart() {
    let home = Home::new();
    let started = || {
        let mut runtime = scene("diff");
        let store = Store::in_home(home.path());
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.load_preferences(store);
        });
        settle(&mut runtime);
        runtime
    };
    let mut first = started();
    first.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.toggle_hide_tests();
    });

    let mut again = started();
    again.update(|app, _| {
        app.main_mut().expect("the main screen").refresh_diff();
    });
    let listed = json!({"sources": [{"kind": "branch-range", "baseRef": "main", "files": [
        {"path": "src/signal.rs", "changeType": "new", "additions": 1, "deletions": 0},
        {"path": "tests/fog.rs", "changeType": "new", "additions": 1, "deletions": 0}]}]});
    answer(&mut again, PREVIEW, listed);
    assert_eq!(paths(&again), ["src/signal.rs"]);
}

#[test]
fn a_turn_is_read_as_one_patch() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let thread = Arc::make_mut(view.thread.as_mut().expect("a thread"));
        let turn = |ordinal| Turn {
            run: format!("r{ordinal}"),
            ordinal,
            ready: true,
            totals: Totals::default(),
            completed: None,
            files: Vec::new(),
            cut: false,
        };
        thread.turns = vec![turn(1), turn(2)].into();
        main.show_at_once(view);
        main.open_surface(Surface::Diff);
    });
    settle(&mut runtime);
    press(&mut runtime, "Diff scope: Branch changes");
    press(&mut runtime, "Latest turn");
    assert_eq!(
        asked(&runtime, "orchestration.getTurnDiff")["toTurnCount"],
        2
    );
    answer(
        &mut runtime,
        "orchestration.getTurnDiff",
        json!({"diff": PATCH}),
    );
    assert_eq!(paths(&runtime), ["notes.txt"]);
    press(&mut runtime, "Expand notes.txt");
    assert!(says(&runtime, "Collapse notes.txt"));

    // The checkpoint was not there yet when it was asked: once it is, the diff is read again.
    let turn_of = |runtime: &mut Runtime<App>, ready: bool| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            let thread = Arc::make_mut(view.thread.as_mut().expect("a thread"));
            let mut turns = thread.turns.to_vec();
            let last = turns.last_mut().expect("a turn");
            (last.ready, last.completed) = (ready, ready.then_some(1));
            thread.turns = turns.into();
            main.show_at_once(view);
        });
        settle(runtime);
    };
    let number = |runtime: &Runtime<App>| {
        diff_scenes::asked(main_of(runtime), "orchestration.getTurnDiff").map(|asked| asked.0)
    };
    turn_of(&mut runtime, false);
    let missing = number(&runtime);
    turn_of(&mut runtime, true);
    assert!(number(&runtime) > missing);
    // What was there stays until the answer.
    assert_eq!(paths(&runtime), ["notes.txt"]);
    answer(
        &mut runtime,
        "orchestration.getTurnDiff",
        json!({"diff": PATCH}),
    );

    // A patch the server cut short says so.
    press(&mut runtime, "Refresh diff");
    let cut = format!("{PATCH}\n\n[truncated]");
    answer(
        &mut runtime,
        "orchestration.getTurnDiff",
        json!({"diff": cut}),
    );
    assert!(runtime.find("diff-cut").is_some());
    assert_eq!(paths(&runtime), ["notes.txt"]);

    press(&mut runtime, "Diff scope: Latest turn");
    press(&mut runtime, "Turn");
    press(&mut runtime, "Turn 1");
    assert_eq!(
        asked(&runtime, "orchestration.getTurnDiff")["toTurnCount"],
        1
    );
    assert_eq!(main_of(&runtime).diff_scope(), Scope::Turn(Some(1)));
}

#[test]
fn a_button_opens_all_files_and_escape_closes_a_list() {
    let mut runtime = scene("panel");
    press(&mut runtime, "Diff scope: Branch changes");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("diff-menu").is_none());

    press(&mut runtime, "Expand all files");
    for file in ["notes.txt", "README.md", "src/signal.rs"] {
        assert!(says(&runtime, &format!("Collapse {file}")), "{file}");
    }
    press(&mut runtime, "Split diff view");
    assert!(main_of(&runtime).changes.split);
}

#[test]
fn the_diff_of_a_real_checkout_and_of_a_turn() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    let git = |args: &[&str]| {
        let identity = ["-c", "user.name=A", "-c", "user.email=a@b.invalid"];
        let status = std::process::Command::new("git")
            .args(identity)
            .args(args)
            .current_dir(&folder)
            .env("HOME", home.path().join("home"))
            .status();
        assert!(status.is_ok_and(|status| status.success()), "git {args:?}");
    };
    let write = |name: &str, text: &str| {
        std::fs::write(folder.join(name), text).expect("a file of the project");
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    write("lamp.txt", "off\n");
    git(&["add", "."]);
    git(&["commit", "--quiet", "--message=start"]);
    git(&["switch", "--quiet", "--create", "fog"]);
    write("signal.txt", "one\ntwo\n");
    git(&["add", "."]);
    git(&["commit", "--quiet", "--message=signal"]);
    git(&["branch", "half"]);
    write("lamp.txt", "on\n");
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
    until(&mut runtime, "the checkout", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.view.changes.is_some())
    });

    runtime.click("changes");
    until(&mut runtime, "the files of the branch", |runtime| {
        paths(runtime) == ["lamp.txt", "signal.txt"]
    });
    let lines = |runtime: &Runtime<App>, index: usize| {
        let patch = main_of(runtime).diff_files()[index].patch();
        patch.map(|patch| (patch.additions(), patch.deletions()))
    };
    press(&mut runtime, "Expand lamp.txt");
    until(&mut runtime, "its patch", |runtime| {
        lines(runtime, 0) == Some((1, 1))
    });

    // Against a branch that already has the commit, only what is not committed is left.
    press(&mut runtime, "Change comparison target. Currently main");
    until(&mut runtime, "the refs", |runtime| says(runtime, "half"));
    press(&mut runtime, "half");
    until_shown(&mut runtime, "the diff against it", |runtime| {
        paths(runtime) == ["lamp.txt"]
    });
    press(&mut runtime, "Change comparison target. Currently half");
    press(&mut runtime, "Automatic");
    until_shown(&mut runtime, "the diff against main", |runtime| {
        paths(runtime) == ["lamp.txt", "signal.txt"]
    });

    // One commit of the branch, and back.
    press(&mut runtime, "Diff scope: Branch changes");
    press(&mut runtime, "Commits");
    until(&mut runtime, "the commits", |runtime| {
        says(runtime, "signal")
    });
    press(&mut runtime, "signal");
    until_shown(&mut runtime, "the commit's files", |runtime| {
        paths(runtime) == ["signal.txt"]
    });
    press(&mut runtime, "Expand signal.txt");
    until(&mut runtime, "the commit's patch", |runtime| {
        lines(runtime, 0) == Some((2, 0))
    });
    press(&mut runtime, "Diff scope: signal");
    press(&mut runtime, "Commits");
    press(&mut runtime, "signal");
    until_shown(&mut runtime, "the branch again", |runtime| {
        paths(runtime) == ["lamp.txt", "signal.txt"]
    });

    // The list beside the diff opens a file and reads its patch.
    press(&mut runtime, "Show file tree");
    press(&mut runtime, "signal.txt");
    until(&mut runtime, "the picked file's patch", |runtime| {
        lines(runtime, 1) == Some((2, 0))
    });

    press(&mut runtime, "Diff scope: Branch changes");
    press(&mut runtime, "Working tree");
    until(&mut runtime, "what is not committed", |runtime| {
        paths(runtime) == ["lamp.txt"]
    });

    runtime.click("message");
    enter(&mut runtime, "wait for me");
    // The turn's first snapshot is taken before its agent does anything: only a file written
    // after the agent's command is there is the turn's.
    until(&mut runtime, "the agent's command", |runtime| {
        command_of(runtime).is_some() && runtime.find("stop").is_some()
    });
    write("wick.txt", "trim\n");
    runtime.click("stop");
    until_shown(&mut runtime, "the turn's checkpoint", |runtime| {
        let turns = main_of(runtime).diff_turns();
        turns.first().is_some_and(|turn| turn.ready)
    });
    press(&mut runtime, "Diff scope: Working tree");
    press(&mut runtime, "Latest turn");
    until_shown(&mut runtime, "what the turn changed", |runtime| {
        paths(runtime) == ["wick.txt"] && lines(runtime, 0) == Some((1, 0))
    });

    // The next turn's diff takes its place without a thing being pressed in the tab.
    runtime.click("message");
    enter(&mut runtime, "write oil.txt");
    until_shown(&mut runtime, "what the second turn changed", |runtime| {
        paths(runtime) == ["oil.txt"] && lines(runtime, 0) == Some((1, 0))
    });

    // The working tree's diff follows the agent too: a new file, then more of an open one.
    press(&mut runtime, "Diff scope: Latest turn");
    press(&mut runtime, "Working tree");
    until_shown(&mut runtime, "the working tree", |runtime| {
        paths(runtime) == ["lamp.txt", "oil.txt", "wick.txt"]
    });
    press(&mut runtime, "Expand lamp.txt");
    until_shown(&mut runtime, "the lines of the lamp", |runtime| {
        lines(runtime, 0) == Some((1, 1))
    });
    runtime.click("message");
    enter(&mut runtime, "write lamp.txt");
    until_shown(&mut runtime, "the line the agent added", |runtime| {
        lines(runtime, 0) == Some((2, 1))
    });
    runtime.click("message");
    enter(&mut runtime, "write glass.txt");
    until_shown(&mut runtime, "the file the agent made", |runtime| {
        paths(runtime) == ["glass.txt", "lamp.txt", "oil.txt", "wick.txt"]
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The row of the diff that shows this line, as a path.
fn line_of(runtime: &Runtime<App>, words: &str) -> String {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| {
        let label = one.label.as_deref();
        label.is_some_and(|label| label.ends_with(words))
    });
    found.unwrap_or_else(|| panic!("{words}")).path.clone()
}

fn copied(clipboard: &MemoryClipboard) -> Option<String> {
    clipboard.text().map(|text| text.to_string())
}

#[test]
fn selected_lines_are_copied_with_the_keys_and_the_menu() {
    let mut runtime = scene("diff");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let first = line_of(&runtime, "const LIMIT: u32 = 900;");
    let last = line_of(&runtime, "const LIMIT: u32 = 900;");
    let (from_x, from_y) = runtime
        .find(&format!("{first}/gutter/nn"))
        .expect("a number");
    let (_, to_y) = runtime
        .find(&format!("{last}/gutter/nn"))
        .expect("a number");

    // Nothing is selected: the other button opens nothing.
    let (code_x, code_y) = runtime
        .find(&format!("{first}/gutter/bar"))
        .expect("a line");
    runtime.secondary_down(code_x, code_y);
    runtime.secondary_up(code_x, code_y);
    settle(&mut runtime);
    assert!(main_of(&runtime).small_menu().is_none());

    runtime.pointer_down(from_x, from_y);
    runtime.pointer_move(from_x, to_y);
    runtime.pointer_up(from_x, to_y);
    settle(&mut runtime);
    // As a keyboard gives it.
    let mut keys = KeyEvent::from(Key::Command('c'));
    keys.mods.cmd = true;
    runtime.key(keys);
    settle(&mut runtime);
    assert_eq!(copied(&board).as_deref(), Some("const LIMIT: u32 = 900;"));

    board.set_text("");
    runtime.secondary_down(from_x, from_y);
    runtime.secondary_up(from_x, from_y);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).small_menu_entries(), ["Copy"]);
    runtime.click_by_role("menuitem", "Copy");
    settle(&mut runtime);
    assert_eq!(copied(&board).as_deref(), Some("const LIMIT: u32 = 900;"));
}

fn copy(runtime: &mut Runtime<App>) {
    let mut keys = KeyEvent::from(Key::Command('c'));
    keys.mods.cmd = true;
    runtime.key(keys);
    settle(runtime);
}

#[test]
fn marked_words_are_copied_and_not_the_lines_chosen_before() {
    let mut runtime = scene("diff");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let number = |runtime: &Runtime<App>, words: &str| {
        let line = line_of(runtime, words);
        runtime
            .find(&format!("{line}/gutter/nn"))
            .expect("a number")
    };
    let limit = "const LIMIT: u32 = 900;";
    let (x, y) = number(&runtime, limit);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);

    let silent = "        _ => Signal::Silent,";
    let words = format!("{}/code/text", line_of(&runtime, silent));
    runtime.update(|_, tx| tx.select_all_text(words));
    settle(&mut runtime);
    let marked = runtime.selected_text().expect("marked words");
    assert!(marked.contains("Signal::Silent"), "{marked}");
    copy(&mut runtime);
    assert_eq!(copied(&board), Some(marked));

    // A press on a number takes the mark away: the lines again.
    let (x, y) = number(&runtime, silent);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    copy(&mut runtime);
    assert_eq!(copied(&board).as_deref(), Some(silent));
}

/// The pointer begins over the removed line, then over the added one: neither says what is copied.
#[test]
fn text_marked_over_a_change_is_copied_with_its_removed_lines() {
    let old = "The signal starts after two readings of fog.";
    let new = "The signal starts with the first reading of fog and stops after two clear ones.";
    let edge = |runtime: &Runtime<App>, words: &str, end: bool| {
        let path = format!("{}/code/text", line_of(runtime, words));
        let elements = runtime.elements();
        let one = elements.iter().find(|one| one.path == path);
        let [x, y, w, h] = one.unwrap_or_else(|| panic!("no {path}")).rect;
        if end {
            (x + w - 1.0, y + h - 4.0)
        } else {
            (x + 1.0, y + 4.0)
        }
    };
    for backwards in [false, true] {
        let mut runtime = scene("diff");
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("the main screen");
            assert!(!main.changes.split);
            let file = { main.diff_files().iter() }.position(|one| one.entry.path == "README.md");
            main.diff_mut()
                .view
                .scroll_to_file(file.expect("the file"), tx);
        });
        settle(&mut runtime);
        let board = clipboard::memory();
        runtime.use_clipboard(&board);
        let (mut from, mut to) = (edge(&runtime, old, false), edge(&runtime, new, true));
        if backwards {
            std::mem::swap(&mut from, &mut to);
        }
        runtime.pointer_move(from.0, from.1);
        settle(&mut runtime);
        runtime.pointer_down(from.0, from.1);
        runtime.pointer_move(to.0, to.1);
        settle(&mut runtime);
        runtime.pointer_up(to.0, to.1);
        settle(&mut runtime);
        copy(&mut runtime);
        assert_eq!(copied(&board), Some(format!("{old}\n{new}")));
    }
}

#[test]
fn chosen_lines_are_copied_with_the_removed_ones() {
    let old = "The signal starts after two readings of fog.";
    let new = "The signal starts with the first reading of fog and stops after two clear ones.";
    let lines = |runtime: &mut Runtime<App>, split: bool, from: Side| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            if main.changes.split != split {
                main.toggle_split();
            }
            let file = { main.diff_files().iter() }.position(|one| one.entry.path == "README.md");
            let lines = LineRange {
                file: file.expect("the file"),
                start: LineRef::new(from, 1),
                end: LineRef::new(Side::New, 3),
            };
            main.diff_mut().view.set_selection(Some(lines));
        });
        main_of(runtime).diff().view.selected_text()
    };
    let mut runtime = scene("diff");
    let both = Some(format!("# Lighthouse\n\n{old}\n{new}"));
    assert_eq!(lines(&mut runtime, false, Side::New), both);
    assert_eq!(lines(&mut runtime, true, Side::Old), both);
    // Side by side only the new side is chosen.
    let one = Some(format!("# Lighthouse\n\n{new}"));
    assert_eq!(lines(&mut runtime, true, Side::New), one);
}

#[test]
fn the_card_opens_the_diff_at_the_last_general_scope() {
    let mut runtime = scene("panel");
    press(&mut runtime, "Diff scope: Branch changes");
    press(&mut runtime, "Working tree");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.choose_scope(Scope::Turn(Some(1)));
        main.close_surface("diff");
    });
    settle(&mut runtime);
    runtime.click("changes");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).diff_scope(), Scope::Uncommitted);
}

#[test]
fn the_list_beside_the_diff_opens_files_and_folders() {
    let mut runtime = scene("panel");
    assert!(runtime.find("diff-tree").is_none());
    press(&mut runtime, "Show file tree");

    press(&mut runtime, "notes.txt");
    assert!(says(&runtime, "Collapse notes.txt"));
    assert_eq!(asked(&runtime, PREVIEW)["file"]["path"], "notes.txt");
    assert_eq!(
        main_of(&runtime).diff().picked.as_deref(),
        Some("notes.txt")
    );
    // Picking an open file leaves it open.
    press(&mut runtime, "notes.txt");
    assert!(says(&runtime, "Collapse notes.txt"));

    press(&mut runtime, "src");
    assert!(!says(&runtime, "src/signal.rs"));
    press(&mut runtime, "Expand all folders");
    assert!(says(&runtime, "src/signal.rs"));
    press(&mut runtime, "Collapse all folders");
    assert!(!says(&runtime, "src/signal.rs"));

    let width = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let tree = elements.iter().find(|one| one.path.ends_with("/diff-tree"));
        tree.expect("the list").rect[2]
    };
    let before = width(&runtime);
    let (x, y) = runtime.find("diff-tree-resize").expect("its bar");
    runtime.pointer_down(x, y);
    runtime.pointer_move(x - 30.0, y);
    runtime.pointer_up(x - 30.0, y);
    settle(&mut runtime);
    assert!((width(&runtime) - before - 30.0).abs() < 1.0);

    press(&mut runtime, "Hide file tree");
    assert!(runtime.find("diff-tree").is_none());
}

/// The line of the list of bases that has the look of the one Return takes.
fn lit_base(runtime: &Runtime<App>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter(|one| one.role == "option" && one.fill.a > 0.0)
        .filter_map(|one| one.accessible_name)
        .collect()
}

#[test]
fn the_base_of_the_branch_is_chosen_with_the_keys() {
    let mut runtime = scene("panel");
    let stroke = |runtime: &mut Runtime<App>, key: Key| {
        runtime.key(KeyEvent::from(key));
        settle(runtime);
    };
    let open = |runtime: &mut Runtime<App>, now: &str| {
        press(
            runtime,
            &format!("Change comparison target. Currently {now}"),
        );
        runtime.update(|app, _| diff_scenes::answer_refs(app.main_mut().expect("the main screen")));
        settle(runtime);
    };
    open(&mut runtime, "main");
    assert_eq!(lit_base(&runtime), ["Automatic"]);
    stroke(&mut runtime, Key::Down);
    let first = lit_base(&runtime);
    assert!(first.len() == 1 && first[0] != "Automatic", "{first:?}");
    // Round the ends.
    stroke(&mut runtime, Key::Up);
    stroke(&mut runtime, Key::Up);
    let last = lit_base(&runtime);
    assert!(last.len() == 1 && last[0] != "Automatic", "{last:?}");
    stroke(&mut runtime, Key::Down);
    assert_eq!(lit_base(&runtime), ["Automatic"]);

    // The first of what the typed words leave is lit, and Return takes it.
    enter_text(&mut runtime, "fog");
    assert_eq!(lit_base(&runtime), ["fog-signal"]);
    stroke(&mut runtime, Key::Enter);
    assert!(runtime.find("diff-against-content").is_none());
    assert_eq!(asked(&runtime, PREVIEW)["baseRef"], "fog-signal");
    let elements = runtime.elements();
    let focused = elements.iter().find(|one| one.focused).expect("a focus");
    assert_eq!(focused.key.as_deref(), Some("diff-base"));

    // The chosen one is lit when it opens again, and Return on it leaves it chosen.
    open(&mut runtime, "fog-signal");
    assert_eq!(lit_base(&runtime), ["fog-signal"]);
    // Nothing fits: Return takes nothing and the list stays.
    enter_text(&mut runtime, "no such ref");
    stroke(&mut runtime, Key::Enter);
    assert!(runtime.find("diff-against-content").is_some());
    assert_eq!(asked(&runtime, PREVIEW)["baseRef"], "fog-signal");
}

#[test]
fn a_narrow_panel_keeps_the_buttons_of_the_diff_in_reach() {
    let long = "feature/the-lamp-turns-at-night-and-the-fog-signal-sounds-by-day-in-every-harbour";
    for (screen, size) in [
        ("panel", (1000.0, 700.0)),
        ("panel", (640.0, 700.0)),
        ("panel", (420.0, 700.0)),
        ("diff-repositories", (420.0, 700.0)),
        ("diff-commits", (420.0, 700.0)),
    ] {
        let mut runtime = crate::scene_in(screen, size, || talia_native::scenes::NOW);
        settle(&mut runtime);
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.choose_diff_base(Some(long.to_owned()));
        });
        settle(&mut runtime);
        let elements = runtime.elements();
        let mut from = 0.0;
        // The switches are buttons, or behind one.
        let folded = { elements.iter() }.any(|one| one.key.as_deref() == Some("diff-options"));
        let switches = if folded { "diff-options" } else { "diff-wrap" };
        for button in ["diff-refresh", switches, "diff-tree-toggle"] {
            let found = { elements.iter() }.find(|one| one.key.as_deref() == Some(button));
            let Some([left, _, wide, _]) = found.map(|one| one.rect) else {
                // Beside two long names the menu has that one as well.
                let inside = button == "diff-refresh" && folded;
                assert!(
                    inside || button == "diff-tree-toggle",
                    "{screen} {size:?}: no {button}"
                );
                continue;
            };
            assert!(
                left >= from && left + wide <= size.0 && (wide - 28.0).abs() < 0.5,
                "{screen} {size:?}: {button} at {left}, {wide} wide"
            );
            let hit = runtime.element_at(left + 14.0, found.expect("it").rect[1] + 14.0);
            let hit = hit.map(|hit| hit.path().to_owned()).unwrap_or_default();
            assert!(
                hit.contains(button),
                "{screen} {size:?}: {button} is under {hit}"
            );
            from = left + wide;
        }
    }
}

/// A window in which the head of the diff has room for everything.
const ROOMY: (f32, f32) = (1900.0, 900.0);

/// The place of what has this key in the head of the diff, where it is there.
fn in_head(runtime: &Runtime<App>, key: &str) -> Option<[f32; 4]> {
    let all = runtime.elements();
    let one = { all.iter() }.find(|one| one.key.as_deref() == Some(key) && !one.exiting);
    one.map(|one| one.rect)
}

/// The files of the branch, against this base.
fn listed_against(base: &str) -> Value {
    let mut listed = diff_scenes::listed();
    for source in listed["sources"].as_array_mut().expect("the sources") {
        source["baseRef"] = json!(base);
    }
    listed
}

fn diff_against(base: &str, size: (f32, f32)) -> Runtime<App> {
    crate::still::forget();
    let mut runtime = crate::scene_in("panel", size, || talia_native::scenes::NOW);
    settle(&mut runtime);
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").refresh_diff();
    });
    answer(&mut runtime, PREVIEW, listed_against(base));
    let shown = main_of(&runtime).diff_base().map(str::to_owned);
    assert_eq!(shown.as_deref(), Some(base));
    runtime
}

/// What a branch is compared with is read at every width: first the counts go, then the switches
/// into one menu, and only then is a name cut.
#[test]
fn the_name_of_the_base_is_read_before_the_buttons_have_room() {
    let long = "feature/the-lamp-turns-at-night-and-the-fog-signal-sounds-by-day";
    for base in ["main", "origin/main", long] {
        let roomy = diff_against(base, ROOMY);
        let whole = |key: &str| in_head(&roomy, key).expect("a name")[2];
        assert!(in_head(&roomy, "diff-counts").is_some(), "{base}");
        // What `diff_panel::LAYOUT` says of the shared part.
        let layout = whole("diff-layout");
        assert!((layout - 70.0).abs() < 0.5, "{layout}");
        // Of a long name as much as "origin/main" needs, and its button.
        let read = whole("diff-base").min(138.0);
        // How wide the head is, and how much of it has given way.
        let mut given = Vec::new();
        for wide in [1700.0, 1500.0, 1360.0, 1200.0, 1000.0, 640.0, 420.0] {
            let case = format!("{base} at {wide}");
            let runtime = diff_against(base, (wide, 800.0));
            let place = |key: &str| in_head(&runtime, key);
            let at = |key: &str| place(key).unwrap_or_else(|| panic!("{case}: no {key}"));
            let [left, _, width, _] = at("diff-base");
            assert!(width >= read - 1.0, "{case}: {width} of {read}");
            let scope = at("diff-scope");
            assert!(scope[0] + scope[2] <= left, "{case}: {scope:?}");
            let tools = at("diff-tools");
            assert!(
                left + width <= tools[0] + 0.5,
                "{case}: {left} {width} {tools:?}"
            );
            let right = tools[0] + tools[2];
            assert!(right <= wide - 8.0, "{case}: {tools:?}");

            // Each switch is a button, or all of them are behind one. In a window of the usual
            // size there is room for them beside a short name.
            let folded = place("diff-options").is_some();
            assert!(!folded || (base, wide) != ("main", 1360.0), "{case}");
            for key in ["diff-layout", "diff-wrap", "diff-spaces"] {
                assert_eq!(place(key).is_none(), folded, "{case}: {key}");
            }
            let counted = place("diff-counts").is_some();
            assert!(!folded || !counted, "{case}");
            // So are those for all the files, where that is still not enough.
            let bare = place("diff-refresh").is_none();
            assert_eq!(place("diff-all").is_none(), bare, "{case}");
            assert!(!bare || folded, "{case}");
            // The scope is whole as long as there is a button that can give way.
            if !bare {
                let all = whole("diff-scope");
                assert!((scope[2] - all).abs() < 1.0, "{case}: {scope:?} of {all}");
            }
            given.push((
                right - scope[0],
                u8::from(!counted) + u8::from(folded) + u8::from(bare),
            ));
        }
        // The narrowest has the menu, and beside a long name all of it.
        let gone = given.last().map(|(_, gone)| *gone);
        assert_eq!(gone, Some(if base == "main" { 2 } else { 3 }), "{base}");
        given.sort_by(|one, other| one.0.total_cmp(&other.0));
        assert!(
            given.is_sorted_by(|narrow, wider| narrow.1 >= wider.1),
            "{base}: {given:?}"
        );
    }
}

/// In a narrow panel the switches and "Diff layout" are rows of one menu, which do the same.
#[test]
fn a_narrow_diff_has_its_switches_and_its_layout_in_a_menu() {
    let mut runtime = crate::scene_in("diff-tests", (420.0, 800.0), || talia_native::scenes::NOW);
    settle(&mut runtime);
    let focused = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        all.into_iter().find(|one| one.focused)?.key
    };
    let is_open = |runtime: &Runtime<App>| in_head(runtime, "diff-menu").is_some();
    let choose = |runtime: &mut Runtime<App>, key: &'static str| {
        press(runtime, "Diff options");
        assert!(is_open(runtime), "{key}");
        runtime.click(key);
        settle(runtime);
        assert!(!is_open(runtime), "{key}");
    };
    let split = |runtime: &Runtime<App>| main_of(runtime).changes.split;
    assert!(!split(&runtime));
    choose(&mut runtime, "diff-side-by-side");
    assert!(split(&runtime));
    // The chosen one again changes nothing.
    choose(&mut runtime, "diff-side-by-side");
    assert!(split(&runtime));
    choose(&mut runtime, "diff-stacked");
    assert!(!split(&runtime));

    let (wraps, spaces) = {
        let changes = &main_of(&runtime).changes;
        (changes.unwrapped, changes.spaces)
    };
    choose(&mut runtime, "diff-wrap");
    assert_eq!(main_of(&runtime).changes.unwrapped, !wraps);
    choose(&mut runtime, "diff-wrap");
    assert_eq!(main_of(&runtime).changes.unwrapped, wraps);
    let hides = main_of(&runtime).hides_test_files();
    choose(&mut runtime, "diff-hide-tests");
    assert_eq!(main_of(&runtime).hides_test_files(), !hides);

    // By the keyboard: into the menu, and with Escape back on its button.
    runtime.update(|_, tx| tx.focus("diff-options", true));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(is_open(&runtime));
    // At which row depends on the pointer, which still lies where it pressed last.
    let all = runtime.elements();
    let at = { all.iter() }.find(|one| one.focused).expect("a focus");
    assert!(at.path.contains("diff-menu/"), "{}", at.path);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!is_open(&runtime));
    assert_eq!(focused(&runtime).as_deref(), Some("diff-options"));

    // The last, as the changes are asked for again with it.
    choose(&mut runtime, "diff-spaces");
    assert_eq!(main_of(&runtime).changes.spaces, !spaces);
}

/// Beside a long name the menu has "Refresh diff" and "Collapse all files" too.
#[test]
fn a_narrow_diff_against_a_long_name_has_all_its_files_in_the_menu() {
    let mut runtime = crate::scene_in("diff-base-long", (420.0, 800.0), || {
        talia_native::scenes::NOW
    });
    settle(&mut runtime);
    let opened = |runtime: &Runtime<App>| {
        let files = main_of(runtime).diff_files();
        files.iter().filter(|file| file.open).count()
    };
    assert_eq!(opened(&runtime), 2);
    assert!(in_head(&runtime, "diff-all").is_none());
    press(&mut runtime, "Diff options");
    press(&mut runtime, "Collapse all files");
    assert_eq!(opened(&runtime), 0);
    press(&mut runtime, "Diff options");
    press(&mut runtime, "Expand all files");
    assert_eq!(opened(&runtime), 3);

    let asked = |runtime: &Runtime<App>| {
        let talia_native::app::Server::Scripted(actions) = &main_of(runtime).server else {
            panic!("a scripted server");
        };
        let calls = actions.iter();
        calls
            .filter(|one| matches!(one, Action::Call { call, .. } if call.method == PREVIEW))
            .count()
    };
    let before = asked(&runtime);
    press(&mut runtime, "Diff options");
    press(&mut runtime, "Refresh diff");
    assert_eq!(asked(&runtime), before + 1);
    assert!(in_head(&runtime, "diff-menu").is_none());
}

#[test]
fn the_base_of_the_branch_is_chosen_from_its_refs() {
    // Only the remote has it, which its row says at the end.
    const TIDES: &str = "origin/tide-tables, Remote only";
    let mut runtime = scene("panel");
    press(&mut runtime, "Change comparison target. Currently main");
    assert_eq!(asked(&runtime, "vcs.listRefs")["limit"], 100);
    runtime.update(|app, _| diff_scenes::answer_refs(app.main_mut().expect("the main screen")));
    settle(&mut runtime);
    for name in ["Automatic", "main", "fog-signal", TIDES] {
        assert!(says(&runtime, name), "{name}");
    }

    // The branch and its remote one are one line with a switch.
    assert!(!says(&runtime, "origin/main"));
    press(&mut runtime, "Use remote version of main");
    assert_eq!(asked(&runtime, PREVIEW)["baseRef"], "origin/main");
    assert!(runtime.find("diff-against-content").is_some());
    press(&mut runtime, "fog-signal");
    assert!(runtime.find("diff-against-content").is_none());
    assert_eq!(asked(&runtime, PREVIEW)["baseRef"], "fog-signal");

    // What is typed is asked for, and what has it stays.
    press(
        &mut runtime,
        "Change comparison target. Currently fog-signal",
    );
    runtime.update(|app, _| diff_scenes::answer_refs(app.main_mut().expect("the main screen")));
    settle(&mut runtime);
    enter_text(&mut runtime, "tide");
    assert_eq!(asked(&runtime, "vcs.listRefs")["query"], "tide");
    assert!(says(&runtime, TIDES) && !says(&runtime, "fog-signal"));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("diff-against-content").is_none());

    answer(&mut runtime, PREVIEW, listed_against("fog-signal"));
    press(
        &mut runtime,
        "Change comparison target. Currently fog-signal",
    );
    press(&mut runtime, "Automatic");
    assert!(asked(&runtime, PREVIEW).get("baseRef").is_none());
}

/// So many files that the list of them scrolls, against this base.
fn many_against(base: &str) -> Value {
    let files = (0..60).map(|at| {
        json!({"path": format!("src/part-{at:02}.rs"), "previousPath": null,
               "changeType": "change", "additions": 1, "deletions": 1})
    });
    json!({"sources": [{"kind": "branch-range", "baseRef": base, "truncated": false, "diff": "",
           "files": files.collect::<Vec<_>>()}]})
}

/// The files in sight, each with how far down it is. Those above it are drawn too.
fn in_sight(runtime: &Runtime<App>) -> Vec<(String, f32)> {
    let [_, top, _, high] = in_head(runtime, "diff-files").expect("the files");
    let all = runtime.elements().into_iter();
    all.filter_map(|one| {
        let name = one.label.as_deref()?.strip_prefix("Expand src/")?;
        let [_, y, _, own] = one.rect;
        (y + own > top && y < top + high).then(|| (name.to_owned(), y))
    })
    .collect()
}

/// How much is seen of what dims the changes.
fn dimmed(runtime: &Runtime<App>) -> f32 {
    let all = runtime.elements();
    let one = { all.iter() }.find(|one| one.key.as_deref() == Some("diff-dimmed") && !one.exiting);
    one.map_or(0.0, |one| one.opacity)
}

/// A quick answer makes nothing flicker, and with a slow one it is seen that others are on their way.
#[test]
fn the_changes_before_dim_only_when_the_next_ones_take_a_moment() {
    for by_return in [false, true] {
        for quick in [false, true] {
            let case = format!("by return: {by_return}, quick: {quick}");
            let (mut runtime, _) = scrolled_down();
            press(&mut runtime, "Change comparison target. Currently main");
            runtime.update(|app, _| {
                diff_scenes::answer_refs(app.main_mut().expect("the main screen"));
            });
            settle(&mut runtime);
            if by_return {
                enter_text(&mut runtime, "fog");
                runtime.key(KeyEvent::from(Key::Enter));
            } else {
                runtime.click("diff-against-option-ref:fog-signal");
            }
            for _ in 0..6 {
                runtime.frame(FRAME);
                assert!(main_of(&runtime).diff_goes_elsewhere(), "{case}");
                assert!(dimmed(&runtime) < 0.01, "{case}");
            }
            if !quick {
                for _ in 0..30 {
                    runtime.frame(FRAME);
                }
                assert!(dimmed(&runtime) > 0.99, "{case}");
            }
            runtime.update(|app, _| {
                let main = app.main_mut().expect("the main screen");
                diff_scenes::answer(main, PREVIEW, many_against("fog-signal"));
            });
            for _ in 0..30 {
                runtime.frame(FRAME);
                assert!(dimmed(&runtime) < 0.01, "{case}");
            }
        }
    }
}

/// Opens the list of bases and takes one.
fn compare_with(runtime: &mut Runtime<App>, now: &str, base: &str) {
    let button = format!("Change comparison target. Currently {now}");
    press(runtime, &button);
    runtime.update(|app, _| diff_scenes::answer_refs(app.main_mut().expect("the main screen")));
    settle(runtime);
    press(runtime, base);
}

/// The branch against "main", scrolled down.
fn scrolled_down() -> (Runtime<App>, Vec<(String, f32)>) {
    let mut runtime = scene("panel");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").refresh_diff();
    });
    answer(&mut runtime, PREVIEW, many_against("main"));
    let first = in_sight(&runtime);
    assert!(
        first.iter().any(|(name, _)| name == "part-00.rs"),
        "{first:?}"
    );
    let (x, y) = runtime.find("diff-files").expect("the files");
    runtime.wheel(x, y, -600.0);
    settle(&mut runtime);
    let down = in_sight(&runtime);
    assert!(
        !down.is_empty() && down.iter().all(|(name, _)| name != "part-00.rs"),
        "{down:?}"
    );
    (runtime, down)
}

#[test]
fn a_base_that_is_refused_leaves_the_diff_where_it_was() {
    let (mut runtime, down) = scrolled_down();
    compare_with(&mut runtime, "main", "fog-signal");
    assert_eq!(asked(&runtime, PREVIEW)["baseRef"], "fog-signal");
    // The button says the new one at once, and the files stay until theirs are there.
    assert!(says(
        &runtime,
        "Change comparison target. Currently fog-signal"
    ));
    assert!(main_of(&runtime).diff_goes_elsewhere());
    assert_eq!(in_sight(&runtime), down);

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let refusal = Refusal {
            tag: "GitCommandError".to_owned(),
            text: json!({"_tag": "GitCommandError", "detail": "No such branch."}).to_string(),
        };
        issues_scenes::answer(main, PREVIEW, Err(refusal));
    });
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert!(!main.diff_goes_elsewhere());
    assert_eq!(main.diff_phase(), Some(&Phase::Ready));
    assert_eq!(main.chosen_diff_base(), None);
    let (_, title, why) = main.notices_said().into_iter().next().expect("a notice");
    assert_eq!(title, "Couldn't compare with fog-signal");
    assert_eq!(why.as_deref(), Some("No such branch."));
    assert!(says(&runtime, "Change comparison target. Currently main"));
    assert_eq!(in_sight(&runtime), down);
}

#[test]
fn the_changes_against_another_base_are_read_from_their_start() {
    let (mut runtime, down) = scrolled_down();
    compare_with(&mut runtime, "main", "fog-signal");
    answer(&mut runtime, PREVIEW, many_against("fog-signal"));
    let now = in_sight(&runtime);
    assert!(now.iter().any(|(name, _)| name == "part-00.rs"), "{now:?}");
    assert_ne!(now, down);

    // The one before, chosen again while another is asked for, asks for nothing and stays.
    compare_with(&mut runtime, "fog-signal", "Automatic");
    assert!(asked(&runtime, PREVIEW).get("baseRef").is_none());
    assert!(main_of(&runtime).diff_goes_elsewhere());
    runtime.click("diff-base");
    settle(&mut runtime);
    runtime.update(|app, _| diff_scenes::answer_refs(app.main_mut().expect("the main screen")));
    settle(&mut runtime);
    press(&mut runtime, "fog-signal");
    assert!(!main_of(&runtime).diff_goes_elsewhere());
    // Its answer comes too late.
    answer(&mut runtime, PREVIEW, many_against("main"));
    assert_eq!(main_of(&runtime).diff_base(), Some("fog-signal"));
    assert_eq!(in_sight(&runtime), now);
}

/// Back at "Automatic" before the other base was answered: whatever comes of that one is too late.
#[test]
fn a_base_that_was_given_up_takes_the_place_of_nothing() {
    for refused in [false, true] {
        let (mut runtime, down) = scrolled_down();
        let notices = |runtime: &Runtime<App>| main_of(runtime).notices_said().len();
        let before = notices(&runtime);
        compare_with(&mut runtime, "main", "fog-signal");
        compare_with(&mut runtime, "fog-signal", "Automatic");
        // Nothing else is asked for: the changes on screen are the wanted ones.
        assert_eq!(asked(&runtime, PREVIEW)["baseRef"], "fog-signal");
        assert!(!main_of(&runtime).diff_goes_elsewhere());
        assert_eq!(in_sight(&runtime), down);

        let late = if refused {
            Err(Refusal {
                tag: "GitCommandError".to_owned(),
                text: "No such branch.".to_owned(),
            })
        } else {
            Ok(many_against("fog-signal"))
        };
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            issues_scenes::answer(main, PREVIEW, late);
        });
        settle(&mut runtime);
        let main = main_of(&runtime);
        assert_eq!(main.diff_base(), Some("main"), "refused: {refused}");
        assert_eq!(main.chosen_diff_base(), None, "refused: {refused}");
        assert_eq!(notices(&runtime), before, "refused: {refused}");
        assert_eq!(in_sight(&runtime), down, "refused: {refused}");
    }
}

#[test]
fn down_and_up_open_the_list_of_bases_and_escape_goes_back_to_its_button() {
    for key in [Key::Down, Key::Up] {
        let mut runtime = scene("panel");
        runtime.update(|_, tx| tx.focus("diff-base", true));
        settle(&mut runtime);
        runtime.key(KeyEvent::from(key));
        settle(&mut runtime);
        assert!(runtime.find("diff-against-content").is_some());
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(runtime.find("diff-against-content").is_none());
        let all = runtime.elements();
        let focused = all.iter().find(|one| one.focused).expect("a focus");
        assert_eq!(focused.key.as_deref(), Some("diff-base"));
    }
}

/// The errors of git come as the JSON of their fields.
#[test]
fn a_diff_that_git_refuses_says_why() {
    let refuse = |runtime: &mut Runtime<App>, method: &str| {
        let error = json!({"_tag": "GitCommandError", "operation": "GitVcsDriver.diff",
            "command": "git diff", "cwd": "/work", "detail": "This branch has no base."});
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let refusal = Refusal {
                tag: "GitCommandError".to_owned(),
                text: error.to_string(),
            };
            issues_scenes::answer(main, method, Err(refusal));
        });
        settle(runtime);
    };
    let mut runtime = scene("panel");
    press(&mut runtime, "Diff scope: Branch changes");
    press(&mut runtime, "Commits");
    refuse(&mut runtime, "review.getBranchCommits");
    let said = main_of(&runtime).diff_commits();
    assert_eq!(said, Some(Err("This branch has no base.")));

    // Another scope asks for its files.
    let mut runtime = scene("panel");
    press(&mut runtime, "Diff scope: Branch changes");
    press(&mut runtime, "Working tree");
    refuse(&mut runtime, PREVIEW);
    let phase = main_of(&runtime).diff_phase();
    let failed = Phase::Failed("This branch has no base.".to_owned());
    assert_eq!(phase, Some(&failed));
}

#[test]
fn a_commit_is_linked_to_its_page_on_the_host() {
    const SHA: &str = "4f1c2a9b77d0e14f1c2a9b77d0e14f1c2a9b77d0";
    let identity = |app: &mut App, identity: Value| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for one in &mut shell.projects {
            let identity = serde_json::from_value(identity.clone()).expect("an identity");
            Arc::make_mut(one).repository_identity = Some(identity);
        }
        main.view.shell = Arc::new(shell);
    };
    let link = "Open commit 4f1c2a9 on host";
    let mut runtime = scene("panel");
    runtime.update(|app, _| {
        identity(
            app,
            json!({"provider": "github", "canonicalKey": "github.com/harbour/lamp",
                "locator": {"remoteUrl": "git@github.com:harbour/lamp.git"}}),
        );
    });
    press(&mut runtime, "Diff scope: Branch changes");
    press(&mut runtime, "Commits");
    answer(
        &mut runtime,
        "review.getBranchCommits",
        json!({"truncated": false, "commits": [{"sha": SHA, "subject": "Sound the signal at once",
            "committedAt": "2026-12-21T11:55:00Z"}]}),
    );
    assert_eq!(
        main_of(&runtime).commit_address(SHA),
        Some(format!("https://github.com/harbour/lamp/commit/{SHA}"))
    );
    assert!(says(&runtime, link), "in the list of commits");
    press(&mut runtime, "Sound the signal at once");
    assert!(says(&runtime, link), "beside the scope");

    // Where links open in talia, so does this one.
    let setting = preferences::setting("browserLinkTarget").expect("the setting");
    runtime.state.set_setting(setting, json!("app"));
    let config = json!({"environment": {"capabilities": {"serverBrowser": true}}});
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.configured(&json!({"version": 1, "type": "snapshot", "config": config.clone()}));
    });
    settle(&mut runtime);
    press(&mut runtime, link);
    assert_eq!(
        asked(&runtime, "preview.open")["url"],
        format!("https://github.com/harbour/lamp/commit/{SHA}")
    );

    // A repository on no forge has no page to open.
    runtime.update(|app, _| {
        identity(
            app,
            json!({"canonicalKey": "git.example.com/harbour/lamp",
                "locator": {"remoteUrl": "git@git.example.com:harbour/lamp.git"}}),
        );
    });
    settle(&mut runtime);
    assert!(!says(&runtime, link));
}

#[test]
fn a_commit_of_the_branch_is_shown_and_left() {
    let mut runtime = scene("panel");
    press(&mut runtime, "Diff scope: Branch changes");
    press(&mut runtime, "Commits");
    assert!(runtime.find("commits-said").is_some());
    assert!(
        asked(&runtime, "review.getBranchCommits")
            .get("baseRef")
            .is_none()
    );
    runtime.update(|app, _| {
        diff_scenes::answer_commits(app.main_mut().expect("the main screen"));
    });
    settle(&mut runtime);
    press(&mut runtime, "Sound the signal at once");
    let preview = asked(&runtime, PREVIEW);
    assert_eq!(preview["commitSha"], "4f1c2a9b77d0e1");
    assert!(preview.get("sourceKind").is_none());
    answer(
        &mut runtime,
        PREVIEW,
        json!({"sources": [{
            "kind": "commit", "headRef": "4f1c2a9b77d0e1", "baseRef": "9b30e7c1aa52f4",
            "commitSubject": "Sound the signal at once", "truncated": false,
            "files": [{"path": "signal.rs", "changeType": "change", "additions": 1, "deletions": 1}],
        }]}),
    );
    assert!(runtime.find("diff-commit").is_some());
    press(&mut runtime, "Expand signal.rs");
    let file = asked(&runtime, PREVIEW);
    assert_eq!(file["commitSha"], "4f1c2a9b77d0e1");
    assert_eq!(file["file"]["sourceKind"], "commit");
    assert!(file.get("baseRef").is_none());

    // The same one, chosen again, gives the branch back.
    press(&mut runtime, "Diff scope: Sound the signal at once");
    press(&mut runtime, "Commits");
    press(&mut runtime, "Sound the signal at once");
    assert_eq!(main_of(&runtime).diff_scope(), Scope::Branch);
}

/// Draws until all that was asked for is there. Without optimisations, beside every other test,
/// that takes minutes, so no time is set for the whole: it fails when for a long while nothing more
/// has arrived, which is longer than a request is given.
fn read_to_the_end(runtime: &mut Runtime<App>, slowest: &mut Duration) {
    let mut least = usize::MAX;
    let mut since = Instant::now();
    loop {
        let waits = main_of(runtime).diff_waits();
        if waits == 0 {
            return;
        }
        if waits < least {
            (least, since) = (waits, Instant::now());
        }
        let stalled = since.elapsed();
        assert!(stalled < Duration::from_secs(120), "{waits} still unread");
        let frame = Instant::now();
        runtime.frame(FRAME);
        *slowest = (*slowest).max(frame.elapsed());
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A diff of 300 files and one patch of 20,000 lines, all of it opened.
#[test]
fn a_large_diff_is_read_whole() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(folder.join("many")).expect("the project's folder");
    let git = |args: &[&str]| {
        let identity = ["-c", "user.name=A", "-c", "user.email=a@b.invalid"];
        let status = std::process::Command::new("git")
            .args(identity)
            .args(args)
            .current_dir(&folder)
            .env("HOME", home.path().join("home"))
            .status();
        assert!(status.is_ok_and(|status| status.success()), "git {args:?}");
    };
    let write = |name: &str, text: String| {
        std::fs::write(folder.join(name), text).expect("a file of the project");
    };
    let lines = |count: usize| -> String {
        { 1..=count }
            .map(|line| format!("let reading_{line} = lamp.read();\n"))
            .collect()
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    write("start.txt", "off\n".to_owned());
    git(&["add", "."]);
    git(&["commit", "--quiet", "--message=start"]);
    git(&["switch", "--quiet", "--create", "fog"]);
    for file in 0..300 {
        write(&format!("many/{file:03}.rs"), lines(20));
    }
    write("long.rs", lines(20_000));
    // Over the server's mebibyte for one file.
    write("huge.rs", lines(40_000));
    git(&["add", "."]);
    git(&["commit", "--quiet", "--message=much"]);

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
    until(&mut runtime, "the checkout", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.view.changes.is_some())
    });
    runtime.click("changes");
    until(&mut runtime, "the files of the branch", |runtime| {
        paths(runtime).len() == 302
    });

    let asked = Instant::now();
    press(&mut runtime, "Expand all files");
    let mut slowest = Duration::ZERO;
    read_to_the_end(&mut runtime, &mut slowest);
    let unread = |runtime: &Runtime<App>| {
        let files = main_of(runtime).diff_files();
        files.iter().filter(|file| file.patch().is_none()).count()
    };
    assert_eq!(unread(&runtime), 0);
    let read = asked.elapsed();
    // What the view draws: every file, whole but the one the server cut.
    let drawn = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let cut: Vec<&str> = { main.diff_files().iter() }
            .filter(|file| file.cut)
            .map(|file| file.entry.path.as_str())
            .collect();
        assert_eq!(cut, ["huge.rs"]);
        let files = main.diff().view.files();
        let lines = files.iter().map(rune_kit::diff::FileDiff::additions);
        (files.len(), lines.sum::<usize>())
    };
    let (files, lines_drawn) = drawn(&runtime);
    assert_eq!(files, 302);
    assert!((26_000..66_000).contains(&lines_drawn), "{lines_drawn}");
    // With all of it there, a frame after a scroll is what a person waits for.
    press(&mut runtime, "Show file tree");
    assert!(says(&runtime, "Partial diff preview"));
    let frame = Instant::now();
    press(&mut runtime, "Split diff view");
    let split = frame.elapsed();
    println!("read in {read:?}, slowest frame {slowest:?}, split in {split:?}");

    // Read again, the same is there once.
    press(&mut runtime, "Refresh diff");
    let start = Instant::now();
    let mut again = Duration::ZERO;
    read_to_the_end(&mut runtime, &mut again);
    println!("read again in {:?}", start.elapsed());
    assert_eq!(drawn(&runtime), (files, lines_drawn));
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn an_edit_opens_its_own_diff() {
    // The scene's turn has its steps open, the edit among them.
    let mut runtime = scene("tools");
    assert!(says(&runtime, "9 additions, 4 deletions"));
    runtime.click("open-diff");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).diff_scope(), Scope::Call);
    let payload = asked(&runtime, "orchestration.getTurnItem");
    assert_eq!(payload["itemId"], "edit");
    assert!(payload["threadId"].is_string(), "{payload}");

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        diff_scenes::answer_call(main);
    });
    settle(&mut runtime);
    assert_eq!(paths(&runtime), ["src/signal.rs"]);
    assert!(says(&runtime, "Collapse src/signal.rs"));
}

#[test]
fn a_diff_that_could_not_be_read_without_a_connection_is_read_on_the_next() {
    let mut runtime = scene("panel");
    let previews = |runtime: &Runtime<App>| {
        let calls = crate::window::actions(runtime).iter();
        calls
            .filter_map(|action| match action {
                Action::Call { number, call } if call.method == PREVIEW => Some(*number),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    press(&mut runtime, "Refresh diff");
    let before = previews(&runtime);
    let number = *before.last().expect("a request");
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
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let answer = Err(Refusal {
            tag: NOT_REACHED.into(),
            text: "Not connected.".into(),
        });
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    show(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(previews(&runtime).len(), before.len() + 1);
}

#[test]
fn a_files_header_copies_its_path_and_its_name_opens_it() {
    let mut runtime = scene("diff");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let path = runtime.state.main().expect("the main screen").diff_files()[0]
        .entry
        .path
        .clone();
    let open = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.diff_files()[0].open
    };
    let before = open(&runtime);
    click(&mut runtime, "file-copy:0");
    assert_eq!(copied(&board).as_deref(), Some(path.as_str()));
    assert_eq!(open(&runtime), before, "copying does not fold the file");
    click(&mut runtime, "file-open:0");
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(
        main.surface().map(|surface| surface.id()),
        Some(format!("file:{path}"))
    );
}

#[test]
fn the_lines_after_the_last_change_open() {
    let mut runtime = scene("diff");
    let rest = "More unchanged context may be available";
    assert!(reads(&runtime, rest));
    press(&mut runtime, rest);
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    let (_, payload) = diff_scenes::asked(main, "review.getDiffFileContents").expect("a question");
    assert_eq!(payload["sourceKind"], "branch-range");
    assert_eq!(payload["changeType"], "change");
    assert_eq!(payload["baseRef"], "main");
    assert_eq!(payload["newPath"], "README.md");
    let (old, new) = (
        "# Lighthouse\n\nThe signal starts after two readings of fog.\nThe end.\n",
        "# Lighthouse\n\nThe signal starts with the first reading of fog and stops after two \
         clear ones.\nThe end.\n",
    );
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let texts = json!({"oldContents": old, "newContents": new});
        diff_scenes::answer(main, "review.getDiffFileContents", texts);
    });
    settle(&mut runtime);
    assert!(reads(&runtime, "The end."));
    assert!(!reads(&runtime, rest));
    // Another file is opened: what was opened here stays.
    let closed = main_of(&runtime)
        .diff_files()
        .iter()
        .position(|file| !file.open);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.toggle_file(closed.expect("a closed file"));
        let patch = "diff --git a/notes.txt b/notes.txt\nnew file mode 100644\n--- /dev/null\n\
                     +++ b/notes.txt\n@@ -0,0 +1 @@\n+low tide\n";
        let read = json!({"sources": [{"kind": "branch-range", "diff": patch}]});
        diff_scenes::answer(main, "review.getDiffPreview", read);
    });
    settle(&mut runtime);
    assert!(reads(&runtime, "low tide"));
    assert!(reads(&runtime, "The end."));
}

#[test]
fn the_lines_around_a_tool_calls_changes_have_no_buttons() {
    let runtime = scene("diff-call");
    let elements = runtime.elements();
    let labels: Vec<_> = elements
        .iter()
        .filter_map(|one| one.label.as_deref())
        .collect();
    assert!(
        !labels
            .iter()
            .any(|label| label.starts_with("Show ") && label.contains("lines")),
        "{labels:?}"
    );
}
