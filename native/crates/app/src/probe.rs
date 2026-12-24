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

/// What of the view is another one now, in words, into the file of TALIA_DIFF_LOG.
pub(crate) fn differs(before: &talia_native_client::View, after: &talia_native_client::View) {
    use std::io::Write;
    use std::sync::Arc;
    let Some(path) = std::env::var_os("TALIA_DIFF_LOG") else { return };
    let mut said = String::new();
    let mut lines = |name: &str, a: String, b: String| {
        for (a, b) in a.lines().zip(b.lines()) {
            if a != b {
                said.push_str(&format!("  {name}: {} -> {}\n", a.trim(), b.trim()));
            }
        }
    };
    if before.connection != after.connection { lines("connection", "a".into(), "b".into()); }
    if before.changes != after.changes { lines("changes", "a".into(), "b".into()); }
    let same = |a: &Option<Arc<talia_native_client::thread::ThreadView>>, b: &Option<Arc<talia_native_client::thread::ThreadView>>| match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b), (None, None) => true, _ => false };
    if !same(&before.thread, &after.thread) { lines("open thread", "a".into(), "b".into()); }
    if !Arc::ptr_eq(&before.beside, &after.beside) { lines("beside", "a".into(), "b".into()); }
    if !Arc::ptr_eq(&before.details, &after.details) { lines("details", "a".into(), "b".into()); }
    let (a, b) = (&before.shell, &after.shell);
    if !Arc::ptr_eq(a, b) {
        lines("sequence", format!("{:?}", a.sequence), format!("{:?}", b.sequence));
        lines("lists", format!("{} {}", a.lists, a.removals), format!("{} {}", b.lists, b.removals));
        lines("projects", format!("{:#?}", a.projects), format!("{:#?}", b.projects));
        let order = |s: &talia_native_client::shell::ShellView| s.threads.iter().map(|t| t.id.clone()).collect::<Vec<_>>().join(" ");
        lines("order", order(a), order(b));
        for row in &b.threads {
            if let Some(was) = a.thread(&row.id) && !Arc::ptr_eq(was, row) {
                lines(&format!("row {}", row.id), format!("{was:#?}"), format!("{row:#?}"));
            }
        }
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = write!(file, "news\n{said}");
    }
}
