//! Measuring only: why the app was polled and what it said changed. `TALIA_POLL_LOG=<file>`.
use std::cell::RefCell;
use std::io::Write;
use std::panic::Location;

#[derive(Default)]
struct Poll { at: Option<std::time::Instant>, first: Option<u32>, news: u32, wakes: Vec<(u32, i64)> }
thread_local! {
    static POLL: RefCell<Poll> = RefCell::default();
    static OUT: RefCell<Option<std::fs::File>> = RefCell::new(std::env::var_os("TALIA_POLL_LOG").and_then(|p| std::fs::File::create(p).ok()));
}
fn unix() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64) }
pub fn start() { POLL.with_borrow_mut(|p| { *p = Poll { at: Some(std::time::Instant::now()), ..Poll::default() } }); }
pub fn changed(line: u32, yes: bool) { if yes { POLL.with_borrow_mut(|p| { p.first.get_or_insert(line); }); } }
pub fn news() { POLL.with_borrow_mut(|p| p.news += 1); }
#[track_caller]
pub fn wake(due: i64) { let l = Location::caller().line(); let left = due - unix(); POLL.with_borrow_mut(|p| p.wakes.push((l, left))); }
pub fn end(changed: bool) {
    let p = POLL.take();
    let us = p.at.map_or(0, |a| a.elapsed().as_micros());
    OUT.with_borrow_mut(|o| if let Some(o) = o { writeln!(o, "{{\"t\":{},\"us\":{us},\"changed\":{changed},\"line\":{},\"news\":{},\"wakes\":{:?}}}", unix(), p.first.unwrap_or(0), p.news, p.wakes.iter().map(|w| [i64::from(w.0), w.1]).collect::<Vec<_>>()).ok(); });
}
pub fn view(took: std::time::Duration) {
    OUT.with_borrow_mut(|o| if let Some(o) = o { writeln!(o, "{{\"t\":{},\"view\":{}}}", unix(), took.as_micros()).ok(); });
}
/// What nobody is there to click: `TALIA_TRIAL_DO` = words of `working`, `minimize`, `thread=<id>`, done once, 4 s after the first poll.
pub fn trial(app: &mut crate::app::App, tx: &mut rune::Tx) -> bool {
    thread_local! { static FROM: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) }; static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if DONE.get() { return false; }
    let Ok(todo) = std::env::var("TALIA_TRIAL_DO") else { DONE.set(true); return false; };
    let from = FROM.get().unwrap_or_else(|| { let now = std::time::Instant::now(); FROM.set(Some(now)); now });
    let wait = std::time::Duration::from_secs(4);
    if from.elapsed() < wait { tx.wake_after(wait - from.elapsed()); return false; }
    DONE.set(true);
    for word in todo.split(' ') {
        if word == "minimize" { tx.minimize(); }
        if let Some(main) = app.main_mut() {
            if word == "working" { main.working_open = Some(true); }
            if let Some(id) = word.strip_prefix("thread=") { main.open_thread(id); }
        }
    }
    eprintln!("trial: did {todo}");
    true
}
