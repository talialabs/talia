//! A link to a pull request, and to a repository that is not here (`NewThreadLinkView`): a
//! thread that has it is shown; cloning it and checking it out are asked, and nothing of that is
//! run before the press.

use std::cmp::Reverse;
use std::collections::VecDeque;

use talia_native_client::commits::{Term, refusal_words};
use talia_native_client::issues::read_linked_threads;
use talia_native_client::outside::link::{Prompt, PullLink, Repository};
use talia_native_client::places::projects;
use talia_native_client::second_machine::destination;
use talia_native_client::starts::pull::{self, Prepared};
use talia_native_client::thread_pulls::{self, url};
use talia_native_client::{Call, outside};

use super::{Awaited, Linked, Main, Then};
use crate::app::notices::Notice;

const NOT_OPENED: &str = "Could not open the link";
const NO_SCRATCH: &str = "Off on this server: its data folder is inside a git repo";
/// How much of a name, and of an address or a folder, a question says at most: the start and the
/// end of a longer one. A button does not wrap, so its name is shorter still.
const NAMED: (usize, usize) = (40, 24);
const SPELLED: (usize, usize) = (220, 80);
const ON_BUTTON: (usize, usize) = (14, 12);

/// A link's words, as long as a question can hold: its buttons stay in the window.
fn cut(words: &str, (start, end): (usize, usize)) -> String {
    let many = words.chars().count();
    if many <= start + end {
        return words.to_owned();
    }
    let first: String = words.chars().take(start).collect();
    let last: String = words.chars().skip(many - end).collect();
    format!("{first}…{last}")
}

const NO_CLONE: &str = "This machine cannot clone from a link. Update talia on it, or clone the \
                        repository from the command palette.";

/// What a link wanted in a repository that no project here has.
pub(super) enum Missing {
    Prompt(Linked),
    Pull(PullLink),
}

impl Main {
    /// The thread that works on the request. Where there is none, the checkout or the clone that
    /// would make one is offered.
    pub(super) fn open_pull_link(&mut self, link: PullLink) {
        if let Some(thread) = self.linked_here(&link) {
            self.show_thread(thread, link.prompt.map(Linked::of));
            return;
        }
        let projects = self.projects_of(&link.repository);
        self.ask_pull_threads(link, projects.clone().into(), projects);
    }

    /// The listed thread of the list that shows the request, the latest one.
    fn linked_here(&self, link: &PullLink) -> Option<String> {
        let repository = &link.repository;
        let wanted = url::key(
            &repository.host,
            &repository.path,
            link.number,
            Some(&link.url),
        );
        let rows = self.view.shell.threads.iter().filter(|row| row.listed);
        let holding =
            rows.filter(|row| thread_pulls::visible(&row.pulls).any(|one| one.key() == wanted));
        let latest = holding.max_by(|one, other| one.marks.updated.cmp(&other.marks.updated));
        latest.map(|row| row.id.clone())
    }

    /// The projects that are checkouts of the repository, the one used last first. One that was
    /// put away is not brought back by a link.
    pub(super) fn projects_of(&self, repository: &Repository) -> Vec<String> {
        let used = |project: &str| {
            let threads = self.view.shell.threads.iter();
            let of = threads.filter(|thread| thread.project_id == project);
            of.map(|thread| thread.at).max()
        };
        let projects = self.view.shell.projects.iter();
        let mut of: Vec<_> = projects
            .filter(|project| !project.archived && repository.is_of(project))
            .map(|project| project.id.clone())
            .collect();
        of.sort_by_key(|project| Reverse(used(project)));
        of
    }

    /// Asks each project for a thread the list does not tell of, until one has one.
    fn ask_pull_threads(
        &mut self,
        link: PullLink,
        mut unasked: VecDeque<String>,
        projects: Vec<String>,
    ) {
        let Some(project) = unasked.pop_front() else {
            self.offer_checkout(link, projects.first().cloned());
            return;
        };
        let call = outside::pull_threads(&project, &link.repository.path, link.number);
        self.outside.calling = true;
        self.call(call, move |main, answer| {
            main.outside.calling = false;
            let threads = answer.map(|answer| read_linked_threads(&answer));
            let mut threads = threads.unwrap_or_default().into_iter();
            match threads.find(|thread| main.view.shell.thread(&thread.id).is_some()) {
                Some(thread) => main.show_thread(thread.id, link.prompt.map(Linked::of)),
                None => main.ask_pull_threads(link, unasked, projects),
            }
        });
    }

    /// Asks before the request is checked out, or before its repository is cloned.
    pub(super) fn offer_checkout(&mut self, link: PullLink, project: Option<String>) {
        let Some(project) = project else {
            self.offer_clone(link.repository.clone(), Missing::Pull(link));
            return;
        };
        let name = cut(&link.repository.name(), NAMED);
        let title = format!("Check out {name}#{}?", link.number);
        let mut projects = self.view.shell.projects.iter();
        let found = projects.find(|one| one.id == project);
        let of = found.map_or_else(String::new, |one| cut(&one.title, NAMED));
        let on = self.outside.whose.as_ref();
        let on = on.map_or_else(String::new, |machine| format!(" on {machine}"));
        let words = format!(
            "This puts the pull request's code in a new worktree of {of}{on} and runs that \
             project's setup script on it."
        );
        let hidden = link.prompt.as_ref().map_or(0, |prompt| prompt.hidden);
        let notice = Notice::warning(title)
            .text(words)
            .action("Check out", move |main| main.check_out_link(&project, link))
            .action_goes();
        // Said once, where the person can still say no.
        if self.ask_question(notice.stays()) {
            self.warn_hidden(hidden);
        }
    }

    /// Opens a new thread of the project and checks the request out for it. The prompt goes into
    /// the field when the code is there.
    fn check_out_link(&mut self, project: &str, link: PullLink) {
        let project = project.to_owned();
        self.leave_for_link(move |main| {
            main.new_thread_in(&project);
            main.outside.moved.start();
            let draft = main.new_draft();
            let draft = draft.filter(|draft| draft.row.project_id == project);
            let draft = draft.map(|draft| draft.row.id.clone());
            let folder = { main.view.shell.projects.iter() }.find(|one| one.id == project);
            let folder = folder.map(|one| one.workspace_root.clone());
            let (Some(draft), Some(folder)) = (draft, folder) else {
                let why = "Try again from the project, or open a thread first.";
                let title = "Could not open a thread for the checkout";
                main.notify(Notice::error(title).text(why));
                return;
            };
            main.prepare_link(draft, &folder, link);
        });
    }

    fn prepare_link(&mut self, draft: String, folder: &str, link: PullLink) {
        let term: Term = pull::presentation(&link.url, None).1;
        let payload = pull::prepare(folder, &link.url, true, &draft);
        let title = format!("Preparing the {} checkout...", term.long());
        let waiting = self.notify(Notice::loading(title).stays());
        let run = self.begin_checkout(&draft, Some(waiting));
        let prompt = link.prompt.map(|prompt| {
            Linked::of(Prompt {
                hidden: 0,
                ..prompt
            })
        });
        // The draft may have been told something else by then.
        self.drop_picks();
        let call = Call::change("git.preparePullRequestThread", payload);
        self.call(call, move |main, answer| {
            // Another checkout was asked for, the thread went elsewhere, or the person put the
            // message away: the draft is left as it is.
            if !main.end_checkout(&draft, run) {
                return;
            }
            let refusal = match answer.map(|answer| Prepared::read(&answer)) {
                Ok(Some(prepared)) => {
                    main.release_held(&draft);
                    main.checked_out(&draft, prepared, term);
                    main.checkout_ready(draft, prompt);
                    return;
                }
                Ok(None) => "The server's answer names no branch.".to_owned(),
                Err(refusal) => refusal_words(&refusal),
            };
            main.cancel_held(&draft);
            let title = format!("Could not prepare the {} checkout", term.long());
            main.notify(Notice::error(title).text(refusal));
        });
    }

    fn checkout_ready(&mut self, draft: String, prompt: Option<Linked>) {
        let Some(prompt) = prompt else {
            let words = "The pull request is in its own worktree, with a thread open on it.";
            self.notify(Notice::success("Checked out").text(words));
            return;
        };
        let title = "Checkout ready";
        if self.thread_id() == Some(draft.as_str()) {
            self.add_prompt(prompt);
            let words = "The task is in the composer. Read it over, then send.";
            self.notify(Notice::success(title).text(words));
            return;
        }
        // Nothing moves under the hands of a person who has gone elsewhere.
        let words = "Open its thread to put the task in the composer.";
        let notice = Notice::success(title).text(words);
        let notice = notice.action("Open it", move |main| {
            main.open_draft(&draft);
            if main.thread_id() == Some(draft.as_str()) {
                main.add_prompt(prompt);
            }
        });
        let notice = notice.action_goes();
        self.notify(notice.stays());
    }

    /// Offers to clone a repository that no project here has, or to do without a project. The
    /// question names what is cloned and where to, and the press makes nothing else.
    pub(super) fn offer_clone(&mut self, repository: Repository, missing: Missing) {
        let without = match &missing {
            Missing::Prompt(linked) => linked.clone(),
            Missing::Pull(link) => {
                let written = link.prompt.as_ref().map(|prompt| prompt.text.clone());
                let text = written.into_iter().chain([link.url.clone()]);
                Linked::of(Prompt {
                    text: text.collect::<Vec<_>>().join("\n\n"),
                    hidden: link.prompt.as_ref().map_or(0, |prompt| prompt.hidden),
                })
            }
        };
        let name = repository.name();
        let folder = self.clone_folder(&repository);
        let into = folder.as_deref();
        let into = into.map(|folder| format!("\nInto {}", cut(folder, SPELLED)));
        // The start that is kept holds the whole host.
        let start = SPELLED.0.max("https://".len() + repository.host.len() + 1);
        let there = match &self.outside.whose {
            Some(machine) => format!("on {machine}"),
            None => "to work on it here".to_owned(),
        };
        let words = format!(
            "Clone it {there}, or start without a project.\nFrom {}{}",
            cut(&repository.address, (start, SPELLED.1)),
            into.unwrap_or_default()
        );
        let short = if name.chars().count() <= NAMED.0 {
            name.clone()
        } else {
            let last = name.rsplit('/').next().unwrap_or_default();
            cut(last, ON_BUTTON)
        };
        let clone = format!("Clone {short}");
        let title = format!("You don't have {}", cut(&name, NAMED));
        let mut notice = Notice::warning(title)
            .text(words)
            .action(&clone, move |main| {
                main.clone_for_link(&repository, folder, missing);
            })
            .action_goes();
        if self.has_scratch() {
            notice = notice.other("Use without project", move |main| {
                main.start_linked_without_project(without);
            });
            notice = notice.other_goes();
        }
        self.ask_question(notice.stays());
    }

    fn has_scratch(&self) -> bool {
        let mut projects = self.view.shell.projects.iter();
        projects.any(|project| self.is_scratch(project)) || self.scratch_root().is_some()
    }

    /// The person pressed for it: the folder is made without another question.
    fn start_linked_without_project(&mut self, linked: Linked) {
        let mut projects = self.view.shell.projects.iter();
        if let Some(project) = projects.find(|project| self.is_scratch(project)) {
            let project = project.id.clone();
            self.start_linked(&project, linked);
        } else if self.scratch_root().is_some() {
            self.await_scratch(Then::Prompt(linked));
        } else {
            self.notify(Notice::error(NOT_OPENED).text(NO_SCRATCH));
        }
    }

    /// Where a clone of the repository goes: under the folder that the server and Settings name
    /// for new projects. A link has no say in it beyond the repository's own name.
    fn clone_folder(&self, repository: &Repository) -> Option<String> {
        let root = self.new_projects_root()?;
        let ghq = self.host_folders();
        let chosen = self.server_config().value()["settings"]["addProjectBaseDirectory"].as_str();
        let base = chosen.filter(|_| ghq).unwrap_or(root);
        Some(destination(Some(base), &repository.address, ghq))
    }

    fn clone_for_link(
        &mut self,
        repository: &Repository,
        folder: Option<String>,
        missing: Missing,
    ) {
        let Some(folder) = folder else {
            self.notify(Notice::error(NOT_OPENED).text(NO_CLONE));
            return;
        };
        let project = self.new_id("project");
        let call = projects::clone(&project, self.outside.now, &repository.address, &folder);
        let name = cut(&repository.name(), NAMED);
        self.outside.calling = true;
        self.call(call, move |main, answer| {
            main.outside.calling = false;
            if let Err(refusal) = answer {
                main.notify(Notice::error("Clone failed").text(refusal.text));
                return;
            }
            match missing {
                Missing::Prompt(linked) => {
                    main.outside.awaited = Some(Awaited {
                        project,
                        then: Then::Prompt(linked),
                        until: None,
                    });
                    main.open_awaited();
                }
                Missing::Pull(_) => {
                    let words = "Open this link again when the clone finishes.";
                    main.notify(Notice::info(format!("Cloning {name}")).text(words));
                }
            }
        });
    }
}
