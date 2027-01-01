//! The command palette (⌘K): what it lists, and what picking a row means. After
//! `CommandPalette.tsx`; only what works in this app is in it. The order is upstream's own ranking
//! ([`talia_native_client::palette`]).

use std::collections::HashSet;
use std::sync::Arc;

use rune::{TextEdit, WakeKey};
use talia_native_client::Call;
use talia_native_client::appearance as look_settings;
use talia_native_client::connection::State as Connection;
use talia_native_client::find::{self, Match};
use talia_native_client::glance::{self, Mark};
use talia_native_client::palette::{self as rank, By, Choice, Groups, Hit, Kind};
use talia_native_client::palette_rest::Target;
use talia_native_client::preferences;
use talia_native_client::settings::Appearance;
use talia_native_client::shell::groups::{Group as Repository, Member};
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::themes::{self, Mode};
use talia_native_client::thread_groups::Group as ThreadGroup;
use talia_native_client::thread_menu::{self as menu, Item, Support};
use talia_native_client::thread_pulls;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::{self, Preset};
use talia_native_client::time::{Millis, age, millis};
use talia_native_client::updater::states::Action as Update;

use super::find::{Empty, Searcher};
use super::forwards::PortAct;
use super::kept_list::Names;
use super::palette_rest::LAYOUT;
use super::preferences::page_of;
use super::settings::Page as Settings;
use super::threads::menu::Copied;
use super::*;
use crate::composer;
use crate::labs_view;
use crate::surfaces::beside;

/// The wake of the palette's wait before it searches messages.
pub(crate) const WAKE: WakeKey = WakeKey::new(35);

#[derive(Default)]
pub struct State {
    open: Option<Palette>,
    /// The threads whose agent session is being restarted.
    pub(super) restarting: HashSet<String>,
    /// What this server finds in its messages for the palette of another, which is shown.
    beside: Searcher,
}

/// What the palette lists from every server, where more than one is saved.
struct Over<'a> {
    /// Each server's environment and screen, the shown one first.
    servers: Vec<(&'a str, &'a Main)>,
    groups: Vec<Repository<'a>>,
    names: Arc<Names>,
    /// Where a thread without a project starts.
    scratch: Option<&'a str>,
}

impl Over<'_> {
    /// What the server's machine is called.
    fn machine(&self, server: &str) -> Option<String> {
        let found = self.servers.iter().find(|(id, _)| *id == server);
        let name = found.map(|(_, screen)| screen.environment.clone());
        name.filter(|name| !name.is_empty())
    }
}

/// A thread the palette may list.
struct Candidate {
    /// The environment of its server, where that one is not shown.
    there: Option<String>,
    id: String,
    /// Its row; where an earlier server has one of this id, under another.
    row: Arc<ThreadRow>,
    /// The word of its row, as its server is reached.
    status: Option<Mark>,
}

/// Where "New thread" begins one.
enum Begins {
    /// On the shown server, in the project of the open thread, else its first.
    Here,
    /// In this project of this server.
    There(String, String),
    /// The projects are offered.
    Asks,
}

/// `command` on the screen of `server`, or here.
fn on(server: Option<&str>, command: Command) -> Command {
    match server {
        Some(server) => Command::There(server.to_owned(), Box::new(command)),
        None => command,
    }
}

pub struct Palette {
    pub input: TextEdit,
    search: Searcher,
    /// The row Return runs, counted through the groups.
    highlighted: usize,
    /// The row that somebody chose, and the first of the list of ports, kept by what it does: rows
    /// come and go under the keys, as when a server has only just answered, and Return must not run
    /// another one.
    held: Option<Command>,
    pub page: Page,
    /// What was typed in each list above this one, for Back to put there again.
    typed_above: Vec<String>,
    /// Ranking is relative to this, so that rows do not move as time passes.
    opened: Millis,
}

/// See [`Main::palette_standing`].
#[derive(PartialEq)]
pub(super) struct Standing {
    typed: String,
    page: Page,
    highlighted: usize,
    held: Option<Command>,
    answers: [Option<String>; 2],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Root,
    NewThreadIn,
    Appearance,
    Theme,
    OpenBeside,
    Layout,
    Snooze,
    CopyOther,
    /// The groups the thread can join.
    Group,
    AutoSettle,
    /// "Forwarded ports", and one forward of it, by its port of this machine.
    Forwards,
    Forwarded(u16),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    NewThread(String),
    ChooseProject,
    AddProject,
    /// A picture of a window for the message ([`super::snapshot`]).
    TakeSnapShot,
    /// The next step of the update of the app.
    UpdateTalia,
    ChooseAppearance,
    Appearance(Appearance),
    BlackChrome,
    ChooseTheme,
    /// A theme's id; "" is the app's own look.
    Theme(String),
    ThemeEditor,
    /// The list by project folders, on or off.
    Folders(bool),
    /// The short list of threads, or the cards.
    ShortList(bool),
    WithoutProject,
    GoToFile,
    SearchFiles,
    Pulls,
    Issues,
    Workflows,
    Usage,
    Settings(Settings),
    ProjectSettings(String),
    ChooseWorkspace,
    /// `chat.find` in the thread.
    Find,
    ChooseBeside,
    /// What the letter of a row of the launcher opens.
    Beside(char),
    ChooseLayout,
    Layout(&'static str),
    /// The keyboard to the next part of the window, or to the one before.
    FocusArea(bool),
    /// The sheet of every shortcut.
    ShortcutSheet,
    /// The box in the window's corner.
    ReportProblem,
    ChooseSnooze,
    Snooze(String, Preset),
    SnoozeForm(String),
    ContinueElsewhere(String),
    ChooseCopy,
    CopyOf(String, Copied),
    /// An entry of the thread's own menu.
    Menu(String, Item),
    ChooseGroup,
    /// A thread, and what to do about its group.
    Group(String, GroupWay),
    ChooseAutoSettle,
    /// A thread, and whether it settles as the settings say.
    AutoSettle(String, bool),
    /// The panel with every subagent of the thread.
    Subagents,
    NewProject,
    /// "Use talia in another app".
    UseElsewhere,
    /// The pairing screen, and the settings' page of the saved servers afterwards.
    AddEnvironment,
    RenameEnvironment(String),
    /// Asks on the settings' page first.
    RemoveEnvironment(String),
    /// A row that is greyed: what it would do.
    Off(Box<Command>),
    PinProject(String, bool),
    /// A setting, by the web app's id.
    Setting(&'static str),
    /// Puts `value` on the clipboard and says `done`.
    Copy {
        value: String,
        done: &'static str,
    },
    LinkPull,
    LinkedItems,
    /// The terminal that the panel shows gets another part, under it where this is true.
    SplitTerminal(bool),
    RestartSession(String),
    /// Of the open thread.
    Act(String, RowAction),
    /// A thread, and the message of it to go to.
    Thread(String, Option<String>),
    /// The newest thread of a project, or a new one.
    Project(String),
    /// A row of "Forwarded ports".
    Ports(PortAct),
    /// On the screen of another server, which is shown for it.
    There(String, Box<Command>),
}

/// What the palette does about a thread's group.
#[derive(Clone, Debug, PartialEq)]
pub enum GroupWay {
    /// Asks which, or for the name of a new one.
    Ask,
    Join(ThreadGroup),
    Leave,
}

/// What the rows depend on that a server's screen does not hold.
#[derive(Clone, Copy, Default)]
struct Around<'a> {
    /// A picture of another window can be taken.
    snaps: bool,
    /// A newer version of the app can be fetched or installed.
    updates: bool,
    /// The app can put its `talia` command into this computer's terminal.
    command: bool,
    /// The groups the thread in front can join.
    groups: &'a [ThreadGroup],
    /// Every saved server: its environment and its name.
    machines: &'a [(String, String)],
}

/// What a row is, and what stands in it beside its title.
#[derive(Clone, Debug)]
pub enum Shape {
    Action {
        /// Under the title.
        under: String,
        /// The one in use of a list of choices.
        current: bool,
        /// The command whose keys are shown.
        keys: Option<&'static str>,
        /// It opens a list of its own.
        more: bool,
    },
    Project {
        root: String,
    },
    /// A thread listed before anything is typed: one line.
    Recent {
        provider: String,
        branch: Option<String>,
        time: String,
    },
    Thread {
        project: String,
        time: String,
        /// Why it is listed, where its title shows nothing of what is typed.
        why: Option<String>,
    },
    /// A thread listed for the words of a message.
    Message {
        project: String,
        time: String,
        hit: Match,
    },
}

/// What the palette calls the status of a thread (`resolveThreadStatusPill`): longer words than
/// the list's cards have, and none for a thread that only woke.
#[must_use]
pub(crate) fn pill(mark: Mark) -> Option<&'static str> {
    Some(match mark {
        Mark::Approval => "Pending Approval",
        Mark::Input => "Awaiting Input",
        Mark::NeedsYou => "Needs you",
        Mark::Request => "Guest Request",
        Mark::Connecting | Mark::SettingUp => "Connecting",
        Mark::Reconnecting => "Reconnecting",
        Mark::Unapproved => "Waiting for approval",
        Mark::Offline => "Offline",
        Mark::Goal | Mark::Working => "Working",
        Mark::Waiting => "Waiting",
        Mark::Limited | Mark::Failed => "Failed",
        Mark::Done => "Completed",
        Mark::Woke => return None,
    })
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub command: Command,
    pub title: String,
    /// The end of the title, drawn heavier: the project of a new thread.
    pub strong: String,
    pub shape: Shape,
    /// Where the row begins or opens something, on a project's row with several servers.
    pub machine: Option<String>,
    /// The word of a thread's row (`resolveThreadStatusPill`).
    pub status: Option<Mark>,
}

impl Entry {
    /// The title as one text.
    #[must_use]
    pub fn name(&self) -> String {
        format!("{}{}", self.title, self.strong)
    }

    /// What a screen reader is told: the title, then the word of its status and the machine, each
    /// where there is one.
    #[must_use]
    pub fn spoken(&self) -> String {
        let status = self.status.and_then(pill);
        let parts = [
            Some(self.name()),
            status.map(str::to_owned),
            self.machine.clone(),
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

pub struct Group {
    pub label: &'static str,
    pub entries: Vec<Entry>,
}

#[derive(Default)]
pub struct Listed {
    pub groups: Vec<Group>,
    /// The query the hits were found for.
    pub hit_query: String,
    /// How far the search in messages is, for what stands where there is no row.
    pub searching: Option<Empty>,
}

/// A row with the texts a query is compared with beside its title.
struct Offer {
    entry: Entry,
    terms: Vec<String>,
    /// Found after all others.
    secondary: bool,
}

impl Offer {
    fn words(&self) -> Vec<String> {
        let name = self.entry.name();
        let mut words = self.terms.clone();
        if words.first() != Some(&name) {
            words.insert(0, name);
        }
        words
    }
}

fn choices<'a>(offers: &[Offer]) -> Vec<Choice<'a>> {
    let choice = |offer: &Offer| Choice {
        by: By::Words(offer.words()),
        secondary: false,
    };
    let choice = |offer: &Offer| Choice {
        secondary: offer.secondary,
        ..choice(offer)
    };
    offers.iter().map(choice).collect()
}

fn action(command: Command, title: &str, terms: &[&str]) -> Offer {
    Offer {
        entry: Entry {
            command,
            title: title.to_owned(),
            strong: String::new(),
            shape: Shape::Action {
                under: String::new(),
                current: false,
                keys: None,
                more: false,
            },
            machine: None,
            status: None,
        },
        terms: terms.iter().map(|&term| term.to_owned()).collect(),
        secondary: false,
    }
}

impl Offer {
    fn more(mut self) -> Self {
        if let Shape::Action { more, .. } = &mut self.entry.shape {
            *more = true;
        }
        self
    }

    fn keys(mut self, command: &'static str) -> Self {
        if let Shape::Action { keys, .. } = &mut self.entry.shape {
            *keys = Some(command);
        }
        self
    }

    /// Greyed where `off`: it stays in the list and does nothing.
    fn off(mut self, off: bool) -> Self {
        if off {
            self.entry.command = Command::Off(Box::new(self.entry.command));
        }
        self
    }

    fn under(mut self, text: &str) -> Self {
        if let Shape::Action { under, .. } = &mut self.entry.shape {
            text.clone_into(under);
        }
        self
    }
}

/// `formatRelativeTimeLabel`.
fn ago(then: Millis, now: Millis) -> String {
    match age(then, now) {
        age if age == "now" => "just now".to_owned(),
        age => format!("{age} ago"),
    }
}

fn last_used(thread: &ThreadRow) -> Millis {
    thread.used.activity_at.unwrap_or(thread.at)
}

fn appearance_offers(appearance: Appearance, black: bool) -> Vec<Offer> {
    let choices = [
        (Appearance::System, "System"),
        (Appearance::Light, "Light"),
        (Appearance::Dark, "Dark"),
    ];
    let marked = |command: Command, name: &str, on: bool| {
        let mut offer = action(command, name, &[name, "appearance", "mode"]);
        if let Shape::Action { current, .. } = &mut offer.entry.shape {
            *current = on;
        }
        offer
    };
    let black = black && appearance == Appearance::Light;
    let offer = |(choice, name): (Appearance, &str)| {
        let on = choice == appearance && !(black && choice == Appearance::Light);
        marked(Command::Appearance(choice), name, on)
    };
    let mut offers: Vec<Offer> = choices.into_iter().map(offer).collect();
    // Between "Light" and "Dark", as the web app lists it.
    offers.insert(2, marked(Command::BlackChrome, "Black chrome", black));
    offers
}

impl Main {
    #[must_use]
    pub fn palette(&self) -> Option<&Palette> {
        self.palette.open.as_ref()
    }

    /// What decides which row is lit, as far as it changes under somebody's hands.
    pub(super) fn palette_standing(&self) -> Option<Standing> {
        let open = self.palette()?;
        Some(Standing {
            typed: open.input.text.clone(),
            page: open.page,
            highlighted: open.highlighted,
            held: open.held.clone(),
            answers: [&open.search, &self.palette.beside].map(Searcher::answers),
        })
    }

    /// The text of the palette's field, for the field to edit.
    pub fn palette_input(&mut self) -> Option<&mut TextEdit> {
        self.palette.open.as_mut().map(|palette| &mut palette.input)
    }

    pub fn open_palette(&mut self, now: Millis) {
        self.close_row_menu();
        self.places.menu = false;
        self.places.editing = None;
        self.palette.open = Some(Palette {
            input: TextEdit::default(),
            search: Searcher::default(),
            highlighted: 0,
            held: None,
            page: Page::Root,
            typed_above: Vec::new(),
            opened: now,
        });
        // For "Forwarded ports".
        self.check_again();
        self.ask_what_is_allowed();
        // Its list of ports names the servers, whether the card shows them or not.
        self.sync_browser();
    }

    pub fn close_palette(&mut self) {
        self.palette.open = None;
    }

    /// The field was edited. Returns when [`Main::palette_tick`] is due.
    pub fn palette_changed(&mut self, now: Millis) -> Option<Millis> {
        let palette = self.palette.open.as_mut()?;
        palette.highlighted = 0;
        palette.held = None;
        let query = find::normalize(&palette.input.text);
        let actions_only = query.starts_with('>');
        let query = if actions_only { String::new() } else { query };
        palette.search.changed(query, now)
    }

    /// Asks the server once the field has rested. Returns when to come again.
    pub fn palette_tick(&mut self, now: Millis) -> Option<Millis> {
        let search = &mut self.palette.open.as_mut()?.search;
        let Some(query) = search.take_due(now) else {
            return search.due;
        };
        let call: Call = find::call(&query, &[]);
        self.call(call, move |main, answer| {
            // An answer to what the field no longer holds is of no use.
            if let Some(palette) = &mut main.palette.open
                && palette.search.query == query
            {
                palette.search.answered(query, answer);
            }
        });
        None
    }

    /// What the palette of this screen searches messages for.
    pub(crate) fn palette_query(&self) -> String {
        let open = self.palette.open.as_ref();
        open.map(|one| one.search.query.clone()).unwrap_or_default()
    }

    /// Searches this server's messages for the palette of another, which holds `query`. Returns
    /// when to come again.
    pub(crate) fn palette_beside(&mut self, query: &str, now: Millis) -> Option<Millis> {
        let search = &mut self.palette.beside;
        search.changed(query.to_owned(), now);
        let Some(query) = search.take_due(now) else {
            return search.due;
        };
        let call: Call = find::call(&query, &[]);
        self.call(call, move |main, answer| {
            if main.palette.beside.query == query {
                main.palette.beside.answered(query, answer);
            }
        });
        None
    }

    /// Goes into a list of choices, or back to the first page.
    pub fn palette_enter(&mut self, page: Page) {
        if let Some(palette) = &mut self.palette.open {
            palette.typed_above.push(palette.input.text.clone());
        }
        self.palette_show(page, String::new());
    }

    fn palette_show(&mut self, page: Page, typed: String) {
        // The first row of a list of ports is lit from the start.
        let held = match page {
            Page::Forwards => self.port_rows(None, ""),
            Page::Forwarded(of) => self.port_rows(Some(of), ""),
            _ => Vec::new(),
        };
        let held = held.first().map(|row| Command::Ports(row.act));
        if let Some(palette) = &mut self.palette.open {
            palette.page = page;
            palette.held = held;
            palette.highlighted = 0;
            palette.input.replace_text(typed);
            // The messages found go with the list; words put back ask again, as typed ones do.
            palette.search.changed(String::new(), 0);
        }
    }

    /// Back from a list of choices; false on the first page.
    pub fn palette_back(&mut self) -> bool {
        let deeper = self.palette().is_some_and(|one| one.page != Page::Root);
        if deeper {
            let one = self.palette().map(|one| one.page);
            let page = match one {
                Some(Page::Forwarded(_)) => Page::Forwards,
                _ => Page::Root,
            };
            let typed = self
                .palette
                .open
                .as_mut()
                .and_then(|one| one.typed_above.pop());
            self.palette_show(page, typed.unwrap_or_default());
        }
        deeper
    }

    /// The row the pointer is on, or the keys went to.
    pub fn palette_point(&mut self, row: usize) {
        if let Some(palette) = &mut self.palette.open {
            palette.highlighted = row;
            palette.held = None;
        }
    }

    /// Keeps `command`'s row lit, however the rows around it change.
    pub fn palette_hold(&mut self, command: &Command) {
        if let Some(palette) = &mut self.palette.open {
            palette.held = Some(command.clone());
        }
    }

    /// The row that is lit in `commands`, which are the rows as they are now.
    #[must_use]
    pub fn palette_lit<'a>(&self, commands: impl Iterator<Item = &'a Command>) -> usize {
        let commands: Vec<&Command> = commands.collect();
        let at = self.palette_highlighted(commands.len());
        let Some(held) = self.palette().and_then(|one| one.held.as_ref()) else {
            return at;
        };
        // Where it was is asked first: two rows can do the same.
        if commands.get(at) == Some(&held) {
            return at;
        }
        let moved = commands.iter().position(|command| *command == held);
        moved.unwrap_or(at)
    }

    /// The row Return runs, of `count`.
    #[must_use]
    pub fn palette_highlighted(&self, count: usize) -> usize {
        let at = self.palette().map_or(0, |one| one.highlighted);
        at.min(count.saturating_sub(1))
    }

    /// Down or up in the rows, around the end. Returns the row now highlighted.
    pub fn palette_move(&mut self, down: bool, count: usize) -> usize {
        let from = self.palette_highlighted(count);
        let step = if down { 1 } else { count.saturating_sub(1) };
        let next = (from + step) % count.max(1);
        self.palette_point(next);
        next
    }

    /// The project a new thread is started in from here: the open thread's, else the first.
    fn project_here(&self) -> Option<(String, String)> {
        let projects = &self.view.shell.projects;
        let open = self.thread_row().map(|row| row.project_id.as_str());
        let project = open
            .and_then(|id| projects.iter().find(|project| project.id == id))
            .or_else(|| self.first_project())?;
        Some((project.id.clone(), project.title.clone()))
    }

    /// The thread the user sees; none while the settings or a page are in front.
    pub(super) fn thread_in_front(&self) -> Option<&str> {
        let covered = self.settings_page().is_some() || self.page().is_some();
        self.thread_id().filter(|_| !covered)
    }

    /// A conversation is in front: the thread, or one beside a workflow's run with the keyboard.
    fn reads_in_front(&self) -> bool {
        let beside_run = || {
            self.settings_page().is_none()
                && self.page() == Some(super::pages::Page::Workflows)
                && self.side_has_keyboard().is_some()
                && self.side_has_keyboard() == self.side_shown()
        };
        self.thread_in_front().is_some() || beside_run()
    }

    /// What can be done with the thread in front: the entries of its own menu
    /// (`useCommandPaletteThreadActions`).
    fn thread_offers(&self, now: Millis, groups: &[ThreadGroup]) -> Vec<Offer> {
        let Some(row) = self.thread_in_front().and_then(|id| self.listed(id)) else {
            return Vec::new();
        };
        let mut offers = Vec::new();
        // Pin, Settle and Snooze are offered before the server has said what it can do, as
        // the list of threads offers them.
        let support = Support {
            loaded: true,
            ..self.menu_support(row)
        };
        for entry in menu::header(row, now, support) {
            let item = entry.item;
            let words = menu::words(item, row);
            let id = || row.id.clone();
            let act = |kind: RowAction| action(Command::Act(id(), kind), &words, &[]);
            let own = |command: Command| action(command, &words, &[]);
            let offer = match item {
                // The palette has its own rows for these, and no field for a title.
                Item::NewSideChat
                | Item::Find
                | Item::Rename
                | Item::CopyLink
                | Item::ShareWithGuest
                | Item::ProjectSettings => continue,
                Item::Pin => act(RowAction::Pin).keys("thread.pin"),
                Item::Unpin => act(RowAction::Unpin).keys("thread.pin"),
                Item::Settle => act(RowAction::Settle).keys("thread.settle"),
                Item::Unsettle => act(RowAction::Unsettle).keys("thread.settle"),
                Item::Snooze => own(Command::ChooseSnooze).more(),
                Item::Wake => act(RowAction::Wake),
                Item::Retitle => act(RowAction::RegenerateTitle).keys("thread.regenerateTitle"),
                Item::MarkUnread => act(RowAction::MarkUnread),
                Item::Archive => act(RowAction::Archive),
                // The app asks before anything is deleted.
                Item::Delete => act(RowAction::Delete),
                Item::NewThread | Item::Move | Item::TurnIntoProject => {
                    own(Command::Menu(id(), item))
                }
                Item::ContinueElsewhere => own(Command::ContinueElsewhere(id())),
                Item::Group if groups.is_empty() => own(Command::Group(id(), GroupWay::Ask)),
                Item::Group => {
                    let words = words.trim_end_matches('\u{2026}');
                    action(Command::ChooseGroup, words, &[]).more()
                }
                Item::Ungroup => own(Command::Group(id(), GroupWay::Leave)),
                Item::AutoSettle => own(Command::ChooseAutoSettle).more(),
                Item::CopyOther => own(Command::ChooseCopy).more(),
            };
            let gone = item == Item::Delete && self.is_deleting(&row.id);
            offers.push(offer.off(!entry.enabled || gone));
        }
        offers
    }

    /// What "Add to group" holds: the groups there are, then a new one.
    fn group_offers(&self, groups: &[ThreadGroup]) -> Vec<Offer> {
        let Some(row) = self.thread_in_front().and_then(|id| self.listed(id)) else {
            return Vec::new();
        };
        if groups.is_empty() {
            return Vec::new();
        }
        let offer =
            |way: GroupWay, name: &str| action(Command::Group(row.id.clone(), way), name, &[]);
        let join = groups
            .iter()
            .map(|group| offer(GroupWay::Join(group.clone()), &group.name));
        join.chain([offer(GroupWay::Ask, "New group\u{2026}")])
            .collect()
    }

    /// The two ways of "Auto-settle behavior", the one in use marked.
    fn auto_settle_offers(&self) -> Vec<Offer> {
        let Some(row) = self.thread_in_front().and_then(|id| self.listed(id)) else {
            return Vec::new();
        };
        let support = self.menu_support(row);
        if !support.auto_settle {
            return Vec::new();
        }
        let way = |words: &str, enabled: bool| {
            let mut offer = action(Command::AutoSettle(row.id.clone(), enabled), words, &[]);
            if let Shape::Action { current, .. } = &mut offer.entry.shape {
                *current = row.menu.never_settles != enabled;
            }
            offer.off(support.read_only)
        };
        vec![way("Follow settings", true), way("Never", false)]
    }

    /// The times of "Snooze", and the form for another one.
    fn snooze_offers(&self, now: Millis) -> Vec<Offer> {
        let Some(thread) = self.thread_in_front() else {
            return Vec::new();
        };
        let presets = snooze::presets(self.server_config().value(), now);
        let mut offers: Vec<Offer> = presets
            .into_iter()
            .map(|preset| {
                let (label, when) = (preset.label.clone(), preset.when.clone());
                let command = Command::Snooze(thread.to_owned(), preset);
                action(command, &label, &[]).under(&when)
            })
            .collect();
        let form = Command::SnoozeForm(thread.to_owned());
        offers.push(action(form, "Custom\u{2026}", &[]));
        offers
    }

    /// What "Copy other" holds (`copyChildren`).
    fn copy_offers(&self) -> Vec<Offer> {
        let Some(row) = self.thread_in_front().and_then(|id| self.listed(id)) else {
            return Vec::new();
        };
        let copy = |title, what| action(Command::CopyOf(row.id.clone(), what), title, &[]);
        let mut offers = vec![copy("Thread ID", Copied::ThreadId)];
        if row.branch.is_some() {
            offers.push(copy("Branch", Copied::Branch));
        }
        if !row.cwd.is_empty() {
            offers.push(copy("Path", Copied::Path));
        }
        offers
    }

    /// What "Open beside\u{2026}" holds.
    fn beside_offers(&self) -> Vec<Offer> {
        if self.thread_in_front().is_none() {
            return Vec::new();
        }
        let offer = |(letter, name): (char, &str)| {
            let words = [name.to_lowercase(), letter.to_string()];
            let terms = [words[0].as_str(), words[1].as_str()];
            action(Command::Beside(letter), name, &terms)
        };
        beside(self).into_iter().map(offer).collect()
    }

    /// What "Layout\u{2026}" holds: the commands that would change something.
    fn layout_offers(&self) -> Vec<Offer> {
        let there = LAYOUT.iter().filter(|one| self.can_lay_out(one.0));
        let offer = |&(command, title, own): &(&'static str, &str, &[&str])| {
            let lower = title.to_lowercase();
            let mut terms = vec![lower.as_str(), "layout", "pane"];
            terms.extend_from_slice(own);
            action(Command::Layout(command), title, &terms).keys(command)
        };
        there.map(offer).collect()
    }

    /// "Add to group", or "Move to group" for a thread that is in one.
    fn group_words(&self) -> &'static str {
        let row = self.thread_in_front().and_then(|id| self.listed(id));
        if row.is_some_and(|row| row.group.is_some()) {
            "Move to group"
        } else {
            "Add to group"
        }
    }

    /// The lists that open from the first page: the name of each and what it holds.
    fn page_lists(
        &self,
        over: Option<&Over>,
        now: Millis,
        appearance: Appearance,
        groups: &[ThreadGroup],
    ) -> Vec<(Page, &'static str, Vec<Offer>)> {
        let projects = match self.project_here() {
            Some(_) => self.project_offers(over, false),
            None => Vec::new(),
        };
        let snoozable = self.thread_in_front().and_then(|id| self.listed(id));
        let times = match snoozable {
            Some(row) if row.section != Section::Snoozed && row.can_snooze(now) => {
                self.snooze_offers(now)
            }
            _ => Vec::new(),
        };
        vec![
            (Page::NewThreadIn, "New thread in...", projects),
            (
                Page::Appearance,
                "Change appearance",
                appearance_offers(appearance, look_settings::black_chrome(self.device())),
            ),
            (Page::Theme, "Change theme", self.theme_offers(appearance)),
            (Page::Snooze, "Snooze", times),
            (Page::CopyOther, "Copy other", self.copy_offers()),
            (Page::Group, self.group_words(), self.group_offers(groups)),
            (
                Page::AutoSettle,
                "Auto-settle behavior",
                self.auto_settle_offers(),
            ),
            (
                Page::OpenBeside,
                "Open beside\u{2026}",
                self.beside_offers(),
            ),
            (Page::Layout, "Layout\u{2026}", self.layout_offers()),
            (
                Page::Forwards,
                "Forwarded ports",
                self.port_offers(None, ""),
            ),
        ]
    }

    /// "Copy prompt link", with and without what it runs on.
    fn prompt_offers(&self) -> Vec<Offer> {
        let link = |context, title, terms: &[&str]| {
            let value = self.prompt_link(context)?;
            let done = "Prompt link copied";
            Some(action(Command::Copy { value, done }, title, terms))
        };
        let plain = ["copy", "share", "prompt", "link"];
        let full = ["copy", "share", "prompt", "link", "repository", "model"];
        let Some(first) = link(false, "Copy prompt link", &plain) else {
            return Vec::new();
        };
        let second = link(true, "Copy prompt link with repo and model", &full);
        [Some(first), second].into_iter().flatten().collect()
    }

    /// Pinning the project in use, where the server keeps pins.
    fn pin_offer(&self, project: &str, title: &str) -> Option<Offer> {
        if !self.organizes_projects() {
            return None;
        }
        let mut projects = self.view.shell.projects.iter();
        let project = projects.find(|one| one.id == project)?;
        let pinned = project.pinned;
        let words = if pinned {
            "Unpin project"
        } else {
            "Pin project"
        };
        let command = Command::PinProject(project.id.clone(), !pinned);
        let terms = ["pin", "unpin", "project", "favorite"];
        Some(action(command, words, &terms).under(title))
    }

    /// The rows of "Forwarded ports" ([`super::forwards`]).
    fn port_offers(&self, of: Option<u16>, typed: &str) -> Vec<Offer> {
        let offer = |row: super::forwards::PortRow| {
            let terms: Vec<&str> = row.terms.iter().map(String::as_str).collect();
            let offer = action(Command::Ports(row.act), &row.title, &terms).under(&row.under);
            if row.more { offer.more() } else { offer }
        };
        self.port_rows(of, typed).into_iter().map(offer).collect()
    }

    /// The commands of the first page.
    fn action_offers(&self, over: Option<&Over>, now: Millis, around: Around) -> Vec<Offer> {
        let mut offers = Vec::new();
        let mut here = self.project_here();
        if let (Some(over), Some((id, title))) = (over, &mut here) {
            let shown = over.servers[0].0;
            if let Some(name) = over.names.title(shown, id) {
                name.clone_into(title);
            }
        }
        if self.thread_in_front().is_some() && self.chooses_workspace() {
            let terms = ["branch", "worktree", "checkout", "workspace"];
            let command = Command::ChooseWorkspace;
            offers.push(action(command, "Choose workspace", &terms).keys("composer.workspace"));
        }
        if let Some((id, title)) = &here {
            let mut new = action(
                Command::NewThread(id.clone()),
                "New thread in ",
                &["new thread", "chat", "create", "draft"],
            );
            title.clone_into(&mut new.entry.strong);
            new.entry.machine = over.and_then(|over| over.machine(over.servers[0].0));
            offers.push(new.keys("chat.newLocal"));
            offers.push(
                action(
                    Command::ChooseProject,
                    "New thread in...",
                    &["new thread", "project", "pick", "choose", "select"],
                )
                .more(),
            );
        }
        if self.starts_without_project(over) {
            let terms = [
                "new thread",
                "no project",
                "without project",
                "none",
                "chat",
            ];
            let title = "New thread without a project";
            offers.push(
                action(Command::WithoutProject, title, &terms).keys("chat.newWithoutProject"),
            );
        }
        if self.reads_in_front() && self.finds(self.side_has_keyboard()) {
            let terms = ["find", "search", "messages", "plans"];
            offers.push(action(Command::Find, "Find in current thread", &terms).keys("chat.find"));
        }
        if self.has_port_list() {
            let terms = [
                "forward port",
                "port forwarding",
                "forwarded ports",
                "ports",
                "tunnel",
            ];
            let list = Command::Ports(PortAct::List);
            offers.push(action(list, "Forwarded ports", &terms).more());
        }
        offers.extend(self.prompt_offers());
        offers.extend(self.open_thread_offers());
        offers.extend(self.thread_offers(now, around.groups));
        offers.extend(self.split_offers());
        if !self.beside_offers().is_empty() {
            let terms = [
                "open beside",
                "side pane",
                "diff",
                "files",
                "browser",
                "pull request",
                "linked pull requests",
                "device",
                "terminal",
            ];
            let title = "Open beside\u{2026}";
            offers.push(action(Command::ChooseBeside, title, &terms).more());
        }
        if !self.layout_offers().is_empty() {
            let terms = [
                "layout",
                "panes",
                "columns",
                "split",
                "focus pane",
                "move pane",
                "workspaces",
            ];
            offers.push(action(Command::ChooseLayout, "Layout\u{2026}", &terms).more());
        }
        offers.extend(self.file_offers());
        if self.new_projects_root().is_some() {
            let terms = [
                "new project",
                "create project",
                "empty",
                "repository",
                "repo",
                "git init",
            ];
            offers.push(action(Command::NewProject, "New project", &terms));
        }
        offers.push(add_project());
        if around.snaps {
            let terms = [
                "take snapshot",
                "snapshot",
                "screenshot",
                "capture",
                "window",
            ];
            offers.push(action(Command::TakeSnapShot, "Take snapshot", &terms));
        }
        if around.updates {
            let terms = [
                "update talia",
                "update",
                "restart",
                "new version",
                "install",
            ];
            offers.push(action(Command::UpdateTalia, "Update talia", &terms));
        }
        if around.command {
            let terms = [
                "install talia command",
                "talia command",
                "cli",
                "terminal",
                "shell",
                "path",
                "uninstall",
                "remove",
            ];
            // The page says which file it is, before anything is pressed.
            let page = Command::Settings(Settings::About);
            let title = "Install the talia command in your terminal";
            offers.push(action(page, title, &terms));
        }
        offers.push(
            action(
                Command::ChooseAppearance,
                "Change appearance",
                &[
                    "change appearance",
                    "light",
                    "dark",
                    "system",
                    "black chrome",
                    "mode",
                    "toggle",
                ],
            )
            .more(),
        );
        let theme_terms = ["change theme", "appearance", "colors", "palette"];
        offers.push(
            action(Command::ChooseTheme, "Change theme", &theme_terms)
                .keys("theme.select")
                .more(),
        );
        let editor_terms = ["theme", "appearance", "colors", "palette", "customize"];
        offers.push(
            action(Command::ThemeEditor, "Toggle theme editor", &editor_terms)
                .keys("themeEditor.toggle"),
        );
        // Only on a device that has read what Labs is (`boringSidebarEnabled !== null`).
        if self.device().on(labs_view::ACCEPTED) {
            let on = folders::on(self);
            let title = if on {
                "Turn off boring sidebar"
            } else {
                "Turn on boring sidebar"
            };
            let terms = [
                "toggle boring sidebar",
                "group by project",
                "project folders",
                "Boring sidebar (group by project)",
            ];
            offers.push(action(Command::Folders(!on), title, &terms));
        }
        let short = short_list::on(self);
        let title = if short {
            "Show thread list as cards"
        } else {
            "Show short thread list"
        };
        let terms = ["thread list", "sidebar", "short", "cards", "compact"];
        offers.push(action(Command::ShortList(!short), title, &terms));
        offers.push(action(Command::Pulls, "Open pull requests", &pulls_terms()));
        offers.push(action(
            Command::Issues,
            "Open issues",
            &["issues", "issue", "bugs", "tracker", "github", "triage"],
        ));
        let terms = [
            "mcp",
            "connector",
            "another app",
            "poke",
            "claude",
            "chatgpt",
            "grok",
            "muse",
            "instinct",
            "openclaw",
            "hermes",
        ];
        let title = "Use talia in another app (MCP)";
        offers.push(action(Command::UseElsewhere, title, &terms));
        if self.workflows_on() {
            let terms = [
                "workflows",
                "workflow",
                "runs",
                "automation",
                "definitions",
                "schedule",
            ];
            offers.push(action(Command::Workflows, "Open workflows", &terms));
        }
        let terms = [
            "usage",
            "use",
            "tokens",
            "cost",
            "spend",
            "limits",
            "stats",
            "analytics",
        ];
        offers.push(action(Command::Usage, "Open usage", &terms).keys("usage.open"));
        let free = !self.panes_covered();
        for (back, title, keys) in [
            (false, "Focus Next Workspace Area", "workspace.focusNext"),
            (
                true,
                "Focus Previous Workspace Area",
                "workspace.focusPrevious",
            ),
        ] {
            if free {
                let terms = [title, "accessibility", "navigation", "focus", "F6"];
                offers.push(action(Command::FocusArea(back), title, &terms).keys(keys));
            }
        }
        let terms = ["shortcuts", "keyboard", "keys", "help", "cheat sheet"];
        offers.push(
            action(Command::ShortcutSheet, "Show every shortcut", &terms)
                .keys("layout.shortcutSheet"),
        );
        let terms = ["report", "problem", "bug", "issue", "feedback", "talia"];
        let title = "Report a problem with talia";
        offers.push(action(Command::ReportProblem, title, &terms));
        offers.push(action(
            Command::Settings(Settings::Appearance),
            "Open settings",
            &["settings", "preferences", "configuration", "keybindings"],
        ));
        if let Some((id, title)) = here {
            offers.extend(self.pin_offer(&id, &title));
            let terms = [
                "project",
                "settings",
                "name",
                "icon",
                "scripts",
                "model",
                "workspace",
                "grouping",
                "checkout",
                "remove",
                "t3.json",
            ];
            offers.push(
                action(Command::ProjectSettings(id), "Project settings", &terms).under(&title),
            );
        }
        offers
    }

    /// Copying, linking and restarting, of the thread in front. Copying is of the conversation with
    /// the keyboard.
    fn open_thread_offers(&self) -> Vec<Offer> {
        if !self.reads_in_front() {
            return Vec::new();
        }
        let copy = |target: &Target| {
            let command = Command::Copy {
                value: target.value.clone(),
                done: target.done,
            };
            action(command, target.title, target.terms).under(&target.value)
        };
        let reference = self.reference_here();
        let mut offers: Vec<Offer> = { reference.iter() }
            .map(|one| copy(one).keys("thread.copyReference"))
            .collect();
        offers.extend(self.own_link(reference.as_ref()).iter().map(copy));
        let Some(thread) = self.thread_in_front() else {
            return offers;
        };
        if self.links_pulls() {
            let terms = ["link", "pull request", "pr", "attach", "stack"];
            let title = "Link pull request to thread";
            offers.push(action(Command::LinkPull, title, &terms));
            // Only where the tab has something to show: pull requests or issues.
            if thread_pulls::visible(&self.linked_pulls()).next().is_some()
                || !self.linked_issues().is_empty()
            {
                let terms = ["pull requests", "issues", "linked", "stack", "prs"];
                offers.push(action(Command::LinkedItems, "Show linked items", &terms));
            }
        }
        // Of a thread of the list, not of a draft.
        if self.listed(thread).is_some() {
            let terms = [
                "subagents",
                "agents",
                "lineage",
                "delegated",
                "children",
                "panel",
            ];
            let show = action(Command::Subagents, "Show subagents", &terms);
            offers.push(show.off(!self.has_subagents()));
            if self.may_share_with_guests() {
                let terms = ["share", "guest", "invite", "link", "teammate"];
                let command = Command::Menu(thread.to_owned(), Item::ShareWithGuest);
                offers.push(action(command, "Share with guest", &terms));
            }
        }
        if self.can_restart() {
            let terms = [
                "restart", "reset", "reload", "agent", "session", "skills", "plugins", "mcp",
            ];
            let command = Command::RestartSession(thread.to_owned());
            offers.push(action(command, "Restart agent session", &terms));
        }
        offers
    }

    /// Splitting the terminal that the panel shows, while it has room.
    fn split_offers(&self) -> Vec<Offer> {
        if self.held_terminal().is_none() || self.terminal_place().is_none() {
            return Vec::new();
        }
        let full = !self.can_split_terminal();
        let split = |vertical, title, way, keys| {
            let terms = ["split terminal", "terminal", "split", way];
            let split = action(Command::SplitTerminal(vertical), title, &terms);
            split.keys(keys).off(full)
        };
        vec![
            split(false, "Split terminal", "horizontal", "terminal.split"),
            split(
                true,
                "Split terminal vertically",
                "vertical",
                "terminal.splitVertical",
            ),
        ]
    }

    /// Going to a file and searching in files, of the thread in front that has a folder.
    fn file_offers(&self) -> Vec<Offer> {
        if self.thread_in_front().is_none() || self.project_folder().is_none() {
            return Vec::new();
        }
        let go = [
            "go to file",
            "open file",
            "file picker",
            "find file",
            "quick open",
        ];
        let search = [
            "search project",
            "find in files",
            "grep",
            "content search",
            "text search",
        ];
        vec![
            action(Command::GoToFile, "Go to file", &go).keys("filePicker.toggle"),
            action(Command::SearchFiles, "Search project contents", &search)
                .keys("projectSearch.toggle"),
        ]
    }

    /// The server has a folder for threads without a project, and a draft can be had to put there.
    pub(crate) fn can_start_without_project(&self) -> bool {
        self.scratch_root().is_some() && !self.view.shell.projects.is_empty()
    }

    /// The same, with more than one server, on the one where such a thread starts.
    fn starts_without_project(&self, over: Option<&Over>) -> bool {
        match over {
            Some(over) => over.scratch.is_some(),
            None => self.can_start_without_project(),
        }
    }

    /// A new thread without a project (`startScratchThread`). False where there is none.
    pub(crate) fn new_without_project(&mut self) -> bool {
        if !self.can_start_without_project() {
            return false;
        }
        match self.scratch_project() {
            Some(project) => self.new_thread_in(&project),
            // The server makes the folder the first time; the draft moves there when it has.
            None => {
                self.new_thread();
                self.start_without_project();
            }
        }
        true
    }

    /// `chat.newLocal`: a new thread in the project the first row of the palette names.
    pub(crate) fn new_thread_here(&mut self) {
        match self.project_here() {
            Some((project, _)) => self.new_thread_in(&project),
            None => self.new_thread(),
        }
    }

    /// The projects, to go to (`opens`) or to start a thread in.
    fn project_offers(&self, over: Option<&Over>, opens: bool) -> Vec<Offer> {
        if let Some(over) = over {
            return self.repository_offers(over, opens);
        }
        let command = if opens {
            Command::Project
        } else {
            Command::NewThread
        };
        // The one in use leads, then the pinned ones (`buildSidebarProjectPickerEntries`). "No
        // project" has a row of its own where a thread is started.
        let here = self.thread_row().map(|row| row.project_id.as_str());
        let mut projects = self.pickable_projects();
        projects.retain(|one| opens || !self.is_scratch(one));
        projects.sort_by_key(|one| (Some(one.id.as_str()) != here, !one.pinned));
        projects
            .into_iter()
            .map(|project| {
                let current = !opens && Some(project.id.as_str()) == here;
                project_offer(
                    command(project.id.clone()),
                    &project.title,
                    &under(current, None, &project.workspace_root),
                    vec![rank::path_term(&project.workspace_root)],
                )
            })
            .collect()
    }

    /// The same over every server: the projects of one repository are one, which is the one of
    /// the thread in front, or the one that stands for them.
    fn repository_offers(&self, over: &Over, opens: bool) -> Vec<Offer> {
        let shown = over.servers[0].0;
        let here = self.project_here();
        let threads = opens.then(|| self.candidates(Some(over)));
        let used = |group: &Repository| {
            let id = self.thread_row().map(|row| &row.project_id);
            let mut members = group.members.iter();
            members.any(|member| member.server == shown && id == Some(&member.project.id))
        };
        let offer = |group: &Repository| {
            let here = group.members.iter().find(|member| {
                let id = here.as_ref().map(|(id, _)| id);
                member.server == shown && id == Some(&member.project.id)
            });
            // A new thread goes to a checkout that is not archived.
            let open = |member: &&Member| offered(over, member, opens);
            let target = here
                .filter(open)
                .or_else(|| Some(&group.representative).filter(open))
                .or_else(|| group.members.iter().find(open))
                .copied()
                .unwrap_or(group.representative);
            let newest = threads.iter().flatten().filter(|one| {
                let server = one.there.as_deref().unwrap_or(shown);
                let mut members = group.members.iter();
                members.any(|member| {
                    member.server == server && member.project.id == one.row.project_id
                })
            });
            // Where the row goes: the newest thread's server and folder, else the target's.
            let (command, server, project) = match newest.max_by_key(|one| one.row.at) {
                Some(one) => {
                    let there = one.there.as_deref();
                    let command = on(there, Command::Thread(one.id.clone(), None));
                    let server = there.unwrap_or(shown);
                    let mut members = group.members.iter();
                    let member = members.find(|member| {
                        member.server == server && member.project.id == one.row.project_id
                    });
                    (
                        command,
                        server,
                        member.map_or(target.project, |one| one.project),
                    )
                }
                None => {
                    let there = Some(target.server).filter(|server| *server != shown);
                    let command = on(there, Command::NewThread(target.project.id.clone()));
                    (command, target.server, target.project)
                }
            };
            let mut terms = Vec::new();
            for member in &group.members {
                terms.push(member.project.title.clone());
                terms.push(rank::path_term(&member.project.workspace_root));
                let server = over.servers.iter().find(|(id, _)| *id == member.server);
                terms.extend(server.map(|(_, screen)| screen.environment.clone()));
            }
            // Where it is, after its machine; in a list that only chooses, "Current" before both.
            let machine = over.machine(server);
            let current = !opens && used(group);
            let place = under(current, machine.as_deref(), &project.workspace_root);
            let mut offer = project_offer(command, &group.label, &place, terms);
            offer.entry.machine = machine;
            offer
        };
        // As in the list of one server: the one in use leads, then the pinned ones.
        let mut groups: Vec<&Repository> = { over.groups.iter() }
            .filter(|group| {
                let mut members = group.members.iter();
                members.any(|member| offered(over, member, opens))
            })
            .collect();
        groups.sort_by_key(|group| {
            let pinned = group.members.iter().any(|member| member.project.pinned);
            (!used(group), !pinned)
        });
        groups.into_iter().map(offer).collect()
    }

    /// Every thread the lists show: this server's, and with `over` those of every server.
    fn candidates(&self, over: Option<&Over>) -> Vec<Candidate> {
        fn listed(main: &Main) -> impl Iterator<Item = &Arc<ThreadRow>> {
            main.view
                .shell
                .threads
                .iter()
                .filter(|thread| thread.listed)
        }
        let status = |screen: &Main, row: &ThreadRow| glance::shown(row, screen.link()).mark;
        let Some(over) = over else {
            return listed(self)
                .map(|row| Candidate {
                    status: status(self, row),
                    there: None,
                    id: row.id.clone(),
                    row: Arc::clone(row),
                })
                .collect();
        };
        let mut seen = HashSet::new();
        let mut all = Vec::new();
        for (at, &(server, screen)) in over.servers.iter().enumerate() {
            for row in listed(screen) {
                let mut named = ThreadRow::clone(&over.names.named(server, row));
                named.server_name = Some(screen.environment.clone());
                if !seen.insert(row.id.as_str()) {
                    named.id = format!("{server}:{}", row.id);
                }
                all.push(Candidate {
                    status: status(screen, row),
                    there: (at != 0).then(|| server.to_owned()),
                    id: row.id.clone(),
                    row: Arc::new(named),
                });
            }
        }
        all
    }

    fn thread_entry(&self, one: &Candidate, now: Millis) -> Entry {
        Entry {
            command: on(one.there.as_deref(), Command::Thread(one.id.clone(), None)),
            title: one.row.title.clone(),
            strong: String::new(),
            shape: Shape::Thread {
                project: one.row.project.clone(),
                time: ago(last_used(&one.row), now),
                why: None,
            },
            // Named where there are several: two threads may have one name.
            machine: (one.row.server_name.clone()).filter(|name| !name.is_empty()),
            status: one.status,
        }
    }

    /// The last used threads but the one in front.
    fn recent_entries(&self, over: Option<&Over>, now: Millis) -> Vec<Entry> {
        let open = self.thread_in_front();
        let mut threads = self.candidates(over);
        threads.retain(|one| one.there.is_some() || Some(one.id.as_str()) != open);
        threads.sort_by(|a, b| rank::recent_use(&b.row).total_cmp(&rank::recent_use(&a.row)));
        threads.truncate(rank::RECENT);
        let entry = |one: &Candidate| {
            let mut entry = self.thread_entry(one, now);
            entry.shape = Shape::Recent {
                provider: one.row.provider.clone(),
                branch: one.row.branch.clone(),
                time: ago(last_used(&one.row), now),
            };
            entry
        };
        threads.iter().map(entry).collect()
    }

    /// What the first page lists for `typed`.
    fn palette_search(
        &self,
        over: Option<&Over>,
        palette: &Palette,
        typed: &str,
        appearance: Appearance,
        now: Millis,
        around: Around,
    ) -> Listed {
        let actions = self.action_offers(over, palette.opened, around);
        let mut nested = Vec::new();
        let lists = self.page_lists(over, palette.opened, appearance, around.groups);
        for (page, name, offers) in lists {
            let stem = name.trim_end_matches("...").trim_end_matches('\u{2026}');
            // "New thread in X", "Layout X"; a list that has no dots names itself: "Snooze: X".
            let prefix = match page {
                Page::Appearance
                | Page::Snooze
                | Page::CopyOther
                | Page::Group
                | Page::AutoSettle => format!("{stem}: "),
                _ => format!("{stem} "),
            };
            nested.extend(nested_offers(stem, &prefix, typed, offers));
        }
        // Not twice what already has a row of its own.
        nested.retain(|one| {
            !actions
                .iter()
                .any(|top| top.entry.name() == one.entry.name())
        });
        let projects = self.project_offers(over, true);
        let mut settings: Vec<Offer> = [
            Settings::Appearance,
            Settings::Providers,
            Settings::Threads,
            Settings::Scheduled,
        ]
        .into_iter()
        .map(|page| {
            action(
                Command::Settings(page),
                page.name(),
                &[page.name(), "settings"],
            )
        })
        .collect();
        settings.extend(environment_offers(around.machines));
        let clones = self.offers_fast_checkout();
        settings.extend(setting_offers(&settings, clones, around.command));
        let threads = self.candidates(over);
        let open = self.thread_in_front();
        // This server's own search, and with more servers theirs.
        let mut searches = vec![(None, &palette.search)];
        for &(server, screen) in over.iter().flat_map(|over| over.servers.iter().skip(1)) {
            if matches!(screen.view.connection, Connection::Connected { .. }) {
                searches.push((Some(server), &screen.palette.beside));
            }
        }
        let mut hit_query = "";
        let mut hits: Vec<(&Candidate, &Match)> = Vec::new();
        for &(server, search) in &searches {
            let (query, found) = search.hits(typed);
            if hit_query.is_empty() {
                hit_query = query;
            }
            hits.extend(found.iter().filter_map(|hit| {
                let thread = threads
                    .iter()
                    .find(|one| one.there.as_deref() == server && one.id == hit.thread_id)?;
                Some((thread, hit))
            }));
        }
        let status = |wanted| {
            let mut all = searches.iter().map(|(_, search)| search.status(typed));
            all.find(|one| *one == wanted)
        };
        let groups = Groups {
            actions: choices(&actions),
            nested: choices(&nested),
            threads: threads
                .iter()
                .map(|one| Choice {
                    by: By::Thread(&one.row),
                    secondary: one.there.is_none() && Some(one.id.as_str()) == open,
                })
                .collect(),
            projects: choices(&projects),
            settings: choices(&settings),
            messages: hits
                .iter()
                .map(|(one, hit)| Hit {
                    thread: &one.row,
                    from_user: hit.from_user(),
                    quality: hit.quality(),
                    hits: hit.count(),
                    created_at: hit.created_at(),
                })
                .collect(),
        };
        let row = |kind: Kind, at: usize| -> Entry {
            match kind {
                Kind::Actions => actions[at].entry.clone(),
                Kind::Suggestions => nested[at].entry.clone(),
                Kind::Projects => projects[at].entry.clone(),
                Kind::Settings => settings[at].entry.clone(),
                Kind::Threads => {
                    let mut entry = self.thread_entry(&threads[at], now);
                    if let Shape::Thread { why, .. } = &mut entry.shape {
                        *why = rank::hint(typed, &threads[at].row);
                    }
                    entry
                }
                Kind::Phrases | Kind::Messages => {
                    let (one, hit) = hits[at];
                    let written = hit.created_at().and_then(millis);
                    let mut entry = self.thread_entry(one, now);
                    let command = Command::Thread(one.id.clone(), hit.message_id.clone());
                    entry.command = on(one.there.as_deref(), command);
                    entry.shape = Shape::Message {
                        project: one.row.project.clone(),
                        time: ago(written.unwrap_or_else(|| last_used(&one.row)), now),
                        hit: hit.clone(),
                    };
                    entry
                }
            }
        };
        let sections = rank::search(typed, palette.opened, &groups);
        Listed {
            groups: sections
                .iter()
                .map(|section| Group {
                    label: section.kind.label(),
                    entries: section
                        .rows
                        .iter()
                        .map(|&at| row(section.kind, at))
                        .collect(),
                })
                .collect(),
            hit_query: hit_query.to_owned(),
            searching: status(Empty::Searching).or_else(|| status(Empty::Failed)),
        }
    }

    /// The rows of the palette as they are now, with this server alone. `appearance` is the one
    /// in use.
    #[must_use]
    pub fn palette_listed(&self, appearance: Appearance, now: Millis) -> Listed {
        self.listed_over(None, appearance, now, Around::default())
    }

    fn listed_over(
        &self,
        over: Option<&Over>,
        appearance: Appearance,
        now: Millis,
        around: Around,
    ) -> Listed {
        let Some(palette) = self.palette() else {
            return Listed::default();
        };
        let typed = find::normalize(&palette.input.text);
        let one = |label, entries: Vec<Entry>| Listed {
            groups: if entries.is_empty() {
                Vec::new()
            } else {
                vec![Group { label, entries }]
            },
            ..Listed::default()
        };
        if palette.page != Page::Root {
            let (label, mut offers) = match palette.page {
                Page::Appearance => (
                    "Change appearance",
                    appearance_offers(appearance, look_settings::black_chrome(self.device())),
                ),
                Page::Theme => ("Change theme", self.theme_offers(appearance)),
                Page::Snooze => ("Snooze", self.snooze_offers(palette.opened)),
                Page::CopyOther => ("Copy other", self.copy_offers()),
                Page::Group => (self.group_words(), self.group_offers(around.groups)),
                Page::AutoSettle => ("Auto-settle behavior", self.auto_settle_offers()),
                Page::OpenBeside => ("Open beside", self.beside_offers()),
                Page::Layout => ("Layout", self.layout_offers()),
                Page::Forwards => (
                    "Forwarded ports",
                    self.port_offers(None, &palette.input.text),
                ),
                Page::Forwarded(local) => ("Forwarded ports", self.port_offers(Some(local), "")),
                Page::NewThreadIn | Page::Root => ("Projects", self.project_offers(over, false)),
            };
            if palette.page == Page::NewThreadIn && self.starts_without_project(over) {
                let at = self.no_project_at(over, offers.len());
                let terms = ["no project", "without project", "none"];
                let mut none = action(Command::WithoutProject, "No project", &terms);
                none.entry.machine = over.and_then(|over| over.machine(over.scratch?));
                offers.insert(at, none.keys("chat.newWithoutProject"));
            }
            if offers.is_empty() && palette.page == Page::NewThreadIn {
                offers.push(add_project());
            }
            let found = rank::search_within(&typed, palette.opened, &choices(&offers));
            if !found.is_empty() {
                let entries = found.into_iter().map(|at| offers[at].entry.clone());
                return one(label, entries.collect());
            }
            // Nothing of this list: what the first page has for it.
        } else if typed.is_empty() {
            let mut listed = one(
                "Actions",
                self.action_offers(over, palette.opened, around)
                    .into_iter()
                    .map(|one| one.entry)
                    .collect(),
            );
            let recent = self.recent_entries(over, now);
            if !recent.is_empty() {
                listed.groups.push(Group {
                    label: "Recent Threads",
                    entries: recent,
                });
            }
            return listed;
        }
        self.palette_search(over, palette, &typed, appearance, now, around)
    }

    /// Where "No project" stands among `listed` projects (`newThreadNoProjectIndex`): first where
    /// it is in use, else after the one in use and the pinned ones.
    fn no_project_at(&self, over: Option<&Over>, listed: usize) -> usize {
        let used = self.thread_row().map(|row| row.project_id.as_str());
        let mut projects = self.view.shell.projects.iter();
        let used = projects.find(|project| Some(project.id.as_str()) == used);
        if used.is_some_and(|project| self.is_scratch(project)) {
            return 0;
        }
        let pinned = match over {
            Some(over) => { over.groups.iter() }
                .filter(|group| {
                    let mut members = group.members.iter();
                    members.any(|one| offered(over, one, false) && one.project.pinned)
                })
                .count(),
            None => {
                let projects = self.pickable_projects();
                let mine = projects
                    .iter()
                    .filter(|one| one.pinned && !self.is_scratch(one));
                mine.count()
            }
        };
        listed.min(pinned + 1)
    }

    /// Opens the newest thread of a project, or starts one.
    pub fn open_project(&mut self, project: &str) {
        let threads = self.view.shell.threads.iter();
        let newest = threads
            .filter(|thread| thread.listed && thread.project_id == project)
            .max_by_key(|thread| thread.at)
            .map(|thread| thread.id.clone());
        match newest {
            Some(id) => self.open_thread(&id),
            None => self.new_thread_in(project),
        }
    }
}

impl Main {
    /// The themes to change to, the one in use marked.
    fn theme_offers(&self, appearance: Appearance) -> Vec<Offer> {
        let device = self.device();
        let installed = themes::installed(device);
        // Where the appearance follows the system, either half may be on the screen.
        let modes = match appearance.dark() {
            Some(true) => vec![Mode::Dark],
            Some(false) => vec![Mode::Light],
            None => Mode::BOTH.to_vec(),
        };
        let worn: Vec<String> = modes
            .into_iter()
            .map(|mode| themes::chosen(device, mode).map_or_else(String::new, |one| one.id))
            .collect();
        let offer = |id: &str, label: &str, under: Option<&str>| {
            let mut offer = action(
                Command::Theme(id.to_owned()),
                label,
                &[label, "theme", "appearance"],
            );
            if let Shape::Action { current, .. } = &mut offer.entry.shape {
                *current = worn.iter().any(|one| one == id);
            }
            match under {
                Some(words) => offer.under(words),
                None => offer,
            }
        };
        let mut offers = vec![offer("", "talia", None)];
        let published = themes::published(device);
        for theme in (themes::built_in().iter())
            .chain(&installed)
            .chain(&published)
        {
            let only = match (theme.colors(Mode::Light), theme.colors(Mode::Dark)) {
                (Some(_), None) => Some("For light mode"),
                (None, Some(_)) => Some("For dark mode"),
                _ => None,
            };
            offers.push(offer(&theme.id, &theme.label, only));
        }
        offers
    }
}

/// Every setting the app has, as a row of its own (`CommandPaletteSettingsItems`); not one that
/// `pages` lists already, and not the switch for Macs where `clones` says it is not there, nor
/// the row of the command where `command` says so.
fn setting_offers(pages: &[Offer], clones: bool, command: bool) -> Vec<Offer> {
    let built = preferences::BUILT.iter();
    built
        .filter_map(|id| preferences::item(id))
        .filter(|item| page_of(&item.page).is_some())
        .filter(|item| preferences::fits(item))
        .filter(|item| clones || item.id != preferences::FAST_CHECKOUT)
        .filter(|item| command || item.id != preferences::COMMAND_ROW)
        .filter(|item| !pages.iter().any(|page| page.entry.title == item.title))
        .map(|item| {
            let page = preferences::page_name(&item.page);
            let mut terms = vec![item.title.as_str(), page];
            terms.extend(item.terms.iter().map(String::as_str));
            let command = Command::Setting(&item.id);
            let mut offer = action(command, &item.title, &terms).under(page);
            offer.secondary = item.secondary;
            offer
        })
        .collect()
}

/// The page of the saved servers, and what is done there, each server by its name.
fn environment_offers(machines: &[(String, String)]) -> Vec<Offer> {
    let page = Settings::Environments;
    let mut offers = vec![
        action(
            Command::Settings(page),
            page.name(),
            &[page.name(), "connections", "settings"],
        ),
        action(
            Command::AddEnvironment,
            "Add environment",
            &["add environment", "pair", "connect", "server", "machine"],
        ),
    ];
    for (id, name) in machines {
        let terms = ["rename", "environment", "machine", name];
        let command = Command::RenameEnvironment(id.clone());
        offers.push(action(command, &format!("Rename {name}\u{2026}"), &terms));
        let terms = ["remove", "forget", "environment", "machine", name];
        let command = Command::RemoveEnvironment(id.clone());
        offers.push(action(command, &format!("Remove {name}\u{2026}"), &terms));
    }
    offers
}

/// What the pull request page is found by: the words of every host, then its own.
fn pulls_terms() -> [&'static str; 20] {
    [
        "pull requests",
        "prs",
        "pr",
        "github",
        "cursor",
        "origin",
        "merge requests",
        "mrs",
        "mr",
        "gitlab",
        "gitcafe",
        "tanstack",
        "source",
        "forgejo",
        "bitbucket",
        "azure",
        "devops",
        "review",
        "merge",
        "branch",
    ]
}

impl App {
    /// "New thread", by the sidebar's button or `chat.new` (`handleNewThreadClick`): at once where
    /// there is one project it can be, on whichever server that is, else the projects of every
    /// server are offered. With `shift` it is begun where the open one is, and nothing is asked.
    pub(crate) fn new_thread_asked(&mut self, shift: bool, tx: &mut Tx) {
        self.leave_settings_for();
        self.keep_typed_names();
        let Some(begins) = self.main().map(|main| self.begins(main, shift)) else {
            return;
        };
        let now = self.now;
        match begins {
            Begins::There(server, project) => self.begin_there(&server, &project, tx),
            Begins::Here => {
                if let Some(main) = self.main_mut() {
                    main.new_thread_here();
                    composer::focus(main, tx);
                }
            }
            Begins::Asks => {
                if let Some(main) = self.main_mut() {
                    main.open_palette(now);
                    main.palette_enter(Page::NewThreadIn);
                }
            }
        }
    }

    /// `chat.newLocal` where the shown server has nothing to begin a thread in
    /// ([`App::elsewhere`]). False where that is not so: its screen does it.
    pub(crate) fn new_thread_elsewhere(&mut self, tx: &mut Tx) -> bool {
        let Some((server, project)) = self.main().and_then(|main| self.elsewhere(main)) else {
            return false;
        };
        self.keep_typed_names();
        self.begin_there(&server, &project, tx);
        true
    }

    /// A new thread in a project of any server, which is then the one shown.
    fn begin_there(&mut self, server: &str, project: &str, tx: &mut Tx) {
        self.open_there(server, tx, |main| main.new_thread_in(project));
        if let Some(main) = self.main_mut() {
            composer::focus(main, tx);
        }
    }

    /// Where the shown server has no project and no thread open, the first project of the others,
    /// with its server (`resolveThreadActionProjectRef`, `resolveDefaultProjectRef`). None while
    /// the list of the shown one has not arrived (`defaultProjectFallbackReadyAtom`).
    pub(super) fn elsewhere(&self, main: &Main) -> Option<(String, String)> {
        let arrived = main.view.shell.loaded;
        if !arrived || main.thread_row().is_some() || main.first_project().is_some() {
            return None;
        }
        let first = *self.choices(main).first()?.first()?;
        Some((first.server.to_owned(), first.project.id.clone()))
    }

    /// What "New thread" does, as the web app's button decides.
    fn begins(&self, main: &Main, shift: bool) -> Begins {
        let hidden = !main.hidden_servers().is_empty();
        let choices = self.choices(main);
        let filtered = |member: &Member| {
            self.server_screen(member.server).is_some_and(|screen| {
                let scoped = screen.scoped_projects();
                scoped.iter().any(|one| one.id == member.project.id)
            })
        };
        // A filter on one project says which, and so does a filter on machines that leaves one
        // (`resolveScopedNewThreadProjectRef`). The list by folders has no filter on projects.
        let narrowed: Vec<&Vec<Member>> = if hidden && choices.len() == 1 {
            choices.iter().collect()
        } else if folders::on(main) {
            Vec::new()
        } else {
            let chosen = choices.iter();
            chosen
                .filter(|choice| choice.iter().any(filtered))
                .collect()
        };
        if let [only] = narrowed[..]
            && !shift
        {
            // Of its copies the one in use, else the one that stands for it.
            let shown = self.shown_server();
            let open = main.thread_row().map(|row| row.project_id.as_str());
            let used = only
                .iter()
                .find(|one| one.server == shown && Some(one.project.id.as_str()) == open);
            if let Some(member) = used.or_else(|| only.first()) {
                return Begins::There(member.server.to_owned(), member.project.id.clone());
            }
        }
        // With a machine filtered out, the open thread may be one of its own.
        if shift || (!hidden && choices.len() <= 1) {
            return match self.elsewhere(main) {
                Some((server, project)) => Begins::There(server, project),
                None => Begins::Here,
            };
        }
        Begins::Asks
    }

    /// The projects a new thread can be in, of the servers the list shows: the checkouts of one
    /// repository as one, the one that stands for it first, and after them the folders of threads
    /// without a project as one (`groupScratchProjects`, `pickableProjectGroups`).
    fn choices<'a>(&'a self, main: &'a Main) -> Vec<Vec<Member<'a>>> {
        let screens: Vec<(&str, &Main)> = self.every_screen(main).collect();
        let scratch = |member: &Member| {
            let mut screens = screens.iter();
            screens.any(|(id, screen)| *id == member.server && screen.is_scratch(member.project))
        };
        let mut found = Vec::new();
        let mut none = Vec::new();
        for group in self.project_groups(main) {
            let all = std::iter::once(group.representative).chain(group.members);
            let open = all.filter(|one| !one.project.archived && !main.hides(one.server));
            let (without, with): (Vec<_>, Vec<_>) = open.partition(scratch);
            none.extend(without);
            found.push(with);
        }
        found.push(none);
        found.retain(|choice| !choice.is_empty());
        found
    }

    /// The rows of the palette of `main`, the shown server's screen, as they are now: with more
    /// than one server, the threads and projects of all of them.
    pub(crate) fn palette_rows(&self, main: &Main, now: Millis) -> Listed {
        let over = self.several_servers().then(|| Over {
            servers: self.every_screen(main).collect(),
            groups: self.project_groups(main),
            names: self.project_names(main),
            scratch: self.scratch_server(),
        });
        let row = main.thread_in_front().and_then(|id| main.listed(id));
        let row = row.filter(|_| main.palette().is_some());
        let groups = row.map_or_else(Vec::new, |row| {
            let has = row.group.as_deref().map(|member| member.group.id.as_str());
            self.groups_to_join(main, &[has])
        });
        let known = main.palette().map(|_| self.machines.known.as_slice());
        let machines: Vec<(String, String)> = (known.unwrap_or_default().iter())
            .map(|one| {
                let screen = self.screen_of(&one.environment_id);
                let name = screen.map_or(&one.label, |screen| &screen.environment);
                (one.environment_id.clone(), name.clone())
            })
            .collect();
        let around = Around {
            machines: &machines,
            snaps: self.snapshots.is_some()
                && self.snapshot_device().on(super::snapshot_settings::ENABLED),
            updates: { self.updater.update() }
                .is_some_and(|update| update.action() != Update::None),
            command: self.offers_command(),
            groups: &groups,
        };
        main.listed_over(over.as_ref(), self.appearance(), now, around)
    }
}

/// Whether a thread is offered for this checkout: not archived, and where one is started not the
/// folder of threads without a project, which has a row of its own.
fn offered(over: &Over, member: &Member, opens: bool) -> bool {
    let scratch = || {
        let mut servers = over.servers.iter();
        servers.any(|(id, screen)| *id == member.server && screen.is_scratch(member.project))
    };
    !member.project.archived && (opens || !scratch())
}

/// What stands under a project's name: where it is, after its machine where there are several
/// (`ProjectLocationDescription`).
fn under(current: bool, machine: Option<&str>, root: &str) -> String {
    let current = current.then_some("Current");
    let parts = [current, machine, Some(root)];
    parts
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// A project's row: found by its name, then by `others`.
fn project_offer(command: Command, name: &str, root: &str, others: Vec<String>) -> Offer {
    let mut terms = vec![name.to_owned(), name.to_owned()];
    terms.extend(others);
    terms.retain(|term| !term.is_empty());
    Offer {
        entry: Entry {
            command,
            title: name.to_owned(),
            strong: String::new(),
            shape: Shape::Project {
                root: root.to_owned(),
            },
            machine: None,
            status: None,
        },
        terms,
        secondary: false,
    }
}

fn add_project() -> Offer {
    action(
        Command::AddProject,
        "Add project",
        &[
            "add project",
            "folder",
            "directory",
            "browse",
            "clone",
            "remote",
            "repository",
            "repo",
            "git",
            "url",
            "environment",
        ],
    )
}

/// The choices of a list, offered on the first page under the list's name (`buildNestedSearchItems`).
/// A query that only names the list wants the list's own row.
fn nested_offers(stem: &str, prefix: &str, typed: &str, mut offers: Vec<Offer>) -> Vec<Offer> {
    if stem.to_lowercase().starts_with(&typed.to_lowercase()) {
        return Vec::new();
    }
    for offer in &mut offers {
        offer.entry.title = format!("{prefix}{}", offer.entry.name());
        offer.entry.strong.clear();
        offer.terms.clear();
        if let Shape::Project { root } = &mut offer.entry.shape {
            root.clear();
        }
    }
    offers
}
