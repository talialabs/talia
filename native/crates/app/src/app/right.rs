//! The surfaces of a thread: what can be open of it besides its conversation, each as a tab. Where
//! the tabs stand is of [`super::companions`]; what they hold is drawn by [`crate::surfaces`].

use serde_json::{Value, json};
use talia_native_client::devices::{Platform, Target};

use super::Main;
use super::devices::DeviceTab;

/// Something of a thread that has a tab of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Surface {
    /// A side chat of the thread, by its own id.
    Side(String),
    /// What has changed: of the branch, of the folder, or of a turn.
    Diff,
    /// A terminal of the thread, by its id.
    Terminal(String),
    /// A file, by its path in the thread's folder.
    File(String),
    /// A file that came with a message, by its attachment.
    Attachment { id: String, name: String },
    /// The tree of the thread's folder.
    Files,
    /// A pull request of the thread's project.
    PullRequest {
        /// The project it is read through, where that is not the thread's.
        project: Option<String>,
        /// Where it is, where that is known: one project may have repositories on several hosts.
        host: Option<String>,
        repository: String,
        number: u64,
    },
    /// An issue the thread is linked to: what it is known by here, and how the tracker writes it.
    Issue { id: String, key: String },
    /// A tab of the thread's preview browser, by its id.
    Browser(String),
    /// A phone, simulator or emulator. None: the list of them.
    Device(Option<DeviceTab>),
    /// The pull requests the thread is linked to.
    PullRequests,
    /// Every subagent the thread has started.
    Subagents,
    /// A thread of a linked machine, read through the server. See [`crate::app::linked`].
    Linked {
        machine: String,
        thread: String,
        /// What the machine is called, and the thread when it was opened.
        label: String,
        title: Option<String>,
    },
}

impl Surface {
    /// The same for the same tab.
    #[must_use]
    pub fn id(&self) -> String {
        match self {
            Self::Side(thread) => format!("side:{thread}"),
            Self::Diff => "diff".to_owned(),
            Self::Terminal(terminal) => format!("terminal:{terminal}"),
            Self::File(path) => format!("file:{path}"),
            Self::Attachment { id, .. } => format!("attachment:{id}"),
            Self::Files => "files".to_owned(),
            Self::PullRequest {
                project: _,
                host,
                repository,
                number,
            } => {
                let host = host.as_deref().map(|host| format!("{host}/"));
                let host = host.unwrap_or_default();
                format!("pull-request:{host}{repository}#{number}")
            }
            Self::Browser(tab) => format!("browser:{tab}"),
            Self::Device(None) => "device".to_owned(),
            Self::Device(Some(tab)) => {
                format!("device:{}:{}", tab.target.host, tab.target.device)
            }
            Self::Issue { id, .. } => format!("issue:{id}"),
            Self::PullRequests => "pull-requests".to_owned(),
            Self::Subagents => "subagents".to_owned(),
            Self::Linked {
                machine, thread, ..
            } => {
                // The first "/" ends the machine's id when it is read.
                let machine = machine.replace('%', "%25").replace('/', "%2F");
                format!("linked:{machine}/{thread}")
            }
        }
    }

    /// What its id does not say, as it is kept over a restart ([`Surface::read`]).
    #[must_use]
    pub fn more(&self) -> Option<Value> {
        match self {
            Self::PullRequest {
                project,
                host,
                repository,
                number,
            } => Some(json!({
                "project": project, "host": host, "repository": repository, "number": number,
            })),
            Self::Issue { key, .. } => Some(json!({ "key": key })),
            Self::Attachment { name, .. } => Some(json!({ "name": name })),
            Self::Linked { label, title, .. } => Some(json!({ "label": label, "title": title })),
            Self::Device(Some(tab)) => Some(json!({
                "host": tab.target.host, "device": tab.target.device,
                "platform": tab.platform.wire(), "name": tab.name,
            })),
            _ => None,
        }
    }

    /// The surface with this id. None for what this version does not know.
    #[must_use]
    pub fn read(id: &str, more: Option<&Value>) -> Option<Self> {
        let words = |of: &str| Some(more?[of].as_str()?.to_owned());
        let surface = match id.split_once(':') {
            None => match id {
                "diff" => Self::Diff,
                "files" => Self::Files,
                "device" => Self::Device(None),
                "pull-requests" => Self::PullRequests,
                "subagents" => Self::Subagents,
                _ => return None,
            },
            Some((kind, rest)) => match kind {
                "side" => Self::Side(rest.to_owned()),
                "linked" => {
                    let (machine, thread) = rest.split_once('/')?;
                    if machine.is_empty() || thread.is_empty() {
                        return None;
                    }
                    Self::Linked {
                        machine: machine.replace("%2F", "/").replace("%25", "%"),
                        thread: thread.to_owned(),
                        label: words("label")?,
                        title: words("title"),
                    }
                }
                "terminal" => Self::Terminal(rest.to_owned()),
                "file" => Self::File(rest.to_owned()),
                "browser" => Self::Browser(rest.to_owned()),
                "attachment" => Self::Attachment {
                    id: rest.to_owned(),
                    name: words("name")?,
                },
                "issue" => Self::Issue {
                    id: rest.to_owned(),
                    key: words("key")?,
                },
                "pull-request" => Self::PullRequest {
                    project: words("project"),
                    host: words("host"),
                    repository: words("repository")?,
                    number: more?["number"].as_u64()?,
                },
                "device" => Self::Device(Some(DeviceTab {
                    target: Target {
                        host: words("host")?,
                        device: words("device")?,
                    },
                    platform: match &*words("platform")? {
                        "ios" => Platform::Ios,
                        "android" => Platform::Android,
                        _ => return None,
                    },
                    name: words("name")?,
                })),
                _ => return None,
            },
        };
        Some(surface)
    }

    /// What its tab says (`surfaceTabTitle`).
    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::Side(_) => "Side chat".to_owned(),
            Self::Diff => "Diff".to_owned(),
            Self::Terminal(_) => "Terminal".to_owned(),
            Self::File(path) => path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned(),
            Self::Attachment { name, .. } => name.clone(),
            Self::Files => "Files".to_owned(),
            Self::PullRequest { number, .. } => format!("#{number}"),
            Self::Browser(_) => "Browser".to_owned(),
            Self::Device(None) => "Device".to_owned(),
            Self::Device(Some(tab)) => tab.name.clone(),
            Self::Issue { key, .. } => key.clone(),
            Self::PullRequests => "Linked items".to_owned(),
            Self::Subagents => "Subagents".to_owned(),
            Self::Linked { label, title, .. } => {
                talia_native_client::linked::title("", title.as_deref(), label)
            }
        }
    }
}

#[derive(Default)]
pub struct State {
    /// The new tab that something is being chosen in: what is opened next takes its place.
    pub(super) launcher: Option<String>,
}

impl Main {
    /// What the pane shows instead of a conversation.
    #[must_use]
    pub fn surface(&self) -> Option<&Surface> {
        Some(&self.held()?.surface)
    }

    /// Goes to the tab of this surface of the open thread, which it gets if it has none.
    pub fn open_surface(&mut self, surface: Surface) {
        let launcher = self.right.launcher.take();
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.open_surface_of(&thread, &surface, launcher.as_deref());
        }
    }

    /// [`Main::open_surface`] of any thread, in the place of the new tab `launcher`.
    pub(super) fn open_surface_of(
        &mut self,
        thread: &str,
        surface: &Surface,
        launcher: Option<&str>,
    ) {
        self.open_tab_of(thread, surface, launcher);
        self.look_at_surface(thread, surface);
    }

    /// What was asked for is there: it opens where the user still is with its thread, or in the new
    /// tab it was chosen in, and waits beside the conversation otherwise.
    pub(super) fn surface_made(&mut self, thread: &str, surface: &Surface, launcher: Option<&str>) {
        let launcher = launcher.filter(|tab| self.is_launcher(tab));
        let here = |main: &Self| main.thread_id() == Some(thread);
        if launcher.is_some() || self.of_all_panes(here).contains(&true) {
            self.open_surface_of(thread, surface, launcher);
        } else {
            self.add_surface(thread, surface);
        }
    }

    /// What a tab needs is asked for again, also where it was on the screen already.
    pub(super) fn look_at_surface(&mut self, thread: &str, surface: &Surface) {
        if let Some(pane) = self.pane_showing(thread, &surface.id()) {
            self.in_pane(pane, Self::follow_surface);
        }
    }

    /// Opens a file's tab. An opened file takes the place of the standalone tree; `preview` puts
    /// it where the last file opened that way was.
    pub(super) fn open_file_tab(&mut self, path: &str, preview: bool) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let surface = Surface::File(path.to_owned());
        // Also the one the tree stands in the place of: its row leads back to it.
        self.every_pane(|main| {
            if main.browsing.as_deref() == Some(path) {
                main.browsing = None;
            }
        });
        let old = self.preview_of(&thread).cloned().filter(|_| preview);
        // One that is open is gone to, and the file that is only looked at stays.
        let known = self.surfaces_of(&thread).contains(&surface);
        let old = old.filter(|old| !known && *old != surface.id());
        let instead: Vec<_> = { old.clone().into_iter() }
            .chain([Surface::Files.id()])
            .collect();
        self.open_tab_instead(&thread, &surface, &instead, Some(preview), true);
        if let Some(path) = old.as_deref().and_then(|old| old.strip_prefix("file:")) {
            self.closed_surface(&thread, &Surface::File(path.to_owned()));
        }
        self.look_at_surface(&thread, &surface);
    }

    /// Takes a tab away, asking first where that would end a shell.
    pub fn close_surface(&mut self, id: &str) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.close_surface_of(&thread, id);
        }
    }

    /// [`Main::close_surface`] of any thread.
    pub(super) fn close_surface_of(&mut self, thread: &str, id: &str) {
        if !self.keeps_tab(thread, id) {
            self.remember_surface(thread, id);
            self.drop_surface(thread, id);
        }
    }

    /// Takes a tab of a thread away, without asking, and with it what was only there for it.
    pub(super) fn drop_surface(&mut self, thread: &str, id: &str) {
        let closed = self.drop_tab_of(thread, id);
        if let Some(terminal) = id.strip_prefix("terminal:") {
            self.closed_terminal_tab(thread, terminal);
        } else if let Some(closed) = closed {
            self.closed_surface(thread, &closed);
        }
    }

    /// Adds a surface to a thread without showing it.
    pub fn add_surface(&mut self, thread: &str, surface: &Surface) {
        self.add_tab_of(thread, surface);
    }

    /// Opens a surface of a thread in the place of `instead`, if that is there. It gets the
    /// keyboard if the `user` has asked for it and is in that thread.
    pub(crate) fn put_surface(
        &mut self,
        thread: &str,
        surface: &Surface,
        instead: &Surface,
        user: bool,
    ) {
        let focus = user && self.keyboard_thread() == Some(thread);
        self.open_tab_instead(thread, surface, &[instead.id()], None, focus);
        self.look_at_surface(thread, surface);
    }

    /// The pane shows something else, or what it shows may have changed: what it needs from the
    /// server is asked for. Cheap when nothing changed.
    pub(super) fn follow_surface(&mut self) {
        self.follow_diff();
        self.load_shown_file();
        self.sync_browser();
        self.sync_devices();
        self.load_shown_pull();
        self.follow_pull_code();
        self.load_shown_tree();
        self.refold_side();
        self.see_workflow_rows();
    }

    /// A tab has gone.
    fn closed_surface(&mut self, thread: &str, surface: &Surface) {
        self.forget_tab_player(thread, surface);
        match surface {
            Surface::Diff => self.forget_diff(thread),
            Surface::File(path) => self.forget_file_of(thread, path),
            Surface::Attachment { id, .. } => self.forget_attachment(id),
            Surface::Side(side) => self.delete_unused_side(thread, side),
            Surface::Browser(tab) => self.closed_browser(thread, tab),
            _ => {}
        }
        self.closed_device_tab(thread, surface);
    }
}
