//! The lists an OpenCode 2 changes by itself: until its discovery ends it
//! answers with a startup snapshot, and only an event says when that was or
//! when a list changed. The models are followed as
//! `makeOpenCode2CatalogWatch` of `status.ts` does, a folder's commands and
//! skills as `driver.ts` does. Neither holds the server: one talia started
//! still idles out, and its stream then ends what followed it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::StreamExt as _;
use indexmap::IndexMap;
use talia_prims::timeout;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::api::Api;
use super::catalog::{Listed, Names, Source, fingerprint};
use crate::adapter::Instance;
use crate::client::Events;

/// The registry keeps this many folders; older ones need no watch.
const WATCHED_FOLDERS: usize = 16;
/// `SUBSCRIPTION_TIMEOUT`
const SUBSCRIPTION: Duration = Duration::from_secs(10);
/// `SILENT_STREAM_TIMEOUT`: heartbeats come every 10 to 15 seconds.
const SILENCE: Duration = Duration::from_secs(45);
/// OpenCode announces one change as a burst of events.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// Nothing else bounds a read, and one that hangs would hold every later change.
const READ: Duration = Duration::from_secs(30);
const RETRIES: usize = 3;
const RETRY_PAUSE: Duration = Duration::from_secs(1);
const AT_ONCE: usize = 4;

/// The folders whose scan talia has seen end, on the server at `url`: one is
/// announced only once.
#[derive(Default)]
struct Scans {
    url: String,
    ended: HashSet<String>,
}

impl Scans {
    fn of(&mut self, url: &str) -> &mut HashSet<String> {
        if self.url != url {
            self.url = url.to_owned();
            self.ended.clear();
        }
        &mut self.ended
    }
}

/// A list that is read again, and what it last was.
struct Watched {
    api: Api,
    /// `None`: the server's own folder.
    directory: Option<String>,
    previous: Option<String>,
}

/// What follows the models of one server.
struct Following {
    server: String,
    number: u64,
    machine: Option<Watched>,
    /// By the folder as the registry asks for it, the latest last.
    folders: IndexMap<String, Watched>,
    /// Asks for one more reading of all; one that waits is enough.
    requests: mpsc::Sender<()>,
}

/// The listener for the scans of one server.
struct Scanning {
    url: String,
    number: u64,
    subscribed: watch::Receiver<bool>,
}

#[derive(Default)]
struct State {
    /// Ends all that listens now.
    stop: CancellationToken,
    /// The instance is another one by now.
    closed: bool,
    count: u64,
    following: Option<Following>,
    /// The newest models of the server itself that the watch read; `None` when
    /// the last check knows better.
    latest: Option<Vec<Listed>>,
    scanning: Option<Scanning>,
    scans: Scans,
    /// The folders listed, by how OpenCode names them.
    listed: HashMap<String, String>,
    skill_updates: HashMap<String, u64>,
}

#[derive(Default)]
pub(crate) struct Watch(Mutex<State>);

impl Watch {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends what listens. A later use of the instance listens anew.
    pub fn stop(&self) {
        let mut state = self.state();
        std::mem::take(&mut state.stop).cancel();
        state.following = None;
        state.scanning = None;
        state.latest = None;
    }

    /// Ends what listens, for good.
    pub fn close(&self) {
        self.state().closed = true;
        self.stop();
    }

    pub fn latest(&self) -> Option<Vec<Listed>> {
        self.state().latest.clone()
    }

    /// Whether the scan of `directory` was seen to end on the server at `url`.
    pub fn scanned(&self, url: &str, directory: &str) -> bool {
        self.state().scans.of(url).contains(directory)
    }

    pub fn note_scanned(&self, url: &str, directory: &str) {
        let mut state = self.state();
        state.scans.of(url).insert(directory.to_owned());
    }

    pub fn is_listed(&self, directory: &str) -> bool {
        self.state().listed.contains_key(directory)
    }

    /// A folder OpenCode calls `directory` was listed, asked for as `cwd`.
    pub fn list(&self, directory: &str, cwd: &str) {
        let mut state = self.state();
        state.listed.insert(directory.to_owned(), cwd.to_owned());
    }

    /// How many later changes of a folder's skills were announced.
    pub fn skill_updates(&self, directory: &str) -> u64 {
        let state = self.state();
        state.skill_updates.get(directory).copied().unwrap_or(0)
    }
}

/// Whether there is anybody to tell of a list that changed.
fn heard(instance: &Instance) -> bool {
    instance.host.snapshots.get().is_some()
}

/// A server was verified: a session or a text can start one too, and reads no
/// list when it does.
pub(crate) fn connected(instance: Arc<Instance>, api: Api, external: bool) {
    tokio::spawn(async move {
        follow_scans(&instance, &api).await;
        follow(&instance, &api, external, None);
    });
}

/// To be called beside each read of the models. `folder` is a folder's read,
/// with what it settled on, if it did: the folder is read again once that
/// changes.
pub(crate) fn follow(
    instance: &Arc<Instance>,
    api: &Api,
    external: bool,
    folder: Option<(&str, Option<&[Listed]>)>,
) {
    let watch = &instance.watch;
    let mut state = watch.state();
    if state.closed || !heard(instance) {
        return;
    }
    let mut started = None;
    let current = state.following.as_ref();
    if current.is_none_or(|following| following.server != api.base) {
        state.count += 1;
        let (requests, asked) = mpsc::channel(1);
        started = Some((state.count, requests.clone(), asked, state.stop.clone()));
        state.following = Some(Following {
            server: api.base.clone(),
            number: state.count,
            machine: None,
            folders: IndexMap::new(),
            requests,
        });
    }
    let Some(following) = state.following.as_mut() else {
        return;
    };
    match folder {
        None => {
            let previous = following.machine.take().and_then(|it| it.previous);
            following.machine = Some(Watched {
                api: api.clone(),
                // An external server may not have this machine's folders.
                directory: (!external).then(|| instance.host.cwd.display().to_string()),
                previous,
            });
        }
        Some((cwd, settled)) => {
            let known = following.folders.shift_remove(cwd);
            let previous = settled
                .and_then(fingerprint)
                .or_else(|| known.and_then(|it| it.previous));
            let watched = Watched {
                api: api.clone(),
                directory: Some(cwd.to_owned()),
                previous,
            };
            following.folders.insert(cwd.to_owned(), watched);
            while following.folders.len() > WATCHED_FOLDERS {
                following.folders.shift_remove_index(0);
            }
        }
    }
    // A full channel holds a request already.
    let _ = following.requests.try_send(());
    drop(state);
    if let Some((number, again, asked, stop)) = started {
        let (instance, api) = (Arc::clone(instance), api.clone());
        tokio::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                () = models(&instance, number, &api, again, asked) => {}
            }
            let mut state = instance.watch.state();
            if state
                .following
                .as_ref()
                .is_some_and(|it| it.number == number)
            {
                state.following = None;
            }
        });
    }
}

async fn subscribe(instance: &Instance, api: &Api) -> Option<Events> {
    let clock = &*instance.host.env.clock;
    timeout(clock, SUBSCRIPTION, api.events()).await?.ok()
}

/// The models of one server, while its event stream lasts.
async fn models(
    instance: &Arc<Instance>,
    number: u64,
    api: &Api,
    again: mpsc::Sender<()>,
    mut asked: mpsc::Receiver<()>,
) {
    let clock = &*instance.host.env.clock;
    let Some(mut events) = subscribe(instance, api).await else {
        // Unwatched, a list kept from an earlier server would override every
        // later check.
        instance.watch.state().latest = None;
        return;
    };
    // A new server lists its startup snapshot first.
    reread(instance, number, Which::Machine, Read::Settled).await;
    let ended = CancellationToken::new();
    let heard = async {
        while let Some(Ok(event)) = events.next_unless_silent(clock, SILENCE).await {
            if event["type"] == "model.updated" {
                let _ = again.try_send(());
            }
        }
        ended.cancel();
    };
    let reading = async {
        loop {
            tokio::select! {
                biased;
                request = asked.recv() => if request.is_none() { break },
                () = ended.cancelled() => break,
            }
            while timeout(clock, DEBOUNCE, asked.recv())
                .await
                .flatten()
                .is_some()
            {}
            reread_all(instance, number).await;
        }
    };
    tokio::join!(heard, reading);
}

#[derive(Clone)]
enum Which {
    Machine,
    Folder(String),
}

#[derive(Clone, Copy)]
enum Read {
    /// Until two reads agree (`readSettledOpenCode2Catalog`).
    Settled,
    /// Once, and again after a failure.
    Once,
}

async fn reread_all(instance: &Arc<Instance>, number: u64) {
    let all: Vec<Which> = {
        let state = instance.watch.state();
        let Some(following) = state.following.as_ref().filter(|it| it.number == number) else {
            return;
        };
        let machine = following.machine.iter().map(|_| Which::Machine);
        let folders = following.folders.keys().cloned().map(Which::Folder);
        machine.chain(folders).collect()
    };
    futures_util::stream::iter(all)
        .for_each_concurrent(AT_ONCE, |which| reread(instance, number, which, Read::Once))
        .await;
}

fn watched<'a>(state: &'a mut State, number: u64, which: &Which) -> Option<&'a mut Watched> {
    let following = state.following.as_mut().filter(|it| it.number == number)?;
    match which {
        Which::Machine => following.machine.as_mut(),
        Which::Folder(cwd) => following.folders.get_mut(cwd),
    }
}

/// Reads one list, and tells of it when it is another one than before.
async fn reread(instance: &Arc<Instance>, number: u64, which: Which, how: Read) {
    let found = {
        let mut state = instance.watch.state();
        let watched = watched(&mut state, number, &which);
        watched.map(|it| (it.api.clone(), it.directory.clone()))
    };
    let Some((api, directory)) = found else {
        return;
    };
    let clock = &*instance.host.env.clock;
    let source = Source {
        api: &api,
        directory: directory.as_deref(),
        names: Names::Required,
        env: &instance.env,
        clock,
    };
    let read = async {
        if let Read::Settled = how {
            return source.settled().await;
        }
        for _ in 0..RETRIES {
            if let Ok(models) = source.read().await {
                return Some(models);
            }
            clock.sleep(RETRY_PAUSE).await;
        }
        source.read().await.ok()
    };
    // A stopped server fails every read, which leaves what it had listed.
    let Some(models) = timeout(clock, READ, read).await.flatten() else {
        return;
    };
    // An empty list is a server that has not listed yet.
    let Some(print) = fingerprint(&models) else {
        return;
    };
    {
        let mut state = instance.watch.state();
        let Some(watched) = watched(&mut state, number, &which) else {
            return;
        };
        if watched.previous.as_ref() == Some(&print) {
            return;
        }
        watched.previous = Some(print);
        if let Which::Machine = which {
            state.latest = Some(models);
        }
    }
    let Some(snapshots) = instance.host.snapshots.get() else {
        return;
    };
    match which {
        Which::Machine => snapshots.restate(&instance.id),
        Which::Folder(cwd) => snapshots.rescan_instance_workspace(&instance.id, &cwd),
    }
}

/// Listens for the scans of the server's folders, and returns once it does, or
/// cannot: OpenCode sends no events from before a subscription. A configured
/// server keeps one connection, so a dropped stream is taken up again here.
pub(crate) async fn follow_scans(instance: &Arc<Instance>, api: &Api) {
    let mut subscribed = {
        let mut state = instance.watch.state();
        if state.closed || !heard(instance) {
            return;
        }
        match state.scanning.as_ref().filter(|it| it.url == api.base) {
            Some(scanning) => scanning.subscribed.clone(),
            None => {
                state.count += 1;
                let (tell, subscribed) = watch::channel(false);
                state.scanning = Some(Scanning {
                    url: api.base.clone(),
                    number: state.count,
                    subscribed: subscribed.clone(),
                });
                // Another subscription to the same server keeps what it saw.
                state.scans.of(&api.base);
                let (number, stop) = (state.count, state.stop.clone());
                let (instance, api) = (Arc::clone(instance), api.clone());
                tokio::spawn(async move {
                    tokio::select! {
                        () = stop.cancelled() => {}
                        () = scans(&instance, &api, tell) => {}
                    }
                    let mut state = instance.watch.state();
                    if state
                        .scanning
                        .as_ref()
                        .is_some_and(|it| it.number == number)
                    {
                        state.scanning = None;
                    }
                });
                subscribed
            }
        }
    };
    let _ = subscribed.wait_for(|done| *done).await;
}

/// OpenCode announces the end of a folder's scan once, as `command.updated`
/// with `skill.updated`. Skills that appear later, such as a new `SKILL.md` or
/// an MCP server's, are announced by another `skill.updated`.
async fn scans(instance: &Arc<Instance>, api: &Api, tell: watch::Sender<bool>) {
    let events = subscribe(instance, api).await;
    let _ = tell.send(events.is_some());
    // Those who wait are let go either way.
    drop(tell);
    let Some(mut events) = events else {
        return;
    };
    let clock = &*instance.host.env.clock;
    let mut pending: HashMap<String, (bool, bool)> = HashMap::new();
    while let Some(Ok(event)) = events.next_unless_silent(clock, SILENCE).await {
        let Some(directory) = event["location"]["directory"].as_str() else {
            continue;
        };
        let (commands, skills) = (
            event["type"] == "command.updated",
            event["type"] == "skill.updated",
        );
        if !commands && !skills {
            continue;
        }
        if skills {
            // The one that ends a scan is covered by the read that waits for
            // that scan: the folder is neither seen nor listed yet.
            let rescan = {
                let mut state = instance.watch.state();
                let listed = state.listed.get(directory).cloned();
                if listed.is_some() || state.scans.of(&api.base).contains(directory) {
                    let count = state.skill_updates.entry(directory.to_owned()).or_default();
                    *count += 1;
                }
                listed
            };
            if let (Some(cwd), Some(snapshots)) = (rescan, instance.host.snapshots.get()) {
                snapshots.rescan_instance_workspace(&instance.id, &cwd);
            }
        }
        let seen = pending.entry(directory.to_owned()).or_default();
        seen.0 |= commands;
        seen.1 |= skills;
        if *seen == (true, true) {
            pending.remove(directory);
            instance.watch.note_scanned(&api.base, directory);
        }
    }
}
