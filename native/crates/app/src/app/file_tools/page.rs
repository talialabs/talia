//! An HTML file drawn in its tab (`WorkspaceBrowserPreview`): a tab of the server's browser that
//! the panel does not list, on the file's address, for as long as the file is shown that way.
//!
//! The web app has a sandboxed frame there; this app has no web engine of its own. A page that is
//! not on the screen is closed, so that nothing of the folder runs unseen.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::Value;
use talia_native_client::connection::State as Connection;
use talia_native_client::file_tools::{self, PageTab};
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal, browser, outside};

use super::super::conversation::Opened;
use super::super::right::Surface;
use super::Main;

/// How long before its address stops being served a page is drawn from a new one.
const AHEAD: Millis = 60_000;
/// A page stands at least this long, also where this machine's clock is far from the server's.
const STANDS: Millis = 5 * 60_000;

/// How far the page of a file is.
#[derive(Debug)]
pub enum At {
    /// Its address or its tab is asked for.
    Opening,
    Tab(String),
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
    at: At,
    /// The server's revision of the page and of the files it asked for, where it tells one.
    revision: Option<String>,
    /// The workspace's state when the revision was last asked.
    workspace: String,
    /// The revision is being asked.
    asking: bool,
    /// When the address is near its end.
    renew: Option<Millis>,
}

fn revision(answer: &Value) -> Option<String> {
    answer["fileRevision"].as_str().map(str::to_owned)
}

#[derive(Default)]
pub(super) struct Pages {
    /// The tabs opened to draw files and not known closed: thread and tab.
    open: Vec<(String, String)>,
    /// Those being closed.
    closing: HashSet<String>,
    /// Those an earlier run of the app left have been read.
    recalled: bool,
    number: u64,
}

impl Main {
    /// The page of the file at `path`, when it is the one the pane draws.
    #[must_use]
    pub fn file_page(&self, path: &str) -> Option<&At> {
        let preview = self.page.preview.as_ref()?;
        let thread = self.thread_id()?;
        (preview.thread == thread && preview.path == path).then_some(&preview.at)
    }

    /// The browser tab that draws the file at `path`, once there is one.
    pub(in crate::app) fn file_page_tab(&self, path: &str) -> Option<&str> {
        match self.file_page(path)? {
            At::Tab(tab) => Some(tab),
            At::Opening | At::Failed(_) => None,
        }
    }

    fn connected(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
    }

    /// The thread and file whose page the pane is to draw now.
    fn page_wanted(&self) -> Option<(String, String)> {
        if self.aside || !self.is_front() {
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

    /// Opens the page that is to be drawn, drops the one that is not, and draws it anew when the
    /// file says something else. Cheap when nothing changed.
    pub(crate) fn sync_file_page(&mut self) {
        let wanted = self.page_wanted();
        let text = wanted
            .as_ref()
            .and_then(|(_, path)| match self.opened_file(path)? {
                Opened::Ready { text, .. } => Some(Arc::clone(text)),
                Opened::Loading | Opened::Failed(_) => None,
            });
        let now = self.file_tools.now;
        if let Some(preview) = &mut self.page.preview
            && wanted
                .as_ref()
                .is_some_and(|(thread, path)| preview.thread == *thread && preview.path == *path)
        {
            let changed = matches!(
                (&preview.seen, &text),
                (Some(seen), Some(now)) if !Arc::ptr_eq(seen, now) && seen != now
            );
            if !changed && preview.renew.is_none_or(|renew| now < renew) {
                if text.is_some() {
                    preview.seen = text;
                }
                self.ask_page_again();
                return;
            }
        }
        // The tab of the one before is closed by [`Main::close_loose_file_pages`].
        self.page.preview = None;
        if let Some((thread, path)) = wanted
            && self.connected()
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

    fn open_file_page(&mut self, thread: String, path: String, seen: Option<Arc<str>>) {
        let Some(call) = self.page_call(&thread, &path) else {
            return;
        };
        self.file_tools.pages.number += 1;
        let number = self.file_tools.pages.number;
        self.page.preview = Some(Preview {
            number,
            thread: thread.clone(),
            path,
            seen,
            at: At::Opening,
            revision: None,
            workspace: self.workspace_revision(),
            asking: false,
            renew: None,
        });
        self.call(call, move |main, answer| {
            let now = main.file_tools.now;
            // Left meanwhile: no tab is made.
            let Some(preview) = main.asked_page(number) else {
                return;
            };
            if let Ok(value) = &answer {
                preview.revision = revision(value);
                let expires = value["expiresAt"].as_i64();
                preview.renew = expires.map(|expires| (expires - AHEAD).max(now + STANDS));
            }
            let address = answer.and_then(|value| {
                outside::page_address(&main.origin, &value).ok_or_else(|| Refusal {
                    tag: String::new(),
                    text: "The server gave no address for it.".to_owned(),
                })
            });
            match address {
                Ok(address) => main.browse_page(thread, number, &address),
                Err(refusal) => main.without_page(number, &refusal),
            }
        });
    }

    /// The workspace changed: the server is asked whether the page or a file it loaded did, and
    /// the page is drawn anew if so. Where it cannot say, every change draws it anew, as in the web
    /// app.
    fn ask_page_again(&mut self) {
        let workspace = self.workspace_revision();
        let Some(preview) = &self.page.preview else {
            return;
        };
        let drawn = matches!(preview.at, At::Tab(_));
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
            // Not answered: the page that is drawn stays.
            let Ok(value) = answer else {
                return;
            };
            if preview.revision.is_none() || preview.revision != revision(&value) {
                main.draw_file_page_again();
            }
        });
    }

    /// When the first page's address is near its end. One that is there already is drawn anew.
    pub(super) fn pages_due(&mut self, now: Millis) -> Option<Millis> {
        let renews = self.of_panes(|main| main.page.preview.as_ref()?.renew);
        let first = renews.into_iter().flatten().min()?;
        if first > now {
            return Some(first);
        }
        self.sync_browser();
        None
    }

    fn browse_page(&mut self, thread: String, number: u64, address: &str) {
        let call = browser::open_page_of_file(&thread, address);
        self.call(call, move |main, answer| match answer {
            Ok(snapshot) => main.keep_page(&thread, number, &snapshot),
            Err(refusal) => main.without_page(number, &refusal),
        });
    }

    fn asked_page(&mut self, number: u64) -> Option<&mut Preview> {
        let preview = self.page.preview.as_mut();
        preview.filter(|preview| preview.number == number)
    }

    fn without_page(&mut self, number: u64, refusal: &Refusal) {
        if refusal.tag == NOT_REACHED {
            // Asked again once the server is back.
            if self.asked_page(number).is_some() {
                self.page.preview = None;
            }
        } else if let Some(preview) = self.asked_page(number) {
            preview.at = At::Failed(refusal.text.clone());
        }
    }

    /// The tab is there, whether or not the file is still shown: one that is not is closed.
    fn keep_page(&mut self, thread: &str, number: u64, snapshot: &Value) {
        let Some(tab) = snapshot["tabId"].as_str().map(str::to_owned) else {
            return;
        };
        self.recall_pages();
        let kept = (thread.to_owned(), tab.clone());
        self.file_tools.pages.open.push(kept);
        self.keep_pages();
        self.hidden_browser_tab(thread, snapshot);
        if let Some(preview) = self.asked_page(number) {
            preview.at = At::Tab(tab);
        }
        self.sync_browser();
    }

    /// Draws the page anew: a tab from the start.
    pub fn draw_file_page_again(&mut self) {
        self.close_file_page();
        self.sync_browser();
    }

    pub(super) fn close_file_page(&mut self) {
        self.page.preview = None;
    }

    /// The screen is put aside: its pages are closed. None is drawn until it is back.
    pub(in crate::app) fn leave_file_pages(&mut self) {
        self.each_pane(|main| main.page.preview = None);
        self.close_loose_file_pages();
    }

    /// Closes the tabs that no pane draws any more, also those an earlier run left.
    pub(crate) fn close_loose_file_pages(&mut self) {
        if !self.browser_supported() || !self.connected() {
            return;
        }
        self.recall_pages();
        if self.file_tools.pages.open.is_empty() {
            return;
        }
        let drawn = self.of_panes(|main| match &main.page.preview {
            Some(Preview {
                at: At::Tab(tab), ..
            }) => Some(tab.clone()),
            _ => None,
        });
        let pages = &self.file_tools.pages;
        let loose: Vec<(String, String)> = { pages.open.iter() }
            .filter(|(_, tab)| !pages.closing.contains(tab))
            .filter(|(_, tab)| !drawn.iter().flatten().any(|drawn| drawn == tab))
            .cloned()
            .collect();
        for (thread, tab) in loose {
            self.file_tools.pages.closing.insert(tab.clone());
            let call = browser::close(&thread, &tab);
            self.call(call, move |main, answer| {
                main.file_tools.pages.closing.remove(&tab);
                // Any other refusal says there is no such tab to close.
                if !matches!(&answer, Err(refusal) if refusal.tag == NOT_REACHED) {
                    main.file_tools.pages.open.retain(|(_, one)| *one != tab);
                    main.keep_pages();
                }
            });
        }
    }

    /// Which server this is, once it has said.
    fn server_id(&self) -> Option<String> {
        let config = self.server_config().value();
        let id = config["environment"]["environmentId"].as_str()?;
        Some(id.to_owned())
    }

    fn recall_pages(&mut self) {
        if self.file_tools.pages.recalled {
            return;
        }
        let (Some(server), Some(store)) = (self.server_id(), &self.file_tools.store) else {
            return;
        };
        let left = store.page_tabs().into_iter();
        let left = left.filter(|one| one.server == server);
        let left: Vec<(String, String)> = left.map(|one| (one.thread, one.tab)).collect();
        self.file_tools.pages.recalled = true;
        self.file_tools.pages.open.extend(left);
    }

    /// Writes down which tabs are open, so that a later run can close them.
    fn keep_pages(&mut self) {
        let (Some(server), Some(store)) = (self.server_id(), &self.file_tools.store) else {
            return;
        };
        let mut kept = store.page_tabs();
        kept.retain(|one| one.server != server);
        kept.extend(
            self.file_tools
                .pages
                .open
                .iter()
                .map(|(thread, tab)| PageTab {
                    server: server.clone(),
                    thread: thread.clone(),
                    tab: tab.clone(),
                }),
        );
        // Not written: a tab left by this run stays until the server ends.
        let _ = store.keep_page_tabs(&kept);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use talia_native_client::{Action, Event};

    use super::super::super::{App, Server};
    use super::*;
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
        main.sync_browser();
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
    fn the_page_is_drawn_anew_when_it_or_a_file_it_loaded_changed() {
        let mut app = drawn();
        let main = app.main_mut().expect("the main screen");
        main.page.preview.as_mut().expect("a page").revision = Some("one".into());
        let before = asked(main, "assets.createUrl").len();
        work(main, "one");
        assert_eq!(asked(main, "assets.createUrl").len(), before + 1);
        assert_eq!(main.file_page_tab("site/index.html"), Some("page-1"));
        // Nothing happened since: nothing is asked.
        main.sync_browser();
        assert_eq!(asked(main, "assets.createUrl").len(), before + 1);
        work(main, "two");
        assert_eq!(asked(main, "assets.createUrl").len(), before + 3);
        assert_eq!(main.file_page_tab("site/index.html"), None);
    }

    #[test]
    fn the_page_is_drawn_anew_before_its_address_ends() {
        let mut app = drawn();
        let main = app.main_mut().expect("the main screen");
        main.page.preview.as_mut().expect("a page").renew = Some(1_000);
        let before = asked(main, "assets.createUrl").len();
        assert_eq!(main.files_due(999), Some(1_000));
        assert_eq!(asked(main, "assets.createUrl").len(), before);
        main.files_due(1_000);
        assert_eq!(asked(main, "assets.createUrl").len(), before + 1);
        assert_eq!(asked(main, "preview.close").len(), 1);
    }
}
