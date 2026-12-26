//! "Add to another machine": the question, and the work that follows its button. The clone runs
//! on the other machine; the ignored files are read here and written there; a move that waited
//! for it goes on. It spans two servers, so it is stepped by the app and not by one screen.
//!
//! The copied files are often keys and passwords: their text stays in the job until it is
//! written, and nothing here prints, logs or shows it.

use std::collections::BTreeSet;

use rune::{TextEdit, WakeKey};
use serde_json::Value;
use talia_native_client::commits::refusal_words;
use talia_native_client::connection::State as Connection;
use talia_native_client::handoff_request;
use talia_native_client::places::clones::{Phase, ProjectClone};
use talia_native_client::second_machine::{self as add, Listing, Protocol};
use talia_native_client::shell::ShellView;
use talia_native_client::time::Millis;
use talia_native_client::{NOT_REACHED, Refusal};

use super::handoff_request::Held;
use super::notices::Notice;
use super::pins;
use super::{App, Main};

/// Of a clone or a copy that was asked for and never answered.
const LOOK: &str = "No answer came; it may have been done. Look at that machine once connected.";

/// Wakes when a project has had its time to say which repository it is.
pub(crate) const WAKE: WakeKey = WakeKey::new(166);

/// How long a project may take to say which repository it is, once its clone is off the list.
const NAMING: Millis = 15_000;

/// What goes on once the project is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    /// The move of the question over a thread.
    Move { thread: String },
    /// The move of an agent's ask.
    Card { item: String, thread: String },
}

/// The question.
pub struct Form {
    number: u64,
    pub title: String,
    /// What the repository is called.
    pub repository: String,
    /// By what key other copies of the repository are known.
    key: String,
    /// Of the source project.
    cwd: String,
    subdirectory: String,
    /// Without a login.
    url: String,
    /// The machines that can get it, with their names.
    pub targets: Vec<(String, String)>,
    pub target: String,
    pub protocol: Option<Protocol>,
    pub path: TextEdit,
    /// The user wrote the folder, which then stays.
    typed: bool,
    /// None while they are listed.
    pub files: Option<Result<Listing, String>>,
    pub selected: BTreeSet<String>,
    pub then: Option<Then>,
    pub error: Option<String>,
}

impl Form {
    #[must_use]
    pub fn label(&self) -> &str {
        let mut targets = self.targets.iter();
        let found = targets.find(|(id, _)| *id == self.target);
        found.map_or("that machine", |(_, label)| label)
    }

    /// Whether the other protocol can be offered.
    #[must_use]
    pub fn offers(&self, protocol: Protocol) -> bool {
        add::for_protocol(&self.url, protocol).is_some()
    }

    /// The address that is cloned.
    #[must_use]
    pub fn remote(&self) -> String {
        let other = self
            .protocol
            .and_then(|one| add::for_protocol(&self.url, one));
        other.unwrap_or_else(|| self.url.clone())
    }
}

/// The answer to one request of a job.
pub(crate) struct Answer {
    job: u64,
    index: usize,
    answer: Result<Value, Refusal>,
}

enum Stage {
    Reading,
    /// With the clones listed there before the clone was asked for, and the connection.
    Starting(Vec<(String, Value)>, u64),
    /// With the clones listed there before it was asked for.
    Cloning {
        earlier: Vec<(String, Value)>,
        seen: bool,
        /// How often that machine had been connected to anew when the clone was asked for.
        connection: u64,
        /// Since when the clone is off the list of a newer connection.
        gone: Option<Millis>,
    },
    Writing,
}

struct Job {
    number: u64,
    source: String,
    target: String,
    label: String,
    title: String,
    cwd: String,
    key: String,
    subdirectory: String,
    url: String,
    destination: String,
    stage: Stage,
    /// Each file by its path, with its text once read.
    files: Vec<(String, Option<String>)>,
    failed: Vec<String>,
    /// Requests without an answer yet.
    left: usize,
    /// Of the project there, once it is started.
    project: String,
    folder: String,
    then: Option<Then>,
}

#[derive(Default)]
pub struct State {
    last: u64,
    jobs: Vec<Job>,
}

/// The repository of a project of this screen: its address without a login, what it is called and
/// by what key its other copies are known.
fn repository(shell: &ShellView, project: &str) -> Option<(String, String, String)> {
    let project = shell.projects.iter().find(|one| one.id == project)?;
    let identity = project.repository_identity.as_ref()?;
    let origin = identity.origin.as_ref().map(|one| one.remote_url.as_str());
    let url = { origin.filter(|url| !url.is_empty()) }.unwrap_or(&identity.locator.remote_url);
    let url = add::without_login(url);
    let name = identity.display_name.clone();
    (!url.is_empty()).then(|| {
        (
            url,
            name.unwrap_or_else(|| project.title.clone()),
            identity.canonical_key.clone(),
        )
    })
}

/// The machines that are connected and have no copy of the project (`useAddProjectTargets`).
/// Whether this session may clone there is for that server to say.
#[must_use]
pub fn targets(app: &App, main: &Main, project: &str) -> Vec<(String, String)> {
    let Some((_, _, key)) = repository(&main.view.shell, project) else {
        return Vec::new();
    };
    let known = app.machines.known.iter().filter(|one| {
        let there = app.screen_of(&one.environment_id);
        there.is_some_and(|there| {
            matches!(there.view.connection, Connection::Connected { .. })
                && there.view.shell.loaded
                && !there.view.shell.projects.iter().any(|project| {
                    let identity = project.repository_identity.as_ref();
                    identity.is_some_and(|identity| identity.canonical_key == key)
                })
        })
    });
    let mut found: Vec<_> = known
        .map(|one| (one.environment_id.clone(), one.label.clone()))
        .collect();
    found.sort_by(|one, other| (&one.1, &one.0).cmp(&(&other.1, &other.0)));
    pins::pinned_first(&mut found, &main.pinned_machines(), |one| &one.0);
    found
}

/// The folder offered on `target` at first.
fn folder(app: &App, target: &str, url: &str) -> String {
    let there = app.screen_of(target);
    let settings = there.map(|there| &there.server_config().value()["settings"]);
    let base = settings.and_then(|one| one["addProjectBaseDirectory"].as_str());
    let ghq = settings.is_some_and(|one| one["ghqCloneLayout"] == true);
    add::destination(base, url, ghq)
}

impl Main {
    fn add_question(&mut self, number: u64) -> Option<&mut Form> {
        let form = self.handoff.add.as_mut()?;
        (form.number == number).then_some(form)
    }

    pub fn close_add_question(&mut self) {
        self.handoff.add = None;
    }

    pub fn pick_protocol(&mut self, protocol: Protocol) {
        if let Some(form) = &mut self.handoff.add {
            form.protocol = Some(protocol);
        }
    }

    pub fn folder_typed(&mut self) {
        if let Some(form) = &mut self.handoff.add {
            form.typed = true;
            form.error = None;
        }
    }

    /// One file is copied along, or no longer.
    pub fn toggle_copied(&mut self, path: &str) {
        if let Some(form) = &mut self.handoff.add
            && !form.selected.remove(path)
            && form.selected.len() < add::FILES_MAX_COUNT
        {
            form.selected.insert(path.to_owned());
        }
    }

    /// "All", or "None" when all are.
    pub fn toggle_all_copied(&mut self) {
        let Some(form) = &mut self.handoff.add else {
            return;
        };
        let Some(Ok(listing)) = &form.files else {
            return;
        };
        let small = listing.files.iter();
        let small: BTreeSet<_> = small
            .filter(|one| one.byte_length <= add::FILE_MAX_BYTES)
            .take(add::FILES_MAX_COUNT)
            .map(|one| one.path.clone())
            .collect();
        form.selected = if small.is_subset(&form.selected) {
            BTreeSet::new()
        } else {
            small
        };
    }
}

impl App {
    /// Puts the question for a project of the shown server, to the machine `wanted` if it can.
    pub fn ask_add_project(&mut self, project: &str, wanted: Option<&str>, then: Option<Then>) {
        self.second.last += 1;
        let number = self.second.last;
        let Some(main) = self.main() else {
            return;
        };
        let targets = targets(self, main, project);
        let wanted = wanted.filter(|wanted| targets.iter().any(|(id, _)| id == wanted));
        // A move goes where it was asked to and nowhere else.
        let first = if then.is_some() {
            wanted.map(str::to_owned)
        } else {
            let first = targets.first().map(|one| one.0.clone());
            wanted.map(str::to_owned).or(first)
        };
        let Some(target) = first else {
            let words = "Every connected machine has this project, or none is connected.";
            self.say_adding(Notice::info("No machine to add it to").text(words));
            return;
        };
        let targets = if then.is_some() {
            targets.into_iter().filter(|one| one.0 == target).collect()
        } else {
            targets
        };
        let Some((url, repository, key)) = repository(&main.view.shell, project) else {
            return;
        };
        let Some(source) = main
            .view
            .shell
            .projects
            .iter()
            .find(|one| one.id == project)
        else {
            return;
        };
        let identity = source.repository_identity.as_ref();
        let root = identity.and_then(|one| one.root_path.as_deref());
        let config = main.server_config().value();
        let listing = config["environment"]["capabilities"]["ignoredFileListing"] == true;
        let mut path = TextEdit::default();
        path.replace_text(folder(self, &target, &url));
        let form = Form {
            number,
            title: source.title.clone(),
            repository,
            key,
            cwd: source.workspace_root.clone(),
            subdirectory: add::subdirectory(root, &source.workspace_root),
            protocol: add::protocol(&url),
            url,
            targets,
            target,
            path,
            typed: false,
            files: (!listing).then(|| Ok(Listing::default())),
            selected: BTreeSet::new(),
            then,
            error: None,
        };
        let cwd = form.cwd.clone();
        let Some(main) = self.main_mut() else {
            return;
        };
        main.hide_project();
        main.close_move_question();
        main.handoff.add = Some(form);
        if !listing {
            return;
        }
        main.call(add::list_ignored(&cwd), move |main, answer| {
            let Some(form) = main.add_question(number) else {
                return;
            };
            let listed = answer
                .map_err(|refusal| refusal_words(&refusal))
                .and_then(|answer| {
                    Listing::read(&answer).ok_or("The files could not be listed.".to_owned())
                });
            if let Ok(listing) = &listed {
                let files = listing.files.iter();
                form.selected = files
                    .filter(|one| {
                        one.byte_length <= add::FILE_MAX_BYTES && add::copied_by_default(&one.path)
                    })
                    .take(add::FILES_MAX_COUNT)
                    .map(|one| one.path.clone())
                    .collect();
            }
            form.files = Some(listed);
        });
    }

    pub fn pick_add_target(&mut self, target: &str) {
        let Some(main) = self.main() else {
            return;
        };
        let Some(form) = &main.handoff.add else {
            return;
        };
        let offered = folder(self, target, &form.url);
        let Some(form) = self.main_mut().and_then(|main| main.handoff.add.as_mut()) else {
            return;
        };
        target.clone_into(&mut form.target);
        if !form.typed {
            form.path.replace_text(offered);
        }
    }

    /// The button of the question. `target` and `count` are what it named: a press that no
    /// longer fits the question does nothing.
    pub fn start_adding(&mut self, target: &str, count: usize) {
        let Some(source) = self.machines.current.clone() else {
            return;
        };
        let connected = self
            .machines
            .parked(target)
            .is_some_and(|there| matches!(there.view.connection, Connection::Connected { .. }));
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(form) = &mut main.handoff.add else {
            return;
        };
        if form.target != target || form.selected.len() != count || form.files.is_none() {
            return;
        }
        if let Some(Then::Card { item, .. }) = &form.then
            && main
                .handoff
                .cards
                .get(item)
                .is_some_and(|(_, held)| held.busy())
        {
            return;
        }
        let destination = form.path.text.trim().to_owned();
        if destination.is_empty() {
            form.error = Some("Choose a folder on the other machine.".to_owned());
            return;
        }
        if !connected {
            form.error = Some(format!("Not connected to {}.", form.label()));
            return;
        }
        let Some(form) = main.handoff.add.take() else {
            return;
        };
        let number = form.number;
        let job = Job {
            number,
            source,
            target: form.target.clone(),
            label: form.label().to_owned(),
            title: form.title.clone(),
            cwd: form.cwd.clone(),
            key: form.key.clone(),
            subdirectory: form.subdirectory.clone(),
            url: form.remote(),
            destination,
            stage: Stage::Reading,
            files: form
                .selected
                .iter()
                .map(|path| (path.clone(), None))
                .collect(),
            failed: Vec::new(),
            left: form.selected.len(),
            project: String::new(),
            folder: String::new(),
            then: form.then.clone(),
        };
        main.handoff.jobs.insert(number);
        if let Some(Then::Card { item, thread }) = &job.then {
            main.hold_card(item, thread, Some(Held::Adding));
        }
        // Read first, so that the copy is of the files as they are now.
        for (index, (path, _)) in job.files.iter().enumerate() {
            let call = add::read_file(&job.cwd, path);
            main.call(call, move |main, answer| {
                main.handoff.answers.push(Answer {
                    job: number,
                    index,
                    answer,
                });
            });
        }
        main.notify(Notice::info(format!(
            "Adding “{}” to {}…",
            job.title, job.label
        )));
        if let Some(there) = self.machines.parked_main(&job.target) {
            there.handoff.jobs.insert(number);
        }
        self.second.jobs.push(job);
        self.step_adding();
    }

    /// When the first clone that is off its list has had its time.
    #[must_use]
    pub fn adding_due(&self) -> Option<Millis> {
        let due = self.second.jobs.iter().filter_map(|job| match &job.stage {
            Stage::Cloning { gone, .. } => gone.map(|since| since + NAMING),
            _ => None,
        });
        due.min()
    }

    /// Takes each job as far as the answers and the clones' news allow. True when one moved.
    pub fn step_adding(&mut self) -> bool {
        let mut changed = false;
        for mut job in std::mem::take(&mut self.second.jobs) {
            loop {
                match self.step(&mut job) {
                    Step::Wait => {
                        self.second.jobs.push(job);
                        break;
                    }
                    Step::Again => changed = true,
                    Step::Over => {
                        changed = true;
                        break;
                    }
                }
            }
        }
        changed
    }

    fn answers(&mut self, environment_id: &str, job: u64) -> Option<Vec<Answer>> {
        let main = self.screen_of_mut(environment_id)?;
        // A server that was paired again has a new screen, which knows nothing of the job.
        if !main.handoff.jobs.contains(&job) {
            return None;
        }
        let all = std::mem::take(&mut main.handoff.answers);
        let (mine, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|one| one.job == job);
        main.handoff.answers = others;
        Some(mine)
    }

    fn say_adding(&mut self, notice: Notice) {
        if let Some(main) = self.main_mut() {
            main.notify(notice);
        }
    }

    /// The job ends without its project: what waited for it is told.
    fn give_up(&mut self, job: &Job, about: &str, words: &str) {
        self.say_adding(
            Notice::error(about.to_owned())
                .text(words.to_owned())
                .stays(),
        );
        if let Some(main) = self.screen_of_mut(&job.source) {
            main.handoff.jobs.remove(&job.number);
            if let Some(Then::Card { item, thread }) = &job.then {
                main.hold_card(item, thread, Some(Held::Failed(words.to_owned())));
            }
        }
    }

    fn step(&mut self, job: &mut Job) -> Step {
        let (Some(here), Some(there)) = (
            self.answers(&job.source, job.number),
            self.answers(&job.target, job.number),
        ) else {
            let about = format!("Lost track of adding “{}” to {}", job.title, job.label);
            self.give_up(job, &about, LOOK);
            return Step::Over;
        };
        let cloning = format!("Could not add “{}” to {}", job.title, job.label);
        match &mut job.stage {
            Stage::Reading => {
                for one in here {
                    job.left = job.left.saturating_sub(1);
                    let Some((path, text)) = job.files.get_mut(one.index) else {
                        continue;
                    };
                    let read = one
                        .answer
                        .map_err(|refusal| refusal_words(&refusal))
                        .and_then(|answer| add::contents(&answer).map_err(str::to_owned));
                    match read {
                        Ok(read) => *text = Some(read),
                        Err(why) => job.failed.push(format!("{path}: {why}")),
                    }
                }
                if job.left > 0 {
                    return Step::Wait;
                }
                self.start_clone(job)
            }
            Stage::Starting(earlier, connection) => {
                let Some(one) = there.into_iter().next() else {
                    return Step::Wait;
                };
                match one.answer {
                    Ok(answer) => {
                        let (Some(project), Some(folder)) =
                            (answer["projectId"].as_str(), answer["cwd"].as_str())
                        else {
                            self.give_up(job, &cloning, "The answer could not be read.");
                            return Step::Over;
                        };
                        project.clone_into(&mut job.project);
                        folder.clone_into(&mut job.folder);
                        job.stage = Stage::Cloning {
                            earlier: std::mem::take(earlier),
                            seen: false,
                            connection: *connection,
                            gone: None,
                        };
                        Step::Again
                    }
                    Err(refusal) => {
                        let words = if refusal.tag == NOT_REACHED && !refusal.never_sent() {
                            LOOK.to_owned()
                        } else {
                            refusal_words(&refusal)
                        };
                        self.give_up(job, &cloning, &words);
                        Step::Over
                    }
                }
            }
            Stage::Cloning { .. } => self.watch_clone(job, &cloning),
            Stage::Writing => {
                for one in there {
                    job.left = job.left.saturating_sub(1);
                    if let (Err(refusal), Some((path, _))) = (one.answer, job.files.get(one.index))
                    {
                        let why = refusal_words(&refusal);
                        job.failed.push(format!("{path}: {why}"));
                    }
                }
                if job.left > 0 {
                    return Step::Wait;
                }
                self.finish(job);
                Step::Over
            }
        }
    }

    /// The ask a job's move answers is no longer open: nothing more is done for it.
    fn withdrawn(&mut self, job: &Job) -> bool {
        let Some(Then::Card { item, .. }) = &job.then else {
            return false;
        };
        let source = self.screen_of_mut(&job.source);
        source.is_some_and(|main| main.card_closed(item))
    }

    fn start_clone(&mut self, job: &mut Job) -> Step {
        if self.withdrawn(job) {
            let about = format!("Did not add “{}” to {}", job.title, job.label);
            let words = "The request to move is no longer open. Nothing was cloned.";
            self.give_up(job, &about, words);
            return Step::Over;
        }
        let now = self.time();
        let number = job.number;
        let project = talia_native_client::new_id("project");
        let call = add::clone(
            &project,
            &job.title,
            now,
            &job.url,
            &job.destination,
            &job.subdirectory,
        );
        let Some(main) = self.screen_of_mut(&job.target) else {
            return Step::Over;
        };
        let earlier = { main.places.clones.iter() }
            .map(|one| (one.project_id.clone(), one.started_at.clone()))
            .collect();
        let connection = main.handoff.connections;
        main.call(call, move |main, answer| {
            main.handoff.answers.push(Answer {
                job: number,
                index: 0,
                answer,
            });
        });
        job.stage = Stage::Starting(earlier, connection);
        Step::Again
    }

    fn watch_clone(&mut self, job: &mut Job, about: &str) -> Step {
        let now = self.time();
        let Stage::Cloning {
            earlier,
            seen,
            connection,
            gone,
        } = &mut job.stage
        else {
            return Step::Wait;
        };
        let Some(main) = self.screen_of_mut(&job.target) else {
            return Step::Over;
        };
        let new = |one: &&ProjectClone| {
            one.project_id == job.project
                && !{ earlier.iter() }
                    .any(|(id, at)| *id == one.project_id && *at == one.started_at)
        };
        let Some(clone) = main.places.clones.iter().find(new) else {
            // A finished clone is listed only for a while: after a break its project says more.
            let again = main.handoff.connections;
            if again == *connection {
                if !*seen {
                    return Step::Wait;
                }
                self.give_up(job, about, "The clone was removed there.");
                return Step::Over;
            }
            let heard = main.handoff.clones_heard == again
                && matches!(main.view.connection, Connection::Connected { .. })
                && main.view.shell.loaded
                && !main.view.shell.copied;
            if !heard {
                // The time runs again once it can be asked; a wake in the past would spin.
                *gone = None;
                return Step::Wait;
            }
            let mut projects = main.view.shell.projects.iter();
            let project = projects.find(|one| one.id == job.project);
            let identity = project.and_then(|one| one.repository_identity.as_ref());
            // Any repository will not do: an empty folder can lie inside another one.
            if identity.is_some_and(|identity| identity.canonical_key == job.key) {
                self.write_files(job);
                return Step::Again;
            }
            let since = *gone.get_or_insert(now);
            if now - since < NAMING {
                return Step::Wait;
            }
            let words = "It is not known whether the clone finished. No files were copied. Look \
                         at that machine.";
            self.give_up(job, about, words);
            return Step::Over;
        };
        *seen = true;
        match clone.phase {
            Phase::Running => Step::Wait,
            Phase::Done => {
                self.write_files(job);
                Step::Again
            }
            Phase::Failed | Phase::Cancelled => {
                let why = clone.error.clone();
                let why = why.unwrap_or_else(|| "The clone was cancelled.".to_owned());
                let why = if job.files.is_empty() {
                    why
                } else {
                    format!("{why} No files were copied.")
                };
                self.give_up(job, about, &why);
                Step::Over
            }
        }
    }

    fn write_files(&mut self, job: &mut Job) {
        job.stage = Stage::Writing;
        job.left = 0;
        let number = job.number;
        // The project there is the folder of the clone that the source's is in the repository.
        let folder = if job.subdirectory.is_empty() {
            job.folder.clone()
        } else {
            format!("{}/{}", job.folder, job.subdirectory)
        };
        let calls: Vec<_> = { job.files.iter_mut().enumerate() }
            .filter_map(|(index, (path, text))| {
                let text = text.take()?;
                Some((index, add::write_file(&folder, path, &text)))
            })
            .collect();
        let Some(main) = self.screen_of_mut(&job.target) else {
            return;
        };
        for (index, call) in calls {
            job.left += 1;
            main.call(call, move |main, answer| {
                main.handoff.answers.push(Answer {
                    job: number,
                    index,
                    answer,
                });
            });
        }
    }

    fn finish(&mut self, job: &Job) {
        if let Some(main) = self.screen_of_mut(&job.target) {
            main.handoff.jobs.remove(&job.number);
        }
        // A move makes this copy read-only: not while the one there lacks a file.
        let stays = !job.failed.is_empty() && job.then.is_some();
        let count = job.failed.len();
        let files = if count == 1 { "file" } else { "files" };
        let mut words = job.failed.join("\n");
        if stays {
            words = format!(
                "The project is on {}, without these files. The thread stayed here.\n{words}",
                job.label
            );
        }
        if job.failed.is_empty() {
            let about = format!("Added “{}” to {}", job.title, job.label);
            self.say_adding(Notice::success(about));
        } else {
            let about = format!("Could not copy {count} {files} to {}", job.label);
            self.say_adding(Notice::error(about).text(words.clone()).stays());
        }
        let withdrawn = self.withdrawn(job);
        if withdrawn && !stays {
            let words = "The request to move is no longer open. The thread stayed here.";
            self.say_adding(Notice::info(words).stays());
        }
        let target = job.target.clone();
        let project = job.project.clone();
        let Some(main) = self.screen_of_mut(&job.source) else {
            return;
        };
        main.handoff.jobs.remove(&job.number);
        match &job.then {
            Some(Then::Move { thread }) if !stays => {
                main.move_to(thread, &target, &job.label, Some(&project));
            }
            Some(Then::Card { item, thread }) if withdrawn => {
                main.hold_card(item, thread, None);
            }
            Some(Then::Card { item, thread }) if !stays => {
                let call = handoff_request::start(thread, item, &target, Some(&project));
                main.answer_card(item, thread, call);
            }
            Some(Then::Card { item, thread }) => {
                // The list from before says the project is not there.
                main.each_pane(|pane| pane.retry_handoff(item));
                main.hold_card(item, thread, Some(Held::Failed(words)));
            }
            Some(Then::Move { .. }) | None => {}
        }
    }
}

enum Step {
    Wait,
    Again,
    Over,
}

#[cfg(test)]
mod tests {
    use talia_native_client::client::Action;
    use talia_native_client::handoff::Known;
    use talia_native_client::{Store, View};

    use super::*;
    use crate::app::Server;

    fn sent(main: &Main, method: &str) -> usize {
        let Server::Scripted(actions) = &main.server else {
            panic!("a scene has no server");
        };
        let calls = actions.iter();
        calls
            .filter(|one| matches!(one, Action::Call { call, .. } if call.method == method))
            .count()
    }

    /// A job that waits for the clone of a project that the other machine never lists.
    fn waiting(name: &str, then: Option<Then>) -> (App, Job) {
        let folder = std::env::temp_dir().join(name);
        let mut app = App::new(Store::new(folder), || 0);
        // The other machine's screen, put aside, then the thread with the agent's ask.
        crate::handoff_scenes::offered(&mut app, false);
        app.machines.current = Some("env-reef".into());
        app.park();
        app.machines.current = Some("env-desk".into());
        crate::handoff_request_scenes::asked(&mut app, false);
        let job = Job {
            number: 7,
            source: "env-desk".into(),
            target: "env-reef".into(),
            label: "Reef".into(),
            title: "Lighthouse".into(),
            cwd: "/here".into(),
            key: "example.test/lighthouse".into(),
            subdirectory: String::new(),
            url: String::new(),
            destination: String::new(),
            stage: Stage::Cloning {
                earlier: Vec::new(),
                seen: false,
                connection: 0,
                gone: None,
            },
            files: vec![(".env".into(), Some("KEY=1".into()))],
            failed: Vec::new(),
            left: 0,
            project: "gone".into(),
            folder: "/there".into(),
            then,
        };
        app.main_mut().expect("the screen").handoff.jobs.insert(7);
        let there = app.machines.parked_main("env-reef").expect("Reef");
        there.handoff.jobs.insert(7);
        (app, job)
    }

    fn card_job() -> Then {
        Then::Card {
            item: "waits".into(),
            thread: "t1".into(),
        }
    }

    fn held(main: &Main) -> Option<&Held> {
        main.handoff.cards.get("waits").map(|(_, held)| held)
    }

    #[test]
    fn a_move_stays_here_when_a_file_could_not_be_copied() {
        let (mut app, mut job) = waiting("talia-native-add-failed", Some(card_job()));
        job.failed.push(".env: no room".into());
        app.finish(&job);
        let main = app.main().expect("the screen");
        assert_eq!(sent(main, "threadHandoff.start"), 0);
        let Some(Held::Failed(why)) = held(main) else {
            panic!("{:?}", held(main));
        };
        assert!(why.contains("The thread stayed here."), "{why}");
        assert!(why.contains(".env: no room"), "{why}");
        let form = main.handoff_cards.form("waits").expect("the card");
        assert!(form.offered.is_none(), "the machines are asked again");
    }

    #[test]
    fn a_card_left_in_the_middle_of_a_clone_stays_busy_and_hears_how_it_ended() {
        let (mut app, job) = waiting("talia-native-add-left", Some(card_job()));
        let main = app.main_mut().expect("the screen");
        main.hold_card("waits", "t1", Some(Held::Adding));
        // Leaving a thread drops its forms; coming back makes them anew.
        main.handoff_cards.clear();
        main.keep_handoffs();
        main.move_thread("waits", &Known::default());
        main.decline_handoff("waits");
        assert_eq!(sent(main, "threadHandoff.start"), 0);
        assert_eq!(sent(main, "threadHandoff.cancel"), 0);
        main.handoff_cards.clear();
        app.give_up(&job, "Could not add it", "No room.");
        let main = app.main_mut().expect("the screen");
        main.keep_handoffs();
        assert_eq!(held(main), Some(&Held::Failed("No room.".into())));
        main.decline_handoff("waits");
        assert_eq!(sent(main, "threadHandoff.cancel"), 1);
    }

    #[test]
    fn an_ask_that_was_answered_meanwhile_gets_no_clone_and_no_move() {
        let then = Then::Card {
            item: "declined".into(),
            thread: "t1".into(),
        };
        let (mut app, mut job) = waiting("talia-native-add-closed", Some(then));
        app.finish(&job);
        assert!(matches!(app.start_clone(&mut job), Step::Over));
        let main = app.main().expect("the screen");
        assert_eq!(sent(main, "threadHandoff.start"), 0);
        let there = app.machines.parked_main("env-reef").expect("Reef");
        assert_eq!(sent(there, "projectClone.start"), 0);
    }

    #[test]
    fn a_clone_that_left_the_list_during_a_break_is_judged_by_its_project() {
        let (mut app, mut job) = waiting("talia-native-add-break", None);
        assert!(matches!(app.watch_clone(&mut job, "About"), Step::Wait));
        let there = app.machines.parked_main("env-reef").expect("Reef");
        there.handoff.connections = 1;
        // Its list of this connection has not come.
        assert!(matches!(app.watch_clone(&mut job, "About"), Step::Wait));
        let there = app.machines.parked_main("env-reef").expect("Reef");
        there.cloned(&[serde_json::json!([])]);
        let view: &View = &there.view;
        assert!(view.shell.loaded);
        // The project may not have said which repository it is yet.
        assert!(matches!(app.watch_clone(&mut job, "About"), Step::Wait));
        app.second.jobs.push(job);
        assert_eq!(app.adding_due(), Some(NAMING));
        let mut job = app.second.jobs.pop().expect("the job");
        // Another break: nothing to wake for until it can be asked again.
        let there = app.machines.parked_main("env-reef").expect("Reef");
        there.handoff.connections = 2;
        app.second.jobs.push(job);
        app.step_adding();
        assert_eq!(app.adding_due(), None);
        let there = app.machines.parked_main("env-reef").expect("Reef");
        there.cloned(&[serde_json::json!([])]);
        app.step_adding();
        assert_eq!(app.adding_due(), Some(NAMING));
        job = app.second.jobs.pop().expect("the job");
        app.clock = || NAMING;
        assert!(matches!(app.watch_clone(&mut job, "About"), Step::Over));
    }
}
