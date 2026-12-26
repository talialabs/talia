//! The list of what the agents did on this computer before talia: what is ticked in it, and the
//! import of that. It is the projects' part of the welcome (`first_run`) on a server that lists
//! sessions one by one.

use std::collections::{HashMap, HashSet, VecDeque};

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::first_run::sessions::{self, Came, Folder, List, Which};
use talia_native_client::first_run::welcome;
use talia_native_client::{NOT_REACHED, News, Refusal};

use super::first_run::{Scanned, Welcome};
use super::notices::Notice;
use super::{App, Main};

/// The rows of an open folder, at first and for each "Show more".
pub(crate) const ROWS: usize = 30;

#[derive(Default)]
pub struct Listing {
    /// The sessions that are ticked.
    pub picked: HashSet<String>,
    /// They are not only the usual ones: the person changed them.
    own: bool,
    /// What was ticked before the app was closed, until the list is there.
    kept: Option<HashSet<String>>,
    pub search: TextEdit,
    /// The folders whose sessions are shown, by path.
    pub open: HashSet<String>,
    /// How many rows of a folder are shown, where that was changed.
    pub rows: HashMap<String, usize>,
    /// How many sessions of how many were gone through.
    pub progress: Option<(usize, usize)>,
    /// The import is through: for the app to say so.
    ended: Option<Through>,
    /// What it came to, while that is shown.
    pub result: Option<Came>,
    /// The project that "Done" opens.
    land: Option<String>,
}

/// An import that goes through the folders one after another.
#[derive(Default)]
struct Through {
    queue: VecDeque<Folder>,
    came: Came,
    /// Sessions of the folders that are through.
    handled: usize,
    /// The first project that got history, else the first that is complete.
    with_history: Option<String>,
    complete: Option<String>,
}

impl Listing {
    pub(super) fn with(kept: Option<Vec<String>>) -> Self {
        Self {
            kept: kept.map(|ids| ids.into_iter().collect()),
            ..Self::default()
        }
    }

    /// Whether something was ticked before, here or before the app was closed.
    pub(super) fn picked_from(&self) -> bool {
        self.own || self.kept.is_some()
    }

    /// What is written down of it.
    pub(super) fn to_keep(&self, started: bool) -> Option<Vec<String>> {
        let ids = match &self.kept {
            Some(kept) => kept,
            None if self.own || started => &self.picked,
            None => return None,
        };
        let mut ids: Vec<String> = ids.iter().cloned().collect();
        ids.sort_unstable();
        Some(ids)
    }

    /// A folder's sessions are shown: it was opened, or something is searched for.
    #[must_use]
    pub fn shows(&self, path: &str) -> bool {
        self.open.contains(path) || !self.search.text.trim().is_empty()
    }
}

impl Main {
    fn listing(&mut self) -> Option<(&List, &mut Listing)> {
        let welcome = self.first_run.welcome.as_mut()?;
        match &welcome.scan {
            Scanned::Listed(list) => Some((list, &mut welcome.listing)),
            _ => None,
        }
    }

    /// The field over the list.
    pub fn sessions_search_mut(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.first_run.welcome.as_mut()?.listing.search)
    }

    /// The answer of the server: what was ticked before stays so.
    pub(crate) fn sessions_listed(&mut self, answer: &Value) {
        let Some(welcome) = &mut self.first_run.welcome else {
            return;
        };
        let list = sessions::list(answer);
        let listing = &mut welcome.listing;
        listing.picked = match (listing.kept.take(), &welcome.scan) {
            (Some(kept), _) => {
                listing.own = true;
                list.still(&kept)
            }
            (None, Scanned::Listed(_)) if listing.own && listing.picked.is_empty() => {
                HashSet::new()
            }
            (None, Scanned::Listed(before)) => list.carried(before, &listing.picked),
            (None, _) => list.usual(),
        };
        // A short list is seen whole.
        if listing.open.is_empty() && (list.count() <= ROWS || list.folders.len() == 1) {
            let paths = list.folders.iter().map(|one| one.project.path.clone());
            listing.open = paths.collect();
        }
        welcome.scan = Scanned::Listed(list);
    }

    fn pick_session(&mut self, id: &str) {
        if let Some((_, listing)) = self.listing() {
            listing.own = true;
            if !listing.picked.remove(id) {
                listing.picked.insert(id.to_owned());
            }
        }
    }

    /// The box of a folder: all that is shown of it, or none where that is ticked already.
    fn pick_folder(&mut self, path: &str) {
        let Some((list, listing)) = self.listing() else {
            return;
        };
        let found = list.found(&listing.search.text);
        let shown = found
            .iter()
            .find(|(at, _)| list.folders[*at].project.path == path);
        let Some((at, places)) = shown else {
            return;
        };
        let all = places.iter().map(|one| &list.folders[*at].sessions[*one]);
        let ids: Vec<String> = { all.filter(|one| one.pickable()) }
            .map(|one| one.id.clone())
            .collect();
        listing.own = true;
        if ids.iter().all(|id| listing.picked.contains(id)) {
            ids.iter().for_each(|id| {
                listing.picked.remove(id);
            });
        } else {
            listing.picked.extend(ids);
        }
    }

    fn pick_sessions(&mut self, which: Which) {
        if let Some((list, listing)) = self.listing() {
            listing.own = true;
            let search = listing.search.text.to_string();
            list.pick(&mut listing.picked, which, &search);
        }
    }

    /// The arrow of a folder.
    pub fn open_sessions_of(&mut self, path: &str) {
        if let Some((_, listing)) = self.listing()
            && !listing.open.remove(path)
        {
            listing.open.insert(path.to_owned());
        }
    }

    pub fn more_sessions_of(&mut self, path: &str) {
        if let Some((_, listing)) = self.listing() {
            *listing.rows.entry(path.to_owned()).or_insert(ROWS) += ROWS;
        }
    }

    /// Imports what is ticked. False when that is nothing.
    pub(super) fn import_sessions(&mut self) -> bool {
        let Some((list, listing)) = self.listing() else {
            return false;
        };
        let queue: VecDeque<Folder> = list.chosen(&listing.picked).into();
        let asked = queue.iter().map(|one| one.sessions.len()).sum();
        if asked == 0 {
            return false;
        }
        listing.progress = Some((0, asked));
        if let Some(welcome) = &mut self.first_run.welcome {
            welcome.importing = true;
            welcome.started = true;
        }
        let came = Came {
            asked,
            ..Came::default()
        };
        self.import_next_folder(Through {
            queue,
            came,
            ..Through::default()
        });
        true
    }

    fn import_next_folder(&mut self, mut run: Through) {
        self.imported_so_far(run.handled);
        let Some(folder) = run.queue.pop_front() else {
            if let Some(welcome) = &mut self.first_run.welcome {
                welcome.listing.ended = Some(run);
            }
            return;
        };
        let known = welcome::project_of(&folder.project, &self.folders()).map(str::to_owned);
        if let Some(project) = known {
            self.import_folder(run, folder, project);
            return;
        }
        let project = self.new_id("project");
        let command = self.new_id("command");
        let call = welcome::create(&command, &project, &folder.project);
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.import_folder(run, folder, project),
            Err(refusal) => {
                run.refused(&folder, Some(&refusal));
                main.import_next_folder(run);
            }
        });
    }

    fn import_folder(&mut self, run: Through, folder: Folder, project: String) {
        let follow = sessions::import(&project, &folder);
        let before = run.handled;
        let mut under_way = Some((run, folder, project));
        self.follow(follow, move |main, news| match news {
            News::Again => {}
            News::Values(values) => {
                for value in values {
                    if value["type"] == "progress" {
                        let handled = value["processedCount"].as_u64().unwrap_or(0);
                        let handled = usize::try_from(handled).unwrap_or(usize::MAX);
                        main.imported_so_far(before.saturating_add(handled));
                    } else if value["type"] == "complete"
                        && let Some((mut run, folder, project)) = under_way.take()
                    {
                        run.through(&folder, project, &value["result"]);
                        main.import_next_folder(run);
                    }
                }
            }
            News::Ended(refusal) => {
                if let Some((mut run, folder, _)) = under_way.take() {
                    run.refused(&folder, refusal.as_ref());
                    main.import_next_folder(run);
                }
            }
        });
    }

    fn imported_so_far(&mut self, handled: usize) {
        if let Some((_, listing)) = self.listing()
            && let Some((so_far, of)) = &mut listing.progress
        {
            *so_far = handled.min(*of).max(*so_far);
        }
    }
}

impl Through {
    fn through(&mut self, folder: &Folder, project: String, result: &Value) {
        let (before, skipped) = (self.came.imported, self.came.skipped.len());
        self.came.add(folder, result);
        self.handled += folder.sessions.len();
        if self.came.imported > before {
            self.with_history.get_or_insert_with(|| project.clone());
        }
        if self.came.skipped.len() == skipped {
            self.complete.get_or_insert(project);
        }
    }

    /// The folder's import did not end well. Without a server the rest is not asked for: it is
    /// kept for later.
    fn refused(&mut self, folder: &Folder, refusal: Option<&Refusal>) {
        self.handled += folder.sessions.len();
        match refusal {
            Some(refusal) if refusal.tag != NOT_REACHED && !refusal.text.is_empty() => {
                self.came.refused(folder, &refusal.text);
            }
            Some(refusal) if refusal.tag != NOT_REACHED => {
                self.came.refused(folder, "The server refused it.");
            }
            _ => {
                let rest = self.queue.drain(..).map(|one| one.sessions.len());
                self.came.unanswered += folder.sessions.len() + rest.sum::<usize>();
            }
        }
    }
}

impl App {
    /// A change of what is ticked, which is written down.
    fn change_picks(&mut self, change: impl FnOnce(&mut Main)) {
        if let Some(main) = self.main_mut() {
            change(main);
        }
        self.keep_import();
    }

    pub fn pick_session(&mut self, id: &str) {
        self.change_picks(|main| main.pick_session(id));
    }

    pub fn pick_folder_of_sessions(&mut self, path: &str) {
        self.change_picks(|main| main.pick_folder(path));
    }

    /// "Last 30 days", "All" and "None", of what the search leaves.
    pub fn pick_sessions(&mut self, which: Which) {
        self.change_picks(|main| main.pick_sessions(which));
    }

    /// An import that is through: what it came to is shown where there is something to read, or
    /// where it was asked for from the settings. The first start goes on to the project.
    pub(super) fn tend_sessions(&mut self) -> bool {
        let welcome = self
            .main_mut()
            .and_then(|main| main.first_run.welcome.as_mut());
        let Some(welcome) = welcome else {
            return false;
        };
        let Some(run) = welcome.listing.ended.take() else {
            return false;
        };
        let review = welcome.review;
        welcome.importing = false;
        // What did not come for want of a server is still ticked, and offered again.
        welcome.started = run.came.unanswered > 0;
        let listing = &mut welcome.listing;
        listing.progress = None;
        listing.own = welcome.started;
        listing.land = run.with_history.or(run.complete);
        let words = run.came.words();
        let shown = review || !run.came.whole();
        let left = welcome.started;
        listing.result = Some(run.came);
        if left {
            self.keep_import();
        } else if self.this_server().is_some() {
            self.keep_welcomed();
            welcome::forget_kept(&self.store);
        }
        if !shown {
            self.leave_result();
            if let Some(main) = self.main_mut() {
                main.notify(Notice::success(words));
            }
        }
        true
    }

    /// "Done", under what the import came to.
    pub fn leave_result(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let welcome = main.first_run.welcome.as_ref();
        let Some(came) = welcome.and_then(|one| one.listing.result.as_ref()) else {
            return;
        };
        let whole = came.unanswered == 0;
        let land = { main.first_run.welcome.as_mut() }.and_then(|one| one.listing.land.take());
        // The first start has one more page where T3 Code is on this computer. What did not come
        // for want of a server is offered first, by the next start.
        if !(whole && self.other_app_page(land.clone()))
            && let Some(main) = self.main_mut()
        {
            main.first_run.welcome = None;
            main.first_run.land = land;
        }
        self.tell_menu_bar();
    }

    /// "Back to the list", after an import that did not get through.
    pub fn list_sessions_again(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        if let Some(welcome) = &mut main.first_run.welcome {
            welcome.listing.result = None;
        }
        main.find_projects();
    }
}
