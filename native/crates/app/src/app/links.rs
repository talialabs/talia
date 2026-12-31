//! What the links of an answer are and do: a thread, a change request or an issue opens in the app
//! and shows a card under the pointer; the rest goes to the browser. The reading of an address is
//! `talia_native_client::links`, the drawing [`crate::links_view`].

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use rune::WakeKey;
use talia_native_client::events;
use talia_native_client::footnotes;
use talia_native_client::issues::{self, Detail, Reference};
use talia_native_client::link_subject::{self, Subject};
use talia_native_client::links::{self, Preview, Project, Pull, ThreadLink};
use talia_native_client::preferences;
use talia_native_client::quotes::{self, Part, Selector};
use talia_native_client::thread::{Item, Kind};
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::time::Millis;
use talia_native_client::trackers;
use talia_native_client::workflows;
use talia_native_client::{Call, NOT_REACHED, wire};

use super::Main;
use super::pages::Page;
use super::right::Surface;
use crate::project_setup_view::icon;
use talia_native_client::timeline::Row;

/// Wakes the window when a card opens or goes.
pub const WAKE: WakeKey = WakeKey::new(85);
/// The web app's `delay` and `closeDelay`, in milliseconds.
const OPEN_AFTER: Millis = 350;
const CLOSE_AFTER: Millis = 120;
/// How long what a card shows is good for: a card that opens later has it read again
/// (`staleTimeMs` of `previewCard` and `activity`, and of an issue's `detail`).
const PULL_FRESH: Millis = 60_000;
const ISSUE_FRESH: Millis = 30_000;

/// What was asked of the server for a card, or for a thread the list does not hold.
#[derive(Clone, Debug)]
pub enum Read<T> {
    Asking,
    Ready(T),
    Failed,
}

/// What the server said for a card. It stays on the card while it is read again, and when that
/// fails.
#[derive(Debug)]
struct Held<T> {
    read: Read<T>,
    /// When what is there was asked for.
    at: Millis,
    /// A question is on its way.
    waiting: bool,
}

/// What was said for the cards, by what they are of.
#[derive(Debug)]
struct Cards<T>(HashMap<String, Held<T>>);

impl<T> Default for Cards<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T> Cards<T> {
    fn get(&self, key: &str) -> Option<&Read<T>> {
        self.0.get(key).map(|held| &held.read)
    }

    /// Whether the card that opens has to ask, which it then does.
    fn asks(&mut self, key: &str, now: Millis, fresh: Millis) -> bool {
        let held = self.0.entry(key.to_owned()).or_insert(Held {
            read: Read::Asking,
            at: now,
            waiting: false,
        });
        let known = matches!(held.read, Read::Ready(_));
        if held.waiting || known && now - held.at < fresh {
            return false;
        }
        held.waiting = true;
        if !known {
            held.read = Read::Asking;
        }
        true
    }

    /// The answer to what was asked at `at`. `None` when there is none to show.
    fn hear(&mut self, key: &str, at: Millis, answer: Option<T>) {
        let Some(held) = self.0.get_mut(key) else {
            return;
        };
        held.waiting = false;
        if let Some(answer) = answer {
            held.read = Read::Ready(answer);
            held.at = at;
        } else if !matches!(held.read, Read::Ready(_)) {
            held.read = Read::Failed;
        }
    }
}

/// What a link names, as far as its card goes.
#[derive(Clone, Debug)]
pub enum Named {
    Thread(ThreadLink),
    Pull(Pull),
    Issue(Reference),
    /// Only its address is shown.
    Plain(String),
}

/// The link under the pointer.
#[derive(Clone, Debug)]
struct Pointed {
    url: String,
    /// Where it is, in the window.
    rect: [f32; 4],
    open: bool,
    due: Option<Millis>,
}

/// A thread as the server says of it: its title and project. `None` when it has no such thread.
type Metadata = Option<(String, Option<String>)>;

/// Where a link stands: in the message `item` of the open thread, or of the side chat or subagent
/// `beside` it. Neither for one that is in no message.
#[derive(Clone, Copy, Debug, Default)]
pub struct Said<'a> {
    pub item: Option<&'a str>,
    pub beside: Option<&'a str>,
}

#[derive(Default)]
pub struct State {
    pub(super) menu: Option<super::link_menu::Open>,
    /// The entries that wait for the search of their menu.
    pub(super) taken: Vec<super::link_menu::Taken>,
    /// What such an entry copies, until the window has it.
    pub(super) copied: Option<String>,
    /// Counts the searches for files, and says which is the last one a press began.
    pub(super) seeks: u64,
    pub(super) sought: u64,
    pointed: Option<Pointed>,
    pulls: Cards<Preview>,
    /// The comment or commit of each link that names one.
    subjects: Cards<Option<Subject>>,
    /// Whether an answer has held a link only the server's trackers can read.
    wants_trackers: bool,
    /// `issueTrackers.list`, asked only for such a link: its read tries each account.
    trackers: Option<Read<serde_json::Value>>,
    issues: Cards<Detail>,
    /// Threads the list does not hold, by id.
    threads: HashMap<String, Read<Metadata>>,
    /// The thread links of each row, by key, as of its version.
    named: HashMap<String, (u64, Vec<ThreadLink>)>,
    /// What the chips of each row with threads say and are drawn with, hashed.
    stamps: HashMap<String, u64>,
}

impl State {
    /// What the server says of the trackers has changed: it is asked again when needed.
    pub(super) fn forget_trackers(&mut self) {
        self.trackers = None;
    }

    /// Changes when a chip of the row says something else, so that this row alone is drawn again.
    #[must_use]
    pub fn stamp(&self, row: &str) -> Option<u64> {
        self.stamps.get(row).copied()
    }
}

/// What a press on a link does, besides what it did itself.
#[derive(Debug, PartialEq, Eq)]
pub enum Followed {
    Done,
    /// The browser takes it.
    Browser(String),
    /// Nothing can open it.
    Nothing,
}

fn pull_key(pull: &Pull) -> String {
    format!(
        "{}/{}/{}#{}",
        pull.project, pull.host, pull.repository, pull.number
    )
}

/// The words of an answer, whose links are looked up.
fn answered(item: &Item) -> Option<&str> {
    match &item.kind {
        Kind::Assistant { text, .. } | Kind::SentMessage(text) => Some(text),
        _ => None,
    }
}

/// The words in which threads are chips.
fn words_of(item: &Item) -> Option<&str> {
    match &item.kind {
        Kind::User { text, .. } => Some(text),
        _ => answered(item),
    }
}

/// The thread links of the row `key`, read again only when its `version` is another.
fn links_of<'a>(
    named: &'a mut HashMap<String, (u64, Vec<ThreadLink>)>,
    key: &str,
    version: u64,
    item: &Item,
    origins: &[&str],
) -> &'a [ThreadLink] {
    let Some(words) = words_of(item) else {
        return &[];
    };
    if named.get(key).is_none_or(|(known, _)| *known != version) {
        let found = links::thread_links(words, origins);
        named.insert(key.to_owned(), (version, found));
    }
    named.get(key).map_or(&[], |(_, found)| &found[..])
}

fn note(stamps: &mut HashMap<String, u64>, key: &str, stamp: Option<u64>) {
    match stamp {
        Some(stamp) => stamps.insert(key.to_owned(), stamp),
        None => stamps.remove(key),
    };
}

fn web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

impl Main {
    /// The addresses that serve this app: a thread route on them is a link to a thread.
    fn origins(&self) -> Vec<&str> {
        let origin = Some(self.origin.as_str()).filter(|origin| !origin.is_empty());
        origin.into_iter().collect()
    }

    fn environment_id(&self) -> &str {
        &self.quotes.environment
    }

    #[must_use]
    pub fn thread_link(&self, url: &str) -> Option<ThreadLink> {
        links::thread_link(url, &self.origins())
    }

    pub(super) fn projects(&self) -> Vec<Project<'_>> {
        let projects = self.view.shell.projects.iter();
        projects
            .map(|project| Project {
                id: &project.id,
                identity: project.repository_identity.as_ref(),
            })
            .collect()
    }

    pub(super) fn current_project(&self) -> Option<&str> {
        self.thread_row().map(|row| row.project_id.as_str())
    }

    fn reads_issues(&self) -> bool {
        let config = self.server_config().value();
        config["environment"]["capabilities"]["issues"].as_bool() == Some(true)
    }

    /// The issue a link names: of a git host, or of a tracker the server holds an account of.
    fn issue_named(
        &self,
        url: &str,
        projects: &[Project],
        current: Option<&str>,
    ) -> Option<Reference> {
        if !self.reads_issues() {
            return None;
        }
        links::issue_target(url, projects, current).or_else(|| match &self.links.trackers {
            Some(Read::Ready(trackers)) => links::linear_target(url, projects, current, trackers),
            _ => None,
        })
    }

    /// Asks once for the trackers and what each project is bound to.
    fn read_link_trackers(&mut self) {
        if !self.links.wants_trackers || self.links.trackers.is_some() || !self.reads_issues() {
            return;
        }
        self.links.trackers = Some(Read::Asking);
        self.call(trackers::list(), |main, answer| {
            main.links.trackers = match answer {
                Ok(found) => Some(Read::Ready(found)),
                Err(refusal) if refusal.tag == NOT_REACHED => None,
                Err(_) => Some(Read::Failed),
            };
        });
    }

    /// The setting "Open pull requests in talia".
    #[must_use]
    pub fn opens_pulls_here(&self) -> bool {
        self.chosen("pullRequestLinksOpenInApp") == true
    }

    /// Takes a web page into the thread's browser, where "Open links in" says so and there is one.
    pub fn take_into_browser(&mut self, url: &str) -> bool {
        let here = self.chosen("browserLinkTarget") == "app"
            && web(url)
            && self.thread_id().is_some()
            && self.browser_supported();
        if here {
            self.record_visit(url);
            self.new_browser_tab(Some(url.to_owned()));
        }
        here
    }

    fn chosen(&self, key: &str) -> serde_json::Value {
        preferences::setting(key).map_or(serde_json::Value::Null, |one| self.setting_value(one))
    }

    /// The id of the thread a link names, if there is one: of the list, or as the server said.
    fn linked_thread(&self, link: &ThreadLink) -> Option<(String, String, Option<String>)> {
        let own = self.environment_id();
        for (environment, id) in link.candidates(own) {
            if environment != own {
                continue;
            }
            if let Some(row) = self
                .view
                .shell
                .thread(&id)
                .map(|row| &**row)
                .or_else(|| self.threads.row(&id))
            {
                return Some((id, row.title.clone(), Some(row.project_id.clone())));
            }
            if let Some(Read::Ready(Some((title, project)))) = self.links.threads.get(&id) {
                return Some((id, title.clone(), project.clone()));
            }
        }
        None
    }

    /// Whether the server has said that it has no such thread.
    fn missing_thread(&self, link: &ThreadLink) -> bool {
        let own = self.environment_id();
        let candidates = link.candidates(own);
        candidates.iter().all(|(environment, id)| {
            environment != own
                || matches!(
                    self.links.threads.get(id),
                    Some(Read::Ready(None) | Read::Failed)
                )
        })
    }

    /// What a thread link's chip says (`MarkdownThreadLink`): the thread's title, else what was
    /// written, else what is known of it. `true` when there is no such thread.
    #[must_use]
    pub fn thread_chip(&self, link: &ThreadLink, written: Option<&str>) -> (String, bool) {
        if let Some((_, title, _)) = self.linked_thread(link) {
            let title = title.trim();
            let label = if title.is_empty() {
                written.unwrap_or("Thread")
            } else {
                title
            };
            return (label.to_owned(), false);
        }
        let elsewhere = link
            .environment
            .as_deref()
            .is_some_and(|environment| environment != self.environment_id());
        if !elsewhere && !self.missing_thread(link) {
            return (written.unwrap_or("Thread").to_owned(), false);
        }
        let unknown = if elsewhere {
            "Thread on another machine"
        } else {
            "Thread no longer available"
        };
        // A thread elsewhere may well open: it is not marked as gone.
        (written.unwrap_or(unknown).to_owned(), !elsewhere)
    }

    /// The project of a linked thread, where both are known.
    #[must_use]
    pub fn chip_project(&self, link: &ThreadLink) -> Option<&wire::Project> {
        let (_, _, project) = self.linked_thread(link)?;
        let project = project?;
        let mut projects = self.view.shell.projects.iter();
        projects.find(|one| one.id == project).map(|one| &**one)
    }

    /// The project of a thread of the list.
    pub(crate) fn project_of_thread(&self, thread: &str) -> Option<&wire::Project> {
        let row = self.view.shell.thread(thread)?;
        let mut projects = self.view.shell.projects.iter();
        projects
            .find(|one| one.id == row.project_id)
            .map(|one| &**one)
    }

    /// The words of an answer with each thread link saying what the web app's chip says.
    #[must_use]
    pub fn relabelled<'a>(&self, words: &'a str) -> Cow<'a, str> {
        links::relabel(words, &self.origins(), |link, written| {
            self.thread_chip(link, written).0
        })
    }

    /// The selector of `parts`, texts as they are on the screen, in the words as written: a chip
    /// says a thread's title where the answer has other words, or an address.
    pub(super) fn selector(&self, words: &str, parts: &[Part]) -> Option<Selector> {
        let chips = links::chip_words(words, &self.origins(), |link, written| {
            self.thread_chip(link, written).0
        });
        let texts: Vec<String> = { parts.iter() }
            .map(|part| {
                chips
                    .iter()
                    .fold(part.text.to_owned(), |text, (shown, written)| {
                        text.replace(shown, written)
                    })
            })
            .collect();
        let written: Vec<Part> = { parts.iter().zip(&texts) }
            .map(|(part, text)| Part {
                text,
                len: (part.len + text.len()).saturating_sub(part.text.len()),
                ..*part
            })
            .collect();
        quotes::selected(words, &written)
            .or_else(|| quotes::selected(words, parts))
            // Over a footnote's number: the screen has other characters than what was written.
            .or_else(|| {
                let shown = footnotes::footnoted(&self.relabelled(words))?;
                quotes::selected(&shown.words, parts)
            })
            // Half a chip was selected: what is seen is all there is to quote.
            .or_else(|| quotes::selected(&self.relabelled(words), parts))
    }

    /// What a link's card is of. `None` for a link that has none.
    #[must_use]
    pub fn link_names(&self, url: &str) -> Option<Named> {
        if let Some(link) = self.thread_link(url) {
            return Some(Named::Thread(link));
        }
        if !web(url) {
            return self.shows_address(url);
        }
        let projects = self.projects();
        let current = self.current_project();
        if let Some(pull) = links::preview_target(url, &projects, current) {
            return Some(Named::Pull(pull));
        }
        let issue = self.issue_named(url, &projects, current);
        Some(issue.map_or_else(|| Named::Plain(url.to_owned()), Named::Issue))
    }

    /// The path of a link to a file of the folder.
    fn shows_address(&self, url: &str) -> Option<Named> {
        let cwd = self.thread_row().map(|row| row.cwd.clone())?;
        let target = talia_native_client::file_link::target(url, &cwd)?;
        Some(Named::Plain(target.path))
    }

    /// The page of the workflows, on this run.
    pub(crate) fn open_workflow(&mut self, run: &str) {
        self.open_page(Page::Workflows);
        self.open_workflow_run(run);
    }

    /// A press on a link of a message. `browser` is the key that asks for the browser.
    pub fn follow_link(&mut self, url: &str, browser: bool) -> Followed {
        self.follow_link_of(Said::default(), url, browser)
    }

    /// [`Main::follow_link`] for one in a message, whose agent may have worked elsewhere.
    pub fn follow_link_of(&mut self, said: Said<'_>, url: &str, browser: bool) -> Followed {
        if let Some(link) = self.thread_link(url) {
            if let Some((id, ..)) = self.linked_thread(&link) {
                self.close_link_card();
                self.open_thread(&id);
            } else if let Some((machine, id)) = (link.candidates(self.environment_id()).into_iter())
                .find(|(environment, _)| environment != self.environment_id())
            {
                self.linked_threads.wanted = Some((machine, id));
            }
            return Followed::Done;
        }
        if let Some((environment, run)) = links::workflow_run(url) {
            // Another server's run is opened by the one who has all the servers.
            if environment != self.environment_id() {
                return Followed::Nothing;
            }
            self.close_link_card();
            self.open_workflow(&run);
            return Followed::Done;
        }
        if !web(url) {
            return if self.seek_link(said, url) {
                Followed::Done
            } else {
                Followed::Nothing
            };
        }
        if browser {
            return Followed::Browser(url.to_owned());
        }
        let current = self.current_project().map(str::to_owned);
        let projects = self.projects();
        let pull = links::pull_target(url, &projects, current.as_deref(), true)
            .filter(|_| self.opens_pulls_here());
        let issue = pull
            .is_none()
            .then(|| self.issue_named(url, &projects, current.as_deref()))
            .flatten();
        if self.thread_id().is_none() {
            return self.follow_from_page(url, pull, issue);
        }
        if let Some(pull) = pull {
            self.close_link_card();
            self.open_surface(Surface::PullRequest {
                project: Some(pull.project),
                host: Some(pull.host),
                repository: pull.repository,
                number: pull.number,
            });
            Followed::Done
        } else if let Some(reference) = issue {
            self.close_link_card();
            self.open_issue_address(reference, url);
            Followed::Done
        } else if self.take_into_browser(url) {
            self.close_link_card();
            Followed::Done
        } else {
            Followed::Browser(url.to_owned())
        }
    }

    /// On a page a pull request and an issue open on the pages that list them, whose filters
    /// stay.
    fn follow_from_page(
        &mut self,
        url: &str,
        pull: Option<Pull>,
        issue: Option<Reference>,
    ) -> Followed {
        if self.page().is_none() {
            return Followed::Browser(url.to_owned());
        }
        if let Some(pull) = pull {
            self.show_pull_of_page(workflows::Pull {
                project: pull.project,
                host: Some(pull.host),
                repository: pull.repository,
                number: pull.number,
            });
        } else if let Some(reference) = issue {
            self.show_issue_page(reference, url.to_owned());
        } else {
            return Followed::Browser(url.to_owned());
        }
        Followed::Done
    }

    /// For scenes, which set the server's address after the thread is shown.
    pub(crate) fn follow_links_now(&mut self) {
        self.links.named.clear();
        self.follow_links();
    }

    /// Looks through the messages that are new or have changed for threads: asks the server, once,
    /// for those that answers link and the list does not hold, and notes what each row's chips say
    /// and which icons they have. Also after an icon has changed or its picture has come: a row is
    /// drawn again only when what is noted of it is another.
    pub(super) fn follow_links(&mut self) {
        let mut wanted = Vec::new();
        let mut trackers = false;
        let mut named = std::mem::take(&mut self.links.named);
        let mut stamps = std::mem::take(&mut self.links.stamps);
        for entry in &self.rows {
            let (Row::Item(item) | Row::Answer(item)) = &entry.row else {
                continue;
            };
            let key = entry.row.key();
            let new = (named.get(key)).is_none_or(|(version, _)| *version != entry.version);
            let links = links_of(&mut named, key, entry.version, item, &self.origins());
            if let Some(words) = answered(item) {
                trackers |= new && links::may_link_linear(words);
                self.unlisted(links, &mut wanted);
            }
            note(&mut stamps, key, self.link_stamp(item, links));
        }
        for row in self.every_side_row() {
            let (Row::Item(item) | Row::Answer(item) | Row::Member(item)) = row else {
                continue;
            };
            // These rows have no version of their own.
            let mut version = DefaultHasher::new();
            words_of(item).hash(&mut version);
            let links = links_of(
                &mut named,
                row.key(),
                version.finish(),
                item,
                &self.origins(),
            );
            note(&mut stamps, row.key(), self.link_stamp(item, links));
        }
        self.links.named = named;
        self.links.stamps = stamps;
        self.links.wants_trackers |= trackers;
        self.read_link_trackers();
        if wanted.is_empty() {
            return;
        }
        for id in &wanted {
            self.links.threads.insert(id.clone(), Read::Asking);
        }
        let call = Call::read(
            "orchestration.getThreadLinkMetadata",
            serde_json::json!({ "threadIds": wanted }),
        );
        self.call(call, move |main, answer| {
            for id in wanted {
                match &answer {
                    Ok(value) => {
                        let found = value.get(&id).and_then(|one| {
                            let title = one.get("title")?.as_str()?.to_owned();
                            let project = one["projectId"].as_str().map(str::to_owned);
                            Some((title, project))
                        });
                        main.links.threads.insert(id, Read::Ready(found));
                    }
                    Err(refusal) if refusal.tag == NOT_REACHED => {
                        main.links.threads.remove(&id);
                    }
                    Err(_) => {
                        main.links.threads.insert(id, Read::Failed);
                    }
                }
            }
            // Not after a call that never left: that would only call again.
            if !matches!(&answer, Err(refusal) if refusal.tag == NOT_REACHED) {
                main.each_pane(Self::follow_links);
            }
        });
    }

    /// Adds the threads of these links that neither the list nor the server's answers hold.
    fn unlisted(&self, links: &[ThreadLink], wanted: &mut Vec<String>) {
        let own = self.environment_id();
        for (environment, id) in links.iter().flat_map(|link| link.candidates(own)) {
            let listed = self.view.shell.thread(&id).is_some()
                || self.threads.row(&id).is_some()
                || self.links.threads.contains_key(&id);
            if environment == own && !listed && !wanted.contains(&id) {
                wanted.push(id);
            }
        }
    }

    /// What the message's chips of threads say and are drawn with; none for one without any.
    fn link_stamp(&self, item: &Item, links: &[ThreadLink]) -> Option<u64> {
        let given = match &item.kind {
            Kind::User { context, .. } => Some(context),
            _ => None,
        };
        let mut given = given.into_iter().flat_map(events::threads).peekable();
        if links.is_empty() && given.peek().is_none() {
            return None;
        }
        let mut stamp = DefaultHasher::new();
        for link in links {
            self.thread_chip(link, None).hash(&mut stamp);
            let project = self.chip_project(link);
            let drawn = project.map(|project| icon::version(self, &project.id));
            drawn.hash(&mut stamp);
        }
        for thread in given {
            let project = self.project_of_thread(thread);
            let drawn = project.map(|project| icon::version(self, &project.id));
            drawn.hash(&mut stamp);
        }
        Some(stamp.finish())
    }

    /// The pointer is on a link, or has left the links of the message. Returns when to look again.
    pub fn point_link(&mut self, url: Option<(&str, [f32; 4])>, now: Millis) -> Option<Millis> {
        let Some((url, rect)) = url else {
            return self.leave_link_card(now);
        };
        if let Some(pointed) = &mut self.links.pointed
            && pointed.url == url
        {
            pointed.rect = rect;
            if pointed.open {
                pointed.due = None;
            } else {
                pointed.due = pointed.due.or(Some(now + OPEN_AFTER));
            }
            return pointed.due;
        }
        self.links.pointed = self.link_names(url).map(|_| Pointed {
            url: url.to_owned(),
            rect,
            open: false,
            due: Some(now + OPEN_AFTER),
        });
        self.links.pointed.as_ref().and_then(|pointed| pointed.due)
    }

    /// The pointer came into the card, which stays.
    pub fn point_link_card(&mut self) {
        if let Some(pointed) = &mut self.links.pointed
            && pointed.open
        {
            pointed.due = None;
        }
    }

    /// The pointer left the link or its card. Returns when to look again.
    pub fn leave_link_card(&mut self, now: Millis) -> Option<Millis> {
        let pointed = self.links.pointed.as_mut()?;
        if !pointed.open {
            self.links.pointed = None;
            return None;
        }
        pointed.due = Some(now + CLOSE_AFTER);
        pointed.due
    }

    pub fn close_link_card(&mut self) {
        self.links.pointed = None;
    }

    /// Opens or closes the card whose wait is over. Returns whether it did, and when to look again.
    pub fn link_card_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let Some(pointed) = &mut self.links.pointed else {
            return (false, None);
        };
        match pointed.due {
            Some(due) if due > now => (false, Some(due)),
            Some(_) if pointed.open => {
                self.links.pointed = None;
                (true, None)
            }
            Some(_) => {
                pointed.open = true;
                pointed.due = None;
                let url = pointed.url.clone();
                self.read_link_card(&url, now);
                (true, None)
            }
            None => (false, None),
        }
    }

    /// The open card: the link's address and place, and what it names.
    #[must_use]
    pub fn link_card(&self) -> Option<(&str, [f32; 4], Named)> {
        let pointed = self.links.pointed.as_ref().filter(|pointed| pointed.open)?;
        let named = self.link_names(&pointed.url)?;
        Some((&pointed.url, pointed.rect, named))
    }

    #[must_use]
    pub fn pull_preview(&self, pull: &Pull) -> Option<&Read<Preview>> {
        self.links.pulls.get(&pull_key(pull))
    }

    /// The comment or commit the link names, for the card of its pull request.
    #[must_use]
    pub fn link_subject(&self, url: &str) -> Option<&Read<Option<Subject>>> {
        self.links.subjects.get(url)
    }

    #[must_use]
    pub fn issue_preview(&self, reference: &Reference) -> Option<&Read<Detail>> {
        self.links.issues.get(&format!("{reference:?}"))
    }

    /// The thread a link names: its id, title and project.
    #[must_use]
    pub fn card_thread(&self, link: &ThreadLink) -> Option<(String, String, Option<String>)> {
        self.linked_thread(link)
    }

    /// Reads the pull request's talk for a link to a comment or a commit of it.
    fn read_link_subject(&mut self, url: &str, pull: &Pull, now: Millis) {
        if link_subject::names(url).is_none() || !self.links.subjects.asks(url, now, PULL_FRESH) {
            return;
        }
        let call = Call::read(
            "pullRequests.activity",
            serde_json::json!({
                "projectId": pull.project, "host": pull.host,
                "repository": pull.repository, "number": pull.number,
            }),
        );
        let url = url.to_owned();
        self.call(call, move |main, answer| {
            let subject = answer.ok().map(|value| link_subject::subject(&url, &value));
            main.links.subjects.hear(&url, now, subject);
        });
    }

    /// Asks the server what the card shows, unless it was just read or is on its way.
    fn read_link_card(&mut self, url: &str, now: Millis) {
        match self.link_names(url) {
            Some(Named::Pull(pull)) => {
                self.read_link_subject(url, &pull, now);
                let key = pull_key(&pull);
                if !self.links.pulls.asks(&key, now, PULL_FRESH) {
                    return;
                }
                let call = Call::read(
                    "pullRequests.preview",
                    serde_json::json!({
                        "projectId": pull.project, "host": pull.host,
                        "repository": pull.repository, "number": pull.number,
                    }),
                );
                self.call(call, move |main, answer| {
                    let preview =
                        { answer.ok() }.and_then(|value| serde_json::from_value(value).ok());
                    main.links.pulls.hear(&key, now, preview);
                });
            }
            Some(Named::Issue(reference)) => {
                let key = format!("{reference:?}");
                if !self.links.issues.asks(&key, now, ISSUE_FRESH) {
                    return;
                }
                self.call(issues::detail(&reference, false), move |main, answer| {
                    let detail = answer.ok().and_then(|value| Detail::read(value).ok());
                    main.links.issues.hear(&key, now, detail);
                });
            }
            _ => {}
        }
    }
}

/// Used by the scenes and tests: the identity of a project made up.
#[must_use]
pub fn identity(provider: &str, key: &str) -> Identity {
    Identity {
        canonical_key: key.to_owned(),
        provider: Some(provider.to_owned()),
        display_name: key.split_once('/').map(|(_, path)| path.to_owned()),
        ..Identity::default()
    }
}
