//! The other side of the pages in the conversation: `talia-native --page-worker`. An agent wrote
//! them, and they run scripts, so they are shown in a process of their own, one for all pages,
//! which the app kills when it takes too long and may lose to a crash. It is asked on its standard
//! input, answers on its standard output, and ends when its input does.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use talia_native_page::{Beside, Engine, Fonts, Input, Look, Page, Painter, Scroller, Size};

use super::wire::{Ask, LONGEST_WHY, STRIP, Said};
use crate::pdf::worker::limit_memory;

/// The most address space the worker may have. Its JavaScript engine sets aside more than it uses.
const MOST_MEMORY: u64 = 4 * 1024 * 1024 * 1024;
/// A page's elements are gone through by functions that call themselves, as deep as they nest.
const STACK: usize = 64 * 1024 * 1024;

/// Answers until the input ends, and then ends the process: also in the middle of a page.
pub fn run() -> std::process::ExitCode {
    limit_memory(MOST_MEMORY);
    let (asks, asked) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(ask) = Ask::receive(&mut input) {
            if asks.send(ask).is_err() {
                break;
            }
        }
        std::process::exit(0);
    });
    // What a panic says could hold some of the page.
    std::panic::set_hook(Box::new(|_| {}));
    let served = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let began = Instant::now();
            let mut output = io::BufWriter::new(io::stdout().lock());
            serve(&asked, crate::page::fonts(), &mut output, || {
                began.elapsed()
            })
        });
    match served.map(std::thread::JoinHandle::join) {
        Ok(Ok(Ok(()))) => std::process::ExitCode::SUCCESS,
        _ => std::process::ExitCode::FAILURE,
    }
}

/// A page that is open.
struct Shown {
    page: Page,
    /// The strips the app holds or waits for.
    held: Range<u32>,
    /// Those of them it was sent as they now are.
    fresh: Vec<u32>,
    /// What it was last told of the page's size.
    laid: Option<((u32, u32), Vec<Scroller>)>,
    /// Whether anything was done with it since the app was last told what is new.
    is_touched: bool,
}

impl Shown {
    /// Notes which strips look different now.
    fn changes(&mut self) {
        if let Some(rows) = self.page.changes() {
            self.fresh
                .retain(|strip| strip * STRIP >= rows.end || (strip + 1) * STRIP <= rows.start);
        }
    }
}

/// Answers questions until there are no more.
///
/// # Errors
/// When the app is gone.
pub fn serve(
    asked: &mpsc::Receiver<Ask>,
    fonts: Fonts,
    to: &mut impl Write,
    now: impl Fn() -> Duration,
) -> io::Result<()> {
    let mut worker = Worker {
        fonts,
        engine: Engine::default(),
        painter: Painter::default(),
        pages: BTreeMap::new(),
        to,
        now,
        pixels: Vec::new(),
        at: None,
    };
    loop {
        worker.rest()?;
        // The next page's scripts find their engine started.
        let waiting = if worker.engine.is_ready() {
            None
        } else {
            let waiting = asked.try_recv().ok();
            if waiting.is_none() {
                worker.engine.prepare();
            }
            waiting
        };
        // A page nobody sees stands still.
        let pages = worker.pages.values_mut();
        let seen = pages.filter(|shown| !shown.held.is_empty());
        let due = seen.filter_map(|shown| shown.page.wakes_at()).min();
        let first = match due {
            _ if waiting.is_some() => waiting,
            None => match asked.recv() {
                Ok(ask) => Some(ask),
                Err(_) => return Ok(()),
            },
            Some(due) => match asked.recv_timeout(due.saturating_sub((worker.now)())) {
                Ok(ask) => Some(ask),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            },
        };
        let asks: Vec<Ask> = first.into_iter().chain(asked.try_iter()).collect();
        for (at, ask) in asks.iter().enumerate() {
            // Of a row of movements only the last counts.
            if !is_outrun(ask, asks.get(at + 1)) {
                worker.at(ask.page())?;
                worker.answer(ask)?;
            }
            Said::Done.send(worker.to)?;
            // One page is there before the next is begun.
            if matches!(ask, Ask::Hold { .. }) && at + 1 < asks.len() {
                worker.show()?;
            }
        }
        worker.tick()?;
        worker.show()?;
    }
}

/// Whether the next question makes this one needless.
fn is_outrun(ask: &Ask, next: Option<&Ask>) -> bool {
    match (ask, next) {
        (
            Ask::Act {
                page,
                input: Input::Move(before),
            },
            Some(Ask::Act {
                page: of,
                input: Input::Move(after),
            }),
        ) => page == of && before.held == after.held,
        (Ask::Resize { page, .. }, Some(Ask::Resize { page: of, .. })) => page == of,
        _ => false,
    }
}

struct Worker<'to, W, N> {
    fonts: Fonts,
    engine: Engine,
    painter: Painter,
    pages: BTreeMap<u64, Shown>,
    to: &'to mut W,
    now: N,
    pixels: Vec<u8>,
    /// The page the app was told it is busy with.
    at: Option<u64>,
}

impl<W: Write, N: Fn() -> Duration> Worker<'_, W, N> {
    /// Tells the app which page it is that takes long, should this never end.
    fn at(&mut self, page: u64) -> io::Result<()> {
        if self.at.replace(page) == Some(page) {
            return Ok(());
        }
        Said::At { page }.send(self.to)
    }

    fn rest(&mut self) -> io::Result<()> {
        match self.at.take() {
            Some(_) => Said::Rest.send(self.to),
            None => Ok(()),
        }
    }

    fn answer(&mut self, ask: &Ask) -> io::Result<()> {
        let now = (self.now)();
        match ask {
            Ask::Open {
                page,
                html,
                look,
                size,
                beside,
            } => self.open(*page, html, beside.clone(), look, *size),
            Ask::Close { page } => {
                self.pages.remove(page);
                Ok(())
            }
            Ask::Resize { page, size } => self.with(*page, |shown| {
                shown.page.resize(*size, now);
                // The app waits for an answer, also when it is the same.
                shown.laid = None;
            }),
            Ask::Hold { page, strips } => {
                if let Some(shown) = self.pages.get_mut(page) {
                    shown.held = strips.clone();
                    shown.fresh.retain(|strip| strips.contains(strip));
                    shown.is_touched = true;
                }
                Ok(())
            }
            Ask::Act { page, input } => self.with(*page, |shown| {
                shown.page.input(input.clone(), now);
            }),
        }
    }

    fn open(
        &mut self,
        page: u64,
        html: &str,
        beside: Option<Beside>,
        look: &Look,
        size: Size,
    ) -> io::Result<()> {
        let now = (self.now)();
        let opened = catch_unwind(AssertUnwindSafe(|| {
            let (fonts, engine) = (&self.fonts, &mut self.engine);
            Page::open_file(html, beside, look, fonts, engine, size, now)
        }));
        let why = match opened {
            // It is opened anew once they are here: its scripts and styles run in their order.
            Ok(Ok(opened)) if !opened.wants().is_empty() => {
                self.pages.remove(&page);
                let files = opened.wants();
                return Said::Wants { page, files }.send(self.to);
            }
            Ok(Ok(opened)) => {
                // A script says what failed, and may say much.
                let lacks = opened.lacks().map(ToString::to_string);
                let lacks = lacks.map(|why| {
                    let line = why.lines().next().unwrap_or_default();
                    line.chars().take(LONGEST_WHY).collect::<String>()
                });
                let shown = Shown {
                    page: opened,
                    held: 0..0,
                    fresh: Vec::new(),
                    laid: None,
                    is_touched: true,
                };
                self.pages.insert(page, shown);
                return match lacks {
                    Some(why) => Said::Lacks { page, why }.send(self.to),
                    None => Ok(()),
                };
            }
            Ok(Err(why)) => why.to_string(),
            Err(_) => "it could not be read".to_owned(),
        };
        self.pages.remove(&page);
        Said::Refused { page, why }.send(self.to)
    }

    /// Does something with a page. One that then panics is given up.
    fn with(&mut self, page: u64, does: impl FnOnce(&mut Shown)) -> io::Result<()> {
        let Some(shown) = self.pages.get_mut(&page) else {
            return Ok(());
        };
        shown.is_touched = true;
        if catch_unwind(AssertUnwindSafe(|| does(shown))).is_ok() {
            return Ok(());
        }
        self.pages.remove(&page);
        let why = "it could not be shown".to_owned();
        Said::Refused { page, why }.send(self.to)
    }

    /// Lets the pages do what is due by itself.
    fn tick(&mut self) -> io::Result<()> {
        let now = (self.now)();
        let due = self.pages.iter_mut().filter_map(|(page, shown)| {
            let is_due = shown.page.wakes_at().is_some_and(|due| due <= now);
            (is_due && !shown.held.is_empty()).then_some(*page)
        });
        let pages: Vec<u64> = due.collect();
        for page in pages {
            self.at(page)?;
            self.with(page, |shown| {
                shown.page.tick(now);
            })?;
        }
        Ok(())
    }

    /// Tells the app what is new: sizes, wishes and pixels.
    fn show(&mut self) -> io::Result<()> {
        let pages = self.pages.iter().filter(|(_, shown)| shown.is_touched);
        let pages: Vec<u64> = pages.map(|(page, _)| *page).collect();
        for page in pages {
            self.at(page)?;
            let mut said = Vec::new();
            self.with(page, |shown| {
                shown.changes();
                let told = shown.page.told();
                said.extend(told.into_iter().map(|told| Said::Told { page, told }));
                let laid = (shown.page.pixels(), shown.page.scrollers());
                if shown.laid.as_ref() != Some(&laid) {
                    let (size, scrollers) = laid.clone();
                    shown.laid = Some(laid);
                    let laid = Said::Laid {
                        page,
                        size,
                        scrollers,
                    };
                    said.push(laid);
                }
            })?;
            for said in said {
                said.send(self.to)?;
            }
            self.paint(page)?;
            if let Some(shown) = self.pages.get_mut(&page) {
                shown.is_touched = false;
            }
        }
        Ok(())
    }

    /// Paints the strips the app waits for, each sent as soon as it is done.
    fn paint(&mut self, page: u64) -> io::Result<()> {
        loop {
            let mut painter = std::mem::take(&mut self.painter);
            let mut pixels = std::mem::take(&mut self.pixels);
            let mut drawn = None;
            self.with(page, |shown| {
                let (width, height) = shown.page.pixels();
                let strips = shown.held.start..shown.held.end.min(height.div_ceil(STRIP));
                let Some(strip) = strips.into_iter().find(|at| !shown.fresh.contains(at)) else {
                    return;
                };
                let rows = strip * STRIP..((strip + 1) * STRIP).min(height);
                let size = (width, rows.end - rows.start);
                shown.page.paint(&mut painter, rows, &mut pixels);
                shown.fresh.push(strip);
                drawn = Some((strip, size));
            })?;
            self.painter = painter;
            let Some((strip, size)) = drawn else {
                self.pixels = pixels;
                return Ok(());
            };
            let drawn = Said::Drawn {
                page,
                strip,
                size,
                rgba: pixels,
            };
            drawn.send(self.to)?;
            if let Said::Drawn { rgba, .. } = drawn {
                self.pixels = rgba;
            }
        }
    }
}
