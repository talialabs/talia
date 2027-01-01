//! An HTML file drawn in its tab (`WorkspaceBrowserPreview`), by this computer, for as long as the
//! file is shown that way: by the system's web engine where the app has one ([`Engine`]), else as
//! the pages agents show ([`own_page`]).
//!
//! The web app has a sandboxed frame there. A page that is not on the screen is closed, so that
//! nothing of the folder runs unseen.
//!
//! [`own_page`]: super::super::own_page

use std::rc::Rc;
use std::sync::Arc;

use rune::Waker;
use serde_json::Value;
use talia_native_client::attached::Source;
use talia_native_client::connection::State as Connection;
use talia_native_client::file_tools;
use talia_native_client::media_relay::Played;
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::super::conversation::Opened;
use super::super::pane::PaneId;
use super::super::right::Surface;
use super::Main;
use crate::web_engine::tab::Tabs;
use crate::web_engine::{Engine, Lost, Web};

/// How often a page looks whether the window has a place for it: at first, and when it takes long,
/// as behind a dialog.
const SOON: Millis = 30;
const LATER: Millis = 250;
/// So many looks are soon ones.
const SOON_LOOKS: u32 = 20;

/// How far the page of a file is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    /// It is being read.
    Opening,
    /// It is drawn, by its name among the pages.
    Page(String),
    /// The web engine runs it.
    Web,
    /// Why there is none.
    Failed(String),
}

/// The page a pane draws.
#[derive(Debug)]
pub struct Preview {
    /// Which asking it is: an answer to an earlier one finds another.
    number: u64,
    thread: String,
    path: String,
    /// The file's text as it was when the page was asked for, or as it was first read since.
    seen: Option<Arc<str>>,
    /// It was asked for the web engine, and not to be drawn by the app.
    by_engine: bool,
    at: At,
    /// What the web engine runs, and the address it was got from.
    web: Option<(Rc<dyn Web>, String)>,
    /// How often it was looked for a place for it.
    looks: u32,
    /// The server's revision of the page and of the files it asked for, where it tells one.
    revision: Option<String>,
    /// The workspace's state when the revision was last asked.
    workspace: String,
    /// The revision is being asked.
    asking: bool,
    /// It could not be read for want of a connection.
    is_lost: bool,
}

fn revision(answer: &Value) -> Option<String> {
    answer["fileRevision"].as_str().map(str::to_owned)
}

/// Where the engine has the page now.
fn preview_address(main: &Main) -> Option<String> {
    let (_, at) = main.page.preview.as_ref()?.web.as_ref()?;
    Some(at.clone())
}

impl Main {
    /// The page of the file at `path`, when it is the one the pane draws.
    #[must_use]
    pub fn file_page(&self, path: &str) -> Option<&At> {
        let preview = self.page.preview.as_ref()?;
        let thread = self.thread_id()?;
        (preview.thread == thread && preview.path == path).then_some(&preview.at)
    }

    fn connected(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
    }

    /// The thread and file whose page the pane is to draw now.
    fn page_wanted(&self) -> Option<(String, String)> {
        if self.aside {
            return None;
        }
        let Some(Surface::File(path)) = self.surface() else {
            return None;
        };
        if !self.renders_page(path) {
            return None;
        }
        self.thread_row()?;
        // The page is read from the disk: what is typed is written first.
        let editing = self.editing(path);
        if editing.is_some_and(|one| one.is_unsaved() || one.is_writing()) {
            return None;
        }
        Some((self.thread_id()?.to_owned(), path.clone()))
    }

    /// Whether all is said of why the app draws the page itself, or only that it does.
    #[must_use]
    pub fn tells_page(&self) -> bool {
        self.file_tools.tells_page
    }

    pub fn toggle_tells_page(&mut self) {
        self.file_tools.tells_page = !self.file_tools.tells_page;
    }

    /// Whether this computer's web engine runs files, which it does only where it has a sandbox for them. `None` while
    /// that is found out.
    fn engine_runs_files(&self) -> Option<bool> {
        let Some(engine) = &self.file_tools.engine else {
            return Some(false);
        };
        match engine.tabs() {
            Tabs::Run => Some(true),
            Tabs::Not(_) => Some(false),
            Tabs::Untried | Tabs::Trying => {
                engine.tries_tabs(false, self.file_tools.waker.clone());
                None
            }
        }
    }

    /// Opens the page that is to be drawn, drops the one that is not, and draws it anew when the
    /// file says something else. Cheap when nothing changed.
    pub(crate) fn sync_file_page(&mut self) {
        let wanted = self.page_wanted();
        let text = wanted
            .as_ref()
            .and_then(|(_, path)| match self.opened_file(path)? {
                Opened::Ready { text, .. } => Some(Arc::clone(text)),
                Opened::Loading | Opened::Binary | Opened::Failed(_) => None,
            });
        let is_same = |preview: &Preview| {
            let wanted = wanted.as_ref();
            wanted.is_some_and(|(thread, path)| preview.thread == *thread && preview.path == *path)
        };
        if let Some(preview) = &mut self.page.preview {
            if is_same(preview) {
                let changed = matches!(
                    (&preview.seen, &text),
                    (Some(seen), Some(now)) if !Arc::ptr_eq(seen, now) && seen != now
                );
                if !changed {
                    if text.is_some() {
                        preview.seen = text;
                    }
                    let by_engine = preview.by_engine;
                    let runs = self.engine_runs_files();
                    // The person has installed what was missing.
                    if runs.is_some_and(|runs| runs != by_engine) && self.connected() {
                        self.draw_file_page_again();
                    } else {
                        self.ask_page_again();
                    }
                    return;
                }
            } else {
                self.close_file_page();
            }
        }
        if let Some((thread, path)) = wanted
            && self.connected()
            && self.engine_runs_files().is_some()
        {
            self.open_file_page(thread, path, text);
        }
    }

    /// The call that asks for the address of a page.
    fn page_call(&self, thread: &str, path: &str) -> Option<Call> {
        let cwd = &self.thread_row()?.cwd;
        // A thread that is only begun is not at the server yet.
        let begun = self.view.shell.thread(thread).is_none();
        Some(file_tools::page_resource(thread, cwd, path, begun))
    }

    /// Reads a page. One that is drawn already stays until it is painted anew.
    fn open_file_page(&mut self, thread: String, path: String, seen: Option<Arc<str>>) {
        let Some(call) = self.page_call(&thread, &path) else {
            return;
        };
        self.file_tools.page_number += 1;
        let number = self.file_tools.page_number;
        let before = self.page.preview.as_ref();
        let by_engine = { self.engine_runs_files() }
            .unwrap_or_else(|| before.is_some_and(|before| before.by_engine));
        let (at, web) = match self.page.preview.take() {
            Some(before) => match before.at {
                At::Page(_) | At::Web => (before.at, before.web),
                At::Opening | At::Failed(_) => (At::Opening, None),
            },
            None => (At::Opening, None),
        };
        self.page.preview = Some(Preview {
            number,
            thread,
            path,
            seen,
            by_engine,
            at,
            web,
            looks: 0,
            revision: None,
            workspace: self.workspace_revision(),
            asking: false,
            is_lost: false,
        });
        self.call(call, move |main, answer| {
            // Left meanwhile: nothing is read.
            let Some(preview) = main.asked_page(number) else {
                return;
            };
            let value = match answer {
                Ok(value) => value,
                Err(refusal) => {
                    main.without_page(number, &refusal);
                    return;
                }
            };
            preview.revision = revision(&value);
            let address = value["relativeUrl"].as_str();
            let own = |address: &&str| address.starts_with('/') && !address.starts_with("//");
            let Some(address) = address.filter(own).map(str::to_owned) else {
                let refusal = Refusal {
                    tag: String::new(),
                    text: "The server gave no address for it.".to_owned(),
                };
                main.without_page(number, &refusal);
                return;
            };
            if by_engine {
                let at = preview_address(main);
                main.get_file(
                    Source::Shown { path: address, at },
                    |_| None,
                    move |main, file| match file {
                        Ok(file) => main.run_file_page(number, &file.bytes),
                        Err(refusal) => main.without_page(number, &refusal),
                    },
                );
                return;
            }
            main.get_file(
                Source::Path(address.clone()),
                |_| None,
                move |main, file| match file {
                    Ok(file) => main.draw_file_page(number, &file.bytes, address),
                    Err(refusal) => main.without_page(number, &refusal),
                },
            );
        });
    }

    fn draw_file_page(&mut self, number: u64, bytes: &[u8], address: String) {
        let Some(preview) = self.asked_page(number) else {
            return;
        };
        let name = match &preview.at {
            At::Page(name) => name.clone(),
            _ => format!("file-{number}"),
        };
        preview.at = At::Page(name.clone());
        preview.web = None;
        let text = String::from_utf8_lossy(bytes).into_owned();
        self.show_page_of_file(&name, text, address);
    }

    /// With an engine, an HTML file runs there.
    pub fn set_web_engine(&mut self, engine: Option<Rc<dyn Engine>>, waker: Option<Waker>) {
        self.file_tools.engine = engine;
        self.file_tools.waker = waker;
    }

    pub(in crate::app) fn web_engine(&self) -> (Option<Rc<dyn Engine>>, Option<Waker>) {
        (
            self.file_tools.engine.clone(),
            self.file_tools.waker.clone(),
        )
    }

    /// Has the web engine show the page at the address on this machine that `bytes` name. The same
    /// address again is the same page after a change: it is loaded anew at its place.
    fn run_file_page(&mut self, number: u64, bytes: &[u8]) {
        let (engine, waker) = (
            self.file_tools.engine.clone(),
            self.file_tools.waker.clone(),
        );
        let Some(preview) = self.asked_page(number) else {
            return;
        };
        let (Some(played), Some(engine)) = (Played::read(bytes), engine) else {
            return;
        };
        let address = played.address;
        match &mut preview.web {
            Some((web, at)) if *at == address => web.reload(),
            Some((web, at)) => {
                web.show(&address);
                *at = address;
            }
            none => *none = Some((engine.open(&address, waker), address)),
        }
        let before = std::mem::replace(&mut preview.at, At::Web);
        if let At::Page(name) = before {
            self.drop_page_of_file(&name);
        }
    }

    /// What the web engine runs for this pane.
    #[must_use]
    pub(crate) fn file_web(&self) -> Option<&dyn Web> {
        let (web, _) = self.page.preview.as_ref()?.web.as_ref()?;
        Some(&**web)
    }

    /// Starts a page once the window has a place for it. Whether something is to be drawn anew, and
    /// when to look again.
    pub(in crate::app) fn tick_file_web(&mut self, now: Millis) -> (bool, Option<Millis>) {
        // Before it is started: the tree may have come while it was got.
        if let Some(web) = self.file_web() {
            web.quiet(self.tree_hides_file());
        }
        match self.file_web().map(Web::tend) {
            Some(Ok(false)) => {
                let looks = self.page.preview.as_mut().map_or(0, |preview| {
                    preview.looks = preview.looks.saturating_add(1);
                    preview.looks
                });
                let next = if looks > SOON_LOOKS { LATER } else { SOON };
                (false, Some(now + next))
            }
            // The app draws such files itself from now on.
            Some(Err(Lost::Engine(why))) => {
                eprintln!("talia: no web engine for HTML files: {why}");
                self.file_tools.engine = None;
                self.close_file_page();
                (true, Some(now))
            }
            Some(Err(Lost::Page(why))) => {
                if let Some(preview) = &mut self.page.preview {
                    preview.web = None;
                    preview.at = At::Failed(why);
                }
                (true, None)
            }
            Some(Ok(true)) => (self.file_web().is_some_and(Web::turned), None),
            None => (false, None),
        }
    }

    /// The workspace changed: the server is asked whether the page or a file it loaded did, and
    /// the page is drawn anew if so. Where it cannot say, every change draws it anew, as in the web
    /// app.
    fn ask_page_again(&mut self) {
        let workspace = self.workspace_revision();
        let Some(preview) = &self.page.preview else {
            return;
        };
        let drawn = matches!(preview.at, At::Page(_) | At::Web);
        if !drawn || preview.asking || preview.workspace == workspace || !self.connected() {
            return;
        }
        let Some(call) = self.page_call(&preview.thread, &preview.path) else {
            return;
        };
        let number = preview.number;
        if let Some(preview) = self.asked_page(number) {
            preview.asking = true;
            preview.workspace = workspace;
        }
        self.call(call, move |main, answer| {
            let Some(preview) = main.asked_page(number) else {
                return;
            };
            preview.asking = false;
            let value = match answer {
                Ok(value) => value,
                // Not answered: the page that is drawn stays.
                Err(refusal) => {
                    preview.is_lost |= refusal.tag == NOT_REACHED;
                    return;
                }
            };
            if preview.revision.is_none() || preview.revision != revision(&value) {
                main.draw_file_page_again();
            }
        });
    }

    fn asked_page(&mut self, number: u64) -> Option<&mut Preview> {
        let preview = self.page.preview.as_mut();
        preview.filter(|preview| preview.number == number)
    }

    fn without_page(&mut self, number: u64, refusal: &Refusal) {
        let Some(preview) = self.asked_page(number) else {
            return;
        };
        preview.is_lost = refusal.tag == NOT_REACHED;
        // What is drawn stays until there is a connection again.
        if preview.is_lost && matches!(preview.at, At::Page(_) | At::Web) {
            return;
        }
        preview.web = None;
        let before = std::mem::replace(&mut preview.at, At::Failed(refusal.text.clone()));
        if let At::Page(name) = before {
            self.drop_page_of_file(&name);
        }
    }

    /// Reads the page anew and draws it.
    pub fn draw_file_page_again(&mut self) {
        let is_known = self.engine_runs_files().is_some();
        // What is drawn stays meanwhile. Else it waits until it is known where the page is drawn.
        let goes_on = |at: &At| is_known || matches!(at, At::Page(_) | At::Web);
        match &self.page.preview {
            Some(preview) if self.connected() && goes_on(&preview.at) => {
                let (thread, path) = (preview.thread.clone(), preview.path.clone());
                let seen = preview.seen.clone();
                self.open_file_page(thread, path, seen);
            }
            _ => {
                self.close_file_page();
                self.sync_file_page();
            }
        }
    }

    /// There is a connection again: a page that lacks something for want of one is read anew.
    pub(in crate::app) fn file_page_reconnected(&mut self) {
        let is_lost = self.page.preview.as_ref().is_some_and(|preview| {
            let page = matches!(&preview.at, At::Page(name) if self.page_of_file_is_lost(name));
            preview.is_lost || page
        });
        if is_lost && self.connected() {
            self.draw_file_page_again();
        }
    }

    pub(super) fn close_file_page(&mut self) {
        let preview = self.page.preview.take();
        if let Some(At::Page(name)) = preview.map(|preview| preview.at) {
            self.drop_page_of_file(&name);
        }
    }

    /// The screen is put aside: its pages are closed. None is drawn until it is back.
    pub(in crate::app) fn leave_file_pages(&mut self) {
        self.every_pane(Self::close_file_page);
    }

    /// A page that is a file has a link to one that lies beside it.
    pub(in crate::app) fn open_linked_file(&mut self, pane: PaneId, address: &str) {
        self.in_pane(pane, |main| {
            let page = main.page.preview.as_ref();
            if let Some(path) = page.and_then(|page| file_tools::linked(&page.path, address)) {
                main.open_surface(Surface::File(path));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use talia_native_client::{Action, Event};

    use super::super::super::{App, Server};
    use super::*;
    use crate::web_engine::scripted::Scripted;
    use crate::web_engine::tab::Unfit;
    use talia_native_client::Store;

    fn drawn() -> App {
        let folder = std::env::temp_dir().join("talia-native-page-anew");
        let mut app = App::new(Store::new(folder), || 0);
        let mut scenes = crate::file_tools_scenes::ALL.iter();
        let (_, draw) = scenes
            .find(|(name, _)| *name == "file-page")
            .expect("the scene");
        draw(&mut app);
        app
    }

    /// The numbers of the calls of `method`, in their order.
    fn asked(main: &Main, method: &str) -> Vec<u64> {
        let Server::Scripted(actions) = &main.server else {
            unreachable!("a script")
        };
        { actions.iter() }
            .filter_map(|action| match action {
                Action::Call { number, call } if call.method == method => Some(*number),
                _ => None,
            })
            .collect()
    }

    /// The workspace changes, and the server says the page's revision is `revision`.
    fn work(main: &mut Main, revision: &str) {
        main.page.preview.as_mut().expect("a page").workspace = "before".into();
        main.sync_file_page();
        let number = *asked(main, "assets.createUrl").last().expect("asked");
        let address = json!({
            "relativeUrl": "/api/assets/made-up/index.html", "fileRevision": revision,
        });
        main.heard(Event::Answered {
            number,
            answer: Ok(address),
        });
    }

    #[test]
    fn a_page_whose_connection_broke_is_read_again_with_the_next_one() {
        let mut app = drawn();
        let main = app.main_mut().expect("the main screen");
        main.draw_file_page_again();
        let number = *asked(main, "assets.createUrl").last().expect("asked");
        main.heard(Event::Answered {
            number,
            answer: Err(Refusal {
                tag: NOT_REACHED.to_owned(),
                text: String::new(),
            }),
        });
        let before = asked(main, "assets.createUrl").len();
        // Not again and again while nothing changed.
        main.sync_file_page();
        assert_eq!(asked(main, "assets.createUrl").len(), before);
        assert!(matches!(
            main.file_page("site/index.html"),
            Some(At::Page(_))
        ));
        for connection in [
            Connection::Connecting { failures: 1 },
            Connection::Connected { failures: 0 },
        ] {
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        }
        assert_eq!(asked(main, "assets.createUrl").len(), before + 1);
    }

    /// What a made-up engine was told, in its order.
    #[derive(Debug, Default)]
    struct Told(
        std::cell::RefCell<Vec<String>>,
        std::cell::RefCell<Option<Lost>>,
    );

    impl Web for Told {
        fn show(&self, address: &str) {
            self.0.borrow_mut().push(format!("show {address}"));
        }
        fn reload(&self) {
            self.0.borrow_mut().push("reload".into());
        }
        fn tend(&self) -> Result<bool, Lost> {
            self.1.borrow().clone().map_or(Ok(true), Err)
        }
        fn links(&self) -> Vec<String> {
            Vec::new()
        }
        /// It takes the keyboard, as the one of Linux does.
        fn draw(&self, place: rune::El) -> rune::El {
            place.focusable(true)
        }
    }

    struct MadeUp(Rc<Told>);

    impl Engine for MadeUp {
        fn run(&self, _: crate::web_engine::mcp::Opened) -> Rc<dyn Web> {
            unreachable!("no app")
        }

        fn open(&self, address: &str, _: Option<Waker>) -> Rc<dyn Web> {
            self.0.0.borrow_mut().push(format!("open {address}"));
            Rc::clone(&self.0) as Rc<dyn Web>
        }
    }

    /// The server gives the page's address, and this machine the one for the engine. The address the
    /// engine has already is named to it.
    fn run(main: &mut Main, address: &str, before: Option<&str>) {
        let number = *asked(main, "assets.createUrl").last().expect("asked");
        let there = json!({ "relativeUrl": "/api/assets/made-up/index.html" });
        main.heard(Event::Answered {
            number,
            answer: Ok(there),
        });
        let Server::Scripted(actions) = &main.server else {
            unreachable!("a script")
        };
        let number = { actions.iter().rev() }
            .find_map(|action| match action {
                Action::Fetch {
                    number,
                    source: Source::Shown { at, .. },
                    ..
                } => {
                    assert_eq!(at.as_deref(), before);
                    Some(*number)
                }
                _ => None,
            })
            .expect("the page is got for the engine");
        let bytes = json!({ "address": address, "size": 1 }).to_string();
        main.heard(Event::Fetched {
            number,
            file: Ok(talia_native_client::attached::File {
                bytes: bytes.into_bytes().into(),
                decoded: None,
            }),
        });
    }

    #[test]
    fn with_a_web_engine_the_page_runs_there_and_a_change_loads_it_anew_at_its_place() {
        let mut app = drawn();
        let main = app.main_mut().expect("the main screen");
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("talia"));
        store.settle_browser().expect("settled");
        main.load_preferences(store.clone());
        let told = Rc::new(Told::default());
        main.set_web_engine(Some(Rc::new(MadeUp(Rc::clone(&told)))), None);
        main.close_file_page();
        main.sync_file_page();
        run(main, "http://127.0.0.1:1/a/index.html", None);
        assert_eq!(main.file_page("site/index.html"), Some(&At::Web));
        main.draw_file_page_again();
        // What is there stays until the new one is.
        assert!(main.file_web().is_some());
        run(
            main,
            "http://127.0.0.1:1/a/index.html",
            Some("http://127.0.0.1:1/a/index.html"),
        );
        main.draw_file_page_again();
        run(
            main,
            "http://127.0.0.1:1/b/index.html",
            Some("http://127.0.0.1:1/a/index.html"),
        );
        let wanted = [
            "open http://127.0.0.1:1/a/index.html",
            "reload",
            "show http://127.0.0.1:1/b/index.html",
        ];
        assert_eq!(*told.0.borrow(), wanted);
        // By that folder it is known who had browser's tabs on this computer.
        assert!(!store.browser_folder().exists());
        // It ends: the person is told, and may try again.
        *told.1.borrow_mut() = Some(Lost::Page("It ended.".into()));
        assert_eq!(main.tick_file_web(0), (true, None));
        let failed = At::Failed("It ended.".into());
        assert_eq!(main.file_page("site/index.html"), Some(&failed));
        assert_eq!(Rc::strong_count(&told), 2, "nothing of it runs on");
        // There is no engine after all: the app draws the page.
        main.draw_file_page_again();
        run(main, "http://127.0.0.1:1/c/index.html", None);
        *told.1.borrow_mut() = Some(Lost::Engine("no such library".into()));
        assert_eq!(main.tick_file_web(0), (true, Some(0)));
        main.sync_file_page();
        assert!(main.file_web().is_none() && main.file_tools.engine.is_none());
        assert_eq!(main.file_page("site/index.html"), Some(&At::Opening));
    }

    /// The server gives the page's address: from where is the page got then?
    fn got_from(main: &mut Main) -> Option<Source> {
        let number = *asked(main, "assets.createUrl").last().expect("asked");
        let there = json!({ "relativeUrl": "/api/assets/made-up/index.html" });
        main.heard(Event::Answered {
            number,
            answer: Ok(there),
        });
        let Server::Scripted(actions) = &main.server else {
            unreachable!("a script")
        };
        { actions.iter().rev() }.find_map(|action| match action {
            Action::Fetch { source, .. } => Some(source.clone()),
            _ => None,
        })
    }

    #[test]
    fn without_a_sandbox_the_app_draws_the_page_until_there_is_one() {
        let mut app = drawn();
        let main = app.main_mut().expect("the main screen");
        let engine = Scripted::default();
        engine.5.borrow_mut().0 = Some(Tabs::Untried);
        main.close_file_page();
        main.set_web_engine(Some(Rc::new(engine.clone())), None);
        let before = asked(main, "assets.createUrl").len();
        main.sync_file_page();
        // It is found out first, once.
        main.sync_file_page();
        assert_eq!(engine.5.borrow().1, 1);
        assert_eq!(asked(main, "assets.createUrl").len(), before);
        assert_eq!(main.file_page("site/index.html"), None);
        let unfit = Unfit {
            why: "It needs bubblewrap.".into(),
            command: None,
            is_boxless: true,
        };
        engine.5.borrow_mut().0 = Some(Tabs::Not(unfit));
        main.sync_file_page();
        assert!(matches!(got_from(main), Some(Source::Path(_))));
        assert!(engine.0.borrow().is_empty());
        // The person installs it. What is drawn stays until the engine has the page.
        main.tries_tabs_again();
        main.sync_file_page();
        assert_eq!(asked(main, "assets.createUrl").len(), before + 1);
        engine.5.borrow_mut().0 = Some(Tabs::Run);
        main.sync_file_page();
        main.sync_file_page();
        assert_eq!(asked(main, "assets.createUrl").len(), before + 2);
        run(main, "http://127.0.0.1:1/a/index.html", None);
        assert_eq!(main.file_page("site/index.html"), Some(&At::Web));
        assert_eq!(engine.0.borrow().len(), 1);
    }

    /// A question of `ssh` takes the keyboard from nobody who types there.
    #[test]
    fn a_page_that_runs_is_a_place_where_one_types() {
        let folder = tempfile::tempdir().expect("a folder");
        let host = crate::host_with(Store::new(folder.path().join("talia")), || 0);
        let mut runtime = host.headless_runtime(crate::SIZE, rune::Env::new(false, 1.0));
        let (_, draw) = { crate::file_tools_scenes::ALL.iter() }
            .find(|(name, _)| *name == "file-page")
            .expect("the scene");
        draw(&mut runtime.state);
        let main = runtime.state.main_mut().expect("the main screen");
        main.close_file_page();
        main.set_web_engine(Some(Rc::new(MadeUp(Rc::default()))), None);
        main.sync_file_page();
        run(main, "http://127.0.0.1:1/a/index.html", None);
        runtime.update(|_, _| ());
        runtime.frame(0.016);
        let is_in_words = |runtime: &mut rune::Runtime<App>| {
            let mut is = false;
            runtime.update(|app, tx| is = crate::keyboard_view::is_in_words(app, tx));
            is
        };
        runtime.update(|_, tx| tx.blur());
        runtime.frame(0.016);
        assert!(runtime.find(crate::web_engine::KEY).is_some());
        assert!(!is_in_words(&mut runtime));
        runtime.update(|app, tx| {
            let main = app.main().expect("the main screen");
            crate::pane_view::focus(main, tx, crate::web_engine::KEY);
        });
        runtime.frame(0.016);
        assert!(is_in_words(&mut runtime));
    }

    #[test]
    fn a_page_that_is_drawn_goes_into_the_engine_and_back_when_its_sandbox_fails() {
        const PATH: &str = "site/index.html";
        let there = "http://127.0.0.1:1/a/index.html";
        let mut app = drawn();
        let main = app.main_mut().expect("the main screen");
        let engine = Scripted::default();
        let is = |tabs: Tabs| engine.5.borrow_mut().0 = Some(tabs);
        let cannot = || {
            Tabs::Not(Unfit {
                why: "The sandbox needs bubblewrap.".into(),
                command: None,
                is_boxless: true,
            })
        };
        let draws = |main: &mut Main| {
            assert!(matches!(got_from(main), Some(Source::Path(_))));
            let number = main.page.preview.as_ref().expect("a page").number;
            main.draw_file_page(number, b"<p>One", "/api/assets/made-up/index.html".into());
        };
        is(cannot());
        main.close_file_page();
        main.set_web_engine(Some(Rc::new(engine.clone())), None);
        main.sync_file_page();
        draws(main);
        let Some(At::Page(name)) = main.file_page(PATH).cloned() else {
            panic!("the app draws it")
        };
        let version = main.html.version;
        // What is drawn stays until the engine has the page, and then goes.
        is(Tabs::Run);
        main.sync_file_page();
        assert_eq!(main.file_page(PATH), Some(&At::Page(name.clone())));
        run(main, there, None);
        assert_eq!(main.file_page(PATH), Some(&At::Web));
        assert!(main.html.version > version, "what was drawn is dropped");
        // Its sandbox is gone. Tried again, it waits until that is found out.
        let page = engine.0.borrow()[0].clone();
        *page.ends.borrow_mut() = Some(Lost::Page("The sandbox for it did not start.".into()));
        assert_eq!(main.tick_file_web(0), (true, None));
        is(Tabs::Untried);
        let before = asked(main, "assets.createUrl").len();
        main.draw_file_page_again();
        assert_eq!(asked(main, "assets.createUrl").len(), before);
        is(cannot());
        main.sync_file_page();
        draws(main);
        assert!(main.file_web().is_none());
        // Another pane had it: nothing of it runs on behind what the app draws.
        is(Tabs::Run);
        main.sync_file_page();
        run(main, there, None);
        assert!(main.file_web().is_some());
        is(cannot());
        main.sync_file_page();
        draws(main);
        assert!(main.file_web().is_none());
        assert_eq!(Rc::strong_count(&engine.0.borrow()[1]), 1);
    }

    #[test]
    fn the_page_is_drawn_anew_when_it_or_a_file_it_loaded_changed() {
        let mut app = drawn();
        let main = app.main_mut().expect("the main screen");
        main.page.preview.as_mut().expect("a page").revision = Some("one".into());
        let before = asked(main, "assets.createUrl").len();
        work(main, "one");
        assert_eq!(asked(main, "assets.createUrl").len(), before + 1);
        // Nothing happened since: nothing is asked.
        main.sync_file_page();
        assert_eq!(asked(main, "assets.createUrl").len(), before + 1);
        work(main, "two");
        assert_eq!(asked(main, "assets.createUrl").len(), before + 3);
        // What is drawn stays until the new page is.
        assert!(matches!(
            main.file_page("site/index.html"),
            Some(At::Page(_))
        ));
    }
}
