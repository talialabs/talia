//! The right-click menu of a link in an answer and of a link that names a file: the web app's
//! entries in its order (`externalLinkContextMenu`, `MarkdownFileLink`). Drawn by
//! [`crate::link_menu_view`].

use std::path::PathBuf;

use rune::{PointerPress, Tx};
use serde_json::{Value, json};
use talia_native_client::file_link::{self, Target};
use talia_native_client::file_tools::{self, Form};
use talia_native_client::pictures;
use talia_native_client::thread_pulls::url;
use talia_native_client::{Call, attached, changes};

use super::Main;
use super::changes::Scope;
use super::link_seek::same_folder;
use super::links::Said;
use super::notices::Notice;
use super::pane::PaneId;
use super::right::Surface;
use super::thread_pulls::{Which, pull_of};

const FILE_MANAGER: &str = "file-manager";

/// What the menu is of.
#[derive(Clone, Debug)]
pub enum Linked {
    Web(String),
    /// A file of the thread's folder, or of its host.
    File(Target),
}

#[derive(Clone, Debug)]
pub struct Open {
    pub pane: PaneId,
    /// None on a page, whose links are of no thread.
    thread: Option<String>,
    pub linked: Linked,
    /// The folder the link is read from, and the side chat or subagent it stands in.
    cwd: String,
    beside: Option<String>,
    /// Where the file turned out to be, and which search tells it.
    found: Option<String>,
    searching: bool,
    seek: u64,
    pub at: PointerPress,
}

/// An entry that was taken before the search had said where the file is.
pub(super) struct Taken {
    entry: Entry,
    open: Open,
    downloads: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Link,
    Unlink,
    OpenInApp,
    OpenSystem,
    CopyLink,
    OpenDiff,
    PreviewMedia,
    Editor,
    OpenPage,
    Reveal,
    Download,
    CopyRelative,
    CopyFull,
}

/// A link in a page opens a tab of the browser; a `.html` or `.pdf` file does too.
fn page(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    [".html", ".htm", ".pdf"]
        .iter()
        .any(|end| path.ends_with(end))
}

impl Main {
    /// A right press on a link. True when it has a menu.
    pub fn open_link_menu(&mut self, address: &str, at: PointerPress) -> bool {
        self.open_link_menu_of(Said::default(), address, at)
    }

    /// [`Main::open_link_menu`] for a link in a message.
    pub(crate) fn open_link_menu_of(
        &mut self,
        said: Said<'_>,
        address: &str,
        at: PointerPress,
    ) -> bool {
        self.links.menu = None;
        let thread = self.thread_id().map(str::to_owned);
        if thread.is_none() && self.page().is_none() {
            return false;
        }
        if self.thread_link(address).is_some() {
            return false;
        }
        let cwd = self.link_folder(said.beside).unwrap_or_default();
        let linked = if address.starts_with("http://") || address.starts_with("https://") {
            Linked::Web(address.to_owned())
        } else {
            if thread.is_none() || cwd.is_empty() {
                return false;
            }
            let Some(target) = file_link::target(address, &cwd) else {
                return false;
            };
            Linked::File(target)
        };
        self.close_link_card();
        let is_file = matches!(linked, Linked::File(_));
        self.links.seeks += 1;
        self.links.menu = Some(Open {
            pane: self.pane(),
            thread,
            linked,
            cwd: cwd.clone(),
            beside: said.beside.map(str::to_owned),
            found: None,
            searching: is_file,
            seek: self.links.seeks,
            at,
        });
        if is_file {
            self.seek_for_menu(said, address, &cwd);
        }
        true
    }

    pub fn close_link_menu(&mut self) {
        self.links.menu = None;
    }

    #[must_use]
    pub fn link_menu(&self) -> Option<&Open> {
        self.links.menu.as_ref()
    }

    /// The thread's linked pull request that an address names.
    pub(crate) fn linked_as(&self, address: &str) -> Option<Which> {
        pull_of(&self.linked_pulls(), address)
    }

    /// The turn whose changes "Open diff" shows, and the file's path there. They are the open
    /// thread's, so a link of a side chat or of another folder has none.
    fn changed_in(&self, open: &Open, target: &Target) -> Option<(u32, String)> {
        let own = open.beside.is_none() && same_folder(&open.cwd, &self.folder()?);
        if !own || target.path.starts_with('/') {
            return None;
        }
        let turns = &self.thread()?.turns;
        let (turn, path) = changes::latest_changing(turns, &target.path)?;
        Some((turn.ordinal, path.to_owned()))
    }

    /// The entries, each with its words.
    #[must_use]
    pub fn link_menu_entries(&self, downloads: bool) -> Vec<(Entry, String)> {
        let Some(open) = &self.links.menu else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        let mut add = |entry, words: &str| entries.push((entry, words.to_owned()));
        // Its tabs are of a thread.
        let browser = self.browser_supported() && open.thread.is_some();
        match &open.linked {
            Linked::Web(address) => {
                if self.linked_as(address).is_some() {
                    add(Entry::Unlink, "Unlink from thread");
                } else if self.links_pulls() && url::parse(address).is_some() {
                    add(Entry::Link, "Link to thread");
                }
                if browser {
                    add(Entry::OpenInApp, "Open in integrated browser");
                }
                add(Entry::OpenSystem, "Open in system browser");
                add(Entry::CopyLink, "Copy Link");
            }
            Linked::File(target) => {
                let inside = !target.path.starts_with('/');
                let editors = self.editors();
                let files = editors.iter().any(|(id, _)| *id == FILE_MANAGER);
                if self.changed_in(open, target).is_some() {
                    add(Entry::OpenDiff, "Open diff");
                }
                if file_tools::form(&target.path) == Form::Picture
                    || pictures::played(&target.path).is_some()
                {
                    add(Entry::PreviewMedia, "Preview media");
                }
                match self.preferred_editor() {
                    Some((id, name)) if id != FILE_MANAGER => {
                        add(Entry::Editor, &format!("Open in {name}"));
                    }
                    Some(_) => add(Entry::Editor, "Open in editor"),
                    None => {}
                }
                if browser && page(&target.path) {
                    add(Entry::OpenPage, "Open in integrated browser");
                }
                let config = self.server_config().value();
                if config["shellRevealInFileManager"] == true && files {
                    add(
                        Entry::Reveal,
                        if cfg!(target_os = "macos") {
                            "Reveal in Finder"
                        } else if cfg!(target_os = "windows") {
                            "Reveal in File Explorer"
                        } else {
                            "Reveal in Files"
                        },
                    );
                }
                if downloads && !target.path.to_ascii_lowercase().ends_with(".app") {
                    add(Entry::Download, "Download");
                }
                if inside {
                    add(Entry::CopyRelative, "Copy relative path");
                }
                add(Entry::CopyFull, "Copy full path");
            }
        }
        entries
    }

    /// Takes an entry of the menu, which goes. `downloads` is the folder a download is saved in.
    pub fn take_link_entry(&mut self, entry: Entry, downloads: Option<PathBuf>, tx: &mut Tx) {
        let Some(open) = self.links.menu.take() else {
            return;
        };
        // The thread may have been left while the menu was open.
        if self.thread_id() != open.thread.as_deref() {
            return;
        }
        let written = match &open.linked {
            Linked::Web(address) => return self.take_web(entry, address, tx),
            Linked::File(target) => target,
        };
        if entry == Entry::OpenDiff {
            // The turn's changes name the file as the link does.
            if let Some((ordinal, path)) = self.changed_in(&open, written) {
                self.choose_scope(Scope::Turn(Some(ordinal)));
                self.open_surface(Surface::Diff);
                self.show_in_diff(path, tx);
            }
            return;
        }
        // Any other is of the file that is found. The web app opens a page in the browser as it is
        // written; here that waits too, which differs only where nothing is at that path.
        let taken = Taken {
            entry,
            open,
            downloads,
        };
        if taken.open.searching {
            self.links.taken.push(taken);
            return;
        }
        self.take_file(taken);
        if let Some(copied) = self.take_link_copy() {
            tx.copy(copied);
        }
    }

    /// The search of a menu has ended: the file is at `found`, or where the link says.
    pub(super) fn menu_file_found(&mut self, seek: u64, found: Option<String>) {
        if let Some(open) = self.links.menu.as_mut().filter(|open| open.seek == seek) {
            open.found = found;
            open.searching = false;
            return;
        }
        let taken = &mut self.links.taken;
        if let Some(at) = taken.iter().position(|taken| taken.open.seek == seek) {
            let mut taken = taken.remove(at);
            taken.open.found = found;
            self.take_file(taken);
        }
    }

    /// What an entry copied, for the clipboard.
    pub fn take_link_copy(&mut self) -> Option<String> {
        self.links.copied.take()
    }

    fn take_web(&mut self, entry: Entry, address: &str, tx: &mut Tx) {
        match entry {
            Entry::Link => self.link_pull_at(address),
            Entry::Unlink => {
                if let Some(which) = self.linked_as(address) {
                    self.unlink_pull(&which);
                }
            }
            Entry::OpenInApp => self.new_browser_tab(Some(address.to_owned())),
            Entry::OpenSystem => {
                if tx.open_url(address).is_err() {
                    self.notify(Notice::error("Unable to open link").text(address.to_owned()));
                }
            }
            Entry::CopyLink => tx.copy(address.to_owned()),
            _ => {}
        }
    }

    fn take_file(&mut self, taken: Taken) {
        let Taken {
            entry,
            open,
            downloads,
        } = taken;
        let Linked::File(written) = open.linked else {
            return;
        };
        let target = Target {
            path: open.found.unwrap_or_else(|| written.path.clone()),
            line: written.line,
        };
        let full = file_tools::absolute(&open.cwd, &target.path);
        let place = |path: &str| match target.line {
            Some(line) => format!("{path}:{line}"),
            None => path.to_owned(),
        };
        // What it shows is of the thread, which may have been left during the search.
        let here = self.thread_id() == open.thread.as_deref();
        match entry {
            Entry::PreviewMedia if here => self.open_from(&open.cwd, target),
            Entry::Editor => {
                if let Some((editor, name)) = self.preferred_editor() {
                    let failed = format!("Could not open in {name}");
                    self.open_full(place(&full), editor, false, failed);
                }
            }
            Entry::OpenPage if here => {
                let inside = !target.path.starts_with('/');
                self.open_file_as_page(open.beside.as_deref(), &full, inside);
            }
            Entry::Reveal => {
                let failed = "Unable to reveal file".to_owned();
                self.open_full(full, FILE_MANAGER, true, failed);
            }
            Entry::Download => {
                if let Some(folder) = downloads {
                    self.download_from(&open.cwd, folder, &full);
                }
            }
            Entry::CopyRelative => {
                let outside = file_tools::absolute("", &target.path) == target.path;
                let path = if outside { &written } else { &target };
                self.links.copied = Some(place(&path.path));
            }
            Entry::CopyFull => self.links.copied = Some(place(&full)),
            _ => {}
        }
    }

    /// A page of the thread's host, or of the side chat's `beside` it, in a tab of its browser.
    fn open_file_as_page(&mut self, beside: Option<&str>, full: &str, inside: bool) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let of = beside.unwrap_or(&thread);
        let tag = if inside {
            "workspace-file"
        } else {
            "media-file"
        };
        let resource = json!({"_tag": tag, "threadId": of, "path": full});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| {
            let failed = |why: String| Notice::error("Unable to open file").text(why);
            let address = answer.map(|value: Value| attached::address(&value).map(str::to_owned));
            match address {
                Ok(Some(address)) => {
                    let url = format!("{}{address}", main.origin.trim_end_matches('/'));
                    main.new_browser_tab_in(thread, Some(url), |refusal| {
                        Notice::error(format!("Unable to open browser. {}", refusal.text))
                    });
                }
                Ok(None) => {
                    main.notify(failed("The file could not be loaded.".to_owned()));
                }
                Err(refusal) => {
                    main.notify(failed(refusal.text));
                }
            }
        });
    }
}
