//! What runs in a terminal's shell (`deriveSubprocessInspectResult` in
//! upstream's `Manager.ts`).

use std::collections::{BTreeMap, BTreeSet};

use talia_prims::js::trim;

use crate::process::ProcessInfo;

/// A root with one of these names is still an interactive shell, e.g. after
/// `.bashrc` runs `exec zsh`.
const INTERACTIVE_SHELLS: [&str; 10] = [
    "bash", "zsh", "fish", "sh", "dash", "ksh", "mksh", "tcsh", "csh", "nu",
];

#[derive(Debug, PartialEq, Eq)]
pub struct Running {
    /// The name of the first command the shell runs.
    pub command: Option<String>,
    /// The shell and every process below it.
    pub processes: BTreeSet<i32>,
    /// The process, if it may be work of the shell itself: its startup files and its prompt run
    /// programs in the shell's own process group, a command that is typed gets one of its own.
    pub own_work: Option<i32>,
}

/// So many looks in a row at ever other work of the shell itself are a command all the same: a loop
/// that is typed and runs only `$(…)`, or startup files that take several seconds.
const OWN_LOOKS: u8 = 5;

/// What the looks at a shell took for work of its own.
#[derive(Debug, Default)]
pub struct OwnWork {
    last: Option<i32>,
    /// How many looks saw another one. A look that saw none takes one away, as such a loop has
    /// moments without.
    looks: u8,
}

impl OwnWork {
    /// A new look at the shell: the command to tell of, and whether that is certain. Work of the
    /// shell itself is over in a moment, and until the next look the shell would pass for busy: a
    /// second press of an action got a second shell. So it is told of only when the next look
    /// sees the same process, as with a program that a startup file leaves in front, or after
    /// [`OWN_LOOKS`].
    pub fn look(&mut self, running: Option<Running>) -> (Option<Running>, bool) {
        let own = running.as_ref().and_then(|running| running.own_work);
        let before = std::mem::replace(&mut self.last, own);
        if own.is_none() {
            self.looks = self.looks.saturating_sub(1);
        } else if own != before {
            self.looks = OWN_LOOKS.min(self.looks + 1);
            if self.looks < OWN_LOOKS {
                return (None, false);
            }
        }
        (running, true)
    }
}

/// One look at the processes of the machine.
#[derive(Debug, Default)]
pub struct Processes {
    by_pid: BTreeMap<i32, ProcessInfo>,
    children: BTreeMap<i32, Vec<i32>>,
}

/// The program's name without its folder and without `ps`'s brackets.
fn command_name(raw: &str) -> Option<&str> {
    let mut name = trim(raw);
    let bracketed = name
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .or_else(|| name.strip_prefix('(').and_then(|r| r.strip_suffix(')')));
    if let Some(inner) = bracketed {
        name = trim(inner);
    }
    let base = trim(name.rsplit('/').next().unwrap_or(name));
    (!base.is_empty()).then_some(base)
}

impl Processes {
    #[must_use]
    pub fn new(mut processes: Vec<ProcessInfo>) -> Self {
        processes.sort_by_key(|process| process.pid);
        let mut all = Self::default();
        for process in processes {
            let siblings = all.children.entry(process.parent).or_default();
            siblings.push(process.pid);
            all.by_pid.insert(process.pid, process);
        }
        all
    }

    fn name(&self, pid: i32) -> Option<&str> {
        command_name(&self.by_pid.get(&pid)?.name)
    }

    fn children(&self, pid: i32) -> &[i32] {
        self.children.get(&pid).map_or(&[], Vec::as_slice)
    }

    /// The command the shell `pid` runs, if it runs one. `shell` is the
    /// program that was started.
    #[must_use]
    pub fn running(&self, pid: i32, shell: Option<&str>) -> Option<Running> {
        let own = self.name(pid);
        // `exec <command>` replaces the shell, leaving the command as the root.
        let root_is_command = shell.zip(own).is_some_and(|(shell, own)| {
            Some(own) != command_name(shell)
                && !INTERACTIVE_SHELLS.contains(&own.strip_prefix('-').unwrap_or(own))
        });
        let child = if root_is_command {
            pid
        } else {
            // Prompt themes fork childless helpers of the shell's own name,
            // which are not commands. A foreground job has a process group of
            // its own, so while the shell's is not in front one is running.
            let children = self.children(pid);
            let command = |&child: &i32| {
                own.is_none() || self.name(child) != own || !self.children(child).is_empty()
            };
            let behind = self
                .by_pid
                .get(&pid)
                .is_none_or(|shell| shell.foreground_group != pid);
            let found = children.iter().copied().find(command);
            found.or_else(|| children.first().copied().filter(|_| behind))?
        };
        let mut processes = BTreeSet::from([pid]);
        let mut pending = vec![pid];
        while let Some(parent) = pending.pop() {
            for &child in self.children(parent) {
                if processes.insert(child) {
                    pending.push(child);
                }
            }
        }
        let in_front = (self.by_pid.get(&pid)).is_some_and(|shell| shell.foreground_group == pid);
        let group = |child: &i32| self.by_pid.get(child).map(|process| process.group);
        // A job beside it is told of at once.
        let is_all_own = { self.children(pid).iter() }.all(|child| group(child) == Some(pid));
        let is_own = child != pid && in_front && is_all_own;
        Some(Running {
            own_work: is_own.then_some(child),
            command: self.name(child).map(str::to_owned),
            processes,
        })
    }
}
