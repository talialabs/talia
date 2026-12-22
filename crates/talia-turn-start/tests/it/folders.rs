//! A start and the others who change the thread's folder.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use talia_app::Want;
use talia_kernel::{Cause, FolderLease, FolderLeases, TurnStarter as _, WorktreeRestore, cause};
use talia_model::*;
use talia_turn_start::Starter;
use tokio::sync::Mutex as Gate;

use crate::world::{Scenario, World};

fn world() -> Arc<World> {
    let text = include_str!("../upstream/recorded/abandoned-turn-not-live.json");
    World::new(Scenario::read(text))
}

/// One folder, which one can have at a time, and what happens in it.
#[derive(Default)]
struct Folder {
    gate: Arc<Gate<()>>,
    needs_set_up: AtomicBool,
    is_unreadable: AtomicBool,
    log: Mutex<Vec<&'static str>>,
    /// The thread moves away while its start waits.
    moves: Mutex<Option<Arc<World>>>,
}

impl Folder {
    fn note(&self, what: &'static str) {
        self.log.lock().unwrap().push(what);
    }
    fn is_leased(&self) -> bool {
        self.gate.try_lock().is_err()
    }
}

#[async_trait]
impl FolderLeases for Folder {
    async fn undo(&self, _: &str, _: bool) -> FolderLease {
        unreachable!()
    }
    async fn start_turn(&self, _: &ProjectId, _: Option<&str>) -> Result<FolderLease, Cause> {
        if self.is_unreadable.load(Ordering::Relaxed) {
            return Err(cause("the project cannot be read"));
        }
        let lease = FolderLease::new(self.gate.clone().lock_owned().await);
        self.note("lease");
        if let Some(world) = self.moves.lock().unwrap().take() {
            let elsewhere = serde_json::from_str("\"/work/elsewhere\"").unwrap();
            world.records.lock().unwrap().thread.worktree_path = Some(elsewhere);
        }
        Ok(lease)
    }
    async fn open_terminal(&self, _: &str) -> FolderLease {
        unreachable!()
    }
}

#[async_trait]
impl WorktreeRestore for Folder {
    async fn removed(&self, _: &Thread) -> Option<String> {
        None
    }
    async fn restore(&self, _: &Thread) -> Result<(), Cause> {
        panic!("the start has the folder")
    }
    async fn restore_held(&self, _: &Thread, _: Arc<FolderLease>) -> Result<(), Cause> {
        assert!(self.is_leased());
        self.note("restore");
        Ok(())
    }
    async fn needs_set_up(&self, _: &Thread) -> bool {
        self.needs_set_up.load(Ordering::Relaxed)
    }
    async fn set_up(&self, _: &Thread) -> Result<bool, Cause> {
        assert!(!self.is_leased(), "the script's terminal would wait");
        self.needs_set_up.store(false, Ordering::Relaxed);
        self.note("set up");
        Ok(true)
    }
}

fn starter(world: &Arc<World>, folder: &Arc<Folder>) -> Starter {
    let mut services = world.services();
    services.leases = Want::ready(folder.clone() as _);
    services.worktrees = Want::ready(folder.clone() as _);
    Starter::new(services)
}

async fn start(world: &Arc<World>, folder: &Arc<Folder>) {
    let (starter, run) = (starter(world, folder), &world.scenario.run_id);
    starter.start(&world.thread_id(), run, false).await.unwrap();
}

/// What happened, and whether the folder was the start's then.
fn watched(world: &Arc<World>, folder: &Arc<Folder>) -> Arc<Mutex<Vec<(String, bool)>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (notes, folder) = (seen.clone(), folder.clone());
    let watch = move |what: &str| {
        let note = (what.to_owned(), folder.is_leased());
        notes.lock().unwrap().push(note);
    };
    *world.watch.lock().unwrap() = Some(Box::new(watch));
    seen
}

#[tokio::test]
async fn a_start_waits_for_who_changes_the_folder() {
    let (world, folder) = (world(), Arc::new(Folder::default()));
    let switch = folder.gate.lock().await;
    let mut started = std::pin::pin!(start(&world, &folder));
    let others_ran = async {
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        biased;
        () = started.as_mut() => panic!("it did not wait"),
        () = others_ran => {}
    }
    assert_eq!(world.called(), [""; 0]);
    assert_eq!(world.writes().len(), 0);
    drop(switch);
    started.await;
    assert_eq!(world.called().last().unwrap(), "startTurn");
    assert_eq!(*folder.log.lock().unwrap(), ["lease", "restore"]);
    assert!(!folder.is_leased());
}

#[tokio::test]
async fn the_setup_of_a_restored_worktree_runs_while_the_folder_is_free() {
    let (world, folder) = (world(), Arc::new(Folder::default()));
    folder.needs_set_up.store(true, Ordering::Relaxed);
    start(&world, &folder).await;
    let expected = ["lease", "restore", "set up", "lease", "restore"];
    assert_eq!(*folder.log.lock().unwrap(), expected);
    let calls = world.called();
    let starts = calls.iter().filter(|call| *call == "startTurn");
    assert_eq!(starts.count(), 1);
}

#[tokio::test]
async fn a_thread_that_moved_while_its_start_waited_gets_its_new_folder() {
    let (world, folder) = (world(), Arc::new(Folder::default()));
    *folder.moves.lock().unwrap() = Some(world.clone());
    start(&world, &folder).await;
    let expected = ["lease", "lease", "restore"];
    assert_eq!(*folder.log.lock().unwrap(), expected);
    assert_eq!(world.called().last().unwrap(), "startTurn");
}

#[tokio::test]
async fn a_start_keeps_the_folder_until_the_run_is_shown_as_running() {
    let (world, folder) = (world(), Arc::new(Folder::default()));
    let seen = watched(&world, &folder);
    start(&world, &folder).await;
    let seen = seen.lock().unwrap();
    let (run, writes) = seen.split_last().unwrap();
    // Others see the run from the last write on.
    assert_eq!(*run, ("run".to_owned(), false));
    assert!(!writes.is_empty());
    let leased = ("write".to_owned(), true);
    assert!(writes.iter().all(|write| *write == leased), "{seen:?}");
}

#[tokio::test]
async fn a_start_that_fails_or_has_nothing_to_do_gives_the_folder_back() {
    let text = include_str!("../upstream/recorded/ensure-fails-retry.json");
    let failing = World::new(Scenario::read(text));
    let folder = Arc::new(Folder::default());
    let run = failing.scenario.run_id.clone();
    let failed = starter(&failing, &folder);
    let failed = failed.start(&failing.thread_id(), &run, true).await;
    failed.unwrap_err();
    assert_eq!(*folder.log.lock().unwrap(), ["lease", "restore"]);
    assert!(!folder.is_leased());

    // Stopped while it waited.
    let (world, folder) = (world(), Arc::new(Folder::default()));
    let run = world.scenario.run_id.clone();
    for stored in &mut world.records.lock().unwrap().runs {
        if stored.id == run {
            stored.status = RunStatus::Interrupted;
        }
    }
    start(&world, &folder).await;
    assert_eq!(*folder.log.lock().unwrap(), ["lease"]);
    assert_eq!(world.called(), [""; 0]);
    assert!(!folder.is_leased());
}

/// The run gets its owner all the same, and the folder is free after it.
#[tokio::test]
async fn a_start_that_nobody_waits_for_any_more_gives_the_folder_back() {
    let (world, folder) = (world(), Arc::new(Folder::default()));
    let seen = watched(&world, &folder);
    let leased = async {
        while !folder.is_leased() {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        biased;
        () = start(&world, &folder) => panic!("it is not halfway"),
        () = leased => {}
    }
    while folder.is_leased() {
        tokio::task::yield_now().await;
    }
    let writes = seen.lock().unwrap();
    assert!(
        writes
            .iter()
            .all(|(what, leased)| (what == "write") == *leased)
    );
}

/// Without the lease an undo could take what the turn writes.
#[tokio::test]
async fn a_start_whose_folder_cannot_be_read_is_tried_again() {
    let (world, folder) = (world(), Arc::new(Folder::default()));
    folder.is_unreadable.store(true, Ordering::Relaxed);
    let run = world.scenario.run_id.clone();
    let (starter, thread) = (starter(&world, &folder), world.thread_id());
    let failed = starter.start(&thread, &run, true).await;
    assert!(failed.unwrap_err().retry);
    assert_eq!(world.called(), [""; 0]);
    assert_eq!(world.writes().len(), 0);

    // The last time the person is told, instead of a run that starts for ever.
    starter.start(&thread, &run, false).await.unwrap();
    assert_eq!(world.called(), [""; 0]);
    let writes = serde_json::to_string(&world.writes()).unwrap();
    assert!(writes.contains("could not start this turn"), "{writes}");
}
