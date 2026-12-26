//! A link of a message to a file that is not where the link says: it is looked for before it is
//! opened (`openFileInPanel` and `findWorkspaceFileMatch` in `ChatMarkdown.tsx`). The rules are in
//! [`talia_native_client::file_by_name`].

use std::cell::RefCell;
use std::rc::Rc;

use talia_native_client::file_by_name::{self, Seek, Step};
use talia_native_client::file_link::{self, Target};
use talia_native_client::file_tools;
use talia_native_client::thread::Kind;

use super::Main;
use super::links::Said;

pub(super) fn same_folder(one: &str, other: &str) -> bool {
    one.trim_end_matches('/') == other.trim_end_matches('/')
}

type Then = Rc<dyn Fn(&mut Main, Option<String>)>;

impl Main {
    /// Opens the file a link of a message names, once it is known where it is. False when it
    /// names none.
    pub(super) fn seek_link(&mut self, said: Said<'_>, href: &str) -> bool {
        let Some(cwd) = self.link_folder(said.beside) else {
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
        self.seek(said, href, &cwd.clone(), move |main, found| {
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
            main.open_from(&cwd, target);
        });
        true
    }

    /// The folder that links are read from: a side chat or subagent can have one of its own.
    pub(crate) fn link_folder(&self, beside: Option<&str>) -> Option<String> {
        self.folder_of(beside).or_else(|| self.folder())
    }

    /// Shows a file of the folder `cwd`. The panel reads from the open thread's folder, so one of
    /// another folder is named in full (`resolvePanelFilePath`).
    pub(super) fn open_from(&mut self, cwd: &str, mut target: Target) {
        let panel = self.folder().unwrap_or_else(|| cwd.to_owned());
        if !same_folder(cwd, &panel) {
            target.path = file_tools::absolute(cwd, &target.path);
        }
        self.open_file(panel, target);
    }

    /// The same for the link whose menu has just opened: its entries are of the file that is found.
    pub(super) fn seek_for_menu(&mut self, said: Said<'_>, href: &str, cwd: &str) {
        let seek = self.links.seeks;
        self.seek(said, href, cwd, move |main, found| {
            main.menu_file_found(seek, found);
        });
    }

    /// Says where the file is, from the folder `cwd` or from the root; nothing for a link that
    /// is to be taken as it is written.
    fn seek(
        &mut self,
        said: Said<'_>,
        href: &str,
        cwd: &str,
        then: impl Fn(&mut Self, Option<String>) + 'static,
    ) {
        let path = file_link::written(href).unwrap_or_default();
        let row = said.beside.and_then(|chat| self.view.shell.thread(chat));
        let own = row.map(|row| &*row.project_id);
        let own = own.or_else(|| self.current_project());
        let others = (self.view.shell.projects.iter())
            .filter(|project| Some(&*project.id) != own && project.workspace_root != cwd)
            .map(|project| project.workspace_root.clone())
            .collect();
        let (seek, step) = Seek::new(&path, cwd, others, self.agent_folders(said, cwd));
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

    /// Where the agent that wrote an answer worked besides `cwd`; nowhere for any other message.
    fn agent_folders(&self, said: Said<'_>, cwd: &str) -> Vec<Vec<String>> {
        let Some((view, id)) = self.view_of(said.beside).zip(said.item) else {
            return Vec::new();
        };
        let wrote = { view.items.iter() }
            .any(|one| one.id == id && matches!(one.kind, Kind::Assistant { .. }));
        if !wrote {
            return Vec::new();
        }
        let source = view.origins.inherited.get(id).unwrap_or(&view.id);
        file_by_name::agent_folders(&view.items, id, source, cwd, &self.view.shell.threads)
    }
}
