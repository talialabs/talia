//! Which of a shell's children counts as a command it runs. The process tables
//! are those of upstream's `Manager.test.ts` and the cases its comments name.

use talia_terminal::process::ProcessInfo;
use talia_terminal::subprocess::{OwnWork, Processes};

/// `(pid, parent, name)`, the shell 100 in front of its terminal or not. Each other process has a
/// group of its own.
fn table(front: i32, processes: &[(i32, i32, &str)]) -> Processes {
    let info = processes.iter().map(|&(pid, parent, name)| ProcessInfo {
        pid,
        parent,
        group: pid,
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

/// A look at the shell 100, which is in front, with one child of this group.
fn look(own: &mut OwnWork, child: Option<(i32, i32)>) -> (Option<String>, bool) {
    let info = |pid, parent, group, name: &str| ProcessInfo {
        pid,
        parent,
        group,
        session: 100,
        foreground_group: 100,
        name: name.into(),
        zombie: false,
    };
    let child = child.map(|(pid, group)| info(pid, 100, group, "cat"));
    let shell = info(100, 1, 100, "bash");
    let processes = Processes::new([shell].into_iter().chain(child).collect());
    let (running, certain) = own.look(processes.running(100, Some("/bin/bash")));
    (running.and_then(|running| running.command), certain)
}

#[test]
fn what_a_shell_runs_for_itself_is_a_command_only_if_it_stays() {
    let own = &mut OwnWork::default();
    // The startup files, each look another program, and then the prompt.
    assert_eq!(look(own, Some((200, 100))), (None, false));
    assert_eq!(look(own, Some((201, 100))), (None, false));
    assert_eq!(look(own, None), (None, true));
    // One of them stays, as `tmux` in a startup file.
    assert_eq!(look(own, Some((202, 100))), (None, false));
    assert_eq!(look(own, Some((202, 100))), (Some("cat".into()), true));
    assert_eq!(look(own, Some((202, 100))), (Some("cat".into()), true));
    // A job has a group of its own and is told of at once, behind the prompt too.
    assert_eq!(look(own, Some((203, 203))), (Some("cat".into()), true));
}

/// `while :; do x=$(curl …); done`: each look sees another process.
#[test]
fn a_loop_of_the_shells_own_work_is_a_command_after_some_looks() {
    let own = &mut OwnWork::default();
    for pid in 200..204 {
        assert_eq!(look(own, Some((pid, 100))), (None, false));
    }
    let busy = (Some("cat".to_owned()), true);
    assert_eq!(look(own, Some((204, 100))), busy);
    assert_eq!(look(own, Some((205, 100))), busy);
    // A look between two of them does not begin the count anew.
    assert_eq!(look(own, None), (None, true));
    assert_eq!(look(own, Some((206, 100))), busy);
    // Over for good, it is forgotten.
    for _ in 0..5 {
        assert_eq!(look(own, None), (None, true));
    }
    assert_eq!(look(own, Some((207, 100))), (None, false));
}
