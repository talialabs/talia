//! The text added to Claude's system prompt: upstream's
//! `runtimeInstructions.ts`. What a session with MCP tools gets on top is in
//! [`crate::mcp`].

use talia_prims::js;
use talia_provider::{RuntimePolicy, Workspace};

const RUNTIME_INFO: &str = "<runtime_info>In case you're asked: you are running in T3 Code through the Claude Code harness. No need to mention this otherwise. You can embed images, video, and audio using Markdown image syntax with absolute file paths. Link every other file you cite or produce by its absolute path, as in [http.ts:42](/abs/path/http.ts:42), so the user can open it in T3 Code's files viewer.</runtime_info>";

const PULL_REQUEST_LINKING: &str = "<pull_request_linking>
Link each PR you create, take over, or push to: link_pull_request, or link_pull_requests for several, full URL, every stack layer, as your next call. Host tools don't link for you. If linking fails, say so. Skip PRs you only read or review and PRs named only as background. Call watch_pull_request when asked to monitor or babysit, or when work you were asked to do, such as a merge, still waits on checks or reviews, even after an earlier unwatch. Finish any needed branch update and push first, then watch and end your turn. Otherwise act now or hand back. Delegated children never watch, even if the brief says babysit. After PR work, a child's last line is: PR <full URL>, head <SHA>, checks and reviews <state>. Links and watches persist across pushes. For PR waits, no sleep, loops, gh --watch, Monitor or ScheduleWakeup. Before handback, call unwatch_pull_request on any PR you watch. When pull_request_* tools are listed, use them, ci_logs and ci_rerun for PRs and checks, not forge CLIs, unless the user asks. pull_request_create links for you.
If available, call link_issue for each issue you take on or file, even via CLI; skip issues you only read.
</pull_request_linking>";

/// `buildRuntimeInstructions`. `feedback` is the line about the feedback
/// tool, for a CLI that has it.
pub fn runtime_instructions(policy: &RuntimePolicy, feedback: Option<&str>) -> String {
    let mut text = format!("{RUNTIME_INFO}\n\n{PULL_REQUEST_LINKING}");
    if let Some(feedback) = feedback {
        text.push('\n');
        text.push_str(feedback);
    }
    if let Some(workspace) = &policy.workspace
        && !workspace.folders.is_empty()
    {
        text.push_str("\n\n");
        text.push_str(&workspace_instructions(policy.cwd.as_deref(), workspace));
    }
    text
}

const WORKSPACE_MAX_BYTES: i64 = 3_600;
const FOLDER_NAME_MAX: usize = 64;

/// `buildWorkspaceInstructions`: the folders of a thread with several.
pub fn workspace_instructions(cwd: Option<&str>, workspace: &Workspace) -> String {
    let mut lines = vec![
        "<workspace_folders>".to_owned(),
        "This project spans several folders. Each Git repository has its own history and branches: run Git commands inside the repository you change, and commit each one separately.".to_owned(),
    ];
    lines.extend(cwd.map(|cwd| format!("- Your working directory: {}", folder_path(cwd))));
    let tail = "</workspace_folders>";
    let bytes = |text: &str| i64::try_from(text.len()).unwrap_or(i64::MAX);
    let framing: i64 = lines.iter().map(|line| bytes(line) + 1).sum();
    // Leaves room for the line that counts the folders not shown.
    let mut budget = WORKSPACE_MAX_BYTES - framing - bytes(tail) - 32;
    let mut shown = 0;
    for folder in &workspace.folders {
        let entry = format!(
            "- {} ({}): {}",
            folder_label(&folder.name),
            if folder.is_git_repository {
                "Git repository"
            } else {
                "folder"
            },
            folder_path(&folder.path)
        );
        budget -= bytes(&entry) + 1;
        if budget < 0 {
            break;
        }
        lines.push(entry);
        shown += 1;
    }
    let hidden = workspace.folders.len() - shown;
    if hidden > 0 {
        lines.push(format!("- Not listed: {hidden} more"));
    }
    lines.push(tail.to_owned());
    lines.join("\n")
}

/// Characters that would let a name or a path add a line.
fn breaks_lines(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

fn folder_label(name: &str) -> String {
    let spaced: String = name
        .chars()
        .map(|c| {
            if breaks_lines(c) || matches!(c, '<' | '>' | '`') || js::is_js_whitespace(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let label = spaced
        .split(' ')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if label.is_empty() {
        return "folder".to_owned();
    }
    if label.chars().count() > FOLDER_NAME_MAX {
        let short: String = label.chars().take(FOLDER_NAME_MAX - 1).collect();
        return format!("{short}…");
    }
    label
}

fn folder_path(path: &str) -> String {
    path.chars()
        .map(|c| match c {
            c if breaks_lines(c) => '?',
            '<' => '‹',
            '>' => '›',
            c => c,
        })
        .collect()
}
