//! Browsing a project: its tree, going to a file, searching in all files: the state, and what
//! changes it.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;

use rune::{PointerPress, TextEdit, WakeKey};
use serde_json::{Value, json};
use talia_native_client::attached;
use talia_native_client::browse::{self as calls, Entry, Line, MOST_IN_A_ROW, Matches, Switches};
use talia_native_client::commits::editors;
use talia_native_client::thread::{Kind, Status as ItemStatus, ToolKind};
use talia_native_client::time::Millis;
use talia_native_client::work;
use talia_native_client::{Call, NOT_REACHED, Refusal, places::link};

use super::Main;
use super::notices::Notice;
use super::right::Surface;
use crate::browse_view::EXPLORER_WIDTH;

/// The wake of the wait before what is typed is searched for.
pub const WAKE: WakeKey = WakeKey::new(70);
/// How long the typing rests before it is asked (`PROJECT_PATH_SEARCH_DEBOUNCE_MS`).
const WAIT: Millis = 120;
/// "Expand all" opens nothing this many folders down. No project is this deep; a link to a folder
/// above itself is. (The server lists no such link, and the web app has no end of its own.)
const DEEPEST: usize = 64;
/// Nor does it list more folders than this.
const MOST_LISTED: usize = 10_000;

pub mod file;
pub mod head;
mod trees;

#[derive(Default)]
pub struct State {
    /// Looking through an open file.
    pub file: file::State,
    /// By folder.
    trees: trees::Trees,
    /// The tree beside an open file is put away.
    pub explorer_hidden: bool,
    /// How wide the user has made it.
    pub(super) explorer_width: Option<f32>,
    picker: Option<Picker>,
    search: Option<Search>,
    menu: Option<EntryMenu>,
    /// The list that is open in the head of a file.
    head: Option<head::Head>,
    /// The file whose steps each pane drew last, and in how much room.
    steps: HashMap<super::pane::PaneId, (String, f32)>,
}

/// The tree of one folder.
#[derive(Default)]
pub struct Tree {
    folders: HashMap<String, Vec<Entry>>,
    open: BTreeSet<String>,
    asking: HashSet<String>,
    /// Listed before the last change of the folder.
    stale: HashSet<String>,
    failed: HashMap<String, String>,
    /// Folders just opened, with how many folders may open below them with them.
    opening: HashMap<String, u8>,
    expand_all: bool,
    pub filter: TextEdit,
    find: Find,
    /// Of what is on the disk, as far as each thread of the folder says.
    revisions: HashMap<String, String>,
    /// The rows, once worked out: thousands of them cost more than a frame has to spare.
    rows: OnceCell<Rc<[Line]>>,
}

/// What the filter field has asked the server for.
#[derive(Default)]
struct Find {
    query: String,
    found: Vec<Entry>,
    truncated: bool,
    pending: bool,
    due: Option<Millis>,
    error: Option<String>,
    /// Folders closed while the filter shows everything open.
    closed: BTreeSet<String>,
}

/// "Go to file".
pub struct Picker {
    thread: Option<String>,
    pub cwd: Option<String>,
    pub input: TextEdit,
    query: String,
    due: Option<Millis>,
    pub found: Vec<Entry>,
    /// The query the files listed answer.
    pub matched: String,
    pub pending: bool,
    pub error: Option<String>,
    pub highlighted: usize,
}

/// "Search in all files".
#[derive(Default)]
pub struct Search {
    thread: Option<String>,
    pub cwd: Option<String>,
    pub input: TextEdit,
    pub switches: Switches,
    query: String,
    due: Option<Millis>,
    pub results: Matches,
    pub pending: bool,
    pub error: Option<String>,
    pub selected: usize,
}

/// The menu of a row of the tree.
#[derive(Clone)]
pub struct EntryMenu {
    pub path: String,
    pub folder: bool,
    pub at: PointerPress,
    /// "Open with" shows its editors.
    pub submenu: bool,
}

/// How a row is marked for what Git says of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
    /// A folder with a change in it.
    Inside,
}

/// What stands in place of the tree.
#[derive(Debug, PartialEq, Eq)]
pub enum Instead {
    Failed(String),
    Empty,
    NoMatch(String),
}

impl Tree {
    /// The rows.
    #[must_use]
    pub fn lines(&self) -> Rc<[Line]> {
        Rc::clone(self.rows.get_or_init(|| self.work_out().into()))
    }

    fn work_out(&self) -> Vec<Line> {
        if calls::needle(&self.filter.text).is_empty() {
            return calls::lines(&self.folders, &self.open);
        }
        let loaded = self.folders.values().flatten();
        let found = self.find.found.iter().filter(|_| !self.find.pending);
        calls::filtered(loaded.chain(found), &self.filter.text, &self.find.closed)
    }

    fn filtering(&self) -> bool {
        !calls::needle(&self.filter.text).is_empty()
    }

    #[must_use]
    pub fn loading(&self) -> bool {
        !self.asking.is_empty() || self.find.pending || !self.folders.contains_key("")
    }

    #[must_use]
    pub fn loading_folder(&self, folder: &str) -> bool {
        self.asking.contains(folder) && !self.folders.contains_key(folder)
    }

    /// Whether a folder and those above it are open already, listed or not, and nothing is looked
    /// for that could hide it. `""` is the project's folder.
    #[must_use]
    pub fn has_open(&self, folder: &str) -> bool {
        let mut at = folder;
        while !at.is_empty() {
            if !self.open.contains(at) {
                return false;
            }
            at = calls::parent(at);
        }
        !self.filtering()
    }

    /// Why something could not be listed or searched.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        let listed = self.failed.get("").or_else(|| {
            let mut open = self.open.iter();
            open.find_map(|folder| self.failed.get(folder))
        });
        listed.or(self.find.error.as_ref()).map(String::as_str)
    }

    #[must_use]
    pub fn truncated(&self) -> bool {
        self.filtering() && self.find.truncated && !self.find.pending
    }

    #[must_use]
    pub fn instead(&self, lines: &[Line]) -> Option<Instead> {
        let root = self.folders.get("");
        if let Some(why) = self.failed.get("")
            && root.is_none_or(Vec::is_empty)
        {
            return Some(Instead::Failed(why.clone()));
        }
        root?;
        if self.filtering() {
            let none = lines.is_empty() && !self.loading() && self.error().is_none();
            return none.then(|| Instead::NoMatch(self.filter.text.trim().to_owned()));
        }
        lines.is_empty().then_some(Instead::Empty)
    }

    /// Every folder that expanding all opens: all that are known but the ignored ones.
    fn expandable(&self) -> impl Iterator<Item = &Entry> {
        let all = self.folders.values().flatten();
        all.filter(|entry| {
            entry.folder && !entry.ignored && entry.path.matches('/').count() < DEEPEST
        })
    }

    /// None where there is no folder to open.
    #[must_use]
    pub fn all_expanded(&self) -> Option<bool> {
        self.folders.values().flatten().find(|entry| entry.folder)?;
        let mut expandable = self.expandable().peekable();
        let all =
            expandable.peek().is_some() && expandable.all(|entry| self.open.contains(&entry.path));
        Some(self.expand_all || all)
    }

    /// Opens the only folder of a folder that was just opened; the folder it asks to have listed.
    fn open_only_child(&mut self, folder: &str) -> Option<String> {
        let &left = self.opening.get(folder)?;
        let listing = self.folders.get(folder)?;
        let only = match listing.as_slice() {
            [only] if only.folder => only.clone(),
            _ => {
                self.opening.remove(folder);
                return None;
            }
        };
        self.opening.remove(folder);
        // An ignored folder such as `node_modules` is left to open by hand.
        let parent_ignored = || {
            let listing = self.folders.get(calls::parent(folder));
            let mut entries = listing.into_iter().flatten();
            entries.any(|entry| entry.path == folder && entry.ignored)
        };
        if left == 0 || only.ignored && !parent_ignored() || !self.open.insert(only.path.clone()) {
            return None;
        }
        self.opening.insert(only.path.clone(), left - 1);
        Some(only.path)
    }

    /// Takes a listing in: what has gone from it goes, with all that was under it.
    fn listed(&mut self, folder: &str, listing: Vec<Entry>) {
        let prefix = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        let folders: HashSet<&str> = listing
            .iter()
            .filter(|entry| entry.folder)
            .map(|entry| entry.path.as_str())
            .collect();
        let gone = |path: &str| {
            let Some(rest) = path.strip_prefix(&prefix).filter(|rest| !rest.is_empty()) else {
                return false;
            };
            let first = rest
                .split_once('/')
                .map_or(rest.len(), |(first, _)| first.len());
            !folders.contains(&path[..prefix.len() + first])
        };
        self.folders.retain(|path, _| !gone(path));
        self.open.retain(|path| !gone(path));
        self.asking.retain(|path| !gone(path));
        self.stale.retain(|path| !gone(path));
        self.failed.retain(|path, _| !gone(path));
        self.opening.retain(|path, _| !gone(path));
        self.folders.insert(folder.to_owned(), listing);
        self.failed.remove(folder);
    }

    /// The folders to list: the project's, and every open one that is not there or not current.
    fn wanted(&self) -> Vec<String> {
        let open = self.open.iter().map(String::as_str);
        std::iter::once("")
            .chain(open)
            .filter(|folder| {
                let current = self.folders.contains_key(*folder) && !self.stale.contains(*folder);
                !current && !self.failed.contains_key(*folder) && !self.asking.contains(*folder)
            })
            .map(str::to_owned)
            .collect()
    }
}

impl Search {
    /// What was asked and not yet what the field says.
    fn start(&mut self, now: Millis) -> Option<Millis> {
        let query = self.input.text.clone();
        let long = query.encode_utf16().count() > calls::LONGEST_QUERY;
        self.query.clone_from(&query);
        self.selected = 0;
        self.error = None;
        if query.trim().is_empty() || long {
            self.results = Matches::default();
            self.pending = false;
            self.due = None;
            if long {
                let most = calls::LONGEST_QUERY;
                self.error = Some(format!("Search is limited to {most} characters."));
            }
            return None;
        }
        self.pending = true;
        self.due = Some(now + WAIT);
        self.due
    }

    #[must_use]
    pub fn has_query(&self) -> bool {
        !self.input.text.trim().is_empty()
    }
}

impl Main {
    /// The open thread's folder, where its files are.
    #[must_use]
    pub fn project_folder(&self) -> Option<String> {
        let row = self.thread_row()?;
        Some(row.cwd.clone()).filter(|cwd| !cwd.is_empty())
    }

    /// The tree of the open thread's folder.
    #[must_use]
    pub fn tree(&self) -> Option<&Tree> {
        self.browse.trees.get(&self.project_folder()?)
    }

    pub fn tree_mut(&mut self) -> Option<&mut Tree> {
        let cwd = self.project_folder()?;
        self.browse.trees.get_mut(&cwd)
    }

    /// The text of the field over the tree of a folder, for the field to change.
    pub fn tree_filter_of(&mut self, cwd: &str) -> Option<&mut TextEdit> {
        Some(&mut self.browse.trees.get_mut(cwd)?.filter)
    }

    /// The pane shows a tree: as its own tab, or beside or in place of a file.
    #[must_use]
    pub fn shows_tree(&self) -> bool {
        match self.surface() {
            Some(Surface::Files) => true,
            Some(Surface::File(path)) => {
                !self.browse.explorer_hidden || self.browsing.as_ref() == Some(path)
            }
            _ => false,
        }
    }

    /// How wide the tree beside a file is to be, where there is room.
    #[must_use]
    pub fn explorer_width(&self) -> f32 {
        self.browse.explorer_width.unwrap_or(256.0)
    }

    /// The tree's edge is moved; `done`: it is let go there.
    pub(crate) fn size_explorer(&mut self, to: f32, done: bool) {
        self.browse.explorer_width = Some(to);
        if done {
            self.keep_preference(EXPLORER_WIDTH, f64::from(to.round()).into());
        }
    }

    /// The name of the open thread's project.
    #[must_use]
    pub fn thread_project_name(&self) -> String {
        let id = self.thread_row().map(|row| row.project_id.as_str());
        let mut projects = self.view.shell.projects.iter();
        let found = projects.find(|one| Some(one.id.as_str()) == id);
        found.map_or_else(|| "the project".to_owned(), |one| one.title.clone())
    }

    /// The tree has just been put on the screen.
    pub fn load_tree_now(&mut self) {
        self.load_shown_tree();
    }

    /// Asks for what the tree that is shown still misses. Called when the panel or the view
    /// changes.
    pub(super) fn load_shown_tree(&mut self) {
        if !self.shows_tree() {
            return;
        }
        let thread = self.thread_id().map(str::to_owned);
        let Some((cwd, thread)) = self.project_folder().zip(thread) else {
            return;
        };
        let revision = self.workspace_revision();
        let shown = match self.surface() {
            Some(Surface::File(path)) => Some(path.clone()),
            _ => None,
        };
        let revealed = std::mem::replace(&mut self.revealed, shown.clone());
        let tree = self.browse.trees.entry(cwd.clone());
        let changed = { tree.revisions.insert(thread, revision.clone()) }
            .is_some_and(|before| before != revision);
        // The folders above the file that is open are open too.
        if revealed != shown
            && let Some(path) = &shown
        {
            let mut at = path.as_str();
            while !calls::parent(at).is_empty() {
                at = calls::parent(at);
                tree.open.insert(at.to_owned());
            }
        }
        if changed {
            self.refresh_tree();
        }
        let Some(tree) = self.browse.trees.get(&cwd) else {
            return;
        };
        for folder in tree.wanted() {
            self.list_tree_folder(&cwd, folder);
        }
    }

    /// Called whenever the view changes: a file may have appeared, and the dialogs belong to the
    /// thread they were opened in.
    pub(super) fn watch_workspace(&mut self) {
        if self.picker().is_none() {
            self.browse.picker = None;
        }
        if self.content_search().is_none() {
            self.browse.search = None;
        }
        self.every_pane(Self::load_shown_tree);
    }

    /// Changes when the thread's work may have changed the folder (`deriveWorkspaceMutationId`,
    /// and Git's status beside it).
    pub(in crate::app) fn workspace_revision(&self) -> String {
        let mut revision = String::new();
        if let Some(thread) = self.thread() {
            let works = |kind: &Kind| matches!(kind, Kind::Tool(tool) if !matches!(tool.kind, ToolKind::Search | ToolKind::Web));
            let mut unsettled = 0;
            let mut last = "";
            for item in thread.items.iter().rev().filter(|item| works(&item.kind)) {
                if item.status == ItemStatus::Running {
                    unsettled += u32::from(!last.is_empty());
                } else if last.is_empty() {
                    last = &item.id;
                }
            }
            let ended = thread.runs.iter().rev().find_map(|run| run.completed);
            let _ = write!(revision, "{last} {unsettled} {ended:?}");
        }
        if let Some(status) = self.git() {
            let _ = write!(revision, " {:?} {:?}", status.ref_name, status.files);
        }
        revision
    }

    /// Lists again what is on the screen, and marks the rest to be listed when it is opened.
    pub fn refresh_tree(&mut self) {
        let Some(cwd) = self.project_folder() else {
            return;
        };
        let Some(tree) = self.browse.trees.get_mut(&cwd) else {
            return;
        };
        tree.stale.extend(tree.folders.keys().cloned());
        tree.failed.clear();
        for folder in tree.wanted() {
            self.list_tree_folder(&cwd, folder);
        }
        if self.tree().is_some_and(Tree::filtering) {
            self.search_tree(&cwd);
        }
    }

    /// The button: also the file that is shown is read again.
    pub fn refresh_files(&mut self) {
        self.refresh_tree();
        if let Some(Surface::File(path)) = self.surface() {
            let path = path.clone();
            self.forget_file(&path);
            self.read_pictures_again();
            self.load_shown_file();
            self.sync_browser();
        }
    }

    fn list_tree_folder(&mut self, cwd: &str, folder: String) {
        let Some(tree) = self.browse.trees.get_mut(cwd) else {
            return;
        };
        tree.asking.insert(folder.clone());
        let call = calls::list(cwd, &folder);
        let cwd = cwd.to_owned();
        self.call(call, move |main, answer| {
            main.folder_listed(&cwd, &folder, answer);
        });
    }

    fn folder_listed(&mut self, cwd: &str, folder: &str, answer: Result<Value, Refusal>) {
        let Some(tree) = self.browse.trees.get_mut(cwd) else {
            return;
        };
        // It has gone from the folder above meanwhile.
        if !tree.asking.remove(folder) {
            return;
        }
        tree.stale.remove(folder);
        match answer {
            Ok(value) => {
                tree.listed(folder, calls::listed(&value, folder));
                let mut ask: Vec<String> = tree.open_only_child(folder).into_iter().collect();
                if tree.expand_all && tree.folders.len() < MOST_LISTED {
                    let all: Vec<String> =
                        tree.expandable().map(|entry| entry.path.clone()).collect();
                    tree.open.extend(all);
                    ask = tree.wanted();
                }
                for next in ask {
                    let known = self.browse.trees.get(cwd).is_some_and(|tree| {
                        tree.folders.contains_key(&next) || tree.asking.contains(&next)
                    });
                    if known {
                        self.open_below(cwd, &next);
                    } else {
                        self.list_tree_folder(cwd, next);
                    }
                }
            }
            // Asked again when the connection is back.
            Err(refusal) if refusal.tag == NOT_REACHED => {}
            Err(refusal) => {
                tree.failed.insert(folder.to_owned(), refusal.text);
            }
        }
    }

    /// Goes on opening a chain of folders that is listed already.
    fn open_below(&mut self, cwd: &str, folder: &str) {
        let mut at = folder.to_owned();
        while let Some(tree) = self.browse.trees.get_mut(cwd) {
            let Some(next) = tree.open_only_child(&at) else {
                break;
            };
            if !tree.folders.contains_key(&next) {
                self.list_tree_folder(cwd, next);
                break;
            }
            at = next;
        }
    }

    pub fn toggle_folder_of_tree(&mut self, path: &str) {
        let Some(cwd) = self.project_folder() else {
            return;
        };
        let Some(tree) = self.browse.trees.get_mut(&cwd) else {
            return;
        };
        if tree.filtering() {
            if !tree.find.closed.remove(path) {
                tree.find.closed.insert(path.to_owned());
            }
            return;
        }
        if tree.open.remove(path) {
            tree.opening.remove(path);
            tree.expand_all = false;
            return;
        }
        tree.open.insert(path.to_owned());
        tree.opening.insert(path.to_owned(), MOST_IN_A_ROW);
        // A listing that failed is asked for again.
        tree.failed.remove(path);
        for folder in tree.wanted() {
            self.list_tree_folder(&cwd, folder);
        }
        self.open_below(&cwd, path);
    }

    /// "Expand all folders" or "Collapse all folders".
    pub fn toggle_whole_tree(&mut self) {
        let Some(cwd) = self.project_folder() else {
            return;
        };
        let Some(tree) = self.browse.trees.get_mut(&cwd) else {
            return;
        };
        if tree.all_expanded() == Some(true) {
            tree.expand_all = false;
            tree.open.clear();
            tree.opening.clear();
            return;
        }
        tree.expand_all = true;
        let all: Vec<String> = tree.expandable().map(|entry| entry.path.clone()).collect();
        tree.open.extend(all);
        for folder in tree.wanted() {
            self.list_tree_folder(&cwd, folder);
        }
    }

    /// The filter field says something else; when the server is to be asked.
    pub fn tree_filtered(&mut self, now: Millis) -> Option<Millis> {
        let tree = self.tree_mut()?;
        let query = tree.filter.text.trim().to_owned();
        if query == tree.find.query {
            return None;
        }
        tree.find.query.clone_from(&query);
        tree.find.closed.clear();
        tree.find.error = None;
        tree.find.pending = !query.is_empty();
        tree.find.due = (!query.is_empty()).then_some(now + WAIT);
        if query.is_empty() {
            tree.find.found.clear();
            tree.find.truncated = false;
        }
        tree.find.due
    }

    fn search_tree(&mut self, cwd: &str) {
        let Some(tree) = self.browse.trees.get_mut(cwd) else {
            return;
        };
        let query = tree.find.query.clone();
        tree.find.due = None;
        let call = calls::search(cwd, &query, false);
        let cwd = cwd.to_owned();
        self.call(call, move |main, answer| {
            let tree = main.browse.trees.get_mut(&cwd);
            let Some(tree) = tree.filter(|tree| tree.find.query == query) else {
                return;
            };
            tree.find.pending = false;
            match answer {
                Ok(value) => (tree.find.found, tree.find.truncated) = calls::found(&value),
                Err(refusal) => tree.find.error = Some(refusal.text),
            }
        });
    }

    /// The only match the filter field's Return opens: the first file shown.
    #[must_use]
    pub fn first_match(&self) -> Option<String> {
        let tree = self.tree().filter(|tree| tree.filtering())?;
        let query = calls::needle(&tree.filter.text);
        let lines = tree.lines();
        let found = lines
            .iter()
            .find(|line| !line.folder && line.path.to_lowercase().contains(&query));
        found.map(|line| line.path.clone())
    }

    /// Opens a file of the project in the panel, at `line`; `preview` in the tab that is replaced
    /// by the next one opened that way.
    pub fn open_project_file(&mut self, path: &str, line: Option<u32>, preview: bool) {
        self.reread_at(path, line);
        self.open_file_tab(path, preview);
    }

    /// "Files": the tree as a tab of its own.
    pub fn open_files(&mut self) {
        self.open_surface(Surface::Files);
    }

    /// Git's marks of the rows, by path in the folder.
    #[must_use]
    pub fn marks(&self) -> HashMap<String, Mark> {
        let mut marks = HashMap::new();
        let (Some(status), Some(cwd)) = (self.git(), self.project_folder()) else {
            return marks;
        };
        for file in &status.files {
            let mark = match file.status.as_deref() {
                Some("added") => Mark::Added,
                Some("modified") => Mark::Modified,
                Some("deleted") => Mark::Deleted,
                Some("renamed") => Mark::Renamed,
                Some("untracked") => Mark::Untracked,
                _ => continue,
            };
            // Status paths are the repository's; the tree's are the folder's.
            let path = match &status.root {
                Some(root) => {
                    let whole = editors::join(root, &file.path);
                    let under = whole.strip_prefix(cwd.trim_end_matches('/'));
                    let Some(path) = under.and_then(|path| path.strip_prefix('/')) else {
                        continue;
                    };
                    path.to_owned()
                }
                None => file.path.clone(),
            };
            let mut at = path.as_str();
            while !calls::parent(at).is_empty() {
                at = calls::parent(at);
                marks.entry(at.to_owned()).or_insert(Mark::Inside);
            }
            marks.insert(path, mark);
        }
        marks
    }

    // The menu of a row.

    #[must_use]
    pub fn entry_menu(&self) -> Option<&EntryMenu> {
        self.browse.menu.as_ref()
    }

    pub fn open_entry_menu(&mut self, path: &str, folder: bool, at: PointerPress) {
        self.browse.menu = Some(EntryMenu {
            path: path.to_owned(),
            folder,
            at,
            submenu: false,
        });
    }

    pub fn close_entry_menu(&mut self) {
        self.browse.menu = None;
    }

    pub fn entry_submenu(&mut self, open: bool) {
        if let Some(menu) = &mut self.browse.menu {
            menu.submenu = open;
        }
    }

    /// The path on the server's machine. One outside the folder is whole already.
    #[must_use]
    pub fn absolute(&self, path: &str) -> Option<String> {
        let folder = self.project_folder()?;
        Some(work::whole_path(path, Some(&folder)))
    }

    /// Opens a file or folder in a program of the server's machine; `reveal` shows it in the file
    /// manager.
    pub fn open_outside(&mut self, path: &str, editor: &str, reveal: bool, failed: String) {
        let Some(path) = self.absolute(path) else {
            return;
        };
        self.open_full(path, editor, reveal, failed);
    }

    /// [`Main::open_outside`] for a path that is already one of the host's.
    pub(super) fn open_full(&mut self, path: String, editor: &str, reveal: bool, failed: String) {
        let mut payload = editors::open_payload(&path, editor);
        if reveal {
            payload["reveal"] = json!(true);
        }
        self.call(Call::change(editors::OPEN, payload), move |main, answer| {
            if let Err(refusal) = answer {
                main.notify(Notice::error(format!("{failed} {path}")).text(refusal.text));
            }
        });
    }

    /// The mention of a file or folder, as a message writes it.
    #[must_use]
    pub fn mention(path: &str) -> String {
        link::file_link(path)
    }

    /// "Add to chat". Quotes and other chips in the field stay.
    pub fn add_to_message(&mut self, path: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.in_message_of(&thread, |main| {
            let draft = main.draft_words();
            let draft = draft.trim_end();
            let space = if draft.is_empty() { "" } else { " " };
            let next = format!("{draft}{space}{} ", Self::mention(path));
            main.set_draft_words(&next);
        });
    }

    /// Saves a file of the project into `folder`, as a browser's download does.
    pub fn download_file(&mut self, folder: PathBuf, path: &str) {
        if let Some(cwd) = self.project_folder() {
            self.download_from(&cwd, folder, path);
        }
    }

    /// The same for a file named from the folder `cwd`.
    pub(super) fn download_from(&mut self, cwd: &str, folder: PathBuf, path: &str) {
        let resource = json!({"_tag": "draft-workspace-file", "cwd": cwd, "path": path,
            "disposition": "attachment"});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        let name = calls::name(path).to_owned();
        let failed = |why: String| Notice::error("Could not download file").text(why);
        self.call(call, move |main, answer| {
            let address = match answer {
                Ok(value) => attached::address(&value).map(str::to_owned),
                Err(refusal) => {
                    main.notify(failed(refusal.text));
                    return;
                }
            };
            let Some(address) = address else {
                main.notify(failed("The file could not be loaded. Try again.".into()));
                return;
            };
            main.get_file(
                attached::Source::Path(address),
                |_| None,
                move |main, file| match file {
                    Ok(file) => main.save_file(folder, name, file.bytes, move |main, saved| {
                        let notice = match saved {
                            Ok(path) => Notice::success("File downloaded")
                                .text(path.as_str().unwrap_or_default()),
                            Err(refusal) => failed(refusal.text),
                        };
                        main.notify(notice);
                    }),
                    Err(refusal) => {
                        main.notify(failed(refusal.text));
                    }
                },
            );
        });
    }

    // "Go to file".

    /// Whether the open thread and its folder are still those a dialog was opened for.
    fn browse_is_of(&self, thread: Option<&str>, cwd: Option<&String>) -> bool {
        self.thread_id() == thread && self.project_folder().as_ref() == cwd
    }

    #[must_use]
    pub fn picker(&self) -> Option<&Picker> {
        let picker = self.browse.picker.as_ref()?;
        self.browse_is_of(picker.thread.as_deref(), picker.cwd.as_ref())
            .then_some(picker)
    }

    pub fn picker_input(&mut self) -> Option<&mut TextEdit> {
        self.browse.picker.as_mut().map(|one| &mut one.input)
    }

    /// Opens it and asks for the files there are.
    pub fn open_picker(&mut self) {
        self.browse.search = None;
        let cwd = self.project_folder();
        self.browse.picker = Some(Picker {
            thread: self.thread_id().map(str::to_owned),
            pending: cwd.is_some(),
            cwd,
            input: TextEdit::new(""),
            query: String::new(),
            due: None,
            found: Vec::new(),
            matched: String::new(),
            error: None,
            highlighted: 0,
        });
        self.search_picker();
    }

    pub fn close_picker(&mut self) {
        self.browse.picker = None;
    }

    pub fn picker_changed(&mut self, now: Millis) -> Option<Millis> {
        let picker = self.browse.picker.as_mut()?;
        let query = picker.input.text.trim().to_owned();
        picker.highlighted = 0;
        if picker.cwd.is_none() || query == picker.query {
            return None;
        }
        picker.query = query;
        picker.pending = true;
        picker.error = None;
        picker.due = Some(now + WAIT);
        picker.due
    }

    fn search_picker(&mut self) {
        let Some(picker) = self.browse.picker.as_mut() else {
            return;
        };
        let Some(cwd) = picker.cwd.clone() else {
            return;
        };
        picker.due = None;
        let query = picker.query.clone();
        let call = calls::search(&cwd, &query, true);
        self.call(call, move |main, answer| {
            let picker = main.browse.picker.as_mut();
            let same = |one: &&mut Picker| one.query == query && one.cwd.as_ref() == Some(&cwd);
            let Some(picker) = picker.filter(same) else {
                return;
            };
            picker.pending = false;
            picker.highlighted = 0;
            match answer {
                Ok(value) => {
                    picker.found = calls::found(&value).0;
                    picker.found.retain(|entry| !entry.folder);
                    picker.matched = query;
                }
                Err(refusal) => {
                    picker.found.clear();
                    picker.error = Some(refusal.text);
                }
            }
        });
    }

    /// Down or up, around the ends.
    pub fn picker_move(&mut self, down: bool) -> usize {
        let Some(picker) = self.browse.picker.as_mut() else {
            return 0;
        };
        picker.highlighted = step(picker.highlighted, down, picker.found.len());
        picker.highlighted
    }

    pub fn picker_point(&mut self, index: usize) {
        if let Some(picker) = self.browse.picker.as_mut() {
            picker.highlighted = index;
        }
    }

    /// Opens the file of this row, unless the list answers an older query. True when it did.
    pub fn picker_pick(&mut self, index: usize) -> bool {
        let picker = self.picker().filter(|one| !one.pending);
        let Some(path) = picker.and_then(|one| Some(one.found.get(index)?.path.clone())) else {
            return false;
        };
        self.browse.picker = None;
        self.open_project_file(&path, None, false);
        true
    }

    // "Search in all files".

    #[must_use]
    pub fn content_search(&self) -> Option<&Search> {
        let search = self.browse.search.as_ref()?;
        self.browse_is_of(search.thread.as_deref(), search.cwd.as_ref())
            .then_some(search)
    }

    pub fn content_input(&mut self) -> Option<&mut TextEdit> {
        self.browse.search.as_mut().map(|one| &mut one.input)
    }

    pub fn open_content_search(&mut self) {
        self.browse.picker = None;
        self.browse.search = Some(Search {
            thread: self.thread_id().map(str::to_owned),
            cwd: self.project_folder(),
            ..Search::default()
        });
    }

    pub fn close_content_search(&mut self) {
        self.browse.search = None;
    }

    pub fn content_changed(&mut self, now: Millis) -> Option<Millis> {
        let search = self.browse.search.as_mut()?;
        if search.cwd.is_none() || search.input.text == search.query {
            return None;
        }
        search.start(now)
    }

    /// One of the three switches; what was found with the old ones goes.
    pub fn content_switch(
        &mut self,
        now: Millis,
        set: impl FnOnce(&mut Switches),
    ) -> Option<Millis> {
        let search = self.browse.search.as_mut()?;
        set(&mut search.switches);
        search.results = Matches::default();
        search.start(now)
    }

    fn search_contents(&mut self) {
        let Some(search) = self.browse.search.as_mut() else {
            return;
        };
        let Some(cwd) = search.cwd.clone() else {
            return;
        };
        search.due = None;
        let (query, switches) = (search.query.clone(), search.switches);
        let call = calls::contents(&cwd, &query, switches);
        self.call(call, move |main, answer| {
            let search = main.browse.search.as_mut().filter(|one| {
                one.query == query && one.switches == switches && one.cwd.as_ref() == Some(&cwd)
            });
            let Some(search) = search else {
                return;
            };
            search.pending = false;
            search.selected = 0;
            match answer {
                Ok(value) => search.results = calls::matches(&value),
                Err(refusal) => {
                    search.results = Matches::default();
                    search.error = Some(refusal.text);
                }
            }
        });
    }

    pub fn content_move(&mut self, down: bool) -> usize {
        let Some(search) = self.browse.search.as_mut() else {
            return 0;
        };
        search.selected = step(search.selected, down, search.results.lines.len());
        search.selected
    }

    pub fn content_point(&mut self, index: usize) {
        if let Some(search) = self.browse.search.as_mut() {
            search.selected = index;
        }
    }

    /// Opens the file of this match at its line, unless the list is not current. True when it did.
    pub fn content_pick(&mut self, index: usize) -> bool {
        let search = self.content_search();
        let current = search.filter(|one| !one.pending && one.error.is_none());
        let Some(found) = current.and_then(|one| one.results.lines.get(index)) else {
            return false;
        };
        let (path, line) = (found.path.clone(), found.line);
        self.browse.search = None;
        self.open_project_file(&path, Some(line), false);
        true
    }

    /// The wait of "Go to file" is over; for pictures, where no time passes.
    pub(crate) fn picker_asks_now(&mut self) {
        self.search_picker();
    }

    /// The same of the search in all files.
    pub(crate) fn content_asks_now(&mut self) {
        self.search_contents();
    }

    /// Asks what has rested long enough; when to look again.
    pub(super) fn browse_tick(&mut self, now: Millis) -> Option<Millis> {
        let due = |at: Option<Millis>| at.is_some_and(|at| at <= now);
        let filtered = |main: &mut Self| {
            if let Some(cwd) = main.project_folder()
                && due(main.browse.trees.get(&cwd).and_then(|tree| tree.find.due))
            {
                main.search_tree(&cwd);
            }
        };
        self.every_pane(filtered);
        if due(self.browse.picker.as_ref().and_then(|one| one.due)) {
            self.search_picker();
        }
        if due(self.browse.search.as_ref().and_then(|one| one.due)) {
            self.search_contents();
        }
        let trees = self.of_all_panes(|main| main.tree().and_then(|tree| tree.find.due));
        let picker = self.browse.picker.as_ref().and_then(|one| one.due);
        let search = self.browse.search.as_ref().and_then(|one| one.due);
        { trees.into_iter().flatten().chain(picker) }
            .chain(search)
            .min()
    }
}

/// The row below or above, around the ends.
fn step(at: usize, down: bool, count: usize) -> usize {
    match (count, down) {
        (0, _) => 0,
        (_, true) => (at + 1) % count,
        (_, false) => (at + count - 1) % count,
    }
}
