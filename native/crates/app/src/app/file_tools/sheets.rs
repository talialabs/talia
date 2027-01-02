//! An Excel workbook of the File tab: the process that reads it, the sheet each pane shows, how far
//! it is scrolled, and the cells that are marked. The process is asked one thing at a time, so what
//! is asked next is chosen when the last answer is in, from what is on the screen then.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;

use rune::{Pixels, Tx};
use talia_native_client::approval_text;
use talia_native_client::first_run::loopback;
use talia_native_office::Refused;
use talia_native_office::sheets::{Book, Cells, Layout};

use super::Key;
use super::bytes::{Unread, attachment_key};
use crate::app::notices::Notice;
use crate::app::right::Surface;
use crate::app::{Main, PaneId, Server, pull_sharing};
use crate::late::Told;
use crate::pdf::host::{self, Heard, Lost, Patience, Stamp, Worker};
use crate::sheets::wire::{Ask, Said, Sheets, TILE, Tile};
use crate::sheets::worker;

/// Read unasked, and after "Load anyway".
pub const MAX_BYTES: usize = 50 * 1024 * 1024;
pub const LARGE_BYTES: usize = 100 * 1024 * 1024;
/// The height of the letters of the columns.
pub(crate) const HEAD: f32 = 22.0;
/// Where each workbook was left, for as many as this.
const KEPT: usize = 40;
/// A workbook that has lost this many workers is given up.
const MOST_LOST: u32 = 8;
/// What is drawn moves in steps of this many points, and reaches this far beyond what is seen.
const STEP: f32 = 128.0;
const BEYOND: f32 = 256.0;
/// More frozen cells than this part of the room would leave too little to scroll in.
const MOST_FROZEN: f32 = 0.7;

const UNREAD: &str = "This workbook could not be loaded.";

/// The marked cells: the row and column where the marking began, and where it is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Marked {
    from: [u32; 2],
    to: [u32; 2],
}

/// How a pane shows a workbook.
#[derive(Clone, Default)]
struct View {
    /// None: the one that was open when the file was saved.
    sheet: Option<usize>,
    /// How far each sheet is scrolled.
    places: HashMap<usize, [f32; 2]>,
    /// The width and height of the view, once laid out.
    room: [f32; 2],
    /// The part of the sheet that is drawn: left, top, right, bottom.
    area: [f32; 4],
    marked: Option<Marked>,
    /// It was scrolled to its place after it came on the screen.
    is_placed: bool,
}

struct Open {
    names: Vec<String>,
    active: usize,
    /// None for a sheet that cannot be shown.
    layouts: HashMap<usize, Option<Arc<Layout>>>,
    tiles: HashMap<(usize, Tile), Pixels>,
    failed: HashSet<(usize, Tile)>,
    /// The cells whose words are to be copied.
    copies: Option<(usize, Cells)>,
}

enum Got {
    Loading,
    Unread(Unread),
    Refused(Refused),
    Failed(&'static str),
    Open(Box<Open>),
}

struct Held {
    /// Of this read of the file.
    number: u64,
    /// Of the process that runs for it now; one before it may still have had a word to say.
    run: u64,
    got: Got,
    /// For a worker started in a lost one's place.
    file: Arc<[u8]>,
    worker: Option<Worker<Sheets>>,
    /// A scene has no worker.
    book: Option<Book>,
    waiting: Option<Ask>,
    /// How many workers it has lost.
    lost: u32,
    /// A file over [`MAX_BYTES`] is read too.
    large: bool,
    /// The panes that show it now.
    shown: HashSet<PaneId>,
    views: HashMap<PaneId, View>,
    /// What a pane begins with.
    left: View,
}

/// What the view draws.
pub(crate) enum Shown<'a> {
    Loading,
    Failed(Told),
    /// With `anyway` it is too large only until a person asks for it all the same.
    TooLarge {
        anyway: bool,
    },
    Refused(Refused),
    Open(Drawn<'a>),
}

/// A sheet as a pane shows it.
pub(crate) struct Drawn<'a> {
    pub names: Vec<String>,
    pub sheet: usize,
    /// None while it is on its way; Some(None) when the sheet cannot be shown.
    pub layout: Option<Option<&'a Arc<Layout>>>,
    pub frozen: Frozen,
    /// The part of the sheet that is drawn: left, top, right, bottom.
    pub area: [f32; 4],
    pub marked: Option<Cells>,
    /// The file is of a guest whose message waits: a person decides about what they see here.
    pub is_judged: bool,
    open: &'a Open,
}

impl Drawn<'_> {
    pub(crate) fn tile(&self, tile: Tile) -> Option<&Pixels> {
        self.open.tiles.get(&(self.sheet, tile))
    }

    pub(crate) fn is_failed(&self, tile: Tile) -> bool {
        self.open.failed.contains(&(self.sheet, tile))
    }
}

/// The room that the rows and columns take which stay in place.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Frozen {
    pub width: f32,
    pub height: f32,
}

pub struct State {
    /// The program that is the worker; None: this one, or in a scene none.
    program: Option<PathBuf>,
    patience: Patience,
    held: HashMap<Key, Held>,
    places: HashMap<Key, View>,
    asked: u64,
    heard: (mpsc::Sender<Heard<Sheets>>, mpsc::Receiver<Heard<Sheets>>),
    /// This program's file when the app began.
    began: Stamp,
    /// Words for the clipboard.
    copied: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            program: None,
            patience: Patience::default(),
            held: HashMap::new(),
            places: HashMap::new(),
            asked: 0,
            heard: mpsc::channel(),
            began: host::own_stamp(),
            copied: None,
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a place on a sheet"
)]
fn whole(place: f32) -> u32 {
    place.max(0.0) as u32
}

/// How wide the numbers of the rows are.
#[expect(clippy::cast_precision_loss, reason = "the digits of a row")]
pub(crate) fn numbers(layout: &Layout) -> f32 {
    let digits = layout.rows.len().to_string().len();
    (12.0 + 7.0 * digits as f32).max(36.0)
}

/// Which row or column a place is in.
fn cell_at(edges: &[f32], place: f32) -> u32 {
    let before = edges.partition_point(|edge| *edge <= place);
    let last = edges.len().saturating_sub(2);
    u32::try_from(before.saturating_sub(1).min(last)).unwrap_or(u32::MAX)
}

/// The rows or columns that `from..to` touches.
pub(crate) fn cells_in(edges: &[f32], from: f32, to: f32) -> Range<usize> {
    let first = cell_at(edges, from) as usize;
    let end = edges.partition_point(|edge| *edge < to);
    first..end.min(edges.len().saturating_sub(1)).max(first)
}

fn frozen(layout: &Layout, room: [f32; 2]) -> Frozen {
    // Before the view is laid out nothing says how many are too many.
    if room[0] <= 0.0 || room[1] <= 0.0 {
        return Frozen::default();
    }
    let [rows, columns] = layout.frozen;
    let height = layout.rows.get(rows as usize).copied().unwrap_or_default();
    let width = { layout.columns.get(columns as usize) }
        .copied()
        .unwrap_or_default();
    let mut frozen = Frozen { width, height };
    if width > (room[0] - numbers(layout)) * MOST_FROZEN {
        frozen.width = 0.0;
    }
    if height > (room[1] - HEAD) * MOST_FROZEN {
        frozen.height = 0.0;
    }
    frozen
}

/// The pictures that a part of a sheet needs: left, top, right, bottom.
pub(crate) fn tiles_in(layout: &Layout, [left, top, right, bottom]: [f32; 4]) -> Vec<Tile> {
    let last = |edges: &[f32]| edges.last().copied().unwrap_or_default();
    let (right, bottom) = (
        right.min(last(&layout.columns)),
        bottom.min(last(&layout.rows)),
    );
    if right <= left || bottom <= top {
        return Vec::new();
    }
    let range = |from: f32, to: f32, side: u32| whole(from) / side..whole(to.ceil()).div_ceil(side);
    let across = range(left, right, TILE[0]);
    range(top, bottom, TILE[1])
        .flat_map(|down| across.clone().map(move |across| [across, down]))
        .collect()
}

/// The part of the sheet that is drawn when `offset` is scrolled to.
fn area(offset: [f32; 2], room: [f32; 2]) -> [f32; 4] {
    let from = |at: f32| ((at - BEYOND) / STEP).floor().max(0.0) * STEP;
    let to = |at: f32| ((at + BEYOND) / STEP).ceil() * STEP;
    [
        from(offset[0]),
        from(offset[1]),
        to(offset[0] + room[0]),
        to(offset[1] + room[1]),
    ]
}

/// The parts of a sheet that are drawn: where the frozen cells meet, those above, those at the
/// left, and the rest.
pub(crate) fn parts(frozen: Frozen, [left, top, right, bottom]: [f32; 4]) -> [[f32; 4]; 4] {
    let (wide, high) = (frozen.width, frozen.height);
    let (x, y) = (left.max(wide), top.max(high));
    [
        [0.0, 0.0, wide, high],
        [x, 0.0, right, high],
        [0.0, y, wide, bottom],
        [x, y, right, bottom],
    ]
}

/// The cells with every merged range they touch.
fn grown(mut cells: Cells, merged: &[Cells]) -> Cells {
    // One range that reaches into the next, and so on: not without end.
    for _ in 0..8 {
        let before = cells;
        for [top, left, bottom, right] in merged {
            if *top <= cells[2] && *bottom >= cells[0] && *left <= cells[3] && *right >= cells[1] {
                cells = [
                    cells[0].min(*top),
                    cells[1].min(*left),
                    cells[2].max(*bottom),
                    cells[3].max(*right),
                ];
            }
        }
        if cells == before {
            break;
        }
    }
    cells
}

fn marked_cells(marked: Marked, layout: &Layout) -> Cells {
    let Marked { from, to } = marked;
    let cells = [
        from[0].min(to[0]),
        from[1].min(to[1]),
        from[0].max(to[0]),
        from[1].max(to[1]),
    ];
    grown(cells, &layout.merged)
}

/// The row or column that a step from `from` leads to; hidden ones are passed over.
fn stepped(edges: &[f32], from: u32, forward: bool, far: bool) -> u32 {
    let last = edges.len().saturating_sub(2);
    let seen = |at: &usize| edges[at + 1] > edges[*at];
    let at = (from as usize).min(last);
    let found = match (forward, far) {
        (true, false) => (at + 1..=last).find(seen),
        (true, true) => (at + 1..=last).rev().find(seen),
        (false, false) => (0..at).rev().find(seen),
        (false, true) => (0..at).find(seen),
    };
    u32::try_from(found.unwrap_or(at)).unwrap_or(from)
}

/// Where to scroll to on one axis so that a cell is seen.
fn revealed(offset: f32, frozen: f32, room: f32, from: f32, to: f32) -> f32 {
    if to <= frozen {
        offset
    } else if from < offset + frozen {
        from - frozen
    } else if to > offset + room {
        (to - room).min(from - frozen)
    } else {
        offset
    }
}

impl View {
    fn sheet(&self, open: &Open) -> usize {
        self.sheet
            .filter(|sheet| *sheet < open.names.len())
            .unwrap_or(open.active)
    }

    /// Scrolls so far that the cell is seen. None when it is.
    fn reveal(
        &mut self,
        sheet: usize,
        layout: &Layout,
        [row, column]: [u32; 2],
    ) -> Option<[f32; 2]> {
        let at = self.places.get(&sheet).copied().unwrap_or_default();
        let frozen = frozen(layout, self.room);
        let edges = |edges: &[f32], cell: u32| {
            Some((*edges.get(cell as usize)?, *edges.get(cell as usize + 1)?))
        };
        let (left, right) = edges(&layout.columns, column)?;
        let (top, bottom) = edges(&layout.rows, row)?;
        let (wide, high) = (self.room[0] - numbers(layout), self.room[1] - HEAD);
        let to = [
            revealed(at[0], frozen.width, wide, left, right).max(0.0),
            revealed(at[1], frozen.height, high, top, bottom).max(0.0),
        ];
        if to == at {
            return None;
        }
        self.places.insert(sheet, to);
        self.area = area(to, self.room);
        Some(to)
    }
}

impl Open {
    fn layout(&self, sheet: usize) -> Option<&Arc<Layout>> {
        self.layouts.get(&sheet)?.as_ref()
    }

    /// The pictures that the view needs, those that scroll first.
    fn wanted(&self, view: &View) -> Vec<(usize, Tile)> {
        let sheet = view.sheet(self);
        let Some(layout) = self.layout(sheet).filter(|_| view.room[1] > 0.0) else {
            return Vec::new();
        };
        let parts = parts(frozen(layout, view.room), view.area);
        let tiles = parts.iter().rev().flat_map(|part| tiles_in(layout, *part));
        tiles.map(|tile| (sheet, tile)).collect()
    }

    /// What is to be asked next, if anything.
    fn next(&self, views: &[&View]) -> Option<Ask> {
        if let Some((sheet, cells)) = self.copies {
            return Some(Ask::Words(sheet, cells));
        }
        let mut sheets = views.iter().map(|view| view.sheet(self));
        if let Some(sheet) = sheets.find(|sheet| !self.layouts.contains_key(sheet)) {
            return Some(Ask::Layout(sheet));
        }
        let mut wanted = views.iter().flat_map(|view| self.wanted(view));
        let (sheet, tile) =
            wanted.find(|one| !self.tiles.contains_key(one) && !self.failed.contains(one))?;
        Some(Ask::Draw(sheet, tile))
    }

    /// Lets go of the pictures that no view needs.
    fn forget(&mut self, views: &[&View]) {
        let wanted: HashSet<_> = views.iter().flat_map(|view| self.wanted(view)).collect();
        self.tiles.retain(|tile, _| wanted.contains(tile));
    }
}

impl Held {
    fn views_shown(&self) -> Vec<&View> {
        let views = self
            .views
            .iter()
            .filter(|(pane, _)| self.shown.contains(pane));
        views.map(|(_, view)| view).collect()
    }

    /// Takes the panes that show it now.
    fn seen_in(&mut self, shown: HashSet<PaneId>) {
        for (pane, view) in &mut self.views {
            // It comes back on the screen at its top.
            view.is_placed &= shown.contains(pane);
        }
        for pane in &shown {
            let left = &self.left;
            self.views.entry(*pane).or_insert_with(|| left.clone());
        }
        self.shown = shown;
    }

    /// What it is left with: how the last pane shows it.
    fn view_left(&self) -> View {
        let view = self.shown.iter().find_map(|pane| self.views.get(pane));
        let view = view
            .or_else(|| self.views.values().next())
            .unwrap_or(&self.left);
        View {
            sheet: view.sheet,
            places: view.places.clone(),
            ..View::default()
        }
    }
}

/// How much of a file is read.
pub(in crate::app) const fn largest(large: bool) -> usize {
    if large { LARGE_BYTES } else { MAX_BYTES }
}

impl State {
    pub(super) fn keys(&self) -> impl Iterator<Item = &Key> {
        self.held.keys()
    }

    /// Closes the workbooks that `shown` does not name; their processes end.
    pub(super) fn keep(&mut self, shown: impl Fn(&Key) -> bool) {
        let gone: Vec<Key> = { self.held.keys() }
            .filter(|key| !shown(key))
            .cloned()
            .collect();
        for key in gone {
            if let Some(held) = self.held.remove(&key) {
                if self.places.len() >= KEPT {
                    self.places.clear();
                }
                self.places.insert(key, held.view_left());
            }
        }
    }

    /// See [`Unread::again`]; `opened` is the file that was opened again.
    pub(super) fn ask_again(&mut self, opened: Option<&Key>) {
        self.held.retain(|key, held| match &held.got {
            Got::Unread(why) => !why.again(opened == Some(key)),
            Got::Failed(_) => opened != Some(key),
            _ => true,
        });
    }

    pub(super) fn size(&self, key: &Key) -> Option<u64> {
        let held = self.held.get(key)?;
        matches!(held.got, Got::Open(_)).then_some(held.file.len() as u64)
    }

    fn of_run(&mut self, run: u64) -> Option<(&Key, &mut Held)> {
        self.held.iter_mut().find(|(_, held)| held.run == run)
    }
}

impl Main {
    /// Which program reads workbooks and how long it may take, for tests.
    pub fn set_sheet_program(&mut self, program: PathBuf, patience: Patience) {
        self.file_tools.sheets.program = Some(program);
        self.file_tools.sheets.patience = patience;
    }

    /// The processes that read workbooks, for a test.
    #[must_use]
    pub fn sheet_workers(&self) -> Vec<u32> {
        let held = self.file_tools.sheets.held.values();
        held.filter_map(|held| Some(held.worker.as_ref()?.id()))
            .collect()
    }

    /// Whether a workbook's process was asked something it has not answered, for a test.
    #[must_use]
    pub fn sheets_busy(&self) -> bool {
        let mut held = self.file_tools.sheets.held.values();
        held.any(|held| held.waiting.is_some())
    }

    /// Reads the workbook that is shown, as far as it is not here. A file of a message has no
    /// folder: its key is `("", id)`.
    pub(super) fn follow_sheets(&mut self, key: &Key, changed: bool) {
        // Read again each time it is shown, and on Refresh: it may have changed since.
        if changed || !self.file_tools.sheets.held.contains_key(key) {
            self.get_sheets(key);
        }
    }

    fn get_sheets(&mut self, key: &Key) {
        // As for a database: a file of a message and one of this computer's have no limit to ask
        // about.
        let near = key.0.is_empty() || loopback(pull_sharing::address(self));
        let sheets = &mut self.file_tools.sheets;
        sheets.asked += 1;
        let number = sheets.asked;
        let before = sheets.held.remove(key);
        let large = near || before.as_ref().is_some_and(|held| held.large);
        let mut views = HashMap::new();
        let left = match before {
            Some(before) => {
                for (pane, view) in &before.views {
                    let view = View {
                        sheet: view.sheet,
                        places: view.places.clone(),
                        ..View::default()
                    };
                    views.insert(*pane, view);
                }
                before.view_left()
            }
            None => sheets.places.get(key).cloned().unwrap_or_default(),
        };
        let held = Held {
            number,
            run: 0,
            got: Got::Loading,
            file: Arc::from([]),
            worker: None,
            book: None,
            waiting: None,
            lost: 0,
            large,
            shown: HashSet::new(),
            views,
            left,
        };
        sheets.held.insert(key.clone(), held);
        let wanted = move |main: &Self| {
            let mut held = main.file_tools.sheets.held.values();
            held.any(|held| held.number == number)
        };
        self.get_bytes(key, Some(largest(large)), wanted, move |main, bytes| {
            // Nothing is read for a tab that is gone or has asked again.
            let mut held = main.file_tools.sheets.held.values_mut();
            let Some(held) = held.find(|held| held.number == number) else {
                return;
            };
            match bytes {
                Ok(bytes) if bytes.len() > largest(held.large) => {
                    held.got = Got::Unread(Unread::TooLarge);
                }
                Ok(bytes) if bytes.is_empty() => held.got = Got::Refused(Refused::Damaged),
                Ok(bytes) => {
                    held.file = bytes;
                    main.see_sheets();
                    main.next_of_sheets();
                }
                Err(why) => held.got = Got::Unread(why),
            }
        });
    }

    /// The file that this pane shows in a tab of the panel.
    fn key_shown(&self) -> Option<Key> {
        match self.surface()? {
            Surface::File(_) => self.file.clone(),
            Surface::Attachment { id, .. } => Some(attachment_key(id)),
            _ => None,
        }
    }

    /// Looks which panes show which workbook.
    fn see_sheets(&mut self) {
        if self.file_tools.sheets.held.is_empty() {
            return;
        }
        let shown = self.of_all_panes(|main| Some((main.pane(), main.key_shown()?)));
        for (key, held) in &mut self.file_tools.sheets.held {
            let panes = { shown.iter().flatten() }.filter(|(_, one)| one == key);
            held.seen_in(panes.map(|(pane, _)| *pane).collect());
        }
    }

    /// Starts the process that reads the workbook, and has it open the file.
    fn start_sheets(&mut self, key: &Key) {
        let waker = self.file_tools.waker.clone();
        let is_scene = matches!(self.server, Server::Scripted(_));
        let sheets = &mut self.file_tools.sheets;
        let Some(held) = sheets.held.get_mut(key) else {
            return;
        };
        sheets.asked += 1;
        held.run = sheets.asked;
        let program = match &sheets.program {
            Some(program) => Ok(program.clone()),
            None if is_scene => {
                let read = worker::open(&held.file);
                let said = read
                    .as_ref()
                    .map_or_else(|why| Said::Refused(*why), worker::opened);
                held.book = read.ok();
                let run = held.run;
                self.sheets_said(run, said);
                return;
            }
            None => host::this_program(sheets.began)
                .map_err(|_| "The app was changed on disk. Restart it to show workbooks."),
        };
        let started = program.and_then(|program| {
            let heard = sheets.heard.0.clone();
            Worker::start(&program, held.run, sheets.patience, heard, waker).map_err(|_| UNREAD)
        });
        match started {
            Ok(worker) => {
                let ask = Ask::Open(Arc::clone(&held.file));
                worker.ask(ask.clone());
                held.worker = Some(worker);
                held.waiting = Some(ask);
            }
            Err(why) => held.got = Got::Failed(why),
        }
    }

    /// Asks each process for the next thing, where nothing is out. One that nobody looks at ends,
    /// and what it drew goes.
    fn next_of_sheets(&mut self) {
        let keys: Vec<Key> = self.file_tools.sheets.held.keys().cloned().collect();
        for key in keys {
            while let Some(held) = self.file_tools.sheets.held.get_mut(&key) {
                if held.shown.is_empty() {
                    held.run = 0;
                    held.worker = None;
                    held.book = None;
                    held.waiting = None;
                    if let Got::Open(open) = &mut held.got {
                        open.tiles.clear();
                        open.copies = None;
                    }
                    break;
                }
                if held.waiting.is_some() || held.file.is_empty() {
                    break;
                }
                let is_there = held.worker.is_some() || held.book.is_some();
                let ask = match &held.got {
                    Got::Loading => None,
                    Got::Open(open) => match open.next(&held.views_shown()) {
                        Some(ask) => Some(ask),
                        None => break,
                    },
                    _ => break,
                };
                match ask.filter(|_| is_there) {
                    // It is opened first.
                    None if is_there => break,
                    None => self.start_sheets(&key),
                    Some(ask) => {
                        if let Some(worker) = &held.worker {
                            worker.ask(ask.clone());
                            held.waiting = Some(ask);
                        } else if let Some(book) = &held.book
                            && let Some(said) = worker::answer(book, &ask)
                        {
                            let run = held.run;
                            self.sheets_said(run, said);
                        }
                    }
                }
            }
        }
    }

    /// Takes what the processes said, and gives the clipboard what was to be copied. True when
    /// there is something new to draw.
    pub(crate) fn hear_sheets(&mut self, tx: &mut Tx) -> bool {
        if self.file_tools.sheets.held.is_empty() {
            return false;
        }
        self.see_sheets();
        let heard: Vec<_> = self.file_tools.sheets.heard.1.try_iter().collect();
        let changed = !heard.is_empty();
        for (run, said) in heard {
            match said {
                Ok(said) => self.sheets_said(run, said),
                Err(lost) => self.sheets_lost(run, lost),
            }
        }
        self.next_of_sheets();
        if let Some(words) = self.file_tools.sheets.copied.take() {
            tx.copy(words);
        }
        changed
    }

    fn sheets_said(&mut self, run: u64, said: Said) {
        let Some((key, held)) = self.file_tools.sheets.of_run(run) else {
            return;
        };
        let key = key.clone();
        held.waiting = None;
        match said {
            Said::Open { names, active } => {
                // A process in a lost one's place: what was read stays.
                if !matches!(held.got, Got::Open(_)) {
                    held.got = Got::Open(Box::new(Open {
                        names,
                        active,
                        layouts: HashMap::new(),
                        tiles: HashMap::new(),
                        failed: HashSet::new(),
                        copies: None,
                    }));
                }
            }
            Said::Refused(why) => {
                held.worker = None;
                held.got = Got::Refused(why);
            }
            Said::Layout(sheet, layout) => {
                if let Got::Open(open) = &mut held.got {
                    open.layouts.insert(sheet, layout.map(Arc::new));
                }
            }
            Said::Drawn {
                sheet,
                tile,
                width,
                height,
                rgba,
            } => {
                if let Got::Open(open) = &mut held.got {
                    let pixels = Pixels::from_rgba(width, height, rgba);
                    open.tiles.insert((sheet, tile), pixels);
                }
                let views: Vec<View> = held.views_shown().into_iter().cloned().collect();
                if let Got::Open(open) = &mut held.got {
                    open.forget(&views.iter().collect::<Vec<_>>());
                }
            }
            Said::NotDrawn(sheet, tile) => {
                if let Got::Open(open) = &mut held.got {
                    open.failed.insert((sheet, tile));
                }
            }
            Said::Words(sheet, cells, words) => {
                if let Got::Open(open) = &mut held.got {
                    // Others may have been asked for since.
                    open.copies = open.copies.filter(|copies| *copies != (sheet, cells));
                }
                match words {
                    Some(words) if self.judges_file(&key) => {
                        self.file_tools.sheets.copied = Some(approval_text::named(&words));
                    }
                    Some(words) => self.file_tools.sheets.copied = Some(words),
                    None => {
                        let words = "These are too many cells. Mark at most 200,000.";
                        self.notify(Notice::warning("Nothing was copied").text(words));
                    }
                }
            }
        }
    }

    /// The process is no more. What it was lost over is given up and another one takes the rest; a
    /// workbook it was lost over while opening fails.
    fn sheets_lost(&mut self, run: u64, lost: Lost) {
        let Some((_, held)) = self.file_tools.sheets.of_run(run) else {
            return;
        };
        held.worker = None;
        let asked = held.waiting.take();
        held.lost += 1;
        let slow = lost == Lost::Slow;
        let Got::Open(open) = &mut held.got else {
            // It had ended by itself before it read anything: another try.
            if lost != Lost::Gone || held.lost > MOST_LOST {
                held.got = Got::Failed(if slow {
                    "This workbook took too long to load."
                } else {
                    UNREAD
                });
            }
            return;
        };
        if held.lost > MOST_LOST || matches!(asked, Some(Ask::Open(_))) {
            held.got = Got::Failed(if slow {
                "This workbook took too long to show."
            } else {
                UNREAD
            });
            return;
        }
        // It had ended between two questions, which is no cell's fault.
        if lost == Lost::Gone {
            return;
        }
        match asked {
            Some(Ask::Layout(sheet)) => {
                open.layouts.insert(sheet, None);
            }
            Some(Ask::Draw(sheet, tile)) => {
                open.failed.insert((sheet, tile));
            }
            Some(Ask::Words(sheet, cells)) => {
                open.copies = open.copies.filter(|copies| *copies != (sheet, cells));
                self.notify(Notice::warning("The cells could not be copied"));
            }
            _ => {}
        }
    }

    pub(crate) fn sheets_shown(&self, key: &Key) -> Shown<'_> {
        let Some(held) = self.file_tools.sheets.held.get(key) else {
            return Shown::Loading;
        };
        let open = match &held.got {
            Got::Loading => return Shown::Loading,
            Got::Unread(Unread::TooLarge) => {
                return Shown::TooLarge {
                    anyway: !held.large,
                };
            }
            Got::Unread(why) => {
                let told = self.unread_told("workbook", why);
                return told.map_or(Shown::Loading, Shown::Failed);
            }
            Got::Failed(why) => return Shown::Failed(Told::broken(why)),
            Got::Refused(why) => return Shown::Refused(*why),
            Got::Open(open) => open,
        };
        let view = held.views.get(&self.pane()).unwrap_or(&held.left);
        let sheet = view.sheet(open);
        let layout = open.layouts.get(&sheet).map(Option::as_ref);
        let is_judged = self.judges_file(key);
        let names = { open.names.iter() }.map(|name| {
            if is_judged {
                approval_text::named(name)
            } else {
                name.clone()
            }
        });
        Shown::Open(Drawn {
            names: names.collect(),
            sheet,
            layout,
            frozen: (layout.flatten()).map_or_else(Frozen::default, |one| frozen(one, view.room)),
            area: view.area,
            marked: { view.marked.zip(layout.flatten()) }
                .map(|(marked, layout)| marked_cells(marked, layout)),
            is_judged,
            open,
        })
    }

    /// Reads it anew, after it could not be loaded.
    pub(crate) fn sheets_again(&mut self, key: &Key) {
        self.get_sheets(key);
    }

    /// Reads a file that is over the limit all the same.
    pub(crate) fn sheets_anyway(&mut self, key: &Key) {
        if let Some(held) = self.file_tools.sheets.held.get_mut(key) {
            held.large = true;
            self.get_sheets(key);
        }
    }

    /// Runs with this pane's view of the workbook, the sheet it shows and where its cells are.
    fn with_sheet<T>(
        &mut self,
        key: &Key,
        run: impl FnOnce(&mut View, &mut Open, usize, &Layout) -> T,
    ) -> Option<T> {
        let pane = self.pane();
        let held = self.file_tools.sheets.held.get_mut(key)?;
        let Got::Open(open) = &mut held.got else {
            return None;
        };
        let left = &held.left;
        let view = held.views.entry(pane).or_insert_with(|| left.clone());
        let sheet = view.sheet(open);
        let layout = Arc::clone(open.layout(sheet)?);
        Some(run(view, open, sheet, &layout))
    }

    pub(crate) fn show_sheet(&mut self, key: &Key, sheet: usize) {
        let pane = self.pane();
        if let Some(held) = self.file_tools.sheets.held.get_mut(key) {
            let left = &held.left;
            let view = held.views.entry(pane).or_insert_with(|| left.clone());
            view.sheet = Some(sheet);
            view.marked = None;
            view.is_placed = false;
            view.area = [0.0; 4];
            view.room = [0.0; 2];
            self.next_of_sheets();
        }
    }

    /// The view was laid out or scrolled. Gives where to scroll to, and whether there is something
    /// else to draw.
    pub(crate) fn sheet_viewed(
        &mut self,
        key: &Key,
        offset: [f32; 2],
        most: [f32; 2],
        room: [f32; 2],
    ) -> (Option<[f32; 2]>, bool) {
        // Hidden by the tree of a narrow pane.
        if room[0] <= 0.0 {
            return (None, false);
        }
        let seen = self.with_sheet(key, |view, _, sheet, layout| {
            let mut go = None;
            let mut at = offset;
            if !view.is_placed {
                view.is_placed = true;
                let place = view.places.get(&sheet).copied().unwrap_or(layout.start);
                at = [0, 1].map(|side| place[side].min(most[side].max(0.0)));
                go = (at != offset).then_some(at);
            }
            view.places.insert(sheet, at);
            let area = area(at, room);
            let changed = view.area != area || view.room != room;
            (view.area, view.room) = (area, room);
            (go, changed)
        });
        let (go, changed) = seen.unwrap_or_default();
        if changed {
            self.next_of_sheets();
        }
        (go, changed)
    }

    /// Cells are marked by a press or a drag: `new` where it begins, at a place of the sheet that
    /// lies in a frozen part, or not. Gives where to scroll to.
    pub(crate) fn mark_sheet(
        &mut self,
        key: &Key,
        [x, y]: [f32; 2],
        [across, down]: [bool; 2],
        new: bool,
    ) -> Option<[f32; 2]> {
        self.with_sheet(key, |view, _, sheet, layout| {
            let at = view.places.get(&sheet).copied().unwrap_or_default();
            let held = frozen(layout, view.room);
            // A drag may leave the part it began in: what lies under the pointer counts.
            let place = |place: f32, offset: f32, fixed: bool, frozen: f32| {
                let seen = if fixed { place } else { place - offset };
                if seen < frozen { seen } else { seen + offset }
            };
            let cell = [
                cell_at(&layout.rows, place(y, at[1], down, held.height)),
                cell_at(&layout.columns, place(x, at[0], across, held.width)),
            ];
            match &mut view.marked {
                Some(marked) if !new => marked.to = cell,
                _ => {
                    view.marked = Some(Marked {
                        from: cell,
                        to: cell,
                    });
                    // What is pressed is on the screen.
                    return None;
                }
            }
            view.reveal(sheet, layout, cell)
        })?
    }

    /// Marks a row or a column, or with None for both the whole sheet; `further` from what is
    /// marked.
    pub(crate) fn mark_sheet_line(
        &mut self,
        key: &Key,
        row: Option<u32>,
        column: Option<u32>,
        further: bool,
    ) {
        self.with_sheet(key, |view, _, _, layout| {
            let last = |edges: &[f32]| u32::try_from(edges.len().saturating_sub(2)).unwrap_or(0);
            let from = [row.unwrap_or(0), column.unwrap_or(0)];
            let to = [
                row.unwrap_or_else(|| last(&layout.rows)),
                column.unwrap_or_else(|| last(&layout.columns)),
            ];
            let before = view.marked.filter(|_| further).map(|marked| marked.from);
            let from = before.map_or(from, |before| {
                [
                    row.map_or(0, |_| before[0]),
                    column.map_or(0, |_| before[1]),
                ]
            });
            view.marked = Some(Marked { from, to });
        });
    }

    /// Moves the marking by a cell, or with `far` to the end; `further` makes it larger. None when
    /// nothing is marked, else where to scroll to.
    pub(crate) fn step_sheet(
        &mut self,
        key: &Key,
        [down, right]: [i8; 2],
        far: bool,
        further: bool,
    ) -> Option<Option<[f32; 2]>> {
        self.with_sheet(key, |view, _, sheet, layout| {
            let marked = view.marked.as_mut()?;
            let from = if further {
                marked.to
            } else {
                // From the edge of a merged cell on, where the marking began.
                let one = [
                    marked.from[0],
                    marked.from[1],
                    marked.from[0],
                    marked.from[1],
                ];
                let cells = grown(one, &layout.merged);
                [
                    if down > 0 { cells[2] } else { cells[0] },
                    if right > 0 { cells[3] } else { cells[1] },
                ]
            };
            let mut to = from;
            if down != 0 {
                to[0] = stepped(&layout.rows, from[0], down > 0, far);
            }
            if right != 0 {
                to[1] = stepped(&layout.columns, from[1], right > 0, far);
            }
            marked.to = to;
            if !further {
                marked.from = to;
            }
            Some(view.reveal(sheet, layout, to))
        })?
    }

    /// False when nothing was marked.
    pub(crate) fn unmark_sheet(&mut self, key: &Key) -> bool {
        let unmarked = self.with_sheet(key, |view, _, _, _| view.marked.take().is_some());
        unmarked.unwrap_or_default()
    }

    /// Asks for the words of the marked cells. False when none are marked.
    pub(crate) fn copy_sheet(&mut self, key: &Key) -> bool {
        let copies = self.with_sheet(key, |view, open, sheet, layout| {
            let cells = marked_cells(view.marked?, layout);
            open.copies = Some((sheet, cells));
            Some(())
        });
        if copies.flatten().is_none() {
            return false;
        }
        self.next_of_sheets();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout {
            columns: (0..=30_u8)
                .map(|column| f32::from(column) * 100.0)
                .collect(),
            rows: (0..=200_u8).map(|row| f32::from(row) * 20.0).collect(),
            frozen: [1, 2],
            ..Layout::default()
        }
    }

    #[test]
    fn a_place_is_in_a_cell_and_an_area_touches_some() {
        let edges = [0.0, 10.0, 10.0, 30.0];
        assert_eq!(cell_at(&edges, 0.0), 0);
        // The second one is hidden.
        assert_eq!(cell_at(&edges, 10.0), 2);
        assert_eq!(cell_at(&edges, 99.0), 2);
        assert_eq!(cell_at(&edges, -5.0), 0);
        assert_eq!(cells_in(&edges, 0.0, 10.0), 0..1);
        assert_eq!(cells_in(&edges, 5.0, 11.0), 0..3);
        assert_eq!(cells_in(&edges, 5.0, 500.0), 0..3);
        assert_eq!(stepped(&edges, 0, true, false), 2);
        assert_eq!(stepped(&edges, 2, false, false), 0);
        assert_eq!(stepped(&edges, 2, true, true), 2);
    }

    #[test]
    fn the_pictures_of_a_part_are_those_it_lies_in() {
        let layout = layout();
        assert_eq!(tiles_in(&layout, [0.0, 0.0, 10.0, 10.0]), [[0, 0]]);
        let across = tiles_in(&layout, [1_000.0, 500.0, 1_100.0, 520.0]);
        assert_eq!(across, [[0, 0], [1, 0], [0, 1], [1, 1]]);
        // Not beyond the last cell.
        assert_eq!(tiles_in(&layout, [2_900.0, 3_990.0, 9e6, 9e6]), [[2, 7]]);
        assert!(tiles_in(&layout, [0.0, 0.0, 0.0, 40.0]).is_empty());
    }

    #[test]
    fn frozen_cells_stay_unless_they_fill_the_room() {
        let layout = layout();
        let held = frozen(&layout, [800.0, 600.0]);
        assert_eq!((held.width, held.height), (200.0, 20.0));
        // Any number of them may be frozen: none are drawn before the room is known.
        assert_eq!(frozen(&layout, [0.0, 0.0]), Frozen::default());
        let held = frozen(&layout, [260.0, 600.0]);
        assert_eq!((held.width, held.height), (0.0, 20.0));
    }

    #[test]
    fn a_marking_takes_whole_merged_cells() {
        let merged = [[2, 2, 3, 3], [3, 4, 5, 4]];
        assert_eq!(grown([0, 0, 1, 1], &merged), [0, 0, 1, 1]);
        assert_eq!(grown([3, 3, 3, 4], &merged), [2, 2, 5, 4]);
    }

    #[test]
    fn a_cell_is_scrolled_to_when_it_is_not_seen() {
        // Frozen, seen, to the left, to the right, and wider than the room.
        assert_eq!(revealed(500.0, 100.0, 400.0, 0.0, 100.0), 500.0);
        assert_eq!(revealed(500.0, 100.0, 400.0, 650.0, 700.0), 500.0);
        assert_eq!(revealed(500.0, 100.0, 400.0, 550.0, 650.0), 450.0);
        assert_eq!(revealed(500.0, 100.0, 400.0, 880.0, 940.0), 540.0);
        assert_eq!(revealed(0.0, 100.0, 400.0, 500.0, 1_500.0), 400.0);
    }
}
