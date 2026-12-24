//! What a thread's row says of the work it gave to threads of other servers, for a list that has
//! the rows of several (`delegatedSubagentRequestsAtom`, `remoteWorkAtom` in `threadShell.ts` of the
//! `refurnish` fork at `121103fdb0`; `tests/upstream/remote.mjs` records what they answer): it
//! works while such a task does, and it asks what the task asks.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::asking::{Asking, Errand, Newest, Request};
use super::{ShellView, ThreadRow};

/// A server of the list.
#[derive(Clone, Copy)]
pub struct Server<'a> {
    pub id: &'a str,
    pub view: &'a ShellView,
    /// It is reached: only then does its work count.
    pub connected: bool,
}

/// A thread, by its server and its id.
type At<'a> = (&'a str, &'a str);

/// The rows of `servers` that say something else for what their tasks elsewhere do, by server and
/// thread. Empty where no thread gave another server work.
#[must_use]
pub fn rows(servers: &[Server<'_>]) -> HashMap<(String, String), Arc<ThreadRow>> {
    let tasks: Vec<(Server<'_>, &Errand)> = { servers.iter() }
        .flat_map(|server| server.view.tasks.iter().map(move |task| (*server, task)))
        .filter(|(server, task)| task.from.0 != server.id)
        .collect();
    if tasks.is_empty() {
        return HashMap::new();
    }
    let known: HashMap<At<'_>, &Arc<ThreadRow>> = { servers.iter() }
        .flat_map(|server| {
            let rows = server.view.threads.iter();
            rows.map(|row| ((server.id, row.id.as_str()), row))
        })
        .collect();
    let above = |(server, id): At<'_>| -> Option<(String, String)> {
        let kin = &known.get(&(server, id))?.kin;
        let parent = kin.parent.as_ref().filter(|_| kin.agent || kin.side_chat)?;
        Some((server.to_owned(), parent.clone()))
    };

    let mut told: HashMap<(String, String), (Request, Asking)> = HashMap::new();
    // What a task asks may come from a task that it gave on: each pass goes one server further.
    // A request only ever gives way to a stronger one, so that this ends.
    loop {
        let mut changed = false;
        for (server, task) in &tasks {
            let passed = told.get(&(server.id.to_owned(), task.id.clone()));
            let asks = match (task.asks.as_ref(), passed) {
                (Some(own), Some(passed)) if passed.0 > own.0 => Some(passed),
                (own, passed) => own.or(passed),
            };
            let Some((request, asking)) = asks.cloned() else {
                continue;
            };
            let mut next = Some(task.from.clone());
            let mut seen = HashSet::new();
            while let Some(at) = next.filter(|at| seen.insert(at.clone())) {
                let row = known.get(&(at.0.as_str(), at.1.as_str()));
                // A coordinator at work can answer a question; an idle one needs the user.
                if request == Request::Input && row.is_none_or(|row| row.kin.live) {
                    break;
                }
                if told.get(&at).is_none_or(|(known, _)| request > *known) {
                    changed = true;
                    told.insert(at.clone(), (request, asking.clone()));
                }
                next = above((&at.0, &at.1));
            }
        }
        if !changed {
            break;
        }
    }

    let mut found: HashMap<(String, String), Arc<ThreadRow>> = HashMap::new();
    let mut change = |at: &(String, String), change: &dyn Fn(&mut ThreadRow) -> bool| {
        let Some(row) = known.get(&(at.0.as_str(), at.1.as_str())) else {
            return;
        };
        let mut new = ThreadRow::clone(found.get(at).unwrap_or(row));
        if change(&mut new) {
            found.insert(at.clone(), Arc::new(new));
        }
    };
    let last = newest(&tasks, &above);
    for (at, (_, asking)) in &told {
        change(at, &|row| {
            // What a thread of its own server asks stands unless this is stronger.
            let stronger =
                { row.asking.as_ref() }.is_none_or(|known| asking.approval && !known.approval);
            if stronger {
                row.ask(asking.clone());
            }
            stronger
        });
    }
    for (at, newest) in last {
        change(&at, &|row| {
            let later = { row.newest_ask.as_ref() }.is_none_or(|known| newest.at > known.at);
            let news = row.asking.is_some() && later;
            if news {
                row.newest_ask = Some(newest.clone());
            }
            news
        });
    }
    for (server, task) in &tasks {
        if server.connected && task.works {
            change(&task.from, &|row| row.glance.works_elsewhere());
        }
    }
    found
}

/// By each thread above them, the one that asked last among its tasks and what is below those.
fn newest(
    tasks: &[(Server<'_>, &Errand)],
    above: &impl Fn(At<'_>) -> Option<(String, String)>,
) -> HashMap<(String, String), Newest> {
    let given: HashMap<At<'_>, &(String, String)> = { tasks.iter() }
        .map(|(server, task)| ((server.id, task.id.as_str()), &task.from))
        .collect();
    let mut found: HashMap<(String, String), Newest> = HashMap::new();
    for (server, task) in tasks {
        let Some(asks) = &task.newest else { continue };
        let mut next = Some(task.from.clone());
        let mut seen = HashSet::from([(server.id.to_owned(), task.id.clone())]);
        while let Some(at) = next.filter(|at| seen.insert(at.clone())) {
            if found.get(&at).is_none_or(|known| asks.at > known.at) {
                let here = at.0 == server.id;
                found.insert(
                    at.clone(),
                    Newest {
                        server: (!here).then(|| server.id.to_owned()),
                        ..asks.clone()
                    },
                );
            }
            let from = given.get(&(at.0.as_str(), at.1.as_str()));
            next = above((&at.0, &at.1)).or_else(|| from.map(|from| (*from).clone()));
        }
    }
    found
}
