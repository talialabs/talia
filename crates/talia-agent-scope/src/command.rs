//! The command line that starts a program inside a scope (`agentScopeCommand`).
//! Every step replaces the one before it, so the agent keeps the process id,
//! the pipes and the signals of the process that was started.

use crate::names;

/// Agents die before the session of the user does (its processes have 200), and
/// after a job that an agent handed to systemd.
pub(crate) const OOM_SCORE: u32 = 300;

/// `$1` is the runtime directory, where systemd-run finds the user's manager.
/// The switch is not upstream's: see [`crate::is_passed_on`].
fn script() -> String {
    [
        &format!("{{ echo {OOM_SCORE} >/proc/self/oom_score_adj; }} 2>/dev/null"),
        ": \"${XDG_RUNTIME_DIR:=$1}\"",
        "export XDG_RUNTIME_DIR",
        // As `is_passed_on`: what turns scopes off stays.
        &format!("[ \"${{{0}-}}\" != 1 ] || unset {0}", crate::SWITCH),
        "shift",
        "exec \"$@\"",
    ]
    .join("\n")
}

/// Without a scope: only the score, for a server that hands on a lower one.
const RAISED: &str = "{ echo SCORE >/proc/self/oom_score_adj; } 2>/dev/null\nexec \"$@\"";

/// The arguments of [`SHELL`].
pub(crate) fn raised(command: &str, args: &[String]) -> Vec<String> {
    let script = RAISED.replace("SCORE", &OOM_SCORE.to_string());
    let mut all = vec!["-c".to_owned(), script, "talia-agent".to_owned()];
    all.push(command.to_owned());
    all.extend_from_slice(args);
    all
}

pub(crate) const SHELL: &str = "/bin/sh";

pub(crate) struct Scoped<'a> {
    pub systemd_run: &'a str,
    pub runtime_dir: &'a str,
    pub slice: &'a str,
    pub unit: &'a str,
    pub options: &'a [String],
}

/// The arguments of [`SHELL`].
pub(crate) fn arguments(scope: &Scoped<'_>, command: &str, args: &[String]) -> Vec<String> {
    let mut all = vec![
        "-c".to_owned(),
        script(),
        "talia-agent".to_owned(),
        scope.runtime_dir.to_owned(),
        scope.systemd_run.to_owned(),
        "--user".to_owned(),
        "--scope".to_owned(),
        "--quiet".to_owned(),
        // Before systemd 250 a helper that asks for passwords stays as a child.
        "--no-ask-password".to_owned(),
        format!("--slice={}", scope.slice),
        format!("--unit={}", scope.unit),
        format!("--description={}", names::description(scope.unit)),
    ];
    all.extend_from_slice(scope.options);
    all.push("--".to_owned());
    all.push(command.to_owned());
    all.extend_from_slice(args);
    all
}
