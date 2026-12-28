//! The other side of the file view's workbook: `talia-native --sheet-worker`. A workbook is a file
//! anyone may have made, so it is read in a process of its own, as a PDF is: the app kills it when
//! it takes too long and may lose it to a crash. It gets the file on its standard input, answers on
//! its standard output, and ends when its input does.

use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;

use talia_native_office::Refused;
use talia_native_office::sheets::Book;

use super::wire::{Ask, DENSITY, Said, TILE, Tile};
use crate::pdf::worker::limit_memory;

/// The most address space the worker may have. A workbook of two million cells takes a third of it.
const MOST_MEMORY: u64 = 3 * 1024 * 1024 * 1024;
/// Formulas are gone through by functions that call themselves.
const STACK: usize = 32 * 1024 * 1024;

/// Answers until the input ends, and then ends the process.
pub fn run() -> std::process::ExitCode {
    process(Ask::receive, serve)
}

/// What a process does that reads an Office file: it has `serve` answer the questions that `receive`
/// reads until the input ends, and then ends itself, also in the middle of a picture.
pub(crate) fn process<A: Send + 'static>(
    receive: fn(&mut io::StdinLock<'static>) -> io::Result<A>,
    serve: fn(&mpsc::Receiver<A>, &mut io::BufWriter<io::StdoutLock<'static>>) -> io::Result<()>,
) -> std::process::ExitCode {
    limit_memory(MOST_MEMORY);
    let (asks, asked) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(ask) = receive(&mut input) {
            if asks.send(ask).is_err() {
                break;
            }
        }
        std::process::exit(0);
    });
    // What a panic says could hold some of the file.
    std::panic::set_hook(Box::new(|_| {}));
    let served = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || serve(&asked, &mut io::BufWriter::new(io::stdout().lock())));
    match served.map(std::thread::JoinHandle::join) {
        Ok(Ok(Ok(()))) => std::process::ExitCode::SUCCESS,
        _ => std::process::ExitCode::FAILURE,
    }
}

fn serve(asked: &mpsc::Receiver<Ask>, to: &mut impl Write) -> io::Result<()> {
    let Ok(Ask::Open(bytes)) = asked.recv() else {
        return Ok(());
    };
    let book = match open(&bytes) {
        Ok(book) => book,
        Err(why) => return Said::Refused(why).send(to),
    };
    drop(bytes);
    opened(&book).send(to)?;
    while let Ok(ask) = asked.recv() {
        let Some(said) = answer(&book, &ask) else {
            return Ok(());
        };
        said.send(to)?;
    }
    Ok(())
}

pub(crate) fn open(bytes: &[u8]) -> Result<Book, Refused> {
    catch_unwind(|| Book::open(bytes)).unwrap_or(Err(Refused::Damaged))
}

pub(crate) fn opened(book: &Book) -> Said {
    Said::Open {
        names: book.names(),
        active: book.active(),
    }
}

/// The part of a sheet that a picture shows.
fn draw(book: &Book, sheet: usize, tile: Tile) -> Option<Said> {
    let [x, y] = [0, 1].map(|side| tile[side].checked_mul(TILE[side]));
    let drawn = book.draw(sheet, [x?, y?, TILE[0], TILE[1]], DENSITY)?;
    Some(Said::Drawn {
        sheet,
        tile,
        width: drawn.width,
        height: drawn.height,
        rgba: drawn.rgba,
    })
}

/// None for a second file.
pub(crate) fn answer(book: &Book, ask: &Ask) -> Option<Said> {
    Some(match ask {
        Ask::Open(_) => return None,
        Ask::Layout(sheet) => {
            let layout = catch_unwind(AssertUnwindSafe(|| book.layout(*sheet)));
            Said::Layout(*sheet, layout.unwrap_or_default())
        }
        Ask::Draw(sheet, tile) => {
            let drawn = catch_unwind(AssertUnwindSafe(|| draw(book, *sheet, *tile)));
            { drawn.ok().flatten() }.unwrap_or(Said::NotDrawn(*sheet, *tile))
        }
        Ask::Words(sheet, cells) => {
            let words = catch_unwind(AssertUnwindSafe(|| book.words(*sheet, *cells)));
            Said::Words(*sheet, *cells, words.unwrap_or_default())
        }
    })
}
