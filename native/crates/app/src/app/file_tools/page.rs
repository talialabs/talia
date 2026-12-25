//! An HTML file drawn in its tab (`WorkspaceBrowserPreview`), by this computer ([`own_page`]), for
//! as long as the file is shown that way.
//!
//! The web app has a sandboxed frame there. A page that is not on the screen is closed, so that
//! nothing of the folder runs unseen.
//!
//! [`own_page`]: super::super::own_page

use std::sync::Arc;

use serde_json::Value;
use talia_native_client::attached::Source;
use talia_native_client::connection::State as Connection;
use talia_native_client::file_tools;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::super::conversation::Opened;
use super::super::pane::PaneId;
use super::super::right::Surface;
use super::Main;

/// How far the page of a file is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    /// It is being read.
    Opening,
    /// It is drawn, by its name among the pages.
    Page(String),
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
    /// It could not be read for want of a connection.
    is_lost: bool,
}

fn revision(answer: &Value) -> Option<String> {
    answer["fileRevision"].as_str().map(str::to_owned)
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
                    self.ask_page_again();
                    return;
                }
            } else {
                self.close_file_page();
            }
        }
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

    /// Reads a page. One that is drawn already stays until it is painted anew.
    fn open_file_page(&mut self, thread: String, path: String, seen: Option<Arc<str>>) {
        let Some(call) = self.page_call(&thread, &path) else {
            return;
        };
        self.file_tools.page_number += 1;
        let number = self.file_tools.page_number;
        let at = match self.page.preview.take().map(|before| before.at) {
            Some(At::Page(name)) => At::Page(name),
            _ => At::Opening,
        };
        self.page.preview = Some(Preview {
            number,
            thread,
            path,
            seen,
            at,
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
        let text = String::from_utf8_lossy(bytes).into_owned();
        self.show_page_of_file(&name, text, address);
    }

    /// The workspace changed: the server is asked whether the page or a file it loaded did, and
    /// the page is drawn anew if so. Where it cannot say, every change draws it anew, as in the web
    /// app.
    fn ask_page_again(&mut self) {
        let workspace = self.workspace_revision();
        let Some(preview) = &self.page.preview else {
            return;
        };
        let drawn = matches!(preview.at, At::Page(_));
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
        if preview.is_lost && matches!(preview.at, At::Page(_)) {
            return;
        }
        let before = std::mem::replace(&mut preview.at, At::Failed(refusal.text.clone()));
        if let At::Page(name) = before {
            self.drop_page_of_file(&name);
        }
    }

    /// Reads the page anew and draws it.
    pub fn draw_file_page_again(&mut self) {
        match &self.page.preview {
            Some(preview) if self.connected() => {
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
