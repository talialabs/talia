//! What the server logs in a test.
//!
//! One subscriber for the whole program, there before any server: `tracing` remembers for each place that
//! logs whether anybody listens, and asks only the thread that comes there first. With a subscriber of one
//! test's own thread, another test that came first left that place silent for good.

use std::cell::RefCell;
use std::io;
use std::sync::{Mutex, Once, PoisonError};

thread_local! {
    static OWN: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Of every thread, once somebody wants it.
static ALL: Mutex<Option<Vec<u8>>> = Mutex::new(None);

struct Lines;

impl io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // A thread that ends logs too, when its own are gone.
        let _ = OWN.try_with(|own| own.borrow_mut().extend_from_slice(bytes));
        let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(all) = &mut *all {
            all.extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Every server of the tests calls it before it does anything.
pub fn listen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(|| Lines)
            .init();
    });
}

/// The lines of this test's own thread since the last call. A test's runtime has no other, but for work that blocks.
pub fn of_this_test() -> Vec<String> {
    let own = String::from_utf8(OWN.take()).unwrap();
    own.lines().map(str::to_owned).collect()
}

/// From here on [`all`] has what any thread logs.
pub fn keep_all() {
    listen();
    let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    all.get_or_insert_default();
}

pub fn all() -> String {
    let all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    String::from_utf8(all.clone().unwrap_or_default()).unwrap()
}
