//! The words of a message that tells about finished background work
//! (`backgroundWorkNotification` in upstream's `notification.ts`).

use talia_contracts::{
    OrchestrationV2Notification as Notification, OrchestrationV2NotificationSource as Source,
    OrchestrationV2NotificationSourceBackgroundCommand as FromCommand,
    OrchestrationV2NotificationSourceBackgroundTask as FromSubagent,
    OrchestrationV2NotificationSourceBackgroundTask2 as FromTask,
    OrchestrationV2NotificationSourceMonitor as FromMonitor,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome, lit,
};
use talia_model::ThreadId;
use talia_prims::js;

use crate::items::non_blank;

const LABEL_MAX: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Subagent,
    Command,
    Monitor,
    Task,
}

impl Kind {
    /// The noun of one, which starts a sentence, and of several.
    fn nouns(self) -> (&'static str, &'static str) {
        match self {
            Self::Subagent => ("Subagent", "subagents"),
            Self::Command => ("Command", "commands"),
            Self::Monitor => ("Monitor", "monitors"),
            Self::Task => ("Background task", "background tasks"),
        }
    }
}

/// How one piece of background work ended.
#[derive(Clone, Debug)]
pub struct Report {
    pub kind: Kind,
    pub label: Option<String>,
    pub outcome: Outcome,
    /// The thread of a subagent.
    pub thread: Option<ThreadId>,
    /// What a command ended with, where the provider says.
    pub exit_code: Option<i64>,
}

/// `reportLabel`: the first line, cut to 80 UTF-16 units.
fn label(report: &Report) -> Option<String> {
    let text = js::trim(report.label.as_deref()?);
    let line = js::trim(text.split('\n').next().unwrap_or(""));
    if line.is_empty() {
        return None;
    }
    if js::utf16_len(line) <= LABEL_MAX {
        return Some(line.to_owned());
    }
    let (mut cut, mut length) = (String::new(), 0);
    for ch in line.chars() {
        length += ch.len_utf16();
        if length > LABEL_MAX - 1 {
            break;
        }
        cut.push(ch);
    }
    Some(format!("{cut}…"))
}

fn verb(kind: Kind, outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Failed => "failed",
        Outcome::Cancelled => "was stopped",
        Outcome::Updated if kind == Kind::Monitor => "reported new output",
        Outcome::Updated => "updated",
        Outcome::Completed | Outcome::Unknown => "finished",
    }
}

fn combined(reports: &[Report]) -> Outcome {
    let any = |outcome| reports.iter().any(|report| report.outcome == outcome);
    if any(Outcome::Failed) {
        Outcome::Failed
    } else if any(Outcome::Cancelled) {
        Outcome::Cancelled
    } else if reports.iter().all(|r| r.outcome == Outcome::Completed) {
        Outcome::Completed
    } else if any(Outcome::Updated) {
        Outcome::Updated
    } else {
        Outcome::Unknown
    }
}

/// `namedReport`: an exit code, which only a command has, comes after the verb.
fn named(report: &Report, starts: bool, verb: Option<&str>) -> String {
    let noun = report.kind.nouns().0;
    let noun = if starts {
        noun.to_owned()
    } else {
        noun.to_ascii_lowercase()
    };
    let named = match label(report) {
        Some(label) => format!("{noun} \"{label}\""),
        None => noun,
    };
    let verb = verb.map_or_else(String::new, |verb| format!(" {verb}"));
    format!("{named}{verb}{}", exit_suffix(report))
}

fn exit_suffix(report: &Report) -> String {
    match (report.kind, report.exit_code) {
        (Kind::Command, Some(code)) => format!(" (exit {code})"),
        _ => String::new(),
    }
}

fn join(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn group_verb(outcome: Outcome, count: usize) -> &'static str {
    match outcome {
        Outcome::Cancelled if count != 1 => "were stopped",
        outcome => verb(Kind::Task, outcome),
    }
}

fn summary(reports: &[Report]) -> String {
    let first = &reports[0];
    if let [only] = reports {
        let verb = verb(only.kind, only.outcome);
        return named(only, true, Some(verb));
    }
    let groups: Vec<(Outcome, usize)> = [
        Outcome::Failed,
        Outcome::Cancelled,
        Outcome::Updated,
        Outcome::Completed,
    ]
    .into_iter()
    .map(|group| {
        let of_group = |report: &&Report| match report.outcome {
            Outcome::Unknown => group == Outcome::Completed,
            outcome => outcome == group,
        };
        (group, reports.iter().filter(of_group).count())
    })
    .filter(|(_, count)| *count > 0)
    .collect();
    if reports.len() > 3 || reports.iter().all(|report| label(report).is_none()) {
        let kind = if reports.iter().all(|report| report.kind == first.kind) {
            first.kind
        } else {
            Kind::Task
        };
        let (one, several) = kind.nouns();
        let parts: Vec<String> = groups
            .iter()
            .enumerate()
            .map(|(index, (group, count))| {
                let noun = match (index, count) {
                    (0, 1) => format!(" {}", one.to_ascii_lowercase()),
                    (0, _) => format!(" {several}"),
                    _ => String::new(),
                };
                format!("{count}{noun} {}", group_verb(*group, *count))
            })
            .collect();
        return join(&parts);
    }
    let each = reports.iter().enumerate();
    if groups.len() > 1 {
        let parts: Vec<String> = each
            .map(|(index, report)| {
                let verb = verb(report.kind, report.outcome);
                named(report, index == 0, Some(verb))
            })
            .collect();
        return join(&parts);
    }
    let names: Vec<String> = each.map(|(index, r)| named(r, index == 0, None)).collect();
    format!(
        "{} {}",
        join(&names),
        group_verb(groups[0].0, reports.len())
    )
}

fn source(reports: &[Report]) -> Source {
    let first = &reports[0];
    let kind = if reports.iter().all(|report| report.kind == first.kind) {
        first.kind
    } else {
        Kind::Task
    };
    match kind {
        Kind::Subagent => Source::BackgroundTask(FromSubagent {
            kind: lit::BackgroundTask,
            work: lit::Subagent,
            child_thread_id: first
                .thread
                .clone()
                .filter(|_| reports.len() == 1)
                .map(Some),
        }),
        Kind::Command => Source::BackgroundCommand(FromCommand {
            kind: lit::BackgroundCommand,
        }),
        Kind::Monitor => Source::Monitor(FromMonitor {
            kind: lit::Monitor,
            pull_request: None,
            other_pull_requests: None,
        }),
        Kind::Task => Source::BackgroundTask2(FromTask {
            kind: lit::BackgroundTask,
        }),
    }
}

/// `None` without a report.
pub fn notification(reports: &[Report]) -> Option<Notification> {
    let first = reports.first()?;
    // A command's label is the whole command when nothing describes it.
    let command = first
        .label
        .as_deref()
        .map(js::trim)
        .filter(|command| reports.len() == 1 && first.kind == Kind::Command && !command.is_empty())
        .filter(|command| label(first).as_deref() != Some(*command));
    Some(Notification {
        source: source(reports),
        source_run_id: None,
        outcome: combined(reports),
        summary: non_blank(&summary(reports))?,
        detail: command.map(|command| Some(command.to_owned())),
    })
}
