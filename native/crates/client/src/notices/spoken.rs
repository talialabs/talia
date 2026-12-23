//! What a screen reader is told of threads as they change: the turn of the open one
//! (`nextThreadAnnouncement`) and the requests and ends of the others
//! (`nextBackgroundThreadAnnouncement`), and the window's title (`resolveWindowTitle`).

use std::collections::HashMap;

/// What the open thread's turn does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Activity {
    Working,
    Approval,
    Input,
    #[default]
    Idle,
}

/// The open thread at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub status: Activity,
    /// The approval or question that waits, when there is one.
    pub request: Option<String>,
    pub run: Option<String>,
    /// The run's status as the server writes it.
    pub run_status: Option<String>,
}

/// What is remembered of the open thread.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    last: Turn,
    /// The turn under way: its run, none of which is known yet, or no turn at all.
    turn: TurnRun,
    /// The run whose end is already known.
    settled: Option<String>,
    /// The run shown while idle belongs to the last turn.
    idle_run: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum TurnRun {
    #[default]
    None,
    Unknown,
    Run(String),
}

fn active(status: Option<&str>) -> bool {
    matches!(
        status,
        Some("preparing" | "starting" | "running" | "waiting")
    )
}

fn starting(status: Option<&str>) -> bool {
    matches!(status, Some("queued" | "preparing" | "starting"))
}

/// How a run that ended is said.
#[must_use]
pub fn outcome(status: Option<&str>) -> Option<&'static str> {
    match status? {
        "completed" => Some("Done"),
        "failed" => Some("Failed"),
        "interrupted" | "cancelled" => Some("Stopped"),
        _ => None,
    }
}

/// What is said when the open thread's turn changes. The first look at a thread says nothing.
pub fn open(previous: Option<&Memory>, next: Turn) -> (Memory, Option<&'static str>) {
    let idle = next.status == Activity::Idle;
    let idle_run = if idle && !starting(next.run_status.as_deref()) {
        next.run.clone()
    } else {
        previous.and_then(|before| before.idle_run.clone())
    };
    let new_run = (!idle && active(next.run_status.as_deref()) && next.run != idle_run)
        .then(|| next.run.clone())
        .flatten();
    let Some(previous) = previous else {
        let turn = if idle {
            TurnRun::None
        } else {
            new_run.map_or(TurnRun::Unknown, TurnRun::Run)
        };
        let settled = outcome(next.run_status.as_deref()).and(next.run.clone());
        let memory = Memory {
            last: next,
            turn,
            settled,
            idle_run,
        };
        return (memory, None);
    };
    let mut memory = Memory {
        last: next.clone(),
        idle_run,
        ..previous.clone()
    };
    if !idle {
        let started = match (&previous.turn, &new_run) {
            (TurnRun::None, _) => true,
            (TurnRun::Run(turn), Some(run)) => turn != run,
            _ => false,
        };
        memory.turn = if started || previous.turn == TurnRun::Unknown {
            new_run.map_or(TurnRun::Unknown, TurnRun::Run)
        } else {
            previous.turn.clone()
        };
        let asked_before = |status: Activity| {
            previous.last.status == status && previous.last.request == next.request
        };
        let said = match next.status {
            Activity::Approval => (!asked_before(Activity::Approval)).then_some("Needs approval"),
            Activity::Input => (!asked_before(Activity::Input)).then_some("Needs your input"),
            _ => started.then_some("Working"),
        };
        return (memory, said);
    }
    let ended = outcome(next.run_status.as_deref());
    if previous.turn == TurnRun::None {
        // A run that ended unseen is history too.
        if ended.is_some() {
            memory.settled = next.run;
        }
        return (memory, None);
    }
    if next.run_status.as_deref() == Some("rolled_back") {
        memory.turn = TurnRun::None;
        memory.settled = next.run;
        return (memory, None);
    }
    let Some(ended) = ended else {
        return (memory, None);
    };
    // Work stopped without a new run: a send that failed.
    if next.run == previous.settled {
        memory.turn = TurnRun::None;
        return (memory, None);
    }
    // The last turn's run settling while this one waits for its own is not this turn's end.
    if previous.turn == TurnRun::Unknown && next.run == previous.idle_run {
        memory.settled = next.run;
        return (memory, None);
    }
    memory.turn = TurnRun::None;
    memory.settled = next.run;
    (memory, Some(ended))
}

/// What another thread asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Approval,
    Input,
}

impl Asked {
    fn words(self) -> &'static str {
        match self {
            Self::Approval => "Needs approval",
            Self::Input => "Needs your input",
        }
    }
}

/// A listed thread at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub request: Option<Asked>,
    /// None for a subagent's request, which the thread only knows by kind.
    pub request_id: Option<String>,
    pub run: Option<String>,
    pub run_status: Option<String>,
    /// The run at work now, which can be older than a queued run that was cancelled.
    pub active_run: Option<String>,
    /// A snoozed thread stays quiet.
    pub snoozed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    request: Option<Asked>,
    request_id: Option<String>,
    settled: Option<String>,
}

pub type Others = HashMap<String, Seen>;

/// What is said of threads other than the open one. The first look at a thread says nothing.
pub fn others(previous: &Others, threads: &[Thread], shown: &[&str]) -> (Others, Option<String>) {
    let mut memory = Others::new();
    let mut said = Vec::new();
    for thread in threads {
        let before = previous.get(&thread.id);
        let ended = outcome(thread.run_status.as_deref());
        let settles = ended.is_some() || thread.run_status.as_deref() == Some("rolled_back");
        let settled = if settles {
            thread.run.clone()
        } else {
            before.and_then(|before| before.settled.clone())
        };
        memory.insert(
            thread.id.clone(),
            Seen {
                request: thread.request,
                request_id: thread.request_id.clone(),
                settled,
            },
        );
        let Some(before) = before else {
            continue;
        };
        // What is on the screen says it for itself.
        if shown.contains(&thread.id.as_str()) || thread.snoozed {
            continue;
        }
        if let Some(asked) = thread.request
            && (thread.request != before.request || thread.request_id != before.request_id)
        {
            said.push(format!("{}: {}", asked.words(), thread.title));
        }
        let another = thread.active_run.is_some() && thread.active_run != thread.run;
        if let Some(ended) = ended
            && thread.run != before.settled
            && !another
        {
            said.push(format!("{ended}: {}", thread.title));
        }
    }
    let said = (!said.is_empty()).then(|| said.join(". "));
    (memory, said)
}

/// The window's title (`resolveWindowTitle`): the open thread and its project, or the app's name.
/// `reader` is the title for a screen reader, which reads from the start: what the thread is
/// doing, then the thread, then the project.
#[must_use]
pub fn window_title(
    app: &str,
    project: Option<&str>,
    thread: Option<&str>,
    reader: Option<Option<&str>>,
) -> String {
    let thread = thread.map(str::trim).unwrap_or_default();
    let status = reader.flatten();
    let said = |words: String| match status {
        Some(status) => format!("{status}: {words}"),
        None => words,
    };
    if thread.is_empty() {
        return said(app.to_owned());
    }
    let project = project.map(str::trim).unwrap_or_default();
    said(if project.is_empty() {
        thread.to_owned()
    } else if reader.is_some() {
        format!("{thread} - {project}")
    } else {
        format!("{project} / {thread}")
    })
}

#[cfg(test)]
mod tests;
