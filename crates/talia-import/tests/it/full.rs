//! A disk that has no room left while an import runs, though it had before. What
//! was copied goes again, the source and what was here stay as they were, and
//! the next import does all of it.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use rustix::process::{Resource, Signal, getrlimit, setrlimit};
use talia_import::{Error, Import, Progress};
use tokio::signal::unix::{SignalKind, signal};

use crate::home::{Home, changed, contents, env};
use crate::merge::{Talia, all, assert_sum, plain};
use crate::versions::unpacked;

const ALONE: &str = "TALIA_TEST_SMALL_FILES";
const VERSION: &str = "0.1.17";

/// Runs the test in a process of its own, as a limit on files is the whole
/// process's. Whether this is the other one.
fn is_alone(name: &str) -> bool {
    if std::env::var_os(ALONE).is_some() {
        return true;
    }
    let alone = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name])
        .env(ALONE, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&alone.stdout);
    assert!(
        alone.status.success() && said.contains("1 passed"),
        "{alone:?}"
    );
    false
}

/// No file may become larger than this: real writes fail, wherever they are.
fn limit(bytes: Option<u64>) {
    let mut limit = getrlimit(Resource::Fsize);
    limit.current = bytes;
    setrlimit(Resource::Fsize, limit).unwrap();
}

/// Notes the step that an import is at.
fn noting() -> (Arc<Mutex<String>>, Progress) {
    let at = Arc::new(Mutex::new(String::new()));
    let noted = Arc::clone(&at);
    let progress = move |step: &str| step.clone_into(&mut noted.lock().unwrap());
    (at, Box::new(progress))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_talia_is_not_there_when_writing_fails() {
    if !is_alone("full::a_new_talia_is_not_there_when_writing_fails") {
        return;
    }
    // Writing past the limit sends a signal that would end the process.
    let _signal = signal(SignalKind::from_raw(Signal::XFSZ.as_raw())).unwrap();
    let home = unpacked(VERSION);
    home.write(
        "from/userdata/attachments/large.txt",
        &"made up ".repeat(500_000),
    );
    let before = contents(&home.from());
    let mut failed = Vec::new();
    let mut bytes = 16 * 1024;
    loop {
        let (at, progress) = noting();
        limit(Some(bytes));
        let result = home.import_hearing(progress).await;
        limit(None);
        let now = contents(&home.from());
        assert!(changed(&before, &now).is_empty(), "{bytes}: the source");
        if result.is_ok() {
            break;
        }
        assert!(!home.to().exists(), "{bytes}: something is left");
        failed.push(at.lock().unwrap().clone());
        bytes += bytes / 4;
    }
    // A file that is cloned is not written, and macOS does not limit it.
    let steps = match cfg!(target_os = "macos") {
        true => &["Copying the database"][..],
        false => &["Copying the database", "Copying attachments"],
    };
    for step in steps {
        let is_at = |at: &String| at.starts_with(step);
        assert!(failed.iter().any(is_at), "{step}: {failed:?}");
    }
    assert!(home.to().join("userdata/statev2.sqlite").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_talia_in_use_keeps_what_it_has_when_writing_fails() {
    if !is_alone("full::a_talia_in_use_keeps_what_it_has_when_writing_fails") {
        return;
    }
    let _signal = signal(SignalKind::from_raw(Signal::XFSZ.as_raw())).unwrap();
    let home = unpacked(VERSION);
    let talia = Talia::of(&home).await;
    let (own, before) = (all(&talia.db()), contents(&home.from()));
    let whole = plain(VERSION, false).await;
    let mut failed = Vec::new();
    let mut bytes = 16 * 1024;
    loop {
        let (at, progress) = noting();
        limit(Some(bytes));
        let result = talia.merger.merge(home.from(), progress).await;
        limit(None);
        let now = contents(&home.from());
        assert!(changed(&before, &now).is_empty(), "{bytes}: the source");
        let found = all(&talia.db());
        for (table, rows) in &own {
            for row in rows {
                assert!(found[table].contains(row), "{bytes}: {table} lost {row}");
            }
        }
        let names = std::fs::read_dir(home.to()).unwrap().flatten();
        let mut names = names.map(|entry| entry.file_name().into_string().unwrap());
        assert!(
            names.all(|name| !name.contains("merging")),
            "{bytes}: a copy is left"
        );
        if result.is_ok() {
            break;
        }
        failed.push(at.lock().unwrap().clone());
        bytes += bytes / 4;
    }
    assert!(failed.len() > 3, "{failed:?}");
    // What is left to do is done, and nothing twice.
    let merged = talia.merge(&home).await;
    assert!(merged.is_complete(), "{merged}");
    assert_sum(&all(&talia.db()), [&own, &whole], "in the end");
    talia.assert_tidy();
}

/// Fills the disk of `folder` when an import comes to a step.
struct Filler {
    file: PathBuf,
    at: usize,
    steps: Mutex<Vec<String>>,
}

impl Filler {
    fn at(folder: &Path, at: usize) -> Arc<Self> {
        Arc::new(Self {
            file: folder.join("filler"),
            at,
            steps: Mutex::default(),
        })
    }

    fn progress(self: &Arc<Self>) -> Progress {
        let filler = Arc::clone(self);
        Box::new(move |step| {
            let mut steps = filler.steps.lock().unwrap();
            steps.push(step.to_owned());
            if steps.len() != filler.at + 1 {
                return;
            }
            let mut file = std::fs::File::create(&filler.file).unwrap();
            for size in [1 << 22, 1 << 16, 1 << 12] {
                let zeros = vec![0; size];
                while file.write_all(&zeros).is_ok() {}
            }
            // What the system still has to find a place for.
            let _ = file.sync_all();
        })
    }

    /// The step it was filled at, and none if the import ended before.
    fn empty(&self) -> Option<String> {
        let _ = std::fs::remove_file(&self.file);
        rustix::fs::sync();
        self.steps.lock().unwrap().get(self.at).cloned()
    }
}

/// On a small disk of its own, which `tests/space/on` makes and has as the
/// temporary folder.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "fills the disk of the temporary folder"]
async fn a_disk_that_is_really_full() {
    let home = unpacked(VERSION);
    home.write(
        "from/userdata/attachments/large.txt",
        &"made up ".repeat(500_000),
    );
    let before = contents(&home.from());
    let mut full = 0;
    for nth in 0.. {
        let filler = Filler::at(&home.path(""), nth);
        let import = Import {
            from: home.from(),
            to: home.to(),
            replace: false,
        };
        let result = talia_import::import(import, &env(), filler.progress()).await;
        let step = filler.empty();
        let now = contents(&home.from());
        assert!(changed(&before, &now).is_empty(), "{step:?}: the source");
        match result {
            Ok(_) => std::fs::remove_dir_all(home.to()).unwrap(),
            Err(error) => {
                println!("new, {step:?}: {error}");
                assert!(!home.to().exists(), "{step:?}: something is left");
                full += usize::from(matches!(error, Error::Filled(_)));
            }
        }
        if step.is_none() {
            break;
        }
    }
    assert!(full > 1, "{full}");

    let whole = plain(VERSION, false).await;
    let mut full = 0;
    for nth in 0.. {
        let home = Home::bare();
        std::fs::remove_dir_all(home.from()).unwrap();
        let from = unpacked(VERSION);
        let talia = Talia::of(&home).await;
        let own = all(&talia.db());
        let filler = Filler::at(&home.path(""), nth);
        let result = talia.merger.merge(from.from(), filler.progress()).await;
        let step = filler.empty();
        if let Err(error) = result {
            println!("in use, {step:?}: {error}");
            full += usize::from(matches!(error, Error::FilledHere(_)));
        }
        let found = all(&talia.db());
        for (table, rows) in &own {
            for row in rows {
                assert!(found[table].contains(row), "{step:?}: {table} lost {row}");
            }
        }
        let merged = talia.merge(&from).await;
        assert!(merged.is_complete(), "{step:?}: {merged}");
        assert_sum(&all(&talia.db()), [&own, &whole], &format!("{step:?}"));
        talia.assert_tidy();
        talia.store.close().await;
        if step.is_none() {
            break;
        }
    }
    assert!(full > 1, "{full}");
}
