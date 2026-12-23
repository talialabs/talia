//! The small menus of a right press, on what had none: a picture or a video of a message, a pull
//! request's row and number. The web app's words and order. Drawn by
//! [`crate::small_menu_view`].

use std::path::PathBuf;

use rune::{Image, PointerPress, Tx};
use talia_native_client::file_link::Target;
use talia_native_client::media_reference::{self, Reference};
use talia_native_client::pictures::{self, Named};
use talia_native_client::pull_review::host_label;

use super::Main;
use super::notices::Notice;
use super::pane::PaneId;
use super::viewer::{self, Origin};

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
}

#[derive(Clone, Debug)]
pub struct Open {
    pub pane: PaneId,
    thread: Option<String>,
    /// What the menu is of.
    pub name: String,
    pub entries: Vec<(String, Act)>,
    pub at: PointerPress,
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
        });
        true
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
        let cwd = self.folder_of(beside);
        let reference = match origin {
            Origin::Named { source, .. } => {
                if pictures::named(source, cwd.as_deref()) == Named::Blocked {
                    return false;
                }
                media_reference::of(source, cwd.as_deref())
            }
            Origin::Viewed { path, .. } => {
                let folder = cwd.as_deref().unwrap_or_default();
                let (full, _) = viewer::viewed_file(folder, path);
                Some(media_reference::file(&full, cwd.as_deref()))
            }
            Origin::Hosted { address, .. } => address.clone().map(Reference::Url),
            Origin::Output { .. } | Origin::Attachment(_) | Origin::Draft(_) => None,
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
            Some(Reference::Url(address)) => add("Copy URL", Act::Copy(address)),
            None => {}
        }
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
            if let Some(image) = self.seen().picture(&key) {
                add("Copy image", Act::CopyImage(image.clone()));
            }
        }
        self.open_small_menu(name.to_owned(), entries, at)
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

    /// Takes the entry at `index` of the menu, which goes.
    pub fn take_small_entry(&mut self, index: usize, downloads: Option<PathBuf>, tx: &mut Tx) {
        let Some(mut open) = self.small_menu.take() else {
            return;
        };
        // The thread may have been left while the menu was open.
        if self.thread_id() != open.thread.as_deref() || index >= open.entries.len() {
            return;
        }
        match open.entries.swap_remove(index).1 {
            Act::Copy(text) => tx.copy(text),
            Act::Browse(address) => {
                if tx.open_url(&address).is_err() {
                    self.notify(Notice::error("Could not open the link").text(address));
                }
            }
            Act::View { cwd, path } => self.open_file(cwd, Target { path, line: None }),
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
                tx.copy_image_then(&image, |app: &mut super::App, copied, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        crate::viewer_view::tell_copied(main, copied);
                    }
                });
            }
        }
    }

    fn save_media(
        &mut self,
        folder: PathBuf,
        beside: Option<&str>,
        origin: Origin,
        name: String,
        video: bool,
    ) {
        let said = if video {
            "Could not save video"
        } else {
            "Could not save image"
        };
        self.picture_file(beside, origin, move |main, file| {
            let bytes = match file {
                Ok(bytes) => bytes,
                Err(refusal) => {
                    main.notify(Notice::error(said).text(refusal.text));
                    return;
                }
            };
            let name = if video {
                let plain = |c| if "/\\:".contains(c) { '-' } else { c };
                name.chars().map(plain).collect()
            } else {
                viewer::attached_name(&name, &bytes)
            };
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
