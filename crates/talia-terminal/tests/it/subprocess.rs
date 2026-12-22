//! Which of a shell's children counts as a command it runs. The process tables
//! are those of upstream's `Manager.test.ts` and the cases its comments name.

use talia_terminal::process::ProcessInfo;
use talia_terminal::subprocess::Processes;

/// `(pid, parent, name)`, the shell 100 in front of its terminal or not.
fn table(front: i32, processes: &[(i32, i32, &str)]) -> Processes {
    let info = processes.iter().map(|&(pid, parent, name)| ProcessInfo {
        pid,
        parent,
        session: 100,
        foreground_group: front,
        name: name.into(),
        zombie: false,
    });
    Processes::new(info.collect())
}

fn command(processes: &Processes, shell: &str) -> Option<String> {
    processes.running(100, Some(shell))?.command
}

#[test]
fn a_child_of_another_name_is_a_command() {
    let processes = table(
        100,
        &[(100, 1, "zsh"), (200, 100, "node"), (300, 200, "esbuild")],
    );
    let running = processes.running(100, Some("/bin/zsh"));
    let running = running.map(|r| (r.command, r.processes.into_iter().collect::<Vec<_>>()));
    assert_eq!(running, Some((Some("node".into()), vec![100, 200, 300])));
}

#[test]
fn a_childless_child_of_the_shells_name_is_a_prompt_helper() {
    let processes = table(100, &[(100, 1, "zsh"), (200, 100, "zsh")]);
    assert_eq!(command(&processes, "/bin/zsh"), None);
}

#[test]
fn it_is_a_command_when_it_has_the_terminal_or_children() {
    // The shell is not in front, so a job is.
    let front = table(200, &[(100, 1, "bash"), (200, 100, "bash")]);
    assert_eq!(command(&front, "/bin/bash"), Some("bash".into()));
    let parent = table(
        100,
        &[(100, 1, "bash"), (200, 100, "bash"), (300, 200, "sleep")],
    );
    assert_eq!(command(&parent, "/bin/bash"), Some("bash".into()));
}

#[test]
fn a_command_that_replaced_the_shell_runs_itself() {
    let processes = table(100, &[(100, 1, "/usr/local/bin/vite")]);
    assert_eq!(command(&processes, "/bin/zsh"), Some("vite".into()));
    // Another shell is still a shell, as after `exec zsh` in `.bashrc`.
    let other = table(100, &[(100, 1, "-zsh")]);
    assert_eq!(command(&other, "/bin/bash"), None);
}

#[test]
fn a_bracketed_name_loses_its_brackets() {
    let processes = table(100, &[(100, 1, "sh"), (200, 100, "(node)")]);
    assert_eq!(command(&processes, "sh"), Some("node".into()));
}
