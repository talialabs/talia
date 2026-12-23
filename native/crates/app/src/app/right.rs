//! The panel at the right of a thread, as the web app's: its tabs, which one is shown, and how wide
//! it is. Each thread has its own tabs. What a tab holds is drawn by [`crate::right_panel`].

use std::collections::HashMap;

use super::Main;
use super::devices::DeviceTab;

/// The share of the thread's column that the panel takes (the web app's
/// `DEFAULT_LAYOUT_COMPANION_SIZES`).
pub const SHARE: f32 = 0.45;

/// One tab of the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Surface {
    /// A side chat of the thread, by its own id.
    Side(String),
    /// What has changed: of the branch, of the folder, or of a turn.
    Diff,
    /// A terminal of the thread, by its id. It has a tab of its own beside the thread
    /// ([`super::companions`]) and is never one of the panel's.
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
        }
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
        }
    }
}

#[derive(Default)]
struct Tabs {
    open: bool,
    surfaces: Vec<Surface>,
    active: usize,
    /// The file tab that the next file opened from the tree takes the place of.
    preview: Option<String>,
}

#[derive(Default)]
pub struct State {
    /// By thread.
    threads: HashMap<String, Tabs>,
    /// The share the user has dragged it to.
    pub share: Option<f32>,
    /// The list behind "+" is shown.
    pub adding: bool,
}

impl Main {
    fn tabs(&self) -> Option<&Tabs> {
        self.right.threads.get(self.thread_id()?)
    }

    fn tabs_mut(&mut self) -> Option<&mut Tabs> {
        let thread = self.thread_id()?.to_owned();
        Some(self.right.threads.entry(thread).or_default())
    }

    /// What the open thread has tabs for, also while the panel is put away.
    pub(super) fn tabs_of_thread(&self) -> &[Surface] {
        self.tabs().map_or(&[], |tabs| &tabs.surfaces)
    }

    /// The panel's tabs and which of them is shown, while the panel is there. None shown: the list
    /// of what can be opened.
    #[must_use]
    pub fn panel_tabs(&self) -> Option<(&[Surface], Option<&Surface>)> {
        let tabs = self.tabs().filter(|tabs| tabs.open)?;
        Some((&tabs.surfaces, tabs.surfaces.get(tabs.active)))
    }

    /// The tab that is shown.
    #[must_use]
    pub fn surface(&self) -> Option<&Surface> {
        self.panel_tabs()?.1
    }

    /// Opens the panel at this tab, which is added if it is not there.
    pub fn open_surface(&mut self, surface: Surface) {
        self.right.adding = false;
        if let Surface::Terminal(terminal) = &surface {
            self.open_terminal_tab(terminal);
            return;
        }
        let Some(tabs) = self.tabs_mut() else { return };
        let id = surface.id();
        let known = tabs.surfaces.iter().position(|one| one.id() == id);
        tabs.active = if let Some(index) = known {
            index
        } else {
            tabs.surfaces.push(surface);
            tabs.surfaces.len() - 1
        };
        tabs.open = true;
        if tabs.preview.as_ref() == Some(&id) {
            tabs.preview = None;
        }
        self.shown_surface();
    }

    /// Opens a file's tab. An opened file takes the place of the standalone tree; `preview` puts
    /// it where the last file opened that way was.
    pub(super) fn open_file_tab(&mut self, path: &str, preview: bool) {
        self.right.adding = false;
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let surface = Surface::File(path.to_owned());
        let id = surface.id();
        let Some(tabs) = self.tabs_mut() else { return };
        tabs.surfaces.retain(|one| *one != Surface::Files);
        let mut replaced = None;
        if let Some(index) = tabs.surfaces.iter().position(|one| one.id() == id) {
            tabs.active = index;
            if !preview && tabs.preview.as_ref() == Some(&id) {
                tabs.preview = None;
            }
        } else {
            let old = preview.then(|| tabs.preview.take()).flatten();
            let old = old.and_then(|old| tabs.surfaces.iter().position(|one| one.id() == old));
            if let Some(index) = old {
                replaced = Some(std::mem::replace(&mut tabs.surfaces[index], surface));
                tabs.active = index;
            } else {
                tabs.surfaces.push(surface);
                tabs.active = tabs.surfaces.len() - 1;
            }
            if preview {
                tabs.preview = Some(id);
            }
        }
        tabs.open = true;
        if let Some(replaced) = replaced {
            self.closed_surface(&thread, &replaced);
        }
        self.shown_surface();
    }

    /// The tab is not replaced by the next file opened.
    pub fn keep_surface(&mut self, id: &str) {
        if let Some(tabs) = self.tabs_mut()
            && tabs.preview.as_deref() == Some(id)
        {
            tabs.preview = None;
        }
    }

    #[must_use]
    pub fn is_preview(&self, id: &str) -> bool {
        self.tabs()
            .is_some_and(|tabs| tabs.preview.as_deref() == Some(id))
    }

    pub fn show_surface(&mut self, id: &str) {
        self.right.adding = false;
        let Some(tabs) = self.tabs_mut() else { return };
        if let Some(index) = tabs.surfaces.iter().position(|one| one.id() == id) {
            tabs.active = index;
            self.shown_surface();
        }
    }

    /// Takes a tab away, asking first where that would end a shell. With the last one the panel
    /// goes.
    pub fn close_surface(&mut self, id: &str) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.close_surface_of(&thread, id);
        }
    }

    /// [`Main::close_surface`] of any thread.
    pub(super) fn close_surface_of(&mut self, thread: &str, id: &str) {
        if !self.keeps_tab(thread, id) {
            self.drop_surface(thread, id);
        }
    }

    /// Takes a tab of a thread away, without asking.
    pub(super) fn drop_surface(&mut self, thread: &str, id: &str) {
        if let Some(terminal) = id.strip_prefix("terminal:") {
            self.drop_terminal_tab(thread, id);
            self.closed_terminal_tab(thread, terminal);
            return;
        }
        let Some(tabs) = self.right.threads.get_mut(thread) else {
            return;
        };
        let Some(index) = tabs.surfaces.iter().position(|one| one.id() == id) else {
            return;
        };
        let closed = tabs.surfaces.remove(index);
        if tabs.active > index || tabs.active >= tabs.surfaces.len() {
            tabs.active = tabs.active.saturating_sub(1);
        }
        tabs.open &= !tabs.surfaces.is_empty();
        self.closed_surface(thread, &closed);
        self.shown_surface();
    }

    /// Adds a tab to a thread's panel without showing it.
    pub(super) fn add_surface(&mut self, thread: &str, surface: Surface) {
        let tabs = self.right.threads.entry(thread.to_owned()).or_default();
        if !tabs.surfaces.iter().any(|one| one.id() == surface.id()) {
            tabs.surfaces.push(surface);
        }
    }

    /// Puts a tab into a thread's panel, in the place of `instead` if that is there, shows it and
    /// opens the panel.
    pub(crate) fn put_surface(&mut self, thread: &str, surface: Surface, instead: &Surface) {
        let tabs = self.right.threads.entry(thread.to_owned()).or_default();
        let (id, instead) = (surface.id(), instead.id());
        let place = |surfaces: &[Surface], id: &str| surfaces.iter().position(|one| one.id() == id);
        if let Some(index) = place(&tabs.surfaces, &instead) {
            if place(&tabs.surfaces, &id).is_some() {
                tabs.surfaces.remove(index);
            } else {
                tabs.surfaces[index] = surface;
            }
        } else if place(&tabs.surfaces, &id).is_none() {
            tabs.surfaces.push(surface);
        }
        tabs.active = place(&tabs.surfaces, &id).unwrap_or(0);
        tabs.open = true;
        if self.thread_id() == Some(thread) {
            self.shown_surface();
        }
    }

    /// The tabs of all threads that `which` picks: the thread and the tab's id.
    pub(super) fn surfaces_where(&self, which: impl Fn(&Surface) -> bool) -> Vec<(String, String)> {
        let of = |(thread, tabs): (&String, &Tabs)| {
            let picked = tabs.surfaces.iter().filter(|one| which(one));
            picked
                .map(|one| (thread.clone(), one.id()))
                .collect::<Vec<_>>()
        };
        self.right.threads.iter().flat_map(of).collect()
    }

    /// A thread's tabs.
    pub(super) fn surfaces_of(&self, thread: &str) -> &[Surface] {
        let tabs = self.right.threads.get(thread);
        tabs.map_or(&[], |tabs| &tabs.surfaces)
    }

    /// Hides the panel, or shows it as it was left.
    pub fn toggle_panel(&mut self) {
        self.right.adding = false;
        let Some(tabs) = self.tabs_mut() else { return };
        tabs.open = !tabs.open;
        self.shown_surface();
    }

    /// The tab that is shown is another one: what it needs from the server is asked for.
    fn shown_surface(&mut self) {
        self.in_pane(self.panel_pane(), Self::follow_surface);
    }

    fn follow_surface(&mut self) {
        self.disarm_pulls();
        self.follow_diff();
        self.load_shown_file();
        self.sync_browser();
        self.sync_devices();
        self.load_shown_pull();
        self.load_shown_tree();
        self.refold_side();
    }

    /// A tab has gone.
    fn closed_surface(&mut self, thread: &str, surface: &Surface) {
        if let Surface::File(path) = surface {
            self.forget_file(path);
        }
        if let Surface::Attachment { id, .. } = surface {
            self.forget_attachment(id);
        }
        if let Surface::Side(side) = surface {
            self.delete_unused_side(thread, side);
        }
        if let Surface::Browser(tab) = surface {
            self.closed_browser(thread, tab);
        }
        self.closed_device_tab(thread, surface);
    }

    /// Dragged to `share` of the two columns together.
    pub fn resize_panel(&mut self, share: f32) {
        self.right.share = Some(share.clamp(0.15, 0.85));
    }
}
