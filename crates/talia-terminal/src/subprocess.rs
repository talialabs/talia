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
        Some(Running {
            command: self.name(child).map(str::to_owned),
            processes,
        })
    }
}
