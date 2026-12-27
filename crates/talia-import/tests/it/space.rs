//! How much of a disk an import takes at its worst moment. `tests/space/measure`
//! makes a home, gives it a disk of its own and runs [`measure`] on it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use talia_import::{Import, Progress};

use crate::home::env;
use crate::merge::Talia;

/// What is taken of the disk with `folder`, also by files without a name.
fn used(folder: &Path) -> u64 {
    let space = rustix::fs::statvfs(folder).unwrap();
    (space.f_blocks - space.f_bfree) * space.f_frsize
}

/// The bytes in "needs about 850 MB of free disk space".
fn asked_in(said: &str) -> u64 {
    let mut words = said.split("about ").nth(1).unwrap().split(' ');
    let number: f64 = words.next().unwrap().parse().unwrap();
    let unit = if words.next() == Some("GB") { 1024 } else { 1 };
    (number * 1024.0 * 1024.0) as u64 * unit
}

/// Takes all of the disk but `asked`, so that it is seen whether that is enough,
/// and answers how much that is. Only where a file can take room without being
/// written.
#[cfg(target_os = "linux")]
fn leave(folder: &Path, asked: u64) -> u64 {
    use rustix::fs::{FallocateFlags, fallocate};
    let space = rustix::fs::statvfs(folder).unwrap();
    let taken = (space.f_bavail * space.f_frsize)
        .checked_sub(asked)
        .unwrap();
    let before = used(folder);
    let file = std::fs::File::create(folder.join("filler")).unwrap();
    fallocate(&file, FallocateFlags::empty(), 0, taken).unwrap();
    file.sync_all().unwrap();
    used(folder) - before
}

#[cfg(not(target_os = "linux"))]
fn leave(_: &Path, _: u64) -> u64 {
    0
}

/// The most that was taken since each step began, by its words.
type Steps = Vec<(String, u64, u64)>;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "measures the home that tests/space/measure made"]
async fn measure() {
    let of = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
    let (from, to) = (of("TALIA_SPACE_FROM"), of("TALIA_SPACE_TO"));
    let (disk, temporary) = (to.parent().unwrap().to_owned(), of("SQLITE_TMPDIR"));
    let is_in_use = to.join("userdata/statev2.sqlite").exists();
    let talia = match is_in_use {
        true => Some(Talia::on(to.clone()).await),
        false => None,
    };
    rustix::fs::sync();
    let (at_first, sorted) = (used(&disk), used(&temporary));

    let steps: Arc<Mutex<Steps>> = Arc::new(Mutex::new(vec![("begins".to_owned(), 0, 0)]));
    let ended = Arc::new(AtomicBool::new(false));
    // What was asked for, and what is taken so that no more is there.
    let room = Arc::new((AtomicU64::new(0), AtomicU64::new(0)));
    let is_tight = std::env::var_os("TALIA_SPACE_TIGHT").is_some();
    let ask = {
        let (room, disk) = (Arc::clone(&room), disk.clone());
        move |said: &str| {
            let asked = asked_in(said);
            room.0.store(asked, Ordering::Relaxed);
            if is_tight {
                // XFS writes down for itself what is taken.
                let asked = asked + 8 * 1024 * 1024;
                room.1.store(leave(&disk, asked), Ordering::Relaxed);
            }
        }
    };
    if let Some(talia) = &talia {
        ask(&talia.merger.look(&from).await.unwrap().space);
    }
    let watching = std::thread::spawn({
        let (steps, ended, disk) = (Arc::clone(&steps), Arc::clone(&ended), disk.clone());
        let room = Arc::clone(&room);
        move || {
            while !ended.load(Ordering::Relaxed) {
                let mut steps = steps.lock().unwrap();
                let at_first = at_first + room.1.load(Ordering::Relaxed);
                let now = used(&disk).saturating_sub(at_first);
                let sorting = used(&temporary).saturating_sub(sorted);
                let step = steps.last_mut().unwrap();
                (step.1, step.2) = (step.1.max(now), step.2.max(sorting));
                drop(steps);
                std::thread::sleep(Duration::from_millis(3));
            }
        }
    });
    let progress: Progress = Box::new({
        let steps = Arc::clone(&steps);
        move |step| {
            if step.starts_with("The import needs") {
                // Nothing is counted meanwhile.
                let _counted = steps.lock().unwrap();
                ask(step);
                return;
            }
            // Not each thread, nor how far a copy is.
            let step = step.split(" (").next().unwrap().to_owned();
            if !step.starts_with("Bringing thread") && !step.starts_with("Copied ") {
                steps.lock().unwrap().push((step, 0, 0));
            }
        }
    });
    let began = Instant::now();
    let error = match &talia {
        Some(talia) => {
            let merged = talia.merger.merge(from, progress).await;
            talia.store.close().await;
            merged.map(|merged| assert!(merged.is_complete())).err()
        }
        None => {
            let (replace, to) = (false, to.clone());
            let import = Import { from, to, replace };
            talia_import::import(import, &env(), progress).await.err()
        }
    };
    let seconds = began.elapsed().as_secs_f64();
    ended.store(true, Ordering::Relaxed);
    watching.join().unwrap();
    rustix::fs::sync();
    let steps = steps.lock().unwrap();
    let most = |of: fn(&(String, u64, u64)) -> u64| steps.iter().map(of).max().unwrap();
    let told = json!({
        "most": most(|step| step.1),
        "temporary": most(|step| step.2),
        "after": used(&disk).saturating_sub(at_first + room.1.load(Ordering::Relaxed)),
        "asked": room.0.load(Ordering::Relaxed),
        "seconds": seconds,
        "steps": *steps,
        "error": error.map(|error| error.to_string()),
    });
    println!("MEASURED {told}");
}
