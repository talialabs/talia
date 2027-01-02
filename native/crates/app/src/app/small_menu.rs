//! The small menus of a right press, on what had none: a picture or a video of a message, a pull
//! request's row and number, a branch's name, a subagent's row, the microphone while it works and
//! a workflow file's title. Also of the picture in the viewer and of selected lines of a diff. The web app's words and order. Drawn by [`crate::small_menu_view`].

use std::path::PathBuf;

use rune::{Image, PointerPress, Tx};
use talia_native_client::file_link::Target;
use talia_native_client::media_reference::{self, Reference};
use talia_native_client::pictures::{self, Named};
use talia_native_client::pull_review::host_label;

use super::dictation::Phase;
use super::notices::Notice;
use super::pane::PaneId;
use super::right::Surface;
use super::viewer::{self, Origin};
use super::{App, Main};

const COPY_ADDRESS: &str = "Copy URL";

/// What an entry does.
#[derive(Clone, Debug)]
pub enum Act {
    Copy(String),
    /// Opens the address in the system's browser.
    Browse(String),
    /// Shows a file of the folder in the file viewer.
    View {
        cwd: String,
        path: String,
    },
    Save {
        beside: Option<String>,
        origin: Origin,
        name: String,
        video: bool,
    },
    CopyImage(Image),
    /// Asks once more for the picture under this key, as its "Retry" does.
    RetryImage(String),
    /// Gets the file of a picture that is shown with fewer pixels, and copies that.
    CopyWhole {
        beside: Option<String>,
        origin: Origin,
    },
    /// Does something with the picture that is opened over the window.
    Viewed(fn(&mut App, &mut Tx)),
    /// Opens a path of the host in an editor, or in the file manager that shows where it is.
    OpenOutside {
        path: String,
        editor: &'static str,
        reveal: bool,
        failed: String,
    },
    /// The entry has a list beside the menu.
    Choose(Vec<(String, Act)>),
    /// Shows a subagent or side chat beside its thread.
    Panel(String),
    /// Shows it in the thread's place.
    Alone(String),
    FinishVoice,
    CancelVoice,
}

#[derive(Clone, Debug)]
pub struct Open {
    pub pane: PaneId,
    thread: Option<String>,
    /// What the menu is of.
    pub name: String,
    pub entries: Vec<(String, Act)>,
    pub at: PointerPress,
    /// The list of the entry that has one is shown.
    pub submenu: bool,
}

impl Main {
    /// True when there is something to show.
    pub fn open_small_menu(
        &mut self,
        name: String,
        entries: Vec<(String, Act)>,
        at: PointerPress,
    ) -> bool {
        self.small_menu = None;
        if entries.is_empty() {
            return false;
        }
        self.close_link_card();
        self.small_menu = Some(Open {
            pane: self.pane(),
            thread: self.thread_id().map(str::to_owned),
            name,
            entries,
            at,
            submenu: false,
        });
        true
    }

    /// The menu of a branch's name (`handleBranchContextMenu`).
    pub fn open_branch_menu(&mut self, name: &str, at: PointerPress) {
        let copy = ("Copy branch name".to_owned(), Act::Copy(name.to_owned()));
        let entries = (!name.is_empty()).then_some(copy);
        self.open_small_menu(name.to_owned(), entries.into_iter().collect(), at);
    }

    /// The menu of a row or card that opens a subagent or side chat (`useSideThreadTrigger`); none
    /// for another thread.
    pub fn open_side_menu(&mut self, thread: &str, at: PointerPress) {
        let entries = if self.stands_beside(thread) {
            vec![
                (
                    "Open in side panel".to_owned(),
                    Act::Panel(thread.to_owned()),
                ),
                (
                    "Open in main view".to_owned(),
                    Act::Alone(thread.to_owned()),
                ),
            ]
        } else {
            Vec::new()
        };
        self.open_small_menu("this chat".to_owned(), entries, at);
    }

    /// The menu of the microphone while it has something to finish or to give up.
    pub fn open_voice_menu(&mut self, comment: bool, at: PointerPress) {
        let shown = if comment {
            self.dictating_comment()
        } else {
            self.dictating()
        };
        let mut entries = Vec::new();
        if let Some(shown) = shown {
            if *shown.phase == Phase::Recording {
                entries.push(("Stop voice input".to_owned(), Act::FinishVoice));
            }
            let words = match shown.phase {
                Phase::Failed { .. } | Phase::Silent { .. } => "Dismiss voice input error",
                _ => "Cancel voice input",
            };
            entries.push((words.to_owned(), Act::CancelVoice));
        }
        self.open_small_menu("voice input".to_owned(), entries, at);
    }

    /// The menu of the title of a workflow file's page: its path, and what opens a file.
    pub fn open_definition_menu(&mut self, at: PointerPress) {
        let (Some(files), Some(open)) = (self.definitions(), self.definition_file()) else {
            return;
        };
        let name = open.name.clone();
        let separator = if files.directory.contains('\\') {
            '\\'
        } else {
            '/'
        };
        let directory = files.directory.trim_end_matches(separator);
        let path = format!("{directory}{separator}{name}");
        let mut entries = vec![("Copy path".to_owned(), Act::Copy(path.clone()))];
        entries.extend(self.opening_entries(&path));
        self.open_small_menu(name, entries, at);
    }

    /// "Open", "Reveal in …" and "Open with" of a file of the host (`useFileContextMenu`).
    pub(crate) fn opening_entries(&self, path: &str) -> Vec<(String, Act)> {
        let outside = |editor, reveal, failed: &str| Act::OpenOutside {
            path: path.to_owned(),
            editor,
            reveal,
            failed: failed.to_owned(),
        };
        let editors = self.editors();
        let manager = editors.iter().any(|(id, _)| *id == "file-manager");
        let mut entries = Vec::new();
        if manager {
            let act = outside("file-manager", false, "Could not open file");
            entries.push(("Open".to_owned(), act));
        }
        if manager && self.server_config().value()["shellRevealInFileManager"] == true {
            let words = if cfg!(target_os = "macos") {
                "Reveal in Finder"
            } else if cfg!(target_os = "windows") {
                "Reveal in File Explorer"
            } else {
                "Reveal in Files"
            };
            let act = outside("file-manager", true, "Unable to reveal file");
            entries.push((words.to_owned(), act));
        }
        let others: Vec<(String, Act)> = editors
            .into_iter()
            .filter(|(id, _)| *id != "file-manager")
            .map(|(id, name)| {
                let act = outside(id, false, &format!("Could not open in {name}"));
                (name.to_owned(), act)
            })
            .collect();
        if !others.is_empty() {
            entries.push(("Open with".to_owned(), Act::Choose(others)));
        }
        entries
    }

    pub fn small_submenu(&mut self, open: bool) {
        if let Some(menu) = &mut self.small_menu {
            menu.submenu = open;
        }
    }

    pub fn close_small_menu(&mut self) {
        self.small_menu = None;
    }

    #[must_use]
    pub fn small_menu(&self) -> Option<&Open> {
        self.small_menu.as_ref()
    }

    /// The words of the menu's entries.
    #[must_use]
    pub fn small_menu_entries(&self) -> Vec<String> {
        let entries = self.small_menu.iter().flat_map(|open| &open.entries);
        entries.map(|(words, _)| words.clone()).collect()
    }

    /// The menu of a picture or video of a message (`MediaActions`). `beside` is the side chat or
    /// subagent whose message it is, `saves` that there is a folder to save in.
    pub fn open_media_menu(
        &mut self,
        beside: Option<&str>,
        origin: &Origin,
        name: &str,
        video: bool,
        saves: bool,
        at: PointerPress,
    ) -> bool {
        if let Origin::Named { source, .. } = origin
            && pictures::named(source, self.folder_of(beside).as_deref()) == Named::Blocked
        {
            return false;
        }
        let mut entries = self.source_entries(beside, origin);
        let mut add = |words: &str, act| entries.push((words.to_owned(), act));
        if saves {
            let words = if video { "Save video" } else { "Save image" };
            let act = Act::Save {
                beside: beside.map(str::to_owned),
                origin: origin.clone(),
                name: name.to_owned(),
                video,
            };
            add(words, act);
        }
        if !video {
            let key = match origin {
                Origin::Named { source, .. } => viewer::kept(beside, source),
                other => viewer::kept(beside, &viewer::tool_key(other)),
            };
            // Its place may be too small for the button.
            if self.may_retry_picture(&key) {
                add("Retry", Act::RetryImage(key.clone()));
            }
            if self.is_small(beside, origin) {
                let act = Act::CopyWhole {
                    beside: beside.map(str::to_owned),
                    origin: origin.clone(),
                };
                add("Copy image", act);
            } else if let Some(image) = self.seen().picture(&key) {
                add("Copy image", Act::CopyImage(image.clone()));
            }
        }
        self.open_small_menu(name.to_owned(), entries, at)
    }

    /// The menu of the picture that is opened over the window. What draws the viewer gives what
    /// saves and what copies it: they ask the window.
    pub fn open_viewed_menu(
        &mut self,
        save: fn(&mut App, &mut Tx),
        copy: fn(&mut App, &mut Tx),
        at: PointerPress,
    ) {
        let Some(open) = self.viewer().filter(|open| open.drawing.is_none()) else {
            return;
        };
        let name = open.entry().name.clone();
        let mut entries = self.source_entries(open.of(), &open.entry().origin);
        if let Some((_, Act::Copy(address))) = entries.first()
            && entries[0].0 == COPY_ADDRESS
        {
            let original = Act::Browse(address.clone());
            entries.push(("Open original".to_owned(), original));
        }
        if open.tile().file.is_some() {
            entries.push(("Save image".to_owned(), Act::Viewed(save)));
        }
        if open.tile().full.is_some() {
            entries.push(("Copy image".to_owned(), Act::Viewed(copy)));
        }
        self.open_small_menu(name, entries, at);
    }

    /// The entries of where a picture or video is from: a file of the host, or an address.
    fn source_entries(&self, beside: Option<&str>, origin: &Origin) -> Vec<(String, Act)> {
        let cwd = self.folder_of(beside);
        let reference = match origin {
            Origin::Named { source, .. } => media_reference::of(source, cwd.as_deref()),
            Origin::Viewed { path, .. } => {
                let folder = cwd.as_deref().unwrap_or_default();
                let (full, _) = viewer::viewed_file(folder, path);
                Some(media_reference::file(&full, cwd.as_deref()))
            }
            Origin::Hosted { address, .. } => address.clone().map(Reference::Url),
            Origin::Output { .. }
            | Origin::Attachment(_)
            | Origin::Draft(_)
            | Origin::Diagram { .. }
            | Origin::Tab(_) => None,
        };
        let mut entries = Vec::new();
        let mut add = |words: &str, act| entries.push((words.to_owned(), act));
        match reference {
            Some(Reference::File { path, relative }) => {
                let copy = |of: &str| Act::Copy(media_reference::for_clipboard(of, &path));
                add("Copy full path", copy(&path));
                if let (Some(relative), Some(cwd)) = (relative, cwd) {
                    add("Copy relative path", copy(&relative));
                    add(
                        "Open in file viewer",
                        Act::View {
                            cwd,
                            path: relative,
                        },
                    );
                }
            }
            Some(Reference::Url(address)) => add(COPY_ADDRESS, Act::Copy(address)),
            None => {}
        }
        entries
    }

    /// The menu of a sent video, which the web app only saves.
    pub fn open_sent_video_menu(&mut self, id: &str, name: &str, saves: bool, at: PointerPress) {
        let save = Act::Save {
            beside: None,
            origin: Origin::Attachment(id.to_owned()),
            name: name.to_owned(),
            video: true,
        };
        let entries = saves.then(|| ("Save video".to_owned(), save));
        self.open_small_menu(name.to_owned(), entries.into_iter().collect(), at);
    }

    /// The menu of a video that has a tab of its own. `path` is of a file of the host: one that came
    /// with a message has none.
    pub(crate) fn open_tab_video_menu(
        &mut self,
        key: &str,
        path: Option<&str>,
        name: &str,
        saves: bool,
        at: PointerPress,
    ) {
        let mut entries = Vec::new();
        if let Some(whole) = path.and_then(|path| self.absolute(path)) {
            let cwd = self.project_folder();
            let copy = |of: &str| Act::Copy(media_reference::for_clipboard(of, &whole));
            entries.push(("Copy full path".to_owned(), copy(&whole)));
            if let Reference::File {
                relative: Some(relative),
                ..
            } = media_reference::file(&whole, cwd.as_deref())
            {
                entries.push(("Copy relative path".to_owned(), copy(&relative)));
            }
            entries.extend(self.opening_entries(&whole));
        }
        if saves {
            let save = Act::Save {
                beside: None,
                origin: Origin::Tab(key.to_owned()),
                name: name.to_owned(),
                video: true,
            };
            entries.push(("Save video".to_owned(), save));
        }
        self.open_small_menu(name.to_owned(), entries, at);
    }

    /// The menu of a pull request's row and number (`pullRequestLinkContextMenu`).
    pub fn open_pull_menu(&mut self, number: u64, url: &str, provider: &str, at: PointerPress) {
        let open = match host_label(&[], "", provider).as_str() {
            "source control" => "Open on host".to_owned(),
            host => format!("Open on {host}"),
        };
        let entries = vec![
            ("Copy link".to_owned(), Act::Copy(url.to_owned())),
            (open, Act::Browse(url.to_owned())),
        ];
        let entries = if url.is_empty() { Vec::new() } else { entries };
        self.open_small_menu(format!("#{number}"), entries, at);
    }

    /// Takes the entry at `index` of the menu, which goes; `beside` is the place in the list of
    /// an entry that has one. Gives back what the window does with the opened picture.
    #[must_use]
    pub fn take_small_entry(
        &mut self,
        index: usize,
        beside: Option<usize>,
        downloads: Option<PathBuf>,
        tx: &mut Tx,
    ) -> Option<fn(&mut App, &mut Tx)> {
        let mut open = self.small_menu.take()?;
        // The thread may have been left while the menu was open.
        if self.thread_id() != open.thread.as_deref() || index >= open.entries.len() {
            return None;
        }
        let mut act = open.entries.swap_remove(index).1;
        if let Act::Choose(mut choices) = act {
            match beside {
                Some(at) if at < choices.len() => act = choices.swap_remove(at).1,
                _ => return None,
            }
        }
        match act {
            Act::Copy(text) => tx.copy(text),
            Act::Browse(address) => {
                if tx.open_url(&address).is_err() {
                    self.notify(Notice::error("Could not open the link").text(address));
                }
            }
            Act::View { cwd, path } => {
                // It may have been asked for in the viewer, which would stand over the file.
                self.close_viewer();
                self.open_file(cwd, Target { path, line: None });
            }
            Act::Viewed(run) => return Some(run),
            Act::Save {
                beside,
                origin,
                name,
                video,
            } => {
                if let Some(folder) = downloads {
                    self.save_media(folder, beside.as_deref(), origin, name, video);
                }
            }
            Act::CopyImage(image) => {
                tx.copy_image_then(&image, |app: &mut App, copied, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        crate::viewer_view::tell_copied(main, copied);
                    }
                });
            }
            Act::RetryImage(key) => {
                // The line may have gone, or the picture come, while the menu was open.
                if self.may_retry_picture(&key) {
                    self.retry_picture(&key);
                }
            }
            Act::CopyWhole { beside, origin } => self.copy_whole(beside.as_deref(), origin),
            Act::OpenOutside {
                path,
                editor,
                reveal,
                failed,
            } => self.open_full(path, editor, reveal, failed),
            Act::Choose(_) => {}
            Act::Panel(thread) => {
                self.close_background_work();
                self.open_surface(Surface::Side(thread));
            }
            Act::Alone(thread) => {
                self.chose_thread(&thread);
                self.open_alone(&thread);
            }
            Act::FinishVoice => self.finish_dictation(),
            Act::CancelVoice => self.cancel_dictation(),
        }
        None
    }

    fn save_media(
        &mut self,
        folder: PathBuf,
        beside: Option<&str>,
        origin: Origin,
        name: String,
        video: bool,
    ) {
        if video {
            let plain = |c| if "/\\:".contains(c) { '-' } else { c };
            let name: String = name.chars().map(plain).collect();
            let failed = "Could not save video".to_owned();
            return self.download_media(folder, beside, &origin, &name, failed);
        }
        let said = "Could not save image";
        self.picture_file(beside, origin, move |main, file| {
            let bytes = match file {
                Ok(bytes) => bytes,
                Err(refusal) => {
                    main.notify(Notice::error(said).text(refusal.text));
                    return;
                }
            };
            let name = viewer::attached_name(&name, &bytes);
            main.save_file(folder, name, bytes, move |main, saved| {
                let notice = match saved {
                    Ok(path) => {
                        Notice::success("File downloaded").text(path.as_str().unwrap_or_default())
                    }
                    Err(refusal) => Notice::error(said).text(refusal.text),
                };
                main.notify(notice);
            });
        });
    }
}
