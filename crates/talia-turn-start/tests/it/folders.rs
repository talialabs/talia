//! A start and the others who change the thread's folder.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use talia_app::Want;
use talia_kernel::{Cause, FolderLease, FolderLeases, WorktreeRestore};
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
    async fn start_turn(&self, _: &ProjectId, _: Option<&str>) -> FolderLease {
        let lease = FolderLease::new(self.gate.clone().lock_owned().await);
        self.note("lease");
        if let Some(world) = self.moves.lock().unwrap().take() {
            let elsewhere = serde_json::from_str("\"/work/elsewhere\"").unwrap();
            world.records.lock().unwrap().thread.worktree_path = Some(elsewhere);
        }
        lease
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

async fn start(world: &Arc<World>, folder: &Arc<Folder>) {
    let mut services = world.services();
    services.leases = Want::ready(folder.clone() as _);
    services.worktrees = Want::ready(folder.clone() as _);
    let run = &world.scenario.run_id;
    let starter = Starter::new(services);
    starter.start(&world.thread_id(), run, false).await.unwrap();
}

#[tokio::test]
async fn a_start_waits_for_who_changes_the_folder() {
    let (world, folder) = (world(), Arc::new(Folder::default()));
    let switch = folder.gate.lock().await;
    let mut started = std::pin::pin!(start(&world, &folder));
    for _ in 0..50 {
        assert!(futures_util::poll!(started.as_mut()).is_pending());
        tokio::task::yield_now().await;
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
