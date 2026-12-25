//! A link of a message to a file that is not where the link says: it is looked for before it is
//! opened (`openFileInPanel` and `findWorkspaceFileMatch` in `ChatMarkdown.tsx`). The rules are in
//! [`talia_native_client::file_by_name`].

use std::cell::RefCell;
use std::rc::Rc;

use talia_native_client::file_by_name::{self, Seek, Step};
use talia_native_client::file_link;
use talia_native_client::thread::{Kind, ThreadView};

use super::Main;

type Then = Rc<dyn Fn(&mut Main, Option<String>)>;

impl Main {
    /// Opens the file a link of a message names, once it is known where it is. False when it
    /// names none.
    pub(super) fn seek_link(&mut self, item: Option<&str>, href: &str) -> bool {
        let Some(cwd) = self.folder() else {
            return false;
        };
        let Some(target) = file_link::target(href, &cwd) else {
            return false;
        };
        self.links.seeks += 1;
        let seek = self.links.seeks;
        self.links.sought = seek;
        let thread = self.thread_id().map(str::to_owned);
        let shown = self.surfaces_shown();
        self.seek(item, href, &cwd.clone(), move |main, found| {
            // What the user opened meanwhile stays, as does another thread.
            if main.links.sought != seek
                || main.thread_id() != thread.as_deref()
                || main.surfaces_shown() != shown
            {
                return;
            }
            let mut target = target.clone();
            if let Some(found) = found {
                target.path = found;
            }
            main.open_file(cwd.clone(), target);
        });
        true
    }

    /// The same for the link whose menu has just opened: its entries are of the file that is found.
    pub(super) fn seek_for_menu(&mut self, item: Option<&str>, href: &str) {
        let Some(cwd) = self.folder() else {
            return;
        };
        let seek = self.links.seeks;
        self.seek(item, href, &cwd, move |main, found| {
            let menu = main.links.menu.as_mut();
            if let Some(open) = menu.filter(|open| open.seek == seek) {
                open.found = found;
            }
        });
    }

    /// Says where the file is, from the folder `cwd` or from the root; nothing for a link that
    /// is to be taken as it is written.
    fn seek(
        &mut self,
        item: Option<&str>,
        href: &str,
        cwd: &str,
        then: impl Fn(&mut Self, Option<String>) + 'static,
    ) {
        let path = file_link::written(href).unwrap_or_default();
        let own = self.current_project();
        let others = (self.view.shell.projects.iter())
            .filter(|project| Some(&*project.id) != own && project.workspace_root != cwd)
            .map(|project| project.workspace_root.clone())
            .collect();
        let (seek, step) = Seek::new(&path, cwd, others, self.agent_folders(item, cwd));
        let within = cwd.to_owned();
        let then = move |main: &mut Self, found: Option<String>| {
            let found = found.map(|path| file_link::from_folder(&path, &within).to_owned());
            then(main, found);
        };
        self.seek_on(&Rc::new(RefCell::new(seek)), step, &(Rc::new(then) as Then));
    }

    fn seek_on(&mut self, seek: &Rc<RefCell<Seek>>, step: Step, then: &Then) {
        let calls = match step {
            Step::Ask(calls) => calls,
            Step::Done(found) => return then(self, found),
        };
        for (place, call) in calls.into_iter().enumerate() {
            let (seek, then) = (Rc::clone(seek), Rc::clone(then));
            self.call(call, move |main, answer| {
                let next = seek.borrow_mut().heard(place, answer.ok());
                if let Some(step) = next {
                    main.seek_on(&seek, step, &then);
                }
            });
        }
    }

    /// Where the agent that wrote the answer `item` worked, of the open thread or of a side chat or
    /// subagent beside it.
    fn agent_folders(&self, item: Option<&str>, cwd: &str) -> Vec<Vec<String>> {
        let Some(id) = item else {
            return Vec::new();
        };
        let wrote = |view: &&ThreadView| {
            { view.items.iter() }
                .any(|one| one.id == id && matches!(one.kind, Kind::Assistant { .. }))
        };
        let mut views = self.thread().into_iter().chain(self.side_views());
        let Some(view) = views.find(wrote) else {
            return Vec::new();
        };
        let source = view.origins.inherited.get(id).unwrap_or(&view.id);
        let shell = &self.view.shell;
        // A subagent may have a worktree of its own.
        let home = { shell.thread(&view.id) }
            .map(|row| &*row.cwd)
            .filter(|home| !home.is_empty())
            .unwrap_or(cwd);
        let mut groups = file_by_name::agent_folders(&view.items, id, source, home, &shell.threads);
        if home != cwd {
            groups.insert(0, vec![home.to_owned()]);
        }
        groups
    }
}
