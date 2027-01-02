//! What the message field suggests: which list is open, what is in it, and what choosing does.

use crate::app::notices::Notice;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use super::settings_chat;

use rune::{Image, Key, KeyEvent, Pixels, TextEdit, Tx};
use serde_json::Value;
use talia_native_client::attached::{Decoded, Source};
use talia_native_client::forks::aside;
use talia_native_client::handoff;
use talia_native_client::palette;
use talia_native_client::places::actions::Offered;
use talia_native_client::places::clones::ProjectClone;
use talia_native_client::places::files::{self, File, Kind as FileKind, LARGEST_FILE, Upload};
use talia_native_client::places::projects::{self, Folder};
use talia_native_client::places::pulls;
use talia_native_client::places::{
    self, Abilities, Found, Kind, Machine, Mention, Offer, Pick, Project, Row, Skill, Trigger,
    detect, trigger,
};
use talia_native_client::pull_list;
use talia_native_client::send::{MOST_PICTURES, Picture};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread::Kind as ItemKind;
use talia_native_client::thread_menu;
use talia_native_client::time::Millis;
use talia_native_client::{Call, Refusal};

use super::adding::Then;
use super::answer_files::Sent;
use super::attached_words;
use super::conversation::decode;
use super::moving;
use super::{Main, PaneId};
use crate::composer::FIELD;
use crate::field::Menu;
use crate::{model_picker_view, pane_view};

/// How long the linked machines' names are taken as they were read.
const NAMES_LAST: Millis = 10_000;

/// How long a project's pull requests are taken as they were listed.
const LIST_LASTS: Millis = 30_000;

/// How long a folder's commands and skills are taken as they were read.
const SCAN_LASTS: Millis = 5 * 60_000;

#[derive(Default)]
pub struct State {
    pub(crate) mentions: Mentions,
    attached: Attaching,
    /// The dialog that adds a project, while it is open.
    pub adding: Option<Adding>,
    /// The sidebar's menu of projects is open.
    pub menu: bool,
    pub editing: Option<super::project::Editing>,
    /// The folder whose `t3.json` was read, and what it offers.
    pub(crate) offered: (String, Vec<Offered>),
    /// That file cannot be read.
    pub(crate) offered_invalid: bool,
    /// How many actions were run, by which each run is known again.
    pub(crate) runs: u64,
    /// The address to open once the command of this run is in its terminal: the run's number, the
    /// thread and the address as its row showed it.
    pub(crate) preview_after: Option<(u64, String, String)>,
    /// A server is being stopped.
    pub(crate) stopping: bool,
    /// A changed list of actions is on its way to the server: a second change would be made from
    /// the list it replaces.
    pub(crate) saving_actions: bool,
    /// How many forms for an action were opened.
    pub(crate) action_forms: u64,
    /// The clones the server knows of.
    pub(crate) clones: Vec<ProjectClone>,
    /// A project that was added and whose new thread opens once the list has it.
    pub(super) added: Option<String>,
    /// The project is being added from the screen of another server: the window has to come here
    /// before its thread opens.
    pub(super) elsewhere: bool,
    /// The machine was chosen, so "Back" leads to that choice.
    pub(crate) chosen: bool,
    /// "Add project" was opened by a part that knows of no other server.
    pub(super) machine_unasked: bool,
}

/// What is said of a file whose upload is gone and cannot be made again.
pub(super) const EXPIRED: &str = "Uploaded file expired. Remove it and attach it again.";

impl State {
    /// The attached files of a screen this one takes the place of. What was still on its way to
    /// the server is not any more.
    pub(super) fn take_over(&mut self, old: Self) {
        self.attached = old.attached;
        let files = self.attached.files.values_mut().flatten();
        for file in files.filter(|file| file.upload == Upload::UnderWay) {
            file.upload = Upload::Failed("Upload failed.".to_owned());
        }
    }
}

struct Thumbnail {
    of: Arc<[u8]>,
    /// It was tried to draw it.
    tried: bool,
    /// None for one that cannot be drawn.
    still: Option<Pixels>,
    moving: Option<Image>,
}

/// The files and thumbnails of the messages being written.
#[derive(Default)]
struct Attaching {
    /// Files that are not pictures, by thread.
    files: HashMap<String, Vec<File>>,
    /// Small forms of the attached pictures, by their bytes.
    thumbnails: Vec<Thumbnail>,
    tags: u64,
    /// What went with answers that the server has not taken yet, by request.
    sent: HashMap<String, Sent>,
}

impl Attaching {
    fn file(&mut self, thread: &str, tag: u64) -> Option<&mut File> {
        let files = self.files.get_mut(thread)?;
        files.iter_mut().find(|file| file.tag == tag)
    }
}

#[derive(Default)]
pub(crate) struct Mentions {
    /// The trigger whose list is open, and the thread it was typed in.
    open: Option<Trigger>,
    thread: Option<String>,
    /// That is a side chat, or another thread read beside this one; none for the message field.
    beside: Option<String>,
    /// The pane the field is in.
    pane: Option<PaneId>,
    /// What is known of each field, by its thread, and whether it is one beside another.
    fields: HashMap<(String, bool), Looked>,
    rows: Vec<Row>,
    /// Counts the changes of `rows`: what draws them brings the chosen one into sight then.
    version: u64,
    /// The row the keys are on, if it was moved.
    highlighted: Option<String>,
    /// The machines this device is paired with, and those the server links: ids and names.
    pub(crate) paired: Vec<(String, String)>,
    /// The threads of the other servers this device is connected to, by environment.
    pub(crate) elsewhere: Vec<(String, Vec<Arc<ThreadRow>>)>,
    linked: Vec<(String, String)>,
    linked_asked: Option<Millis>,
    /// What the last search found: of which folder, for which words.
    found: (String, String, Vec<Found>),
    searching: bool,
    /// The project's pull requests as they were last listed.
    listed: Option<Listed>,
    listing: bool,
    /// The one looked up by its number: of which project, and none where there is no such one.
    exact: Option<(String, u64, Option<pull_list::Entry>)>,
    looking: bool,
    /// When the field was last typed in, by which threads are ranked.
    now: Millis,
    /// By provider and folder.
    scans: HashMap<(String, String), Scan>,
}

/// A field as it was last looked at.
#[derive(Default)]
struct Looked {
    /// Escape closed the list of this one.
    dismissed: Option<(Kind, usize)>,
    /// Its text: the caret moving alone opens nothing.
    seen: String,
}

struct Listed {
    project: String,
    /// What the forge was asked to search for.
    words: Option<String>,
    asked: Millis,
    /// None where it could not be read.
    listing: Option<pull_list::Listing>,
}

impl Listed {
    fn of(&self, project: &str, words: Option<&str>) -> bool {
        self.project == project && self.words.as_deref() == words
    }
}

struct Scan {
    asked: Millis,
    under_way: bool,
    /// There was no answer, so it is asked again after the next letter and with the next
    /// connection.
    failed: bool,
    /// What the provider offers in the folder, by the last answer.
    offers: Option<Abilities>,
}

/// The open list, as it is drawn.
pub struct Suggestions<'a> {
    pub kind: Kind,
    pub rows: &'a [Row],
    pub active: usize,
    /// Another one whenever the rows are.
    pub version: u64,
    /// An answer is under way, so an empty list is not the last word.
    pub loading: bool,
    /// What an empty list says once nothing is under way.
    pub empty: String,
}

impl Mentions {
    /// What is known of the field that was typed in last.
    fn looked(&mut self) -> &mut Looked {
        let of = (
            self.thread.clone().unwrap_or_default(),
            self.beside.is_some(),
        );
        self.fields.entry(of).or_default()
    }
}

impl Main {
    /// The field the lists are for.
    fn listed_field(&self) -> Option<&TextEdit> {
        match &self.places.mentions.beside {
            Some(side) => self.side_chat(side).map(|chat| &chat.field),
            None => Some(&self.draft),
        }
    }

    /// The thread that is written to in it.
    fn listed_row(&self) -> Option<&ThreadRow> {
        match &self.places.mentions.beside {
            Some(side) => self.view.shell.thread(side).map(|row| &**row),
            None => self.thread_row(),
        }
    }

    /// The text of the field changed, or its caret moved.
    pub fn typed(&mut self, now: Millis) {
        self.typed_in(None, now);
    }

    /// The same for the message field, or for that of the side chat `side`.
    pub(crate) fn typed_in(&mut self, side: Option<&str>, now: Millis) {
        let thread = side.or(self.thread_id()).map(str::to_owned);
        let of = (thread.clone().unwrap_or_default(), side.is_some());
        let (beside, pane) = (side.map(str::to_owned), Some(self.pane()));
        let mentions = &mut self.places.mentions;
        if mentions.thread != thread || mentions.beside != beside || mentions.pane != pane {
            // The list of another field.
            mentions.open = None;
            mentions.highlighted = None;
        }
        (mentions.thread, mentions.beside, mentions.pane) = (thread, beside, pane);
        let Some(field) = self.listed_field() else {
            return;
        };
        let text = field.text.to_string();
        let candidate = detect(&text, field.focus);
        let key = candidate.as_ref().map(|one| (one.kind, one.start));
        // An answer of the user to a question is taken as it is written.
        let answering = match side {
            Some(side) => self.side_asked(side).is_some(),
            None => false,
        };
        let mentions = &mut self.places.mentions;
        let looked = mentions.fields.entry(of).or_default();
        let edited = looked.seen != text;
        // Words became one letter: they were sent or taken away, and a trigger at their place is a
        // new one.
        let anew = text.chars().count() == 1 && looked.seen.chars().count() > 2;
        looked.seen = text;
        if anew || key.is_none() || key != looked.dismissed {
            looked.dismissed = None;
        }
        let dismissed = looked.dismissed.is_some();
        let open_key = mentions.open.as_ref().map(|one| (one.kind, one.start));
        let next = if dismissed || answering {
            None
        } else if edited || open_key == key {
            candidate
        } else {
            None
        };
        let words = |one: &Trigger| (one.kind, one.query.clone());
        if next.as_ref().map(words) != mentions.open.as_ref().map(words) {
            mentions.highlighted = None;
        }
        if next.is_none() {
            mentions.rows.clear();
        }
        mentions.open = next;
        mentions.now = now;
        self.fetch(now);
        self.list();
    }

    /// An answer came, perhaps in another pane: the open list asks for what it still needs, and
    /// its rows are made again.
    fn follow_open(&mut self) {
        if let Some(pane) = self.places.mentions.pane {
            self.in_pane(pane, |main| {
                let mentions = &main.places.mentions;
                if mentions.beside.is_none() && mentions.thread.as_deref() != main.thread_id() {
                    // Another thread is there by now, with words of its own.
                    let mentions = &mut main.places.mentions;
                    mentions.open = None;
                    mentions.rows.clear();
                    return;
                }
                main.fetch(0);
                main.list();
            });
        }
    }

    /// Asks for what the open list needs and does not have.
    fn fetch(&mut self, now: Millis) {
        let Some(open) = &self.places.mentions.open else {
            return;
        };
        if open.kind == Kind::Pull {
            self.fetch_pulls();
            return;
        }
        // `@` offers the linked machines and their threads.
        if open.kind == Kind::Path {
            self.fetch_linked(now);
        }
        let Some(open) = &self.places.mentions.open else {
            return;
        };
        let Some((cwd, instance)) = self.listed_row().and_then(|row| self.scanned_for(row)) else {
            return;
        };
        if open.kind == Kind::Path {
            let query = open.query.trim().to_owned();
            let mentions = &mut self.places.mentions;
            let have = mentions.found.0 == cwd && mentions.found.1 == query;
            // One search at a time: the next one goes when this answer is here.
            if have || mentions.searching {
                return;
            }
            mentions.searching = true;
            let (method, payload) = places::search(&cwd, &query);
            self.call(Call::read(method, payload), move |main, answer| {
                main.searched(cwd, query, answer);
            });
            return;
        }
        // Zero is what an answer passes: the letter before it has asked already.
        if now != 0 {
            self.scan_folder((instance, cwd), now);
        }
    }

    /// The thread's folder and the provider its next turn goes to.
    fn scanned_for(&self, row: &ThreadRow) -> Option<(String, String)> {
        let model = self.selection_of(row);
        let cwd = Some(row.cwd.clone()).filter(|cwd| !cwd.is_empty())?;
        Some((cwd, model.instance_id.clone()))
    }

    /// A sent message names what may be a skill of the thread's folder, so the folder's list is
    /// asked for, as the web app asks when it opens a thread. `beside` is the side chat it is in.
    pub(crate) fn want_skills(&mut self, beside: Option<&str>, now: Millis) {
        let row = self.row_or_beside(beside);
        if let Some((cwd, instance)) = row.and_then(|row| self.scanned_for(row)) {
            self.scan_folder((instance, cwd), now);
        }
    }

    /// The server is there again: the folders it was asked to look into while it was not are asked
    /// for now.
    pub(super) fn scan_unanswered(&mut self) {
        let scans = self.places.mentions.scans.iter();
        let failed: Vec<_> = scans
            .filter(|(_, scan)| scan.failed)
            .map(|(key, _)| key.clone())
            .collect();
        let now = self.ways.now;
        for key in failed {
            self.scan_folder(key, now);
        }
    }

    fn scan_folder(&mut self, key: (String, String), now: Millis) {
        let scans = &mut self.places.mentions.scans;
        let old = scans.get(&key);
        let lasts = |one: &Scan| !one.failed && now - one.asked < SCAN_LASTS;
        if old.is_some_and(|one| one.under_way || lasts(one)) {
            return;
        }
        let offers = scans.remove(&key).and_then(|one| one.offers);
        scans.insert(
            key.clone(),
            Scan {
                asked: now,
                under_way: true,
                failed: false,
                offers,
            },
        );
        let (method, payload) = places::scan(&key.0, &key.1);
        self.call(Call::read(method, payload), move |main, answer| {
            main.scanned(key, answer);
        });
    }

    /// The project of the thread that is written to, and its repository as its forge names it: none
    /// where its pull requests cannot be listed.
    fn pull_scope(&self) -> Option<(String, String)> {
        let row = self.listed_row()?;
        let mut projects = self.view.shell.projects.iter();
        let project = projects.find(|one| one.id == row.project_id)?;
        let repository = pulls::repository(project.repository_identity.as_ref()?)?;
        Some((project.id.clone(), repository))
    }

    /// Asks for the project's pull requests, and for the one of a number that is not among the
    /// recent ones. One request of each at a time: the next goes when its answer is here.
    fn fetch_pulls(&mut self) {
        let Some((project, repository)) = self.pull_scope() else {
            return;
        };
        let mentions = &mut self.places.mentions;
        let Some(query) = mentions.open.as_ref().map(|one| one.query.clone()) else {
            return;
        };
        let now = mentions.now;
        let words = pulls::words(&query).map(str::to_owned);
        let fresh = mentions.listed.as_ref().is_some_and(|held| {
            held.of(&project, words.as_deref()) && now - held.asked < LIST_LASTS
        });
        if !fresh && !mentions.listing {
            mentions.listing = true;
            let call = pulls::list(&project, words.as_deref());
            let project = project.clone();
            self.call(call, move |main, answer| {
                let mentions = &mut main.places.mentions;
                mentions.listing = false;
                let listing = answer.ok().and_then(|one| serde_json::from_value(one).ok());
                mentions.listed = Some(Listed {
                    project,
                    words,
                    asked: now,
                    listing,
                });
                main.follow_open();
            });
        }
        let mentions = &mut self.places.mentions;
        let Some(number) = pulls::number(&query) else {
            return;
        };
        let recent = mentions
            .listed
            .as_ref()
            .filter(|held| held.of(&project, None))
            .and_then(|held| held.listing.as_ref());
        let listed = recent.is_none_or(|one| pulls::holds(one, &project, &repository, number));
        let asked = mentions
            .exact
            .as_ref()
            .is_some_and(|(of, one, _)| *of == project && *one == number);
        if listed || asked || mentions.looking {
            return;
        }
        mentions.looking = true;
        let call = pulls::detail(&project, &repository, number);
        self.call(call, move |main, answer| {
            let mentions = &mut main.places.mentions;
            mentions.looking = false;
            let found = answer.ok().and_then(|one| pulls::detailed(&one));
            mentions.exact = Some((project, number, found));
            main.follow_open();
        });
    }

    /// The names of the linked machines, when what is held is old or there is none.
    fn fetch_linked(&mut self, now: Millis) {
        let asked = self.places.mentions.linked_asked;
        // Zero is what an answer's own fetch passes: it asks for nothing new.
        if now == 0 || !self.links_offered() || asked.is_some_and(|asked| now - asked < NAMES_LAST)
        {
            return;
        }
        self.places.mentions.linked_asked = Some(now);
        self.call(handoff::linked_names(), |main, answer| {
            if let Ok(answer) = answer {
                main.places.mentions.linked = handoff::names(&answer);
                main.follow_open();
            }
        });
    }

    fn searched(&mut self, cwd: String, query: String, answer: Result<Value, Refusal>) {
        let mentions = &mut self.places.mentions;
        mentions.searching = false;
        // A search that failed found nothing; it is asked again after the next letter.
        let found = answer
            .map(|answer| places::found(&answer))
            .unwrap_or_default();
        mentions.found = (cwd, query, found);
        self.follow_open();
    }

    fn scanned(&mut self, key: (String, String), answer: Result<Value, Refusal>) {
        let mut learned = false;
        if let Some(scan) = self.places.mentions.scans.get_mut(&key) {
            scan.under_way = false;
            scan.failed = answer.is_err();
            if let Ok(answer) = answer {
                let offers = places::scanned(&answer, &key.0, &key.1);
                learned = scan.offers != offers;
                scan.offers = offers;
            }
        }
        // A `$skill` that was written before the provider's skills were known.
        self.each_pane(Self::chips_for_links);
        if let Some(side) = self.places.mentions.beside.clone() {
            self.chips_in_side(&side, false);
        }
        self.follow_open();
        // And one that stands in the conversation.
        if learned {
            // The side chats on the screen, also where the pane that asked has no conversation.
            self.refold_side();
            self.each_pane(Self::refold);
        }
    }

    /// Makes the rows of the open list again.
    fn list(&mut self) {
        let rows = self.rows_now().unwrap_or_default();
        let mentions = &mut self.places.mentions;
        mentions.version += u64::from(mentions.rows != rows);
        mentions.rows = rows;
    }

    fn rows_now(&self) -> Option<Vec<Row>> {
        let mentions = &self.places.mentions;
        let open = mentions.open.as_ref()?;
        let side = mentions.beside.as_deref();
        let (thread, field) = (self.listed_row()?, self.listed_field()?);
        let none = Abilities::default();
        let abilities = self.offered_to(thread).unwrap_or(&none);
        let provider = (self.catalog()).provider(&self.selection_of(thread).instance_id);
        let projects: Vec<Project<'_>> = self
            .view
            .shell
            .projects
            .iter()
            .filter(|project| !project.archived && !self.is_scratch(project))
            .map(|project| Project {
                title: &project.title,
                root: &project.workspace_root,
            })
            .collect();
        let found = &mentions.found;
        let said = match side {
            Some(side) => self.side_written(side),
            None => self.thread().is_some_and(|thread| {
                let mut items = thread.items.iter();
                items.any(|item| matches!(item.kind, ItemKind::User { .. }))
            }),
        };
        // The words can be others than those the trigger was found in.
        let after = field.text.get(open.end..).unwrap_or_default();
        let alone = after.trim().is_empty() && self.pictures_for(&thread.id).is_empty();
        // Those of a linked machine are offered only while this server offers its links.
        let offers = self.links_offered();
        let linked: Vec<(&str, &[Arc<ThreadRow>])> = (mentions.linked.iter())
            .filter(|_| offers)
            .filter_map(|(id, _)| mentions.elsewhere.iter().find(|(there, _)| there == id))
            .map(|(id, threads)| (id.as_str(), threads.as_slice()))
            .collect();
        // What this device calls a machine goes before what the link calls it.
        let called = |environment: &str| {
            let mut names = mentions.paired.iter().chain(&mentions.linked);
            let found = names.find(|(id, _)| id == environment);
            found.map_or("", |(_, name)| name.as_str())
        };
        let others = match open.kind {
            Kind::Path => palette::mentioned(
                open.query.trim(),
                mentions.now,
                &self.view.shell.threads,
                &linked,
                &thread.id,
            ),
            Kind::Pull | Kind::Slash | Kind::Skill => Vec::new(),
        };
        let scope = (open.kind == Kind::Pull)
            .then(|| self.pull_scope())
            .flatten();
        let offered = scope
            .as_ref()
            .map_or_else(Vec::new, |(project, repository)| {
                let words = pulls::words(&open.query);
                let held = mentions
                    .listed
                    .as_ref()
                    .filter(|held| held.of(project, words));
                let exact = mentions.exact.as_ref();
                let exact = exact.filter(|(of, ..)| of == project);
                let linked = pulls::linked(&thread.pulls, project);
                let of = pulls::Of {
                    project,
                    repository,
                    query: &open.query,
                };
                pulls::matching(
                    held.and_then(|held| held.listing.as_ref()),
                    exact.and_then(|(_, _, found)| found.as_ref()),
                    &linked,
                    of,
                )
            });
        let threads: Vec<Mention<'_>> = others
            .into_iter()
            .map(|(environment, other)| Mention {
                id: &other.id,
                title: &other.title,
                machine: environment.map(|environment| (environment, called(environment))),
                // Of the listed ones only the thread's own side chats are such.
                own_side_chat: environment.is_none() && other.kin.side_chat,
            })
            .collect();
        let machines: Vec<Machine<'_>> = match open.kind {
            Kind::Path if self.links_offered() => palette::machines_named(
                &open.query,
                &self.quotes.environment,
                &mentions.paired,
                &mentions.linked,
            )
            .into_iter()
            .map(|(id, label)| Machine { id, label })
            .collect(),
            _ => Vec::new(),
        };
        let models = match open.kind {
            Kind::Path => self.catalog().list.mentioned(&open.query),
            _ => Vec::new(),
        };
        // What acts on the open thread or its field is offered in that field alone.
        let own = side.is_none();
        let offer = Offer {
            abilities,
            driver: provider.map_or("", |one| one.provided.driver.as_str()),
            at_start: trigger::at_prompt_start(&field.text, open),
            compact: said && alone,
            hide_clear: if own {
                self.fresh_offered()
            } else {
                said && self.can_start_fresh()
            },
            clear: own
                && self.fresh_offered()
                && self.approvals().next().is_none()
                && self.question().is_none()
                && self.editing_queued().is_none(),
            fork: own && alone && self.latest_fork().is_some(),
            limits: own && self.limits_offered(),
            side: own.then(|| self.side_commands()).flatten(),
            skills_in_slash: self.device().on("showSkillsInSlashMenu"),
            secret: own && self.can_store_keys(),
            models: &models,
            projects: &projects,
            // What another folder's search found is not offered.
            found: if found.0 == thread.cwd { &found.2 } else { &[] },
            threads: &threads,
            machines: &machines,
            pulls: &offered,
            repository: scope.as_ref().map_or("", |(_, repository)| repository),
        };
        let mut rows = places::rows(open, &offer);
        // A side chat cannot start another, whoever offers it.
        let starts =
            |row: &Row| matches!(&row.pick, Pick::Command(name) if name == "side" || name == "btw");
        rows.retain(|row| own || !starts(row));
        Some(rows)
    }

    /// A skill of the thread's provider, in its folder.
    #[must_use]
    pub fn skill_named(&self, name: &str) -> Option<&Skill> {
        self.skill_of(self.thread_row()?, name)
    }

    /// The same for another thread, such as a side chat.
    pub(crate) fn skill_of(&self, thread: &ThreadRow, name: &str) -> Option<&Skill> {
        let skills = &self.offered_to(thread)?.skills;
        skills.iter().find(|skill| skill.name == name)
    }

    /// The commands and skills of the thread's provider in the thread's folder, and until the
    /// server has looked into that those it has everywhere.
    fn offered_to(&self, thread: &ThreadRow) -> Option<&Abilities> {
        let instance = &self.selection_of(thread).instance_id;
        let scan = (self.places.mentions.scans).get(&(instance.clone(), thread.cwd.clone()));
        scan.and_then(|scan| scan.offers.as_ref()).or_else(|| {
            let provider = self.catalog().provider(instance)?;
            Some(provider.provided.in_folder(&thread.cwd).0)
        })
    }

    /// The side chat `beside` that something is in, else the open thread.
    pub(crate) fn row_or_beside(&self, beside: Option<&str>) -> Option<&ThreadRow> {
        let side = beside.and_then(|side| self.view.shell.thread(side));
        side.map(|row| &**row).or_else(|| self.thread_row())
    }

    /// The open list of the message field: only while that has the keyboard and still holds its
    /// trigger.
    #[must_use]
    pub fn suggestions(&self) -> Option<Suggestions<'_>> {
        self.suggestions_in(None)
    }

    /// The same of the field of the side chat `side` in this pane.
    #[must_use]
    pub(crate) fn suggestions_in(&self, side: Option<&str>) -> Option<Suggestions<'_>> {
        let mentions = &self.places.mentions;
        let open = mentions.open.as_ref()?;
        if mentions.beside.as_deref() != side
            || mentions.pane != Some(self.pane())
            || mentions.thread.as_deref() != side.or(self.thread_id())
        {
            return None;
        }
        let field = self.listed_field()?;
        let now = detect(&field.text, field.focus)?;
        if !field.focused || (now.kind, now.start) != (open.kind, open.start) {
            return None;
        }
        let cwd = self.listed_row().map_or("", |row| row.cwd.as_str());
        let loading = match open.kind {
            Kind::Path => {
                mentions.searching
                    || mentions.found.0 != cwd
                    || mentions.found.1 != open.query.trim()
            }
            Kind::Slash | Kind::Skill => mentions.scans.values().any(|scan| scan.under_way),
            Kind::Pull => self.pull_scope().is_some_and(|(project, _)| {
                let words = pulls::words(&open.query);
                let held = mentions.listed.as_ref();
                !held.is_some_and(|held| held.of(&project, words)) || mentions.looking
            }),
        };
        let empty = match open.kind {
            Kind::Path if open.query.trim().is_empty() => "Type to search files and folders.",
            Kind::Path => "No matching files or folders.",
            Kind::Skill => "No skills found. Try / to browse provider commands.",
            Kind::Slash => "No matching command.",
            Kind::Pull => "",
        };
        let empty = if open.kind == Kind::Pull {
            self.no_pulls(&open.query)
        } else {
            empty.to_owned()
        };
        let rows = &mentions.rows;
        let highlighted = mentions.highlighted.as_ref();
        let active = highlighted.and_then(|id| rows.iter().position(|row| row.id == *id));
        Some(Suggestions {
            kind: open.kind,
            rows,
            active: active.unwrap_or(0),
            version: mentions.version,
            loading,
            empty,
        })
    }

    /// What an empty `#` list says.
    fn no_pulls(&self, query: &str) -> String {
        let Some((project, _)) = self.pull_scope() else {
            return "Pull requests are not available for this project.".to_owned();
        };
        let held = self.places.mentions.listed.as_ref();
        let failed = held
            .filter(|held| held.project == project)
            .is_some_and(|held| {
                let failed = |listing: &pull_list::Listing| {
                    listing.errors.iter().any(|one| one.project_id == project)
                };
                held.listing.as_ref().is_none_or(failed)
            });
        if failed {
            "Pull requests could not be read for this project.".to_owned()
        } else if query.is_empty() {
            "No pull requests found in this repository.".to_owned()
        } else {
            format!("No pull request matches {query}.")
        }
    }

    /// The keys an open list takes from the message field, or that of the side chat `side`. True
    /// when it took this one.
    pub fn suggestion_key(&mut self, side: Option<&str>, event: &KeyEvent, tx: &mut Tx) -> bool {
        let mods = event.mods;
        if mods.cmd || mods.alt || mods.shift {
            return false;
        }
        let Some(shown) = self.suggestions_in(side) else {
            return false;
        };
        let (count, active) = (shown.rows.len(), shown.active);
        match event.key {
            Key::Escape => {
                self.dismiss_suggestions();
                true
            }
            Key::Down | Key::Up if count > 0 => {
                let step = if event.key == Key::Down { 1 } else { count - 1 };
                let next = (active + step) % count;
                let mentions = &mut self.places.mentions;
                mentions.highlighted = mentions.rows.get(next).map(|row| row.id.clone());
                true
            }
            Key::Enter | Key::Tab if count > 0 => {
                let id = self
                    .places
                    .mentions
                    .rows
                    .get(active)
                    .map(|row| row.id.clone());
                if let Some(id) = id {
                    self.choose_suggestion(&id, tx);
                }
                true
            }
            _ => false,
        }
    }

    /// Whether the text field with the caret writes something with Tab: a row of its open list, or
    /// the suggested prompt.
    pub(crate) fn field_takes_tab(&self, back: bool) -> bool {
        let field = self.help_focused_field();
        let help = field.and_then(|field| self.help_list(field));
        let listed = self.suggestions_in(self.places.mentions.beside.as_deref());
        let listed = listed.is_some_and(|list| !list.rows.is_empty())
            || help.is_some_and(|list| !list.rows.is_empty());
        let offered = self.draft.focused && self.prompt_suggestion().is_some();
        !back && (listed || offered)
    }

    pub fn dismiss_suggestions(&mut self) {
        let mentions = &mut self.places.mentions;
        let dismissed = mentions.open.take().map(|one| (one.kind, one.start));
        mentions.looked().dismissed = dismissed;
        mentions.rows.clear();
    }

    /// The app wrote the message itself: nothing in it is being typed.
    pub(super) fn close_suggestions(&mut self) {
        let seen = self.draft.text.to_string();
        let thread = self.thread_id().unwrap_or_default().to_owned();
        let mentions = &mut self.places.mentions;
        let dismissed = None;
        let looked = Looked { dismissed, seen };
        mentions.fields.insert((thread, false), looked);
        mentions.open = None;
        mentions.rows.clear();
    }

    /// Writes what the row stands for into the field.
    pub fn choose_suggestion(&mut self, id: &str, tx: &mut Tx) {
        let mentions = &self.places.mentions;
        let Some(row) = mentions.rows.iter().find(|row| row.id == id) else {
            return;
        };
        let pick = row.pick.clone();
        let side = mentions.beside.clone();
        // One that cannot be used says why, and stays.
        if side.is_none() && self.side_barred(&pick) {
            return;
        }
        let Some(field) = self.listed_field() else {
            return;
        };
        let Some(now) = detect(&field.text, field.focus) else {
            return;
        };
        let (text, caret) = places::apply(&field.text, &now, &pick);
        // A file that answered other words than those in the field now is not written.
        if matches!(pick, Pick::Path(_))
            && row_is_found(row)
            && mentions.found.1 != now.query.trim()
        {
            return;
        }
        if let Pick::Machine { id, label } = &pick {
            // Its record is kept like a terminal's, so that it stays with the draft.
            self.keep_records(vec![aside::machine(id, label).1]);
        }
        if let Pick::Thread {
            id,
            title,
            environment: Some(environment),
        } = &pick
        {
            // A thread of this server is found when the message is sent.
            self.keep_records(vec![aside::thread(environment, id, title)]);
        }
        if let Pick::Pull(pull) = &pick {
            self.keep_records(vec![pulls::chip(pull).1]);
        }
        let field = match &side {
            Some(side) => self.side_field(side),
            None => Some(&mut self.draft),
        };
        let Some(field) = field else {
            return;
        };
        // Only the word changes: the chips beside it stay.
        let after = text.len() - caret;
        let end = field.text.len() - after;
        field.set_selection(now.start, end);
        field.insert(&text[now.start..caret]);
        match &side {
            Some(side) => self.chips_in_side(side, false),
            None => self.chips_for_links(),
        }
        let seen = { self.listed_field() }.map(|field| field.text.to_string());
        let seen = seen.unwrap_or_default();
        let mentions = &mut self.places.mentions;
        mentions.looked().seen = seen;
        mentions.open = None;
        mentions.highlighted = None;
        mentions.rows.clear();
        if pick == Pick::Fork {
            self.fork_latest();
        }
        if pick == Pick::Clear {
            self.arm_fresh();
        }
        if pick == Pick::Limits {
            self.open_limits_panel();
        }
        if pick == Pick::Model && !self.config_to_come() {
            if self.menu() != Some(Menu::Model) || self.menu_of() != side.as_deref() {
                self.open_menu_of(side.as_deref(), Menu::Model);
            }
            pane_view::focus(self, tx, model_picker_view::SEARCH);
        } else if pick == Pick::Secret {
            // The key goes where "/secret" was typed.
            self.open_add_secret(Some(now.start));
        } else if let Some(side) = side {
            pane_view::focus_now(self, tx, &format!("side-field-{side}"), false);
        } else {
            pane_view::focus_now(self, tx, FIELD, false);
        }
    }
}

/// A row of the search, not a project.
fn row_is_found(row: &Row) -> bool {
    row.id.starts_with("path:")
}

/// The longer side of a thumbnail: twice the tile's, so that a wide picture stays sharp.
const THUMBNAIL: u32 = 256;

fn small(file: &[u8]) -> Option<Decoded> {
    decode(file, THUMBNAIL, THUMBNAIL)
}

const TOO_MANY: &str = "You can attach up to 100 files per message.";

fn too_large(name: &str, most: u64) -> String {
    let most = most / (1024 * 1024);
    format!("'{name}' exceeds the {most} MB attachment limit.")
}

/// Attaching.
impl Main {
    /// The files that are not pictures, of the message being written.
    #[must_use]
    pub fn files(&self) -> &[File] {
        self.thread_id().map_or(&[], |id| self.files_for(id))
    }

    #[must_use]
    pub fn files_for(&self, thread: &str) -> &[File] {
        let files = self.places.attached.files.get(thread);
        files.map_or(&[], Vec::as_slice)
    }

    /// Takes a dropped or chosen file into the message.
    pub fn attach_path(&mut self, thread: &str, path: &Path) {
        let name = path.file_name().and_then(|name| name.to_str());
        let name = name.unwrap_or("file");
        let kind = files::kind(name);
        if kind == FileKind::OtherPicture {
            self.notice = Some(format!(
                "'{name}' is not a supported image type. Attach GIF, JPEG, PNG, or WebP images."
            ));
            return;
        }
        let most = match kind {
            // A larger picture is brought down before it is attached.
            FileKind::Picture => settings_chat::LARGEST_SOURCE,
            _ => LARGEST_FILE,
        };
        // Its size first: what is too large is not read.
        let size = std::fs::metadata(path)
            .ok()
            .filter(std::fs::Metadata::is_file);
        let size = size.map(|metadata| metadata.len());
        if size.is_some_and(|size| size > most) {
            self.notice = Some(too_large(name, most));
            return;
        }
        if size.is_none_or(|size| size == 0) {
            self.notice = Some(settings_chat::unread(name));
            return;
        }
        // A window goes on while the disk is read.
        if self.read_beside(thread, name, path, kind) {
            return;
        }
        let Some(bytes) = std::fs::read(path).ok().filter(|bytes| !bytes.is_empty()) else {
            self.notice = Some(settings_chat::unread(name));
            return;
        };
        if kind == FileKind::File {
            self.attach_file_to(thread, name, bytes);
        } else {
            self.take_picture(thread, name, bytes, None);
        }
    }

    /// Whether another attachment fits; says so when not.
    pub(crate) fn room_for_one(&mut self) -> bool {
        let thread = self.thread_id().map(str::to_owned);
        thread.is_some_and(|thread| self.room_for(&thread))
    }

    /// The same for the message of `thread`.
    pub(crate) fn room_for(&mut self, thread: &str) -> bool {
        let pictures = self.pictures_for(thread).len() + self.pictures_coming(thread);
        let files = self.files_for(thread).len() + self.files_coming(thread);
        let others = self.kept_by_edit(thread) + self.beside_in_answer(thread);
        let room = pictures + files + others < MOST_PICTURES;
        if !room {
            self.notice = Some(TOO_MANY.to_owned());
        }
        room
    }

    /// Attaches a file and begins to send it to the server.
    pub fn attach_file(&mut self, name: &str, bytes: Vec<u8>) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.attach_file_to(&thread, name, bytes);
        }
    }

    pub fn attach_file_to(&mut self, thread: &str, name: &str, bytes: Vec<u8>) {
        let into = self.attaching_to(thread);
        self.attach_typed(&into, name, bytes, None);
    }

    /// `attach_file_to` of a file whose type may not be the one its name would give. Its number,
    /// if there was room for it.
    pub(super) fn attach_typed(
        &mut self,
        thread: &str,
        name: &str,
        bytes: Vec<u8>,
        mime: Option<&'static str>,
    ) -> Option<u64> {
        self.attach_behind(thread, name, bytes, mime, None)
    }

    /// The same, with its chip behind these words and not at the caret.
    pub(super) fn attach_behind(
        &mut self,
        thread: &str,
        name: &str,
        bytes: Vec<u8>,
        mime: Option<&'static str>,
        place: Option<&str>,
    ) -> Option<u64> {
        if !self.room_for(thread) {
            return None;
        }
        let mut file = File::new(0, name, bytes);
        file.mime = mime.unwrap_or(file.mime);
        self.tag_files(std::slice::from_mut(&mut file));
        let tag = file.tag;
        let files = self.places.attached.files.entry(thread.to_owned());
        files.or_default().push(file.clone());
        self.place_file(thread, &file, place);
        self.upload_file(thread.to_owned(), tag);
        Some(tag)
    }

    pub(super) fn upload_file(&mut self, thread: String, tag: u64) {
        let Some(file) = self.places.attached.file(&thread, tag) else {
            return;
        };
        // An empty file is never attached, so no bytes means that only an id was kept: there
        // is nothing to send.
        if file.bytes.is_empty() {
            self.uploaded(&thread, tag, Upload::Failed(EXPIRED.to_owned()));
            return;
        }
        file.upload = Upload::UnderWay;
        let (ask, mime, bytes) = (file.ask(), file.mime, Arc::clone(&file.bytes));
        self.call(ask, move |main, answer| {
            let address = answer.as_ref().ok().and_then(files::address);
            let Some((id, path)) = address.map(|(id, path)| (id.to_owned(), path.to_owned()))
            else {
                let why = answer.map_or_else(|refusal| refusal.text, |_| "Upload failed.".into());
                main.uploaded(&thread, tag, Upload::Failed(why));
                return;
            };
            // A recording that was thrown away meanwhile is not sent.
            if !main.upload_named(tag, &id) {
                return;
            }
            main.upload(path, mime, bytes, move |main, answer| {
                main.upload_arrived(tag);
                let upload = match answer {
                    Ok(_) => Upload::Done(id),
                    Err(refusal) => Upload::Failed(refusal.text),
                };
                main.uploaded(&thread, tag, upload);
            });
        });
    }

    /// What the server says of an upload it was asked about: when it took it stays as it was.
    pub(super) fn upload_is(&mut self, thread: &str, tag: u64, upload: Upload) {
        if let Some(file) = self.file_of_upload(thread, tag) {
            file.upload = upload;
        }
    }

    /// The file an upload is about, also when it has gone from an edit to its thread's message.
    fn file_of_upload(&mut self, thread: &str, tag: u64) -> Option<&mut File> {
        let files = &mut self.places.attached.files;
        let from = match files.get(thread) {
            Some(files) if files.iter().any(|file| file.tag == tag) => thread.to_owned(),
            _ => (files.iter())
                .find(|(_, files)| files.iter().any(|file| file.tag == tag))
                .map(|(of, _)| of.clone())?,
        };
        files
            .get_mut(&from)?
            .iter_mut()
            .find(|file| file.tag == tag)
    }

    fn uploaded(&mut self, thread: &str, tag: u64, upload: Upload) {
        let now = self.ways.now;
        if let Some(file) = self.file_of_upload(thread, tag) {
            file.stored = matches!(upload, Upload::Done(_)).then_some(now);
            file.upload = upload;
        }
    }

    /// Sends up again, before a message names them, the files of the open thread that the server
    /// has thrown away by now.
    pub(super) fn renew_files(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.renew_files_of(&thread);
        }
    }

    /// The same for the files of any thread, a side chat's too.
    pub(super) fn renew_files_of(&mut self, thread: &str) {
        let now = self.ways.now;
        let old = self
            .files_for(thread)
            .iter()
            .filter(|file| file.outdated(now));
        let old: Vec<u64> = old.map(|file| file.tag).collect();
        for tag in old {
            self.upload_file(thread.to_owned(), tag);
        }
    }

    /// Offers "try again" for the files a refusal says the server does not have.
    pub(crate) fn mark_gone_files(&mut self, thread: &str, refusal: &str) {
        let files = self.places.attached.files.get_mut(thread);
        for file in files.into_iter().flatten() {
            if files::gone(refusal, &file.name) {
                file.upload = Upload::Failed("Uploaded file expired.".to_owned());
            }
        }
    }

    pub fn retry_file(&mut self, thread: &str, tag: u64) {
        self.upload_file(thread.to_owned(), tag);
    }

    pub fn remove_file(&mut self, thread: &str, tag: u64) {
        if self.take_out_file(thread, tag) {
            return;
        }
        let gone = self.drop_file(thread, tag);
        self.release_uploads(&gone);
    }

    /// Takes the file out of the message; its copy on the server stays.
    pub(super) fn drop_file(&mut self, thread: &str, tag: u64) -> Vec<File> {
        let files = self.places.attached.files.get_mut(thread);
        let gone = files.map(|files| files.extract_if(.., |file| file.tag == tag).collect());
        gone.unwrap_or_default()
    }

    /// Puts it back where it was among the others.
    pub(super) fn insert_file(&mut self, thread: &str, at: usize, file: File) {
        let files = self.places.attached.files.entry(thread.to_owned());
        let files = files.or_default();
        files.insert(at.min(files.len()), file);
    }

    /// The server has every attached file, so the message can go.
    #[must_use]
    pub fn files_ready(&self) -> bool {
        self.thread_id().is_none_or(|id| self.files_ready_of(id))
    }

    #[must_use]
    pub fn files_ready_of(&self, thread: &str) -> bool {
        let mut files = self.files_for(thread).iter();
        !self.is_awaited(thread) && files.all(|file| matches!(file.upload, Upload::Done(_)))
    }

    pub(super) fn sent_answer_files(&mut self) -> &mut HashMap<String, Sent> {
        &mut self.places.attached.sent
    }

    pub(super) fn sent_files(&self) -> &HashMap<String, Sent> {
        &self.places.attached.sent
    }

    pub(super) fn attached_files(&self) -> &HashMap<String, Vec<File>> {
        &self.places.attached.files
    }

    /// Attaches files the app already has, after what is there. Returns their numbers.
    pub(super) fn add_files(&mut self, thread: &str, mut files: Vec<File>) -> Vec<u64> {
        if files.is_empty() {
            return Vec::new();
        }
        self.tag_files(&mut files);
        let tags = files.iter().map(|file| file.tag).collect();
        let kept = self.places.attached.files.entry(thread.to_owned());
        kept.or_default().append(&mut files);
        tags
    }

    /// Gives files their numbers in this app, and an id to one that has none, by which words can
    /// name it.
    pub(super) fn tag_files(&mut self, files: &mut [File]) {
        for file in files {
            self.places.attached.tags += 1;
            file.tag = self.places.attached.tags;
            if file.id.is_empty() {
                file.id = self.uuid();
            }
            attached_words::note_all(&[], std::slice::from_ref(file));
        }
    }

    /// Attaches files read from disk again. Returns those the server does not have yet.
    pub(super) fn restore_files(&mut self, thread: &str, mut files: Vec<File>) -> Vec<u64> {
        self.tag_files(&mut files);
        let missing = { files.iter() }
            .filter(|file| !matches!(file.upload, Upload::Done(_)))
            .map(|file| file.tag)
            .collect();
        self.give_files_back(thread, files);
        missing
    }

    /// The files that go with a message that is sent now.
    pub(crate) fn take_files(&mut self, thread: &str) -> Vec<File> {
        let files = self.places.attached.files.remove(thread);
        files.unwrap_or_default()
    }

    /// Puts back what did not arrive, before what was added since.
    pub(crate) fn give_files_back(&mut self, thread: &str, mut files: Vec<File>) {
        if files.is_empty() {
            return;
        }
        let kept = self
            .places
            .attached
            .files
            .entry(thread.to_owned())
            .or_default();
        files.append(kept);
        *kept = files;
    }

    /// Makes the small pixels of a picture's tile, beside the window.
    pub(crate) fn make_thumbnail(&mut self, picture: &Picture) {
        let bytes = Arc::clone(&picture.bytes);
        // From a copy: how often the file is held says below whether it is still attached.
        let moving = (moving::may_move(&bytes))
            .then(|| self.frames_of(&Arc::from(&bytes[..]), THUMBNAIL))
            .flatten();
        let thumbnails = &mut self.places.attached.thumbnails;
        // Those of pictures that are gone.
        thumbnails.retain(|one| Arc::strong_count(&one.of) > 1);
        thumbnails.push(Thumbnail {
            of: Arc::clone(&bytes),
            tried: false,
            still: None,
            moving,
        });
        let source = Source::File(Arc::clone(&bytes));
        self.get_file(source, small, move |main, file| {
            let made = file.ok().and_then(|file| file.decoded);
            let still = made.map(|one| Pixels::from_rgba(one.size.0, one.size.1, one.rgba));
            let mut thumbnails = main.places.attached.thumbnails.iter_mut();
            if let Some(slot) = thumbnails.find(|one| Arc::ptr_eq(&one.of, &bytes)) {
                slot.tried = true;
                slot.still = still;
            }
        });
    }

    /// The tile of a picture that was sent or taken away is not seen again: its frames go.
    pub(crate) fn still_sent_tiles(&mut self) {
        for one in &mut self.places.attached.thumbnails {
            let mut written = self.field.pictures.values().flatten();
            if one.moving.is_some() && !written.any(|kept| Arc::ptr_eq(&kept.bytes, &one.of)) {
                one.moving = None;
            }
        }
    }

    /// Whether the file of a picture turned out to be none that can be drawn.
    pub(crate) fn is_undrawable(&self, picture: &Picture) -> bool {
        let mut thumbnails = self.places.attached.thumbnails.iter();
        { thumbnails.find(|one| Arc::ptr_eq(&one.of, &picture.bytes)) }
            .is_some_and(|one| one.tried && one.still.is_none())
    }

    #[must_use]
    pub fn thumbnail(&self, picture: &Picture) -> Option<&Pixels> {
        let mut thumbnails = self.places.attached.thumbnails.iter();
        let found = thumbnails.find(|one| Arc::ptr_eq(&one.of, &picture.bytes))?;
        let still = found.still.as_ref()?;
        Some(moving::shown(found.moving.as_ref(), still))
    }
}

/// Where the dialog that adds a project is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Which machine gets the project; asked on the shown server's screen.
    Machine(Then),
    /// Where the project comes from.
    Source,
    /// A folder of the server's machine.
    Folder,
    /// The address of a repository.
    Address,
    /// Where the clone of this address goes.
    Destination(String),
    /// The folder a thread goes on in, when its own is gone.
    Workspace {
        thread: String,
        /// It becomes that of the thread's project, for all its threads.
        project: bool,
    },
}

impl Step {
    /// The field holds a path, with the folders under it listed.
    #[must_use]
    pub fn browses(&self) -> bool {
        matches!(
            self,
            Self::Folder | Self::Destination(_) | Self::Workspace { .. }
        )
    }
}

pub struct Adding {
    pub step: Step,
    /// The path or the address.
    pub input: TextEdit,
    /// The row the keys are on.
    highlighted: Option<usize>,
    /// The machine the keys are on, while one is chosen. By name and not by row: the list can
    /// lose one at any time.
    pub(crate) machine: Option<String>,
    /// The folder that was listed, and what is in it.
    listed: Option<(String, Vec<Folder>)>,
    /// Where the server says that folder is, without `~`.
    listed_at: Option<String>,
    listing: Option<String>,
    /// What went wrong last.
    pub error: Option<String>,
    /// The server is at it.
    pub busy: bool,
    /// The folder the settings start from.
    base: Option<String>,
}

impl Adding {
    fn to(&mut self, step: Step, text: &str) {
        self.step = step;
        // Another `TextEdit` would lose the keyboard's focus.
        self.input.replace_text(text.to_owned());
        self.input.set_caret(text.len());
        self.highlighted = None;
        self.error = None;
    }

    /// The step's folders that answer what is typed.
    #[must_use]
    pub fn folders(&self) -> Vec<&Folder> {
        let browsing = self.step.browses();
        let typed = &*self.input.text;
        match &self.listed {
            Some((folder, folders)) if browsing && folder == projects::folder_of(typed) => {
                // A clone's own folder is at the end of its destination and narrows nothing.
                let leaf = match self.step {
                    Step::Folder | Step::Workspace { .. } => projects::leaf(typed),
                    _ => "",
                };
                projects::narrowed(folders, leaf)
            }
            _ => Vec::new(),
        }
    }

    /// Whether the field can go up a folder.
    #[must_use]
    pub fn above(&self) -> Option<String> {
        matches!(self.step, Step::Folder | Step::Workspace { .. })
            .then(|| projects::up(&self.input.text))
            .flatten()
    }

    #[must_use]
    pub fn highlighted(&self) -> Option<usize> {
        self.highlighted
    }

    /// The typed folder as the listing has it, where it does (`resolvedAddProjectPath`): the
    /// listed folder itself, or the one in it of that name.
    fn in_full(&self, typed: &str) -> Option<&str> {
        let (folder, folders) = self.listed.as_ref()?;
        if folder != projects::folder_of(typed) {
            return None;
        }
        if typed.ends_with('/') {
            return self.listed_at.as_deref();
        }
        let named = folders.iter().find(|one| one.name == projects::leaf(typed));
        named.map(|one| one.path.as_str())
    }

    /// Whether the typed path is not there and will be made.
    #[must_use]
    pub fn creates(&self) -> bool {
        let typed = &*self.input.text;
        if !matches!(self.step, Step::Folder | Step::Destination(_)) || !projects::is_path(typed) {
            return false;
        }
        let Some((folder, folders)) = &self.listed else {
            return false;
        };
        let leaf = projects::leaf(typed);
        folder == projects::folder_of(typed)
            && !leaf.is_empty()
            && !folders.iter().any(|one| one.name == leaf)
    }

    /// The word on the button that goes on.
    #[must_use]
    pub fn action(&self) -> &'static str {
        match self.step {
            Step::Machine(_) | Step::Source => "",
            Step::Folder if self.creates() => "Create & Add",
            Step::Folder => "Add",
            Step::Address => "Continue",
            Step::Destination(_) if self.creates() => "Create & Clone",
            Step::Destination(_) => "Clone",
            Step::Workspace { .. } if self.busy => "Saving…",
            Step::Workspace { .. } => "Use folder",
        }
    }
}

/// Adding a project.
impl Main {
    fn show_adding(&mut self, step: Step) {
        self.places.adding = Some(Adding {
            step,
            input: TextEdit::new(""),
            highlighted: Some(0),
            machine: None,
            listed: None,
            listed_at: None,
            listing: None,
            error: None,
            busy: false,
            base: None,
        });
    }

    /// Asks which machine gets the project.
    pub(super) fn ask_machine(&mut self, then: Then, first: Option<String>) {
        self.show_adding(Step::Machine(then));
        if let Some(adding) = &mut self.places.adding {
            adding.machine = first;
        }
    }

    /// Adds a project on this server. What is pressed anywhere goes through
    /// [`crate::app::App::add_project`], which asks for the machine first.
    pub fn open_add_project(&mut self) {
        self.show_adding(Step::Source);
        self.ask_hosts();
        self.ask_base();
    }

    /// Where a thread goes on whose folder is gone: "Choose folder", or with `project` "Change
    /// project folder".
    pub fn open_workspace_folder(&mut self, thread: &str, project: bool) {
        let listed = self.listed(thread);
        if !listed.is_some_and(|row| self.may_change_folder(row)) {
            return;
        }
        self.places.elsewhere = false;
        self.places.chosen = false;
        let thread = thread.to_owned();
        self.show_adding(Step::Workspace { thread, project });
        // The settings are read anew too, but the field is not left at home until they come.
        let base = { self.server_config().settings()["addProjectBaseDirectory"].as_str() };
        let start = projects::initial(base);
        if let Some(adding) = &mut self.places.adding {
            let step = adding.step.clone();
            adding.to(step, &start);
        }
        self.ask_base();
        self.list_folder();
    }

    fn ask_base(&mut self) {
        // The settings say which folder to start in.
        let call = Call::read("server.getConfig", serde_json::json!({}));
        self.call(call, |main, answer| {
            let base = answer.ok().and_then(|config| {
                let base = config["settings"]["addProjectBaseDirectory"].as_str()?;
                Some(base.to_owned())
            });
            if let Some(adding) = &mut main.places.adding {
                adding.base = base;
                let starts = matches!(adding.step, Step::Folder | Step::Workspace { .. });
                let start = projects::initial(adding.base.as_deref());
                // A folder marked meanwhile stays marked where there is nowhere else to begin.
                if starts && &*adding.input.text == "~/" && start != "~/" {
                    let step = adding.step.clone();
                    adding.to(step, &start);
                    main.list_folder();
                }
            }
        });
    }

    pub fn close_add_project(&mut self) {
        self.places.adding = None;
    }

    /// From a source's step back to the sources, and from a destination to the address.
    pub fn add_project_back(&mut self) {
        let Some(adding) = &mut self.places.adding else {
            return;
        };
        match adding.step.clone() {
            Step::Machine(_) | Step::Source | Step::Workspace { .. } => {
                self.places.adding = None;
            }
            Step::Folder | Step::Address => {
                adding.to(Step::Source, "");
                adding.highlighted = Some(0);
            }
            Step::Destination(address) => adding.to(Step::Address, &address),
        }
    }

    pub fn choose_source(&mut self, step: Step) {
        let Some(adding) = &mut self.places.adding else {
            return;
        };
        let start = match step {
            Step::Folder => projects::initial(adding.base.as_deref()),
            _ => String::new(),
        };
        adding.to(step, &start);
        self.list_folder();
    }

    /// Opens the dialog where the clone of this address goes, with `path` offered.
    pub(crate) fn open_destination(&mut self, address: &str, base: Option<String>, path: &str) {
        self.open_add_project();
        if let Some(adding) = &mut self.places.adding {
            adding.base = base;
            adding.to(Step::Destination(address.to_owned()), path);
        }
        self.list_folder();
    }

    /// The field's text changed.
    pub fn typed_path(&mut self) {
        if let Some(adding) = &mut self.places.adding {
            let gone = adding.highlighted.is_some_and(|row| {
                row >= adding.folders().len().max(1) && adding.step != Step::Source
            });
            if gone {
                adding.highlighted = None;
            }
        }
        self.list_folder();
    }

    /// Asks for the listing of the typed folder, if the dialog does not have it.
    fn list_folder(&mut self) {
        let Some(adding) = &mut self.places.adding else {
            return;
        };
        if !adding.step.browses() {
            return;
        }
        let typed = &*adding.input.text;
        if !projects::is_path(typed) {
            return;
        }
        let folder = projects::folder_of(typed).to_owned();
        let have = adding.listed.as_ref().is_some_and(|one| one.0 == folder);
        if have || adding.listing.is_some() {
            return;
        }
        adding.listing = Some(folder.clone());
        let call = projects::browse(&folder);
        self.call(call, move |main, answer| {
            let Some(adding) = &mut main.places.adding else {
                return;
            };
            adding.listing = None;
            let at = answer
                .as_ref()
                .ok()
                .and_then(|one| one["parentPath"].as_str());
            adding.listed_at = at.map(str::to_owned);
            // A folder that is not there has nothing in it; it can still be made.
            let folders = answer.map(|answer| projects::folders(&answer));
            adding.listed = Some((folder, folders.unwrap_or_default()));
            main.list_folder();
        });
    }

    /// Goes into a folder of the listing.
    pub fn enter_folder(&mut self, name: &str) {
        let Some(adding) = &mut self.places.adding else {
            return;
        };
        let path = projects::into(&adding.input.text, name);
        let step = adding.step.clone();
        adding.to(step, &path);
        self.list_folder();
    }

    pub fn leave_folder(&mut self) {
        let Some(adding) = &mut self.places.adding else {
            return;
        };
        if let Some(path) = adding.above() {
            let step = adding.step.clone();
            adding.to(step, &path);
            self.list_folder();
        }
    }

    /// The keys of the dialog's field. True when it took this one.
    pub fn add_project_key(&mut self, event: &KeyEvent, now: Millis) -> bool {
        let sources = self.add_sources().len();
        let Some(adding) = &mut self.places.adding else {
            return false;
        };
        let rows = match adding.step {
            Step::Source => sources,
            _ => adding.folders().len(),
        };
        match event.key {
            Key::Down if rows > 0 => {
                let next = adding.highlighted.map_or(0, |row| (row + 1) % rows);
                adding.highlighted = Some(next);
                true
            }
            Key::Up if rows > 0 => {
                let next = adding
                    .highlighted
                    .map_or(rows - 1, |row| (row + rows - 1) % rows);
                adding.highlighted = Some(next);
                true
            }
            Key::Enter => {
                let highlighted = adding.highlighted.filter(|row| *row < rows);
                // With Ctrl or ⌘ the typed path is taken, whatever row the keys are on.
                match highlighted.filter(|_| !event.mods.cmd) {
                    Some(row) if adding.step == Step::Source => self.choose_add_source(row),
                    Some(row) => {
                        let name = adding.folders().get(row).map(|one| one.name.clone());
                        if let Some(name) = name {
                            self.enter_folder(&name);
                        }
                    }
                    None => self.submit_project(now),
                }
                true
            }
            _ => false,
        }
    }

    /// Goes on with what the field holds.
    pub fn submit_project(&mut self, now: Millis) {
        let Some(adding) = &mut self.places.adding else {
            return;
        };
        let typed = adding.input.text.trim().to_owned();
        if adding.busy || typed.is_empty() {
            return;
        }
        match adding.step.clone() {
            Step::Machine(_) | Step::Source => {}
            Step::Folder => self.add_folder(&typed),
            Step::Address => {
                let base = adding.base.clone();
                let start =
                    projects::destination(base.as_deref(), &typed, &typed, self.host_folders());
                if let Some(adding) = &mut self.places.adding {
                    adding.to(Step::Destination(typed), &start);
                }
                self.list_folder();
            }
            Step::Destination(address) => self.clone_project(&address, &typed, now),
            Step::Workspace { thread, project } => self.use_folder(thread, project, &typed),
        }
    }

    /// Whether a clone goes into `<host>/<owner>/<repo>` folders ("Clone into host folders").
    pub(crate) fn host_folders(&self) -> bool {
        self.server_config().settings()["ghqCloneLayout"] == true
    }

    /// The project whose folder is this one.
    pub(super) fn project_at(&self, path: &str) -> Option<String> {
        let wanted = projects::normalized(path);
        let mut all = self.view.shell.projects.iter();
        let found = all.find(|one| projects::normalized(&one.workspace_root) == wanted);
        found.map(|one| one.id.clone())
    }

    fn add_folder(&mut self, path: &str) {
        if !projects::is_path(path) {
            self.add_failed("Failed to add project", "Enter a project path.");
            return;
        }
        if path.starts_with('.') {
            self.add_failed(
                "Failed to add project",
                "Relative paths require an active project.",
            );
            return;
        }
        // A project is found by the folder's full path, which `~` is not (`findProjectByPath`).
        let full = self
            .places
            .adding
            .as_ref()
            .and_then(|one| one.in_full(path));
        let path = full.unwrap_or(path).to_owned();
        if let Some(existing) = self.project_at(&path) {
            self.bring_project_back(&existing);
            self.project_added(existing);
            return;
        }
        let project = self.new_id("project");
        let command = self.new_id("command");
        let call = projects::create(&command, &project, &path);
        self.busy_adding();
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.project_added(project),
            Err(refusal) => main.add_failed("Failed to add project", &refusal.text),
        });
    }

    /// "Use folder". The dialog stays with what went wrong.
    fn use_folder(&mut self, thread: String, project: bool, path: &str) {
        let refused = if !projects::is_path(path) {
            Some("Enter a folder path.")
        } else if path.starts_with('.') {
            Some("Relative paths require an active project.")
        } else {
            None
        };
        if let Some(why) = refused {
            if let Some(adding) = &mut self.places.adding {
                adding.error = Some(why.to_owned());
            }
            return;
        }
        let call = Call::change(
            "threads.moveWorkspace",
            thread_menu::move_to_folder(&thread, project, path),
        );
        self.busy_adding();
        let asked = Step::Workspace { thread, project };
        self.call(call, move |main, answer| {
            // Closed meanwhile, the outcome is still said.
            let open = main.places.adding.as_mut();
            let open = open.filter(|one| one.busy && one.step == asked);
            match answer {
                Ok(_) => {
                    if open.is_some() {
                        main.places.adding = None;
                    }
                    main.notify(Notice::success(if project {
                        "Project folder updated"
                    } else {
                        "Thread workspace updated"
                    }));
                }
                Err(refusal) => {
                    let title = "Could not change the workspace.";
                    if let Some(open) = open {
                        open.busy = false;
                        open.error = Some(match refusal.text.as_str() {
                            "" => title.to_owned(),
                            text => text.to_owned(),
                        });
                    } else {
                        main.notify(Notice::error(title).text(refusal.text));
                    }
                }
            }
        });
    }

    fn clone_project(&mut self, address: &str, path: &str, now: Millis) {
        if !projects::is_path(path) || path.starts_with('.') {
            self.add_failed("Clone failed", "Relative paths require an active project.");
            return;
        }
        let project = self.new_id("project");
        let call = projects::clone(&project, now, address, path);
        self.busy_adding();
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.project_added(project),
            Err(refusal) => main.add_failed("Clone failed", &refusal.text),
        });
    }

    fn busy_adding(&mut self) {
        if let Some(adding) = &mut self.places.adding {
            adding.busy = true;
            adding.error = None;
        }
    }

    fn add_failed(&mut self, title: &str, why: &str) {
        // The dialog may be another by now, which asked for something else.
        let adding = self.places.adding.as_mut();
        match adding.filter(|one| !matches!(one.step, Step::Workspace { .. })) {
            Some(adding) => {
                adding.busy = false;
                adding.error = Some(format!("{title}: {why}"));
            }
            None => {
                self.notify(Notice::error(title).text(why));
            }
        }
    }

    pub(crate) fn project_added(&mut self, project: String) {
        // A folder is being chosen for a thread meanwhile: the project is in the list, and the
        // window does not go there.
        let step = self.places.adding.as_ref().map(|one| &one.step);
        if matches!(step, Some(Step::Workspace { .. })) {
            return;
        }
        self.places.adding = None;
        self.places.added = Some(project);
        self.open_added_project();
    }

    /// Opens the new thread of the project that was just added, once the list has it.
    pub(crate) fn open_added_project(&mut self) {
        if self.places.elsewhere {
            return;
        }
        let Some(added) = &self.places.added else {
            return;
        };
        if self.view.shell.projects.iter().any(|one| one.id == *added)
            && let Some(added) = self.places.added.take()
        {
            self.new_thread_in(&added);
        }
    }
}
