//! The line that says the messages of a thread are still coming.

use std::cell::Cell;
use std::sync::Arc;

use rune::{Env, Runtime};
use talia_native::app::{App, poll};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;
use talia_native_client::connection::State;
use talia_native_client::thread::ThreadView;

use crate::{FRAME, settle};

thread_local! {
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

fn pass(runtime: &mut Runtime<App>, wait: i64) {
    PASSED.set(PASSED.get() + wait);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    runtime.frame(FRAME);
    settle(runtime);
}

/// Changes what the client says of the open thread.
fn told(runtime: &mut Runtime<App>, change: impl Fn(ThreadView) -> Option<ThreadView> + 'static) {
    runtime.update(move |app, _| {
        let view = &mut app.main_mut().expect("a window").view;
        let open = view.thread.as_deref().expect("an open thread").clone();
        view.thread = change(open).map(Arc::new);
    });
    pass(runtime, 0);
}

fn says(runtime: &Runtime<App>) -> Option<String> {
    { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some("sync-waiting"))
        .and_then(|element| element.label)
}

/// Where everything else is, from the top of the window, and how high.
fn rest(runtime: &Runtime<App>) -> Vec<(f32, f32)> {
    let elements = runtime.elements().into_iter();
    elements
        .filter(|one| !one.path.contains("sync-"))
        .map(|one| (one.rect[1], one.rect[3]))
        .collect()
}

#[test]
fn a_thread_whose_messages_are_still_coming_says_so_after_a_moment() {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW + PASSED.get());
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "tools")
        .expect("a scene");
    fill(&mut runtime.state);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a window");
        main.view.connection = State::Connected { failures: 0 };
    });
    pass(&mut runtime, 0);
    pass(&mut runtime, 1_000);
    assert_eq!(says(&runtime), None);

    // A copy that may lack the latest: nothing for a moment, then the line.
    told(&mut runtime, |mut thread| {
        thread.behind = true;
        Some(thread)
    });
    pass(&mut runtime, 399);
    assert_eq!(says(&runtime), None);
    let before = rest(&runtime);
    pass(&mut runtime, 1);
    assert_eq!(says(&runtime).as_deref(), Some("Syncing messages..."));
    assert_eq!(rest(&runtime), before, "nothing moves for it");

    // Once shown it stays for as long, so that it does not flicker.
    told(&mut runtime, |mut thread| {
        thread.behind = false;
        Some(thread)
    });
    pass(&mut runtime, 399);
    assert_eq!(says(&runtime).as_deref(), Some("Syncing messages..."));
    pass(&mut runtime, 1);
    assert_eq!(says(&runtime), None);

    // Nothing of the thread is here.
    told(&mut runtime, |mut thread| {
        thread.loaded = false;
        Some(thread)
    });
    pass(&mut runtime, 400);
    assert_eq!(says(&runtime).as_deref(), Some("Loading messages..."));

    // Without a connection nothing is coming.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a window");
        main.view.connection = State::Connecting { failures: 1 };
    });
    pass(&mut runtime, 0);
    assert_eq!(says(&runtime), None);
}
