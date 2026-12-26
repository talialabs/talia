//! An app that goes on without its window, as on a Mac: what closing it ends and what it keeps, and
//! what brings the window back. Rune's own part, the window, is tried by `scripts/mac-close`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use rune::{CloseResponse, Env, QuitKeyEvent, QuitKeyResponse, Runtime, Shell, WindowPlacement};
use talia_native::app::alerts::{Told, clicked};
use talia_native::app::window_frame::{placed, quit_key};
use talia_native::app::{App, close_requested, closing};
use talia_native::scenes::{ALL, NOW};
use talia_native::{SIZE, host_with, menu};
use talia_native_client::window_frame::Confirm;
use talia_native_client::{Store, shortcuts};

use crate::settle;

struct Window {
    _folder: tempfile::TempDir,
    store: Store,
    runtime: Runtime<App>,
    /// How often it was asked to come back.
    opened: Arc<AtomicUsize>,
}

impl Window {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let host = host_with(store.clone(), || NOW);
        let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
        let (_, fill) = { ALL.iter() }
            .find(|(scene, _)| *scene == "tools")
            .expect("the scene");
        fill(&mut runtime.state);
        settle(&mut runtime);
        let opened = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&opened);
        runtime.update(move |app, _| {
            app.outlives_window(move || {
                count.fetch_add(1, SeqCst);
            });
        });
        Self {
            _folder: folder,
            store,
            runtime,
            opened,
        }
    }

    fn ask(&mut self) -> CloseResponse {
        let mut said = None;
        self.runtime
            .update(|app, tx| said = Some(close_requested(app, tx)));
        said.expect("an answer")
    }

    /// The red button.
    fn close(&mut self) {
        assert_eq!(self.ask(), CloseResponse::Close);
        self.runtime.update(closing::closed);
        settle(&mut self.runtime);
        assert!(self.runtime.state.is_window_closed());
    }

    fn opened(&self) -> usize {
        self.opened.load(SeqCst)
    }

    fn pick(&mut self, title: &str) {
        let items = menu::items(true, true, shortcuts::defaults());
        let item = { items.iter() }
            .find(|item| item.title() == title)
            .unwrap_or_else(|| panic!("no entry {title}"));
        self.runtime
            .update(|app, tx| assert!(item.invoke(app, tx), "{title} is off"));
        settle(&mut self.runtime);
    }
}

#[test]
fn a_closed_window_keeps_its_words_and_is_not_looked_at() {
    let mut window = Window::new();
    let main = window.runtime.state.main_mut().expect("the main screen");
    main.draft.replace_text("half a thought");
    let thread = main.thread_id().map(str::to_owned);
    window.runtime.update(|app, _| {
        app.main_mut().expect("the main screen").set_viewing(true);
    });

    window.close();
    let main = window.runtime.state.main().expect("the main screen");
    assert!(!main.viewing(), "nobody looks at it");
    assert_eq!(main.draft_words(), "half a thought");
    assert_eq!(window.opened(), 0);

    let thread = thread.expect("a thread");
    let told = Told {
        server: "gone".to_owned(),
        thread: thread.clone(),
    };
    window
        .runtime
        .update(move |app, tx| clicked(app, &told, tx));
    settle(&mut window.runtime);
    assert_eq!(window.opened(), 1);
    assert!(!window.runtime.state.is_window_closed());
    let main = window.runtime.state.main().expect("the main screen");
    assert!(main.viewing());
    assert_eq!(main.draft_words(), "half a thought");
    assert_eq!(main.thread_id(), Some(thread.as_str()));
}

#[test]
fn an_app_that_ends_with_its_window_is_as_before() {
    let folder = tempfile::tempdir().expect("a folder");
    let host = host_with(Store::new(folder.path().join("app")), || NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    runtime.update(closing::closed);
    assert!(!runtime.state.is_window_closed());
}

#[test]
fn the_menu_brings_the_window_back_and_changes_nothing_unseen() {
    let mut window = Window::new();
    window.close();
    let hidden = |window: &Window| {
        let main = window.runtime.state.main().expect("the main screen");
        main.sidebar_hidden
    };
    let before = hidden(&window);
    for title in ["Toggle Sidebar", "Zoom In", "Toggle Full Screen"] {
        window.pick(title);
    }
    assert_eq!(hidden(&window), before);
    assert!(window.store.window().zoom.factor() < 1.01);
    assert_eq!(window.opened(), 0);

    window.pick("Settings…");
    assert_eq!(window.opened(), 1);
    let main = window.runtime.state.main().expect("the main screen");
    assert!(main.settings_page().is_some());
}

#[test]
fn close_window_in_the_menu_does_what_the_red_button_does() {
    let mut window = Window::new();
    let at = |window: &mut Window, full_screen| {
        let placement = WindowPlacement {
            full_screen,
            ..WindowPlacement::default()
        };
        window.runtime.update(|app, tx| {
            placed(app, placement, tx);
        });
    };
    at(&mut window, true);
    window.pick("Close Window");
    assert_eq!(window.runtime.take_shell_request(), None, "first out of it");
    at(&mut window, false);
    assert_eq!(window.ask(), CloseResponse::Defer, "it is leaving");

    // A dialog for files hangs on the window and holds it.
    let mut window = Window::new();
    crate::dialogs::attach(&mut window.runtime);
    assert!(window.runtime.file_dialog().is_some());
    window.pick("Close Window");
    assert_eq!(window.runtime.take_shell_request(), None);
    window.runtime.resolve_file_dialog(None).expect("a dialog");
    settle(&mut window.runtime);
    window.pick("Close Window");
    assert_eq!(window.runtime.take_shell_request(), Some(Shell::Close));
    window.close();
    window.pick("Close Window");
    assert_eq!(window.runtime.take_shell_request(), None);
    assert_eq!(window.opened(), 0);
}

#[test]
fn the_menu_changes_no_words_in_a_closed_window() {
    let mut window = Window::new();
    let board = rune::clipboard::memory();
    board.set_content(rune::ClipboardContent::new("more"));
    window.runtime.use_clipboard(&board);
    window.runtime.click("message");
    let main = window.runtime.state.main_mut().expect("the main screen");
    main.draft.replace_text("half a thought");
    settle(&mut window.runtime);
    window.close();
    for title in ["Delete", "Paste as Text"] {
        window.pick(title);
    }
    let main = window.runtime.state.main().expect("the main screen");
    assert_eq!(main.draft_words(), "half a thought");
}

#[test]
fn quitting_without_a_window_needs_no_hold() {
    let mut window = Window::new();
    window
        .runtime
        .update(|app, _| app.set_confirm_quit(Confirm::Hold));
    let press = |window: &mut Window| {
        let mut said = None;
        let runtime = &mut window.runtime;
        runtime.update(|app, tx| said = Some(quit_key(app, QuitKeyEvent::Pressed, tx)));
        said.expect("an answer")
    };
    assert_eq!(press(&mut window), QuitKeyResponse::Consume);
    window.close();
    assert_eq!(window.runtime.state.window_frame.quit_hint(), None);
    assert_eq!(press(&mut window), QuitKeyResponse::PassThrough);
}

#[test]
fn a_window_in_full_screen_leaves_that_first() {
    let mut window = Window::new();
    let at = |window: &mut Window, full_screen| {
        let placement = WindowPlacement {
            full_screen,
            ..WindowPlacement::default()
        };
        window.runtime.update(|app, tx| {
            placed(app, placement, tx);
        });
    };
    at(&mut window, true);
    assert_eq!(window.ask(), CloseResponse::Defer);
    at(&mut window, false);
    assert_eq!(window.ask(), CloseResponse::Defer, "it is still leaving");
    assert!(!window.runtime.state.is_window_closed());
    // Something wants the window before it is gone: it stays, and the next press is a new one.
    window.runtime.update(|app, tx| {
        let told = Told {
            server: "gone".to_owned(),
            thread: "gone".to_owned(),
        };
        clicked(app, &told, tx);
    });
    assert_eq!(window.ask(), CloseResponse::Close);

    at(&mut window, true);
    assert_eq!(window.ask(), CloseResponse::Defer);
    at(&mut window, false);
    window.pick("Settings…");
    assert_eq!(window.ask(), CloseResponse::Close, "the menu keeps it too");
}
