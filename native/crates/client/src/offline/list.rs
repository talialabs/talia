//! The list of threads as the server sent it: the newest text of every thread and project.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::value::RawValue;

use super::disk::{Job, Place, VERSION};
use crate::shell::ShellFold;
use crate::time::Millis;
use crate::wire::{ShellItem, ShellSnapshot};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    kind: String,
    sequence: Option<i64>,
    location: Option<String>,
    thread: Option<Box<RawValue>>,
    project: Option<Box<RawValue>>,
    thread_id: Option<String>,
    project_id: Option<String>,
    snapshot: Option<Snapshot>,
    /// Of the word that all has come.
    event_log_id: Option<String>,
    /// Set on a snapshot that only fills in the repositories of projects.
    resolved_repository_identity_roots: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    snapshot_sequence: i64,
    event_log_id: Option<String>,
    projects: Vec<Box<RawValue>>,
    threads: Vec<Box<RawValue>>,
}

#[derive(Deserialize)]
struct Named {
    id: String,
}

fn id_of(value: &RawValue) -> Option<String> {
    Some(serde_json::from_str::<Named>(value.get()).ok()?.id)
}

/// What an item of the stream means for the copy.
#[derive(Default)]
pub(super) struct Heard {
    pub(super) changed: bool,
    /// A whole list arrived, with these threads.
    pub(super) whole: Option<HashSet<String>>,
    /// The server said that this thread is gone.
    pub(super) removed: Option<String>,
    /// This thread is in the list, new or changed.
    pub(super) listed: Option<String>,
}

/// The last whole list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Whole {
    /// Who sent it ([`super::Keeper::list_by`]).
    pub(super) by: String,
    /// When it came. What was added to it since makes it no newer.
    pub(super) at: Millis,
}

#[derive(Default)]
pub(super) struct ListCopy {
    /// None until a whole list arrived, and while the list has a hole: nothing is written then.
    sequence: Option<i64>,
    /// The run of the server that `sequence` is of ([`ShellFold::log`]).
    log: Option<String>,
    /// None where no start may go on from the copy: the server did not say which release it is, or
    /// a row is missing.
    whole: Option<Whole>,
    projects: Vec<(String, Arc<RawValue>)>,
    threads: HashMap<String, Arc<RawValue>>,
}

impl ListCopy {
    pub(super) fn whole(&self) -> Option<&Whole> {
        self.whole.as_ref()
    }

    pub(super) fn is_whole(&mut self, whole: Option<Whole>) {
        self.whole = whole;
    }

    pub(super) fn unread(&mut self) {
        self.sequence = None;
    }

    pub(super) fn hear(&mut self, item: &RawValue) -> Heard {
        let mut heard = Heard::default();
        let Ok(item) = serde_json::from_str::<Envelope>(item.get()) else {
            return heard;
        };
        if item.kind == "snapshot" {
            let Some(snapshot) = item.snapshot else {
                return heard;
            };
            if item.resolved_repository_identity_roots.is_some() {
                return heard;
            }
            self.restore(snapshot);
            heard.changed = true;
            heard.whole = Some(self.threads.keys().cloned().collect());
            return heard;
        }
        if item.kind == "synchronized" {
            if item.event_log_id.is_some() && item.event_log_id != self.log {
                self.log = item.event_log_id;
                heard.changed = true;
            }
            return heard;
        }
        // Gone is gone, also while the list has a hole.
        if item.kind == "thread.removed" {
            heard.removed.clone_from(&item.thread_id);
        }
        let Some((known, sequence)) = self.sequence.zip(item.sequence) else {
            return heard;
        };
        if sequence <= known {
            return heard;
        }
        self.sequence = Some(sequence);
        match item.kind.as_str() {
            "project.updated" => {
                if let Some(project) = item.project
                    && let Some(id) = id_of(&project)
                {
                    let mut known = self.projects.iter_mut();
                    match known.find(|(known, _)| *known == id) {
                        Some((_, old)) => *old = project.into(),
                        None => self.projects.push((id, project.into())),
                    }
                    heard.changed = true;
                }
            }
            "project.removed" => {
                if let Some(id) = item.project_id {
                    self.projects.retain(|(known, _)| *known != id);
                    heard.changed = true;
                }
            }
            "thread.updated" => {
                if let Some(thread) = item.thread
                    && let Some(id) = id_of(&thread)
                {
                    if item.location.as_deref() == Some("archive") {
                        self.threads.remove(&id);
                    } else {
                        heard.listed = Some(id.clone());
                        self.threads.insert(id, thread.into());
                    }
                    heard.changed = true;
                }
            }
            "thread.removed" => {
                if let Some(id) = item.thread_id {
                    self.threads.remove(&id);
                    heard.changed = true;
                }
            }
            "cursor" => {}
            // Something of a later server: as a row that cannot be read.
            _ => self.whole = None,
        }
        heard
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.sequence = Some(snapshot.snapshot_sequence);
        self.log = snapshot.event_log_id.or(self.log.take());
        self.projects = { snapshot.projects.into_iter() }
            .filter_map(|project| Some((id_of(&project)?, project.into())))
            .collect();
        self.threads = { snapshot.threads.into_iter() }
            .filter_map(|thread| Some((id_of(&thread)?, thread.into())))
            .collect();
    }

    pub(super) fn job(&self) -> Option<Job> {
        Some(Job::List {
            sequence: self.sequence?,
            log: self.log.clone(),
            whole: self.whole.clone(),
            projects: { self.projects.iter() }
                .map(|(_, project)| Arc::clone(project))
                .collect(),
            threads: self.threads.values().cloned().collect(),
        })
    }
}

/// The list as it was kept.
pub(crate) struct KeptList {
    pub(super) fold: ShellFold,
    /// What is written on from here.
    pub(super) copy: ListCopy,
}

/// The kept list, folded. None when there is none or it cannot be read.
pub(super) fn read(place: &Place) -> Option<KeptList> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct File {
        version: u32,
        /// Not in a file of an older version.
        #[serde(default)]
        whole_by: Option<String>,
        #[serde(default)]
        whole_at: Option<Millis>,
        list: Box<RawValue>,
    }
    let file: File = serde_json::from_slice(&std::fs::read(place.list()).ok()?).ok()?;
    if file.version != VERSION {
        return None;
    }
    let snapshot: ShellSnapshot = serde_json::from_str(file.list.get()).ok()?;
    let mut copy = ListCopy::default();
    copy.restore(serde_json::from_str(file.list.get()).ok()?);
    let whole = file.whole_by.zip(file.whole_at);
    copy.is_whole(whole.map(|(by, at)| Whole { by, at }));
    let mut fold = ShellFold::default();
    fold.apply(ShellItem::Snapshot {
        snapshot,
        resolved_roots: None,
    });
    fold.set_copied();
    Some(KeptList { fold, copy })
}
