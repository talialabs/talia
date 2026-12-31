//! Terminals one can type in: the state, and what changes it. A terminal is a tab beside its thread
//! ([`Surface::Terminal`]); its shell is the server's and starts when the tab is first drawn, when
//! it is known how large it is. It is followed until the tab is closed, whichever tab or thread is
//! shown meanwhile.

use crate::app::notices::Notice;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use rune::{Key, KeyEvent};
use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::terminal::{
    self as wire, Heard, Input, Listed, Mods, Place, Pointer, Screen, Select, Size, Status, Vt,
};
use talia_native_client::{Call, Follow, NOT_REACHED, News, Refusal, STALLED};

use super::Main;
use super::right::Surface;

pub(crate) mod blink;
pub mod links;
pub mod scroll;
pub mod select;
pub mod split;

/// A terminal's id is its own only within its thread.
type Id = (String, String);

/// One shell and what it shows.
pub struct Term {
    vt: Vt,
    /// What is drawn: made anew after each change.
    pub screen: Rc<Screen>,
    /// Why there is no shell, or why it stopped answering.
    pub problem: Option<String>,
    stream: Option<u64>,
    /// The size the server was last told.
    told: Size,
    /// The connection is a new one, and it has asked for the size of the first.
    again: bool,
    /// The shell is open on the server, so closing its tab ends something.
    opened: bool,
    /// Parts of long inputs that wait for the one before.
    queue: VecDeque<Value>,
    sending: bool,
    hand: Hand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gesture {
    /// The program gets the pointer, at this cell last.
    Program(u16, u16),
    /// The pointer went down on a link, at this cell.
    Link(u16, u16),
    /// The pointer selects, from this cell.
    Select { col: u16, row: u16, moved: bool },
}

/// What the pointer is doing on a screen, whoever runs its program.
#[derive(Default)]
pub(crate) struct Hand {
    /// Where a drag that selects or reports started.
    drag: Option<Gesture>,
    /// What is left of a scroll that was less than a line.
    wheel: f32,
}

/// What a pointer's step did.
#[derive(Default)]
pub(crate) struct Did {
    /// For the program.
    pub send: Option<String>,
    /// The screen looks different.
    pub redraw: bool,
    /// A link was clicked.
    pub link: bool,
}

impl Did {
    fn sends(send: Option<String>) -> Self {
        Self {
            send,
            ..Self::default()
        }
    }
}

impl Hand {
    /// The pointer goes down where a link is: a release there opens it.
    pub fn press_link(&mut self, col: u16, row: u16) {
        self.drag = Some(Gesture::Link(col, row));
    }

    /// The pointer goes down on a cell. `clicks` counts a run of them; `right` is the cell's right
    /// half; `shift` selects even in a program that takes the mouse.
    pub fn press(
        &mut self,
        vt: &mut Vt,
        (col, row, right): (u16, u16, bool),
        clicks: u32,
        shift: bool,
    ) -> Did {
        if vt.takes_mouse() && !shift {
            self.drag = Some(Gesture::Program(col, row));
            return Did::sends(vt.mouse(Pointer::Press, 0, col, row));
        }
        let unit = match clicks {
            0 | 1 => Select::Letters,
            2 => Select::Words,
            _ => Select::Lines,
        };
        vt.select(col, row, right, unit);
        self.drag = Some(Gesture::Select {
            col,
            row,
            moved: unit != Select::Letters,
        });
        Did {
            redraw: true,
            ..Did::default()
        }
    }

    /// The pointer is down and selects.
    pub fn selects(&self) -> bool {
        matches!(self.drag, Some(Gesture::Select { .. }))
    }

    /// The pointer moves while it is down. `past` is above the grid when positive, under it when
    /// negative: a selection scrolls on there.
    pub fn drag(&mut self, vt: &mut Vt, (col, row, right): (u16, u16, bool), past: i32) -> Did {
        // Moved away from a link: it is a selection that began there.
        if let Some(Gesture::Link(from_col, from_row)) = self.drag
            && (from_col, from_row) != (col, row)
        {
            vt.select(from_col, from_row, false, Select::Letters);
            self.drag = Some(Gesture::Select {
                col: from_col,
                row: from_row,
                moved: true,
            });
        }
        match self.drag {
            Some(Gesture::Program(at_col, at_row)) if (at_col, at_row) != (col, row) => {
                self.drag = Some(Gesture::Program(col, row));
                Did::sends(vt.mouse(Pointer::Drag, 0, col, row))
            }
            Some(Gesture::Select {
                col: from_col,
                row: from_row,
                moved,
            }) => {
                vt.scroll(past);
                vt.select_to(col, row, right);
                self.drag = Some(Gesture::Select {
                    col: from_col,
                    row: from_row,
                    moved: moved || (from_col, from_row) != (col, row),
                });
                Did {
                    redraw: true,
                    ..Did::default()
                }
            }
            _ => Did::default(),
        }
    }

    pub fn release(&mut self, vt: &mut Vt, (col, row, _): (u16, u16, bool)) -> Did {
        match self.drag.take() {
            Some(Gesture::Link(..)) => Did {
                link: true,
                ..Did::default()
            },
            Some(Gesture::Program(..)) => Did::sends(vt.mouse(Pointer::Release, 0, col, row)),
            // A click without a drag selects nothing.
            Some(Gesture::Select { moved: false, .. }) => {
                vt.clear_selection();
                Did {
                    redraw: true,
                    ..Did::default()
                }
            }
            _ => Did::default(),
        }
    }

    /// The wheel over a cell, `lines` up when positive; parts of a line are kept for later.
    pub fn wheel(&mut self, vt: &mut Vt, lines: f32, col: u16, row: u16) -> Did {
        self.wheel += lines;
        #[expect(clippy::cast_possible_truncation, reason = "a few lines")]
        let whole = self.wheel.trunc() as i32;
        if whole == 0 {
            return Did::default();
        }
        #[expect(clippy::cast_precision_loss, reason = "a few lines")]
        let used = whole as f32;
        self.wheel -= used;
        Did {
            send: vt.wheel(whole, col, row),
            redraw: true,
            link: false,
        }
    }
}

/// What a key means to a program's screen.
pub(crate) enum Meant {
    /// Not the program's.
    Not,
    Done,
    Copy(String),
    Paste,
    Find,
    /// The screen was scrolled back or forth.
    Redraw,
    /// The program gets this.
    Send(String),
}

/// A key while a program's screen has the keyboard. All keys are the program's; with ⌘ they stay
/// the app's, but for copy, paste and the web app's editing keys.
pub(crate) fn meant(vt: &mut Vt, event: &KeyEvent) -> Meant {
    let held = event.mods;
    // Off macOS `cmd` comes with Control; alone it is ⌘.
    let command = held.logo || (held.cmd && !held.ctrl);
    let letter = match &event.key {
        Key::Command(c) => Some(c.to_ascii_lowercase()),
        Key::Text(text) if command || held.ctrl => {
            let mut chars = text.chars();
            chars
                .next()
                .filter(|_| chars.next().is_none())
                .map(|c| c.to_ascii_lowercase())
        }
        _ => None,
    };
    let copy = |vt: &Vt| vt.selected().map_or(Meant::Done, Meant::Copy);
    let mac = cfg!(target_os = "macos");
    // The keys of the web app's surface for the screen itself.
    let primary = if mac { command } else { held.ctrl };
    if primary && held.shift && !held.alt && !vt.full_screen() {
        // Far past either end; the screen stops there.
        match event.key {
            Key::Home => return scrolled(vt, i32::MAX / 2),
            Key::End => return scrolled(vt, i32::MIN / 2),
            _ => {}
        }
    }
    let selects_all = if mac {
        command && !held.shift
    } else {
        held.ctrl && held.shift
    };
    if selects_all && !held.alt && letter == Some('a') {
        vt.select_all();
        return Meant::Redraw;
    }
    // Off a Mac, Ctrl+C with words selected copies them and lets go of them, so that the next
    // one reaches the program; Ctrl+Insert copies and keeps them.
    if !mac && held.ctrl && !held.shift && !held.alt && !held.logo {
        if letter == Some('c')
            && let Some(words) = vt.selected()
        {
            vt.clear_selection();
            return Meant::Copy(words);
        }
        if event.key == Key::Insert {
            return copy(vt);
        }
    }
    let send = if command {
        match (&event.key, letter) {
            (_, Some('c')) if vt.selected().is_some() => return copy(vt),
            (_, Some('v')) => return Meant::Paste,
            // ⌘F; with Control it stays the shell's.
            (_, Some('f')) if held.logo && !held.shift => return Meant::Find,
            (_, Some('k')) => "\x0c",
            (Key::Backspace, _) => "\x15",
            (Key::Left, _) if !vt.full_screen() => "\x01",
            (Key::Right, _) if !vt.full_screen() => "\x05",
            _ => return Meant::Not,
        }
        .to_owned()
    } else if held.ctrl && held.shift && letter.is_some_and(|c| c.is_ascii_alphabetic()) {
        return match letter {
            Some('c') => copy(vt),
            Some('v') => Meant::Paste,
            Some('f') if !cfg!(target_os = "macos") => Meant::Find,
            _ => Meant::Not,
        };
    } else if held.shift && !held.ctrl && event.key == Key::Insert {
        return Meant::Paste;
    } else if held.shift && matches!(event.key, Key::PageUp | Key::PageDown) && !vt.full_screen() {
        let page = i32::from(vt.size().rows.saturating_sub(1).max(1));
        let up = event.key == Key::PageUp;
        return scrolled(vt, if up { page } else { -page });
    } else if held.ctrl && event.key == Key::Tab {
        return Meant::Not;
    } else if held.alt
        && !held.ctrl
        && matches!(event.key, Key::Left | Key::Right)
        && !vt.full_screen()
    {
        let back = event.key == Key::Left;
        (if back { "\x1bb" } else { "\x1bf" }).to_owned()
    } else {
        let mut mods = Mods {
            ctrl: held.ctrl,
            alt: held.alt,
            shift: held.shift,
        };
        let text;
        let key = if let Key::Command(c) = event.key {
            text = c.to_string();
            wire::Key::Text(&text)
        } else {
            let Some(key) = translate(&event.key) else {
                return Meant::Not;
            };
            key
        };
        // What Option typed on a Mac is the letter itself.
        if matches!(key, wire::Key::Text(text) if !text.is_ascii()) {
            mods.alt = false;
        }
        match vt.key(key, mods) {
            Some(data) => data,
            None => return Meant::Done,
        }
    };
    Meant::Send(send)
}

fn scrolled(vt: &mut Vt, lines: i32) -> Meant {
    vt.scroll(lines);
    Meant::Redraw
}

#[derive(Default)]
pub struct State {
    /// The lines that "Run in terminal" waits to type, until their shell is open.
    to_run: HashMap<Id, String>,
    /// The lines that were given up instead: their terminals say so.
    unrun: HashMap<Id, String>,
    terms: HashMap<Id, Term>,
    /// The server's terminals, of all threads.
    listed: Vec<Listed>,
    /// The server has sent its list.
    known: bool,
    /// The server does not send it now: what it has cannot be known.
    withheld: bool,
    /// Ids of new terminals that the server has not listed yet.
    given: HashSet<Id>,
    /// What was last typed into a terminal that the list has not told of since: the command of an
    /// action, or nothing where the person typed.
    last_typed: HashMap<Id, Option<String>>,
    /// Those whose shell is being ended: the server may still list them.
    ending: HashSet<Id>,
    metadata: Option<u64>,
    /// What closing is asked about, in one question for all.
    pub closing: Vec<Closing>,
    /// The tabs that were split, by the thread and the tab's id.
    groups: HashMap<Id, split::Group>,
    /// Parts of split tabs of the last time, until the server's list has come.
    unconfirmed: HashSet<Id>,
    /// How wide a letter is, once the view has measured it.
    cell: Option<f32>,
    /// The room a drawn terminal has for its letters, and how high a line is.
    areas: HashMap<Id, (f32, f32, f32)>,
    /// How far under the thumb's top the pointer took a scrollbar.
    thumb_held: f32,
    /// The terminal that has the keyboard, and its blinking cursor.
    pub(crate) blink: blink::Blink,
    /// A selection that is dragged past an edge, and scrolls on there.
    scroll_on: Option<ScrollOn>,
    finds: HashMap<Id, select::Find>,
    menu: Option<select::Menu>,
    /// What "Add to chat" made, by its id: sent with the message that names it.
    records: HashMap<String, Value>,
    hover: Option<links::Hover>,
}

/// How often a selection held past an edge scrolls on, as upstream's does.
const SCROLL_EVERY: i64 = 80;

struct ScrollOn {
    id: Id,
    at: (u16, u16, bool),
    /// Up when positive.
    rows: i32,
    due: i64,
}

/// The terminals whose closing is asked about.
pub struct Closing {
    thread: String,
    terminals: Vec<String>,
    /// The tab goes with them, not only their parts of it.
    tab: Option<String>,
}

impl State {
    #[must_use]
    pub fn cell_width(&self) -> Option<f32> {
        self.cell
    }
}

/// What a key meant.
#[derive(Debug, PartialEq, Eq)]
pub enum Pressed {
    /// Not the terminal's: the app's.
    No,
    Done,
    /// Put this on the clipboard.
    Copy(String),
    /// Read the clipboard and give it to [`Main::terminal_paste`].
    Paste,
    /// Open the search and give it the keyboard.
    Find,
}

impl Term {
    fn new(size: Size) -> Self {
        let vt = Vt::new(size);
        Self {
            screen: Rc::new(vt.screen()),
            vt,
            problem: None,
            stream: None,
            told: size,
            again: false,
            opened: false,
            queue: VecDeque::new(),
            sending: false,
            hand: Hand::default(),
        }
    }

    fn redraw(&mut self) {
        self.screen = Rc::new(self.vt.screen());
    }
}

/// The text a key typed, if it is one a program takes.
fn translate(key: &Key) -> Option<wire::Key<'_>> {
    Some(match key {
        Key::Text(text) => wire::Key::Text(text),
        Key::Enter => wire::Key::Enter,
        Key::Backspace => wire::Key::Backspace,
        Key::Delete => wire::Key::Delete,
        Key::Left => wire::Key::Left,
        Key::Right => wire::Key::Right,
        Key::Up => wire::Key::Up,
        Key::Down => wire::Key::Down,
        Key::Home => wire::Key::Home,
        Key::End => wire::Key::End,
        Key::PageUp => wire::Key::PageUp,
        Key::PageDown => wire::Key::PageDown,
        Key::Insert => wire::Key::Insert,
        Key::Escape => wire::Key::Escape,
        Key::Tab => wire::Key::Tab,
        Key::Function(n @ 1..=12) => wire::Key::Function(*n),
        _ => return None,
    })
}

impl Main {
    fn term_id(&self, terminal: &str) -> Option<Id> {
        Some((self.thread_id()?.to_owned(), terminal.to_owned()))
    }

    /// The open thread's terminal of this id, once it has been drawn.
    #[must_use]
    pub fn terminal(&self, terminal: &str) -> Option<&Term> {
        self.terminal.terms.get(&self.term_id(terminal)?)
    }

    fn term_mut(&mut self, id: &Id) -> Option<&mut Term> {
        self.terminal.terms.get_mut(id)
    }

    /// Where a shell of the open thread starts.
    #[must_use]
    pub fn terminal_place(&self) -> Option<Place> {
        let thread = self.thread_row()?;
        (!thread.cwd.is_empty()).then(|| Place {
            cwd: thread.cwd.clone(),
            root: thread.root.clone(),
            worktree: thread.worktree,
        })
    }

    /// What a terminal's tab says: the program that runs in it, or its number.
    #[must_use]
    pub fn terminal_title(&self, terminal: &str) -> String {
        self.title_of(self.thread_id().unwrap_or_default(), terminal)
    }

    /// The question before terminals are closed, and what it says will end. They can be of
    /// another thread than the open one.
    #[must_use]
    pub fn closing_question(&self) -> Option<(String, &'static str)> {
        let closing = self.terminal.closing.iter();
        let all = closing.flat_map(|it| it.terminals.iter().map(|one| (&*it.thread, one)));
        let all: Vec<_> = all.collect();
        Some(match &all[..] {
            [] => return None,
            [(thread, one)] => (
                format!("Close \"{}\"?", self.title_of(thread, one)),
                "This ends its shell and anything running in it, and clears its history.",
            ),
            all => (
                format!("Close {} terminals?", all.len()),
                "This ends their shells and anything running in them, and clears their histories.",
            ),
        })
    }

    pub(super) fn title_of(&self, thread: &str, terminal: &str) -> String {
        let listed = { self.terminal.listed.iter() }
            .find(|one| one.thread_id == thread && one.terminal_id == terminal);
        wire::label(terminal, listed)
    }

    /// The name of the first terminal of a thread that the server lists
    /// (`useTerminalLabelsByThreadKey`).
    pub(super) fn terminal_label(&self, thread: &str) -> Option<String> {
        let mut listed = self.terminal.listed.iter();
        let first = listed.find(|one| one.thread_id == thread)?;
        Some(wire::label(&first.terminal_id, Some(first)))
    }

    /// What the tab of terminals says of them (`PaneTabs.tsx`): any of its parts runs
    /// something, or the last command of the one with the keyboard failed.
    #[must_use]
    pub fn terminal_tab_status(&self, thread: &str, tab: &str) -> &'static str {
        let parts = self.parts_in(thread, tab);
        if { self.running_terminals(thread) }.any(|one| parts.iter().any(|part| part == one)) {
            return "Process running";
        }
        let active = self.active_in(thread, tab);
        let failed = self.terminal.listed.iter().any(|one| {
            one.thread_id == thread
                && one.terminal_id == active
                && one.last_command_exit_code.is_some_and(|code| code != 0)
        });
        if failed {
            "Last command failed"
        } else {
            "Idle"
        }
    }

    /// The terminals of a thread that run something.
    pub(super) fn running_terminals<'a>(
        &'a self,
        thread: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        { self.terminal.listed.iter() }
            .filter(move |one| one.thread_id == thread && one.has_running_subprocess)
            .map(|one| one.terminal_id.as_str())
    }

    /// Takes one event of the server's list of terminals.
    pub fn hear_terminals(&mut self, event: &serde_json::Value) {
        wire::list(&mut self.terminal.listed, event);
        let State {
            listed,
            given,
            ending,
            last_typed,
            ..
        } = &mut self.terminal;
        let is_listed = |(thread, id): &Id| {
            { listed.iter() }.any(|one| one.thread_id == *thread && one.terminal_id == *id)
        };
        ending.retain(|id| is_listed(id) || given.contains(id));
        given.retain(|id| !is_listed(id));
        last_typed.retain(|id, _| !is_listed(id));
        self.terminal.known = true;
        self.terminal.withheld = false;
        match event["type"].as_str() {
            Some("snapshot") => {
                self.confirm_splits();
                self.every_pane(Self::start_drawn_terminals);
            }
            // Closed elsewhere. One that has been drawn hears of it itself.
            Some("remove") => {
                let part = |name: &str| event[name].as_str().unwrap_or_default().to_owned();
                let id = (part("threadId"), part("terminalId"));
                if !self.terminal.terms.contains_key(&id)
                    && self.terminals_to_step(&id.0).contains(&id.1)
                {
                    self.drop_terminal(&id.0, &id.1);
                }
            }
            _ => {}
        }
        self.take_in_terminals();
    }

    /// Every terminal the server has of a thread on the screen is one of its tabs
    /// (`reconcileTerminalIds`): one that runs since the app was started
    /// again, or that another client opened, can be seen and ended.
    pub(super) fn take_in_terminals(&mut self) {
        if !self.terminal.known {
            return;
        }
        let shown = self.of_all_panes(|main| main.thread_id().map(str::to_owned));
        let shown: HashSet<String> = shown.into_iter().flatten().collect();
        for thread in shown {
            let listed = self.listed_terminals(&thread);
            if listed.is_empty() {
                continue;
            }
            let there = self.terminals_to_step(&thread);
            for id in listed {
                if !there.contains(&id) {
                    self.add_terminal_tab(&thread, id);
                }
            }
        }
    }

    /// The terminals the server has of a thread, by their numbers, without those that have ended
    /// or are being ended.
    fn listed_terminals(&self, thread: &str) -> Vec<String> {
        let listed = { self.terminal.listed.iter() }
            .filter(|one| one.thread_id == thread && !one.has_ended())
            .filter(|one| !self.is_ending(thread, &one.terminal_id));
        let mut ids: Vec<_> = listed.map(|one| one.terminal_id.clone()).collect();
        let number = |id: &String| wire::number(id).and_then(|number| number.parse::<u64>().ok());
        ids.sort_by_key(|id| (number(id).unwrap_or(u64::MAX), id.clone()));
        ids
    }

    fn is_ending(&self, thread: &str, terminal: &str) -> bool {
        let id = (thread.to_owned(), terminal.to_owned());
        self.terminal.ending.contains(&id)
    }

    fn is_listed(&self, id: &Id) -> bool {
        let mut listed = self.terminal.listed.iter();
        listed.any(|one| one.thread_id == id.0 && one.terminal_id == id.1)
    }

    /// Follows the server's list of terminals, once.
    pub(super) fn follow_terminals(&mut self) {
        if self.terminal.metadata.is_some() {
            return;
        }
        let follow = Follow::retrying("subscribeTerminalMetadata", json!({}));
        let number = self.follow(follow, |main, news| match news {
            News::Values(values) => {
                for value in values {
                    main.hear_terminals(&value);
                }
                // Also when it names none.
                main.terminal.known = true;
            }
            // A new connection, and this comes before anything it answers.
            News::Again => {
                main.terminal.known = false;
                main.terminal.withheld = false;
                main.forget_runs();
            }
            // The server failed it: the client asks again by itself, after longer and longer.
            News::Ended(Some(why)) if why.tag == STALLED => main.list_withheld(),
            // Refused: not followed again over this connection.
            News::Ended(why) => {
                main.ended_with(why.as_ref(), |main| main.terminal.metadata = None);
                main.list_withheld();
            }
        });
        self.terminal.metadata = Some(number);
    }

    /// The tabs that waited for the list get their shells without it.
    fn list_withheld(&mut self) {
        if !self.terminal.known {
            self.terminal.withheld = true;
            self.every_pane(Self::start_drawn_terminals);
        }
    }

    /// A new terminal of the open thread, in a tab of its own.
    pub fn new_terminal(&mut self) {
        self.add_terminal();
    }

    /// The id of the terminal that [`Main::new_terminal`] opens.
    fn add_terminal(&mut self) -> Option<String> {
        let id = self.free_terminal_id()?;
        self.bring_terminals_back();
        self.open_surface(Surface::Terminal(id.clone()));
        Some(id)
    }

    /// An id that no terminal of the open thread has. It is kept until the server lists it.
    fn free_terminal_id(&mut self) -> Option<String> {
        let thread = self.thread_id().map(str::to_owned)?;
        self.follow_terminals();
        let suffix = (!self.terminal.known).then(|| self.uuid());
        let open = self.terminals_of(&thread);
        let open = open.iter().map(String::as_str);
        let listed = { self.terminal.listed.iter() }
            .filter(|one| one.thread_id == thread)
            .map(|one| one.terminal_id.as_str());
        let held = { self.terminal.terms.keys() }
            .filter(|(of, _)| *of == thread)
            .map(|(_, id)| id.as_str());
        // A tab keeps its id after that shell has gone, and a part may not be drawn yet.
        let split = { self.terminal.groups.iter() }
            .filter(|((of, _), _)| *of == thread)
            .flat_map(|((_, tab), group)| group.parts.iter().chain([tab]))
            .map(String::as_str);
        let given = { self.terminal.given.iter().chain(&self.terminal.ending) }
            .filter(|(of, _)| *of == thread)
            .map(|(_, id)| id.as_str());
        let taken = open.chain(listed).chain(held).chain(split).chain(given);
        let id = wire::next_id(taken, suffix.as_deref());
        let key = (thread, id.clone());
        self.terminal.last_typed.remove(&key);
        self.terminal.given.insert(key);
        Some(id)
    }

    /// The terminal that a project action of the open thread runs in, and whether it was there:
    /// the thread's idle one, or a new one where all are busy, where it is not known what they
    /// do, or where the action's shell ends with the thread (`runProjectScript`).
    pub(crate) fn terminal_for_an_action(
        &mut self,
        stops: bool,
        command: &str,
    ) -> Option<(String, bool)> {
        let idle = if stops {
            None
        } else {
            self.idle_terminal(command)
        };
        let is_there = idle.is_some();
        let id = match idle {
            Some(id) => id,
            None => self.free_terminal_id()?,
        };
        if !is_there || !self.terminal.known {
            let key = (self.thread_id()?.to_owned(), id.clone());
            self.terminal
                .last_typed
                .insert(key, Some(command.to_owned()));
        }
        Some((id, is_there))
    }

    /// Whether the server's list of terminals is here, over this connection.
    #[must_use]
    pub fn knows_terminals(&self) -> bool {
        self.terminal.known
    }

    /// The one in front goes first, then the others as they stand
    /// (`findReusableProjectScriptTerminal`). One without a number belongs to a script, with
    /// surroundings of its own: opened again it would be restarted.
    ///
    /// Until the server's list comes, also over a new connection, the one before it holds, as in the
    /// web app. Where something was typed since, nobody has heard whether that still runs: such a
    /// terminal is used only for the same command again, so that quick presses of one action share
    /// a shell. Where the list was refused, that is never heard.
    fn idle_terminal(&self, command: &str) -> Option<String> {
        let thread = self.thread_id()?;
        let State {
            known,
            withheld,
            last_typed,
            ..
        } = &self.terminal;
        if !known && *withheld {
            return None;
        }
        let is_usable = |id: &Id| match last_typed.get(id) {
            Some(typed) => typed.as_deref() == Some(command),
            None => self.is_listed(id),
        };
        let is_idle = |id: &String| {
            wire::number(id).is_some()
                && (*known || is_usable(&(thread.to_owned(), id.clone())))
                && !self.is_ending(thread, id)
                && !self.running_terminals(thread).any(|one| one == id)
        };
        let front =
            { self.front_terminal(thread) }.map(|tab| self.active_in(thread, &tab).to_owned());
        let tabs = self.terminals_to_step(thread);
        let mut all = { front.into_iter() }
            .chain(tabs)
            .chain(self.listed_terminals(thread));
        all.find(is_idle)
    }

    /// Shows the terminal an action was started in, as the web app does.
    pub(crate) fn show_action_terminal(&mut self, terminal: &str) {
        // Its tab had no shell: that is asked for again.
        if let Some(id) = self.term_id(terminal)
            && let Some(term) = self.terminal.terms.get(&id)
            && term.stream.is_none()
            && term.problem.is_some()
        {
            self.terminal.terms.remove(&id);
        }
        self.show_terminal(terminal);
    }

    /// Runs a line of a code block in a new terminal, as the web app's "Run in terminal". The
    /// line is typed when the shell is open, and never later by itself: see
    /// [`Main::forget_runs`].
    pub fn run_in_terminal(&mut self, command: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(terminal) = self.add_terminal() else {
            return;
        };
        let id = (thread, terminal);
        self.terminal.to_run.insert(id, command.to_owned());
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        // No shell can be opened now.
        if !connected || self.terminal_place().is_none() {
            self.forget_runs();
        }
    }

    /// Gives up the lines that wait for their shells: the connection was lost, or their thread
    /// or server was left.
    pub(super) fn forget_runs(&mut self) {
        let waiting = std::mem::take(&mut self.terminal.to_run);
        self.terminal.unrun.extend(waiting);
    }

    /// And those whose terminal is not on the screen any more: their shells would open later.
    pub(super) fn forget_unseen_runs(&mut self) {
        if self.terminal.to_run.is_empty() {
            return;
        }
        let shown = self.of_all_panes(|main| {
            Some((
                main.thread_id()?.to_owned(),
                main.held_terminal()?.to_owned(),
            ))
        });
        let waiting = std::mem::take(&mut self.terminal.to_run);
        let (seen, unseen): (Vec<_>, Vec<_>) = { waiting.into_iter() }
            .partition(|(id, _)| shown.iter().flatten().any(|one| one == id));
        self.terminal.to_run = seen.into_iter().collect();
        self.terminal.unrun.extend(unseen);
    }

    /// What the open thread's terminal says of a line that was not run in it.
    #[must_use]
    pub fn terminal_unrun(&self, terminal: &str) -> Option<String> {
        let command = self.terminal.unrun.get(&self.term_id(terminal)?)?;
        Some(format!("The command was not run: {command}"))
    }

    /// Random, in the form of a UUID, which is what may follow a terminal's number.
    pub(super) fn uuid(&mut self) -> String {
        let id = self.new_id("terminal");
        let hex = id.rsplit(':').next().unwrap_or_default();
        let hex: String = { hex.chars() }.filter(char::is_ascii_hexdigit).collect();
        let hex = format!("{hex:0>32}");
        let part = |from: usize, to: usize| hex.get(from..to).unwrap_or_default();
        format!(
            "{}-{}-{}-{}-{}",
            part(0, 8),
            part(8, 12),
            part(12, 16),
            part(16, 20),
            part(20, 32)
        )
    }

    /// The view has measured a letter; `line` is how high its font's lines are.
    pub fn terminal_cell(&mut self, terminal: &str, wide: f32, line: f32) {
        if wide <= 0.0 {
            return;
        }
        self.terminal.cell = Some(wide);
        // The font can change while the room stays as it is.
        if let Some(id) = self.term_id(terminal)
            && let Some(area) = self.terminal.areas.get_mut(&id)
        {
            area.2 = line;
        }
        self.fit_terminal(terminal);
    }

    /// The view has measured the room for the letters.
    pub fn terminal_area(&mut self, terminal: &str, wide: f32, high: f32, line: f32) {
        if let Some(id) = self.term_id(terminal) {
            self.terminal.areas.insert(id, (wide, high, line));
            self.fit_terminal(terminal);
        }
    }

    fn fit_terminal(&mut self, terminal: &str) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let (Some(cell), Some(&(wide, high, line))) =
            (self.terminal.cell, self.terminal.areas.get(&id))
        else {
            return;
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a grid"
        )]
        let (cols, rows) = ((wide / cell) as u16, (high / line) as u16);
        if cols >= 2 && rows >= 1 {
            self.terminal_measured(terminal, cols, rows);
        }
    }

    /// The view has measured how many letters fit: the shell starts, or is told its new size.
    pub fn terminal_measured(&mut self, terminal: &str, cols: u16, rows: u16) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let size = Size::new(cols, rows);
        let Some(term) = self.terminal.terms.get_mut(&id) else {
            self.start_terminal(id, size);
            return;
        };
        if size == term.told {
            return;
        }
        term.told = size;
        term.vt.resize(size);
        term.redraw();
        let opened = term.opened;
        self.point_again(&id);
        if opened {
            self.resize_shell(&id, size);
        }
    }

    /// Starts those that the pane has drawn when they could not be started yet: the server's list
    /// or the thread's folder was not known.
    pub(super) fn start_drawn_terminals(&mut self) {
        let parts = { self.held_terminal() }.map(|tab| self.terminal_parts(tab));
        for part in parts.into_iter().flatten() {
            if self.terminal(&part).is_none() {
                self.fit_terminal(&part);
            }
        }
    }

    fn start_terminal(&mut self, id: Id, size: Size) {
        let Some(place) = self.terminal_place() else {
            return;
        };
        self.follow_terminals();
        // One that is only drawn waits for the connection, which comes back here: asked without
        // one it would stay refused. A command that waits for its shell is told at once.
        if !matches!(self.view.connection, Connection::Connected { .. })
            && !self.terminal.to_run.contains_key(&id)
        {
            return;
        }
        // `confirm_splits` comes back to it when the list has come.
        if self.terminal.unconfirmed.contains(&id) {
            return;
        }
        // Nor is it known before whether one that is not new has a shell.
        let new = self.terminal.given.contains(&id) || self.terminal.to_run.contains_key(&id);
        if !new && !self.terminal.known && !self.terminal.withheld {
            return;
        }
        self.terminal.terms.insert(id.clone(), Term::new(size));
        let runs =
            |one: &Listed| one.thread_id == id.0 && one.terminal_id == id.1 && !one.has_ended();
        // Opened again, in another folder than it was started in, it would be restarted and what
        // runs in it would end.
        if self.terminal.listed.iter().any(runs) {
            if let Some(term) = self.term_mut(&id) {
                term.opened = true;
            }
            self.attach_terminal(id, &place, size);
            return;
        }
        // Opened first: only that brings back a terminal of an id that was closed before.
        let payload = wire::open(&id.0, &id.1, &place, size);
        // Asked once: its answer attaches, and sends the command that waits for this shell.
        self.call(
            Call::change("terminal.open", payload),
            move |main, answer| {
                // Nothing reached the server: there is no shell, and nothing was typed. Kept as
                // not started, it is opened again with the connection.
                if answer.as_ref().is_err_and(Refusal::never_sent)
                    && !main.terminal.to_run.contains_key(&id)
                {
                    if main.terminal.terms.remove(&id).is_none() {
                        main.terminal.given.remove(&id);
                        main.terminal.ending.remove(&id);
                    }
                    return;
                }
                let Some(term) = main.term_mut(&id) else {
                    // Its tab was closed meanwhile.
                    if answer.is_ok() {
                        main.end_shell(&id);
                    } else {
                        main.terminal.given.remove(&id);
                        main.terminal.ending.remove(&id);
                    }
                    return;
                };
                if let Err(refusal) = answer {
                    term.problem = Some(refusal.text);
                    if let Some(command) = main.terminal.to_run.remove(&id) {
                        main.terminal.unrun.insert(id, command);
                    }
                    return;
                }
                term.opened = true;
                let size = term.told;
                main.attach_terminal(id.clone(), &place, size);
                if let Some(command) = main.terminal.to_run.remove(&id) {
                    main.terminal_input(&id, format!("{command}\r"));
                }
            },
        );
    }

    fn attach_terminal(&mut self, id: Id, place: &Place, size: Size) {
        let payload = wire::attach(&id.0, &id.1, place, size);
        let follow = Follow::always("terminal.attach", payload);
        let of = id.clone();
        let number = self.follow(follow, move |main, news| match news {
            News::Values(values) => {
                for value in values {
                    if let Some(heard) = wire::heard(&value) {
                        main.terminal_heard(&of, heard);
                    }
                }
            }
            // The snapshot that follows says it all again.
            News::Again => {
                if let Some(term) = main.term_mut(&of) {
                    term.again = true;
                }
            }
            News::Ended(Some(refusal)) => main.terminal_failed(&of, &refusal),
            // The server does not open again what was closed.
            News::Ended(None) => main.terminal_gone(&of),
        });
        if let Some(term) = self.term_mut(&id) {
            term.stream = Some(number);
        }
    }

    /// The server closed the shell itself, as it does when a thread is settled. It keeps the
    /// history then, so it is not told to close it.
    fn terminal_gone(&mut self, id: &Id) {
        if let Some(term) = self.term_mut(id) {
            term.opened = false;
        }
        if self.is_listed(id) {
            self.terminal.ending.insert(id.clone());
        }
        self.drop_terminal(&id.0, &id.1);
    }

    fn terminal_failed(&mut self, id: &Id, refusal: &Refusal) {
        if let Some(term) = self.term_mut(id) {
            term.problem = Some(refusal.text.clone());
        }
    }

    fn terminal_heard(&mut self, id: &Id, heard: Heard) {
        let Some(term) = self.term_mut(id) else {
            return;
        };
        let mut reply = String::new();
        let mut resize = None;
        match heard {
            Heard::Snapshot {
                history,
                size,
                status,
                error,
            } => {
                let stale = std::mem::take(&mut term.again) && size != Some(term.told);
                if let Some(size) = size {
                    term.vt.resize(size);
                }
                term.vt.restart(&history);
                if stale {
                    term.vt.resize(term.told);
                    resize = Some(term.told);
                }
                term.problem = match status {
                    Status::Error => error,
                    _ => None,
                };
                if status == Status::Exited {
                    self.drop_terminal(&id.0, &id.1);
                    return;
                }
            }
            Heard::Output(data) => reply = term.vt.feed(&data),
            Heard::Cleared(pending) => term.vt.restart(&pending),
            Heard::Closed => {
                self.terminal_gone(id);
                return;
            }
            // As in the web app, the tab of a shell that ended goes.
            Heard::Exited => {
                self.drop_terminal(&id.0, &id.1);
                return;
            }
            Heard::Error(message) => term.problem = Some(message),
            Heard::Size(size) => {
                term.vt.resize(size);
            }
        }
        term.redraw();
        self.point_again(id);
        if !reply.is_empty() {
            self.send_input(id, Input::Reply(reply));
        }
        if let Some(size) = resize {
            self.resize_shell(id, size);
        }
    }

    fn resize_shell(&mut self, id: &Id, size: Size) {
        let payload = wire::resize(&id.0, &id.1, size);
        self.call(Call::change("terminal.resize", payload), |_, _| {});
    }

    /// Sends what goes to the program, one part after the other when there are several.
    fn send_input(&mut self, id: &Id, input: Input) {
        let Some(term) = self.term_mut(id) else {
            return;
        };
        if !term.opened {
            return;
        }
        let is_unheard = !self.terminal.known || self.terminal.given.contains(id);
        if is_unheard && matches!(input, Input::Typed(_)) {
            self.terminal.last_typed.insert(id.clone(), None);
        }
        let Some(term) = self.term_mut(id) else {
            return;
        };
        let parts = wire::writes(&id.0, &id.1, &input);
        // Ctrl+C and Ctrl+D do not wait behind a long paste; they end it.
        let interrupts = matches!(&input, Input::Typed(data) if data == "\x03" || data == "\x04");
        if interrupts && !term.queue.is_empty() {
            let bracketed = term
                .queue
                .iter()
                .any(|one| !one["bracketedPaste"].is_null());
            term.queue.clear();
            let abort = if bracketed {
                json!({"threadId": id.0, "terminalId": id.1, "data": "\x1b[201~",
                    "bracketedPaste": "abort"})
            } else {
                json!({"threadId": id.0, "terminalId": id.1, "data": "", "plainWrite": "abort"})
            };
            self.write(id.clone(), abort);
        }
        let Some(term) = self.term_mut(id) else {
            return;
        };
        let waits = !interrupts && (term.sending || parts.len() > 1);
        if waits {
            term.queue.extend(parts);
            self.send_next(id.clone());
        } else {
            for part in parts {
                self.write(id.clone(), part);
            }
        }
    }

    fn write(&mut self, id: Id, payload: Value) {
        let call = Call::change("terminal.write", payload);
        self.call(call, move |main, answer| main.written(&id, answer));
    }

    fn send_next(&mut self, id: Id) {
        let Some(term) = self.term_mut(&id) else {
            return;
        };
        if term.sending {
            return;
        }
        let Some(part) = term.queue.pop_front() else {
            return;
        };
        term.sending = true;
        let call = Call::change("terminal.write", part);
        self.call(call, move |main, answer| {
            if let Some(term) = main.term_mut(&id) {
                term.sending = false;
                if answer.is_err() {
                    term.queue.clear();
                }
            }
            main.written(&id, answer);
            main.send_next(id);
        });
    }

    /// A write that failed is said in the terminal, as the web app says it.
    fn written(&mut self, id: &Id, answer: Result<Value, Refusal>) {
        let Err(refusal) = answer else { return };
        self.say_in_terminal(id, &refusal.text);
    }

    /// What the app says in a terminal itself (`writeSystemMessage`).
    fn say_in_terminal(&mut self, id: &Id, words: &str) {
        if let Some(term) = self.term_mut(id) {
            let _ = term.vt.feed(&format!("\r\n[terminal] {words}\r\n"));
            term.redraw();
        }
    }

    /// Typed or pasted: the screen goes to its end and nothing stays selected.
    fn terminal_input(&mut self, id: &Id, data: String) {
        self.terminal.unrun.remove(id);
        let Some(term) = self.term_mut(id) else {
            return;
        };
        term.vt.scroll_to_end();
        term.vt.clear_selection();
        term.redraw();
        self.send_input(id, Input::Typed(data));
    }

    /// A key while the terminal has the keyboard, but for those `shortcuts::press` took for the
    /// app.
    pub fn terminal_key(&mut self, terminal: &str, event: &KeyEvent) -> Pressed {
        let Some(id) = self.term_id(terminal) else {
            return Pressed::No;
        };
        let Some(term) = self.term_mut(&id) else {
            return Pressed::No;
        };
        match meant(&mut term.vt, event) {
            Meant::Not => Pressed::No,
            Meant::Done => Pressed::Done,
            Meant::Copy(words) => {
                // Ctrl+C lets go of the selection.
                term.redraw();
                Pressed::Copy(words)
            }
            Meant::Paste => Pressed::Paste,
            Meant::Find => Pressed::Find,
            Meant::Redraw => {
                term.redraw();
                Pressed::Done
            }
            Meant::Send(data) => {
                self.terminal_input(&id, data);
                Pressed::Done
            }
        }
    }

    /// A middle click pastes the terminal's own selection, as X11 and Wayland expect of it,
    /// unless the program takes the mouse.
    pub fn terminal_paste_selection(&mut self, terminal: &str, shift: bool) {
        let takes = |term: &Term| term.vt.takes_mouse() && !shift;
        if self.terminal(terminal).is_some_and(takes) {
            return;
        }
        if let Some(words) = self.terminal_selected(terminal) {
            self.terminal_paste(terminal, &words);
        }
    }

    /// Text from the clipboard.
    pub fn terminal_paste(&mut self, terminal: &str, text: &str) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let Some(term) = self.term_mut(&id) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let data = term.vt.paste(text);
        self.terminal_input(&id, data);
    }

    /// The wheel over a cell, `lines` up when positive; parts of a line are kept for later.
    pub fn terminal_wheel(&mut self, terminal: &str, lines: f32, col: u16, row: u16) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let Some(term) = self.term_mut(&id) else {
            return;
        };
        let did = term.hand.wheel(&mut term.vt, lines, col, row);
        if did.redraw {
            term.redraw();
            self.point_again(&id);
        }
        if let Some(data) = did.send {
            self.send_input(&id, Input::Typed(data));
        }
    }

    /// The pointer goes down on a cell, as [`Hand::press`] has it.
    pub fn terminal_press(
        &mut self,
        terminal: &str,
        at: (u16, u16, bool),
        clicks: u32,
        shift: bool,
    ) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let takes = |main: &Main| {
            let term = main.terminal.terms.get(&id);
            term.is_some_and(|term| term.vt.takes_mouse())
        };
        let (col, row, _) = at;
        // A click on a link opens it; with Shift, or twice, it selects as elsewhere.
        if !takes(self) && !shift && clicks <= 1 && self.takes_link(terminal, col, row) {
            if let Some(term) = self.term_mut(&id) {
                term.hand.press_link(col, row);
            }
            return;
        }
        let Some(term) = self.term_mut(&id) else {
            return;
        };
        let did = term.hand.press(&mut term.vt, at, clicks, shift);
        self.pointer_did(&id, did);
    }

    /// The pointer moves while it is down, as [`Hand::drag`] has it.
    /// The pointer moves while it is down; `past` is how many lines a tick scrolls a selection
    /// that is held there, up when positive.
    pub fn terminal_drag(&mut self, terminal: &str, at: (u16, u16, bool), past: i32, now: i64) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let Some(term) = self.term_mut(&id) else {
            return;
        };
        let did = term.hand.drag(&mut term.vt, at, 0);
        let scrolls = past != 0 && term.hand.selects();
        self.pointer_did(&id, did);
        let due = self.terminal.scroll_on.take().map(|one| one.due);
        self.terminal.scroll_on = scrolls.then(|| ScrollOn {
            id,
            at,
            rows: past,
            due: due.unwrap_or(now + SCROLL_EVERY),
        });
    }

    /// Does what of the terminals goes by time, and says when it wants to be asked again.
    pub(crate) fn terminal_tick(&mut self, now: i64, still: bool) -> (bool, Option<i64>) {
        let (mut changed, blink) = self.blink_tick(now, still);
        let mut scroll = None;
        if let Some(mut one) = self.terminal.scroll_on.take()
            && let Some(term) = self.term_mut(&one.id)
        {
            if one.due <= now {
                let did = term.hand.drag(&mut term.vt, one.at, one.rows);
                changed = true;
                self.pointer_did(&one.id, did);
                one.due = now + SCROLL_EVERY;
            }
            scroll = Some(one.due);
            self.terminal.scroll_on = Some(one);
        }
        (changed, blink.into_iter().chain(scroll).min())
    }

    /// Returns the address the browser is to open, after a click on one.
    pub fn terminal_release(&mut self, terminal: &str, at: (u16, u16, bool)) -> Option<String> {
        self.terminal.scroll_on = None;
        let id = self.term_id(terminal)?;
        let term = self.term_mut(&id)?;
        let did = term.hand.release(&mut term.vt, at);
        if did.link {
            return self.open_terminal_link();
        }
        self.pointer_did(&id, did);
        None
    }

    fn pointer_did(&mut self, id: &Id, did: Did) {
        if did.redraw
            && let Some(term) = self.term_mut(id)
        {
            term.redraw();
        }
        if let Some(data) = did.send {
            self.send_input(id, Input::Typed(data));
        }
    }

    /// ⌘J: the thread's terminals are shown or put away; there is one afterwards. False where a
    /// shell has no folder.
    pub fn toggle_terminal(&mut self) -> bool {
        self.turn_terminals()
    }

    pub(super) fn toggle_or_open_terminal(&mut self) -> bool {
        if self.toggle_terminal_tabs() {
            return true;
        }
        if self.terminal_place().is_none() {
            return false;
        }
        // From the pane of the conversation, whatever is in front there: beside a terminal of the
        // side panel, which has the keyboard, it would be one more of those.
        let side = { self.panel_thread().zip(self.layout()) }
            .and_then(|(thread, layout)| self.pane_at(&layout.side_of(&thread)?.id));
        let side = side.unwrap_or_else(|| self.talk_pane());
        self.in_pane(side, Self::open_terminal);
        true
    }

    /// The thread's terminal is shown: the one it has, else a new one. Pressed again it opens no
    /// second (the web app's `setTerminalOpen(true)`).
    pub fn open_terminal(&mut self) -> Option<String> {
        let thread = self.thread_id().map(str::to_owned)?;
        // One may run without a tab, since the app was started again or in another client.
        // Those of the side pane are not meant.
        let id = self.drawer_of(&thread).into_iter().next().or_else(|| {
            let with_tab = self.terminals_to_step(&thread);
            let mut listed = self.terminal.listed.iter();
            let one = listed
                .find(|one| one.thread_id == thread && !with_tab.contains(&one.terminal_id))?;
            Some(one.terminal_id.clone())
        });
        match id {
            Some(id) => {
                self.bring_terminals_back();
                self.open_surface(Surface::Terminal(id.clone()));
                Some(id)
            }
            None => self.add_terminal(),
        }
    }

    /// The colours a program is told when it asks for them.
    pub fn terminal_dark(&mut self, terminal: &str, dark: bool) {
        if let Some(id) = self.term_id(terminal)
            && let Some(term) = self.term_mut(&id)
        {
            term.vt.dark = dark;
        }
    }

    /// Closing this tab would end a shell, or one that is being opened, and clear its
    /// history: it is asked first. Without a connection it is refused, as the shell could not be
    /// ended and the tab is the way back to it. True when the tab is to stay.
    pub(super) fn keeps_tab(&mut self, thread: &str, surface: &str) -> bool {
        let Some(tab) = surface.strip_prefix("terminal:").map(str::to_owned) else {
            return false;
        };
        let terminals = self.parts_in(thread, &tab);
        if !terminals.iter().any(|one| self.ends_a_shell(thread, one)) {
            return false;
        }
        // Without the question the tab goes, and its shells with it.
        if !self.device().on("confirmTerminalClose") {
            return self.refuses_close();
        }
        self.ask_to_close(thread, terminals, Some(tab));
        true
    }

    fn ends_a_shell(&self, thread: &str, terminal: &str) -> bool {
        let id = (thread.to_owned(), terminal.to_owned());
        match self.terminal.terms.get(&id) {
            Some(term) => term.opened || term.problem.is_none(),
            // Its tab was not looked at yet.
            None => self.has_shell(&id),
        }
    }

    /// The server has a shell of this terminal, or was asked for one.
    fn has_shell(&self, id: &Id) -> bool {
        !self.terminal.ending.contains(id)
            && (self.is_listed(id) || self.terminal.given.contains(id))
    }

    fn ask_to_close(&mut self, thread: &str, terminals: Vec<String>, tab: Option<String>) {
        if !self.refuses_close() {
            let thread = thread.to_owned();
            self.terminal.closing = vec![Closing {
                thread,
                terminals,
                tab,
            }];
        }
    }

    /// Closes one terminal of the open thread, after the question where a shell would end.
    pub fn close_terminal(&mut self, terminal: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let ends = self.ends_a_shell(&thread, terminal);
        if ends && self.device().on("confirmTerminalClose") {
            self.ask_to_close(&thread, vec![terminal.to_owned()], None);
        } else if !ends || !self.refuses_close() {
            self.drop_terminal(&thread, terminal);
        }
    }

    /// Says why, when a shell cannot be ended now.
    fn refuses_close(&mut self) -> bool {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        if !connected {
            self.notify(Notice::warning(
                "Not connected: the terminal stays open until its shell can be ended.",
            ));
        }
        !connected
    }

    /// "Confirm" of the question whether to close a terminal.
    pub fn confirm_close_terminal(&mut self) {
        let closing = std::mem::take(&mut self.terminal.closing);
        if closing.is_empty() || self.refuses_close() {
            return;
        }
        for closing in closing {
            match closing.tab {
                Some(tab) => self.drop_surface(&closing.thread, &Surface::Terminal(tab).id()),
                None => {
                    for terminal in closing.terminals {
                        self.drop_terminal(&closing.thread, &terminal);
                    }
                }
            }
        }
    }

    /// A terminal has gone from its tab: the shell ends and its history is deleted.
    pub(super) fn closed_terminal(&mut self, thread: &str, terminal: &str) {
        let id = (thread.to_owned(), terminal.to_owned());
        self.terminal.closing.retain_mut(|closing| {
            if closing.thread == thread {
                closing.terminals.retain(|one| one != terminal);
            }
            !closing.terminals.is_empty()
        });
        self.terminal.areas.remove(&id);
        self.terminal.finds.remove(&id);
        if self.terminal.hover.as_ref().is_some_and(|h| h.is_of(&id)) {
            self.terminal.hover = None;
        }
        if self
            .terminal
            .menu
            .as_ref()
            .is_some_and(|menu| menu.id == id)
        {
            self.terminal.menu = None;
        }
        // A terminal opened later under this id is another one.
        self.terminal.to_run.remove(&id);
        self.terminal.unrun.remove(&id);
        let has_shell = self.has_shell(&id);
        let Some(term) = self.terminal.terms.remove(&id) else {
            if has_shell {
                self.end_shell(&id);
            }
            return;
        };
        if let Some(stream) = term.stream {
            self.unfollow(stream);
        }
        if term.opened {
            self.end_shell(&id);
        } else if has_shell && term.problem.is_none() {
            // It is ended when it is open.
            self.terminal.ending.insert(id);
        } else {
            self.terminal.given.remove(&id);
        }
    }

    fn end_shell(&mut self, id: &Id) {
        let payload = wire::close(&id.0, &id.1);
        self.terminal.ending.insert(id.clone());
        let id = id.clone();
        // Never sent twice: by then the id can be another client's new shell.
        self.call(
            Call::change("terminal.close", payload),
            move |main, answer| {
                main.terminal.given.remove(&id);
                // One the server still lists goes with its next word of it.
                if answer.is_err() || !main.is_listed(&id) {
                    main.terminal.ending.remove(&id);
                }
                if let Err(refusal) = answer {
                    main.notify(Notice::error(if refusal.tag == NOT_REACHED {
                        "The server did not answer: the terminal's shell may still be running."
                            .to_owned()
                    } else {
                        refusal.text
                    }));
                }
            },
        );
    }
}
