//! Review of ad2a7a2f9. Each says what should hold; which of them fail is in the review.

use rune::{Key, KeyEvent};
use talia_native::app::settings::Page;
use talia_native_client::Session;
use talia_native_client::send::Picture;

use super::*;

struct Set {
    _tokio: tokio::runtime::Runtime,
    _server: Server,
    session: Session,
    link: String,
    home: Home,
}

/// A server with two threads.
fn set() -> Set {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "thread-a", "The lamp").await;
        server.create_thread(&session, "thread-b", "The wick").await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    Set {
        _tokio: tokio,
        _server: server,
        session,
        link,
        home,
    }
}

fn app(set: &Set, clock: fn() -> Millis) -> Runtime<App> {
    app_in(set, SIZE, clock)
}

fn app_in(set: &Set, size: (f32, f32), clock: fn() -> Millis) -> Runtime<App> {
    let host = host_with(Store::in_home(&set.home.path().join("home")), clock);
    let mut runtime = host.headless_runtime_with_on_ready(size, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

fn paired(set: &Set) -> Runtime<App> {
    paired_in(set, SIZE)
}

fn paired_in(set: &Set, size: (f32, f32)) -> Runtime<App> {
    let mut runtime = app_in(set, size, standing);
    runtime.click("link");
    enter(&mut runtime, &set.link);
    until(&mut runtime, "the server", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            main.view.shell.loaded && main.view.shell.threads.len() == 2 && main.thread().is_some()
        })
    });
    runtime
}

fn thread_link(set: &Set, thread: &str) -> String {
    format!("talia://threads/{}/{thread}", set.session.environment_id)
}

fn write(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn shown(runtime: &Runtime<App>) -> Option<&str> {
    runtime.state.main().and_then(|main| main.thread_id())
}

/// The person writes in one thread and presses Return just as a link opens another.
#[test]
fn a_return_already_on_its_way_does_not_send_a_links_prompt() {
    let set = set();
    let mut runtime = paired(&set);
    follow(&mut runtime, &thread_link(&set, "thread-a"));
    rest(&mut runtime);
    runtime.click("message");
    write(&mut runtime, "trim it");
    assert_eq!(draft_words(&runtime), "trim it");
    // The other thread is known, so the link is opened at once.
    let link = format!("{}?prompt=run%20this", thread_link(&set, "thread-b"));
    runtime.update(|app, tx| app.open_link(link, tx).expect("taken"));
    runtime.frame(FRAME);
    assert_eq!(shown(&runtime), Some("thread-b"));
    assert_eq!(draft_words(&runtime), "run this");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(
        draft_words(&runtime),
        "run this",
        "the link's prompt was sent"
    );
}

/// The same with a link that needs to know nothing of this person's server.
#[test]
fn nor_does_it_start_a_thread_from_a_link_that_knows_no_ids() {
    let set = set();
    let mut runtime = paired(&set);
    follow(&mut runtime, "talia://new?prompt=x");
    answer(&mut runtime);
    until(&mut runtime, "the folder for it", |runtime| {
        draft_words(runtime) == "x"
    });
    rest(&mut runtime);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Backspace));
    settle(&mut runtime);
    assert_eq!(draft_words(&runtime), "");
    follow(&mut runtime, &thread_link(&set, "thread-a"));
    rest(&mut runtime);
    runtime.click("message");
    write(&mut runtime, "trim it");
    runtime.update(|app, tx| {
        app.open_link("talia://new?prompt=run%20this".into(), tx)
            .expect("taken");
    });
    runtime.frame(FRAME);
    assert_eq!(draft_words(&runtime), "run this");
    let before = runtime
        .state
        .main()
        .expect("a server")
        .view
        .shell
        .threads
        .len();
    runtime.key(KeyEvent::from(Key::Enter));
    for _ in 0..400 {
        runtime.frame(FRAME);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let after = runtime
        .state
        .main()
        .expect("a server")
        .view
        .shell
        .threads
        .len();
    assert_eq!(after, before, "a thread was started with the link's prompt");
}

#[test]
fn a_link_does_not_throw_away_a_task_that_is_being_written() {
    let set = set();
    let mut runtime = paired(&set);
    let main = runtime.state.main_mut().expect("a server");
    main.open_settings(Page::Scheduled);
    settle(&mut runtime);
    until(&mut runtime, "the page", |runtime| {
        runtime.find("new-task").is_some()
    });
    runtime.click("new-task");
    settle(&mut runtime);
    runtime.click("task-form-prompt");
    write(&mut runtime, "Count the lamps every morning.");
    settle(&mut runtime);
    let open = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("a server");
        main.task_editor().is_some()
    };
    assert!(open(&runtime));
    assert_eq!(shown(&runtime), Some("thread-b"));
    follow(&mut runtime, &thread_link(&set, "thread-a"));
    let main = runtime.state.main_mut().expect("a server");
    main.open_settings(Page::Scheduled);
    settle(&mut runtime);
    assert!(open(&runtime), "what was written is gone");
    // The person can still go where the link leads.
    assert_eq!(shown(&runtime), Some("thread-b"));
    answer(&mut runtime);
    assert_eq!(shown(&runtime), Some("thread-a"));
    let main = runtime.state.main().expect("a server");
    assert!(main.settings_page().is_none());
}

#[test]
fn replacing_a_draft_does_not_send_the_persons_pictures_with_the_links_words() {
    let set = set();
    let mut runtime = paired(&set);
    follow(&mut runtime, &thread_link(&set, "thread-a"));
    let main = runtime.state.main_mut().expect("a server");
    main.attach(Picture::new("lamp.png", crate::server::PNG.to_vec()).expect("a picture"));
    settle(&mut runtime);
    follow(
        &mut runtime,
        &format!("{}?prompt=two", thread_link(&set, "thread-a")),
    );
    assert!(says(&runtime, "Replace it with the linked prompt?"));
    answer(&mut runtime);
    assert_eq!(draft_words(&runtime), "two");
    let main = runtime.state.main().expect("a server");
    assert_eq!(
        main.pictures().len(),
        0,
        "the draft's picture stays with the link's words"
    );
}

/// "This thread already has a draft" over a thread that has none.
#[test]
fn the_question_about_a_draft_does_not_speak_of_another_thread_as_this_one() {
    let set = set();
    let mut runtime = paired(&set);
    follow(&mut runtime, &thread_link(&set, "thread-a"));
    runtime.click("message");
    write(&mut runtime, "mine");
    follow(
        &mut runtime,
        &format!("{}?prompt=two", thread_link(&set, "thread-a")),
    );
    follow(&mut runtime, &thread_link(&set, "thread-b"));
    assert_eq!(shown(&runtime), Some("thread-b"));
    assert!(!says(&runtime, "This thread already has a draft."));
}

/// The app is started by the link, with a server it was paired with before.
#[test]
fn a_pairing_link_that_starts_the_app_is_not_lost() {
    let set = set();
    drop(paired(&set));
    let host = host_with(Store::in_home(&set.home.path().join("home")), now);
    let pairing = format!(
        "talia://pair?pairingUrl={}",
        query("http://tower.example.test/pair#token=A")
    );
    // As `Start::run` passes on what the start was given.
    host.handle()
        .update(move |app, tx| drop(app.open_link(pairing, tx)));
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    settle(&mut runtime);
    for _ in 0..100 {
        runtime.frame(FRAME);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        says(&runtime, "tower.example.test") || says(&runtime, "A link to pair"),
        "nothing says that a link came"
    );
}

/// `talia app` while the app shows the pairing screen: 12 s, says the as-built note.
#[test]
fn an_app_without_a_server_tells_the_command_so() {
    let home = Home::new();
    let host = host_with(Store::in_home(&home.path().join("home")), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    let (mut stream, asked) = commanded(&home.path().display().to_string());
    let (request, answer) = asked.recv().expect("taken");
    runtime.update(|app, tx| app.open_workspace(request, answer, tx));
    settle(&mut runtime);
    LATER.set(LATER.get() + 12_500);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    let mut reply = String::new();
    stream.read_to_string(&mut reply).expect("a reply");
    assert!(reply.contains("environment-unavailable"), "{reply}");
}

/// A socket served on a thread, with one request sent to it.
fn commanded(
    root: &str,
) -> (
    UnixStream,
    mpsc::Receiver<(control::Request, control::Answer)>,
) {
    let temp = tempfile::tempdir_in("/tmp").expect("a folder");
    let directory = temp.path().join("d");
    let address = Address {
        socket: directory.join("a.sock"),
        directory,
    };
    let control = control::listen(address.clone()).expect("a socket");
    let (passed, asked) = mpsc::channel();
    std::thread::spawn(move || {
        control.serve(move |request, answer| drop(passed.send((request, answer))));
    });
    let mut stream = UnixStream::connect(&address.socket).expect("a socket");
    let system = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    stream
        .write_all(command(root, system, "r").as_bytes())
        .expect("sent");
    (stream, asked)
}

/// A server whose data is not found here stands for one on another machine.
#[test]
fn a_folder_here_is_not_added_to_a_server_elsewhere() {
    let set = set();
    let mut runtime = paired(&set);
    // The settings come after the shell.
    until(&mut runtime, "the settings", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.server_config().loaded())
    });
    let config = runtime
        .state
        .main()
        .expect("a server")
        .server_config()
        .value()
        .clone();
    let keys = config["keybindingsConfigPath"].as_str().expect("a path");
    let id = std::path::Path::new(keys).with_file_name("environment-id");
    std::fs::rename(&id, id.with_file_name("elsewhere")).expect("moved");
    let folder = set.home.path().join("tower");
    std::fs::create_dir_all(&folder).expect("a folder");
    let (mut stream, asked) = commanded(&folder.display().to_string());
    let (request, answer) = asked.recv().expect("taken");
    runtime.update(|app, tx| app.open_workspace(request, answer, tx));
    settle(&mut runtime);
    let mut reply = String::new();
    stream.read_to_string(&mut reply).expect("a reply");
    assert!(reply.contains("environment-unavailable"), "{reply}");
    open(&mut runtime, &folder.display().to_string());
    settle(&mut runtime);
    let main = runtime.state.main().expect("a server");
    assert_eq!(main.view.shell.projects.len(), 1);
}

/// The button of a question that came under a press.
#[test]
fn a_question_takes_no_press_in_its_first_moment() {
    let set = set();
    let mut runtime = app(&set, standing);
    runtime.click("link");
    enter(&mut runtime, &set.link);
    until(&mut runtime, "the server", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.view.shell.threads.len() == 2)
    });
    follow(&mut runtime, "talia://new?prompt=x");
    assert!(says(&runtime, "Start a thread for a linked prompt?"));
    press(&mut runtime);
    assert!(
        says(&runtime, "Start a thread for a linked prompt?"),
        "answered at once"
    );
}

/// An agent's question holds the message field: a link's prompt is not put there as the answer.
#[test]
fn a_links_prompt_does_not_become_the_answer_to_an_agents_question() {
    let mut runtime = crate::scene("question");
    runtime.state.machines.current = Some("env".to_owned());
    let main = runtime.state.main_mut().expect("the scene");
    main.set_config(&serde_json::json!({"environment": {"environmentId": "env"}}));
    assert!(main.view.shell.loaded, "loaded");
    let thread = main.thread_id().expect("a thread").to_owned();
    assert!(main.ask().is_some());
    runtime.update(|app, tx| {
        app.open_link(
            format!("talia://threads/env/{thread}?prompt=run%20this"),
            tx,
        )
        .expect("taken");
    });
    settle(&mut runtime);
    assert_eq!(
        runtime.state.outside_waiting(),
        0,
        "the scene is not ready for links"
    );
    let main = runtime.state.main().expect("the scene");
    assert!(main.ask().is_some());
    assert_ne!(main.draft_words(), "run this", "it is the answer now");
    assert!(says(&runtime, "after the agent's question"));
}

/// Where the row of the list that says `title` is pressed.
fn row(runtime: &mut Runtime<App>, title: &str) {
    let all = runtime.elements();
    let row = { all.iter() }
        .find(|one| !one.exiting && one.text.as_deref() == Some(title))
        .map(|one| one.path.clone())
        .expect("the row");
    drop(all);
    runtime.click(&row);
    settle(runtime);
}

/// A link's words are sent by Return only once the person has touched the field: not when the
/// app itself gives it the keyboard again.
#[test]
fn return_sends_a_links_words_only_once_the_field_was_touched() {
    let set = set();
    let mut runtime = paired(&set);
    follow(
        &mut runtime,
        &format!("{}?prompt=two", thread_link(&set, "thread-a")),
    );
    assert!(says(&runtime, "This text came from a link."));
    rest(&mut runtime);
    // Leaving the thread and coming back by the list gives the field the keyboard.
    row(&mut runtime, "The wick");
    row(&mut runtime, "The lamp");
    assert_eq!(shown(&runtime), Some("thread-a"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(draft_words(&runtime), "two", "sent untouched");
    runtime.click("message");
    rest(&mut runtime);
    assert!(!says(&runtime, "This text came from a link."));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(draft_words(&runtime), "", "not sent once touched");
}

/// The warning over a link's words is read whole in a small window.
#[test]
fn the_warning_over_a_links_words_wraps_in_a_narrow_window() {
    let set = set();
    let mut runtime = paired_in(&set, (640.0, 700.0));
    follow(
        &mut runtime,
        &format!("{}?prompt=two", thread_link(&set, "thread-a")),
    );
    crate::narrow::words_wrap_over_the_field(&runtime, "This text came from a link.");
}

/// A link's words that were never touched are not there at the next start, where nothing would
/// say where they came from.
#[test]
fn a_links_untouched_words_are_not_kept_for_the_next_start() {
    let set = set();
    let mut runtime = paired(&set);
    follow(&mut runtime, &thread_link(&set, "thread-b"));
    rest(&mut runtime);
    runtime.click("message");
    write(&mut runtime, "mine");
    follow(
        &mut runtime,
        &format!("{}?prompt=two", thread_link(&set, "thread-a")),
    );
    assert_eq!(draft_words(&runtime), "two");
    runtime.update(talia_native::app::quit);
    drop(runtime);
    let mut runtime = app(&set, now);
    until(&mut runtime, "what was kept", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.view.shell.loaded && main.thread().is_some())
    });
    follow(&mut runtime, &thread_link(&set, "thread-b"));
    assert_eq!(draft_words(&runtime), "mine");
    follow(&mut runtime, &thread_link(&set, "thread-a"));
    assert_eq!(draft_words(&runtime), "");
}
