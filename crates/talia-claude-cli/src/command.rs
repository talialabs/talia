//! The command line and environment the SDK 0.3.321 starts `claude` with.

use std::ffi::OsString;
use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::error::Error;
use crate::options::{Env, Options, Settings, Thinking, Tools, process_env};

/// The SDK version the wire behaviour follows.
pub const SDK_VERSION: &str = "0.3.321";

/// What to start, before any process-group wrapper.
#[derive(Clone, PartialEq, Eq)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
    pub env: Env,
    pub cwd: Option<PathBuf>,
}

/// The variables are shown by name only: some of them are secrets.
impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Command")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("env", &self.env.keys().collect::<Vec<_>>())
            .field("cwd", &self.cwd)
            .finish()
    }
}

/// File name endings the SDK runs through `node`.
const SCRIPT_EXTENSIONS: [&str; 5] = [".js", ".mjs", ".tsx", ".ts", ".jsx"];

/// Whether the path is a script rather than a native program.
pub fn is_script(path: &str) -> bool {
    SCRIPT_EXTENSIONS.iter().any(|ext| path.ends_with(ext))
}

/// Builds the command the SDK would start for these options.
pub fn build_command(options: &Options) -> Result<Command, Error> {
    validate(options)?;
    let args = build_args(options);
    let (program, args) = if is_script(&options.executable) {
        let mut full = options.executable_args.clone();
        full.push(options.executable.clone());
        full.extend(args);
        ("node".to_owned(), full)
    } else {
        let mut full = options.executable_args.clone();
        full.extend(args);
        (options.executable.clone(), full)
    };
    Ok(Command {
        program,
        args,
        env: build_env(options.env.as_ref()),
        cwd: options.cwd.clone(),
    })
}

fn validate(options: &Options) -> Result<(), Error> {
    let invalid = |message: &str| Err(Error::Options(message.to_owned()));
    if options.executable.is_empty() {
        return invalid("No Claude executable was given.");
    }
    if options.can_use_tool.is_some() && options.permission_prompt_tool_name.is_some() {
        return invalid(
            "canUseTool callback cannot be used with permissionPromptToolName. Please use one or the other.",
        );
    }
    if options.fallback_model.is_some() && options.fallback_model == options.model {
        return invalid(
            "Fallback model cannot be the same as the main model. Please specify a different model for fallbackModel option.",
        );
    }
    if options
        .supported_dialog_kinds
        .as_ref()
        .is_some_and(|k| !k.is_empty())
        && options.on_user_dialog.is_none()
    {
        return invalid(
            "supportedDialogKinds requires an onUserDialog callback -- declaring dialog kinds without a handler would park dialogs nothing can answer. Provide onUserDialog, or omit supportedDialogKinds.",
        );
    }
    Ok(())
}

/// `--name=value`, for an option that is set and not empty.
fn push_joined(args: &mut Vec<String>, name: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|v| !v.is_empty()) {
        args.push(format!("{name}={value}"));
    }
}

/// `--name value`; a value that looks like a flag is joined with `=`.
fn push_pair(args: &mut Vec<String>, name: &str, value: &str) {
    if value.len() > 1 && value.starts_with('-') {
        args.push(format!("{name}={value}"));
    } else {
        args.push(name.to_owned());
        args.push(value.to_owned());
    }
}

fn build_args(options: &Options) -> Vec<String> {
    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
    ]
    .map(str::to_owned)
    .to_vec();
    let flag = |args: &mut Vec<String>, name: &str| args.push(name.to_owned());

    let thinking = options.thinking.clone().or_else(|| {
        options.max_thinking_tokens.map(|tokens| match tokens {
            0 => Thinking::Disabled,
            tokens => Thinking::Enabled {
                budget_tokens: Some(tokens),
                display: None,
            },
        })
    });
    if let Some(thinking) = thinking {
        let display = match &thinking {
            Thinking::Adaptive { display } => {
                flag(&mut args, "--thinking=adaptive");
                display.clone()
            }
            Thinking::Enabled {
                budget_tokens,
                display,
            } => {
                match budget_tokens {
                    Some(tokens) => args.push(format!("--max-thinking-tokens={tokens}")),
                    None => flag(&mut args, "--thinking=adaptive"),
                }
                display.clone()
            }
            Thinking::Disabled => {
                flag(&mut args, "--thinking=disabled");
                None
            }
        };
        push_joined(&mut args, "--thinking-display", display.as_deref());
    }
    push_joined(&mut args, "--effort", options.effort.as_deref());
    if let Some(turns) = options.max_turns.filter(|turns| *turns > 0) {
        args.push(format!("--max-turns={turns}"));
    }
    if let Some(budget) = options.max_budget_usd {
        args.push(format!(
            "--max-budget-usd={}",
            talia_json::stringify(&Value::from(budget))
        ));
    }
    if let Some(total) = options.task_budget {
        args.push(format!("--task-budget={total}"));
    }
    push_joined(&mut args, "--model", options.model.as_deref());
    push_joined(&mut args, "--agent", options.agent.as_deref());
    if !options.betas.is_empty() {
        args.push(format!("--betas={}", options.betas.join(",")));
    }
    if let Some(schema) = &options.json_schema {
        args.push(format!("--json-schema={}", talia_json::stringify(schema)));
    }
    if options.debug_file.as_deref().is_some_and(|f| !f.is_empty()) {
        push_joined(&mut args, "--debug-file", options.debug_file.as_deref());
    } else if options.debug {
        flag(&mut args, "--debug");
    }
    if options.can_use_tool.is_some() {
        flag(&mut args, "--permission-prompt-tool=stdio");
    } else {
        push_joined(
            &mut args,
            "--permission-prompt-tool",
            options.permission_prompt_tool_name.as_deref(),
        );
    }
    if options.continue_conversation {
        flag(&mut args, "--continue");
    }
    push_joined(&mut args, "--resume", options.resume.as_deref());
    if !options.allowed_tools.is_empty() {
        args.push(format!(
            "--allowedTools={}",
            options.allowed_tools.join(",")
        ));
    }
    if !options.disallowed_tools.is_empty() {
        args.push(format!(
            "--disallowedTools={}",
            options.disallowed_tools.join(",")
        ));
    }
    match &options.tools {
        Some(Tools::List(tools)) => args.push(format!("--tools={}", tools.join(","))),
        Some(Tools::Preset) => flag(&mut args, "--tools=default"),
        None => {}
    }
    if !options.mcp_servers.is_empty() {
        let servers: Map<String, Value> = options.mcp_servers.iter().cloned().collect();
        let config = serde_json::json!({ "mcpServers": servers });
        push_pair(&mut args, "--mcp-config", &talia_json::stringify(&config));
    }
    if let Some(sources) = &options.setting_sources {
        args.push(format!("--setting-sources={}", sources.join(",")));
    }
    if options.strict_mcp_config {
        flag(&mut args, "--strict-mcp-config");
    }
    if let Some(mode) = options.permission_mode {
        args.push(format!("--permission-mode={}", mode.as_str()));
    }
    if options.allow_dangerously_skip_permissions {
        flag(&mut args, "--allow-dangerously-skip-permissions");
    }
    push_joined(
        &mut args,
        "--fallback-model",
        options.fallback_model.as_deref(),
    );
    if options.include_hook_events {
        flag(&mut args, "--include-hook-events");
    }
    if options.include_partial_messages {
        flag(&mut args, "--include-partial-messages");
    }
    for directory in &options.additional_directories {
        args.push(format!("--add-dir={directory}"));
    }
    for plugin in &options.plugins {
        let name = if plugin.skip_mcp_discovery {
            "--plugin-dir-no-mcp"
        } else {
            "--plugin-dir"
        };
        args.push(format!("{name}={}", plugin.path));
    }
    if options.fork_session {
        flag(&mut args, "--fork-session");
    }
    push_joined(
        &mut args,
        "--resume-session-at",
        options.resume_session_at.as_deref(),
    );
    push_joined(&mut args, "--session-id", options.session_id.as_deref());
    if options.persist_session == Some(false) {
        flag(&mut args, "--no-session-persistence");
    }

    // `extraArgs` is a JavaScript object: a repeated key keeps its first place
    // and takes the last value, and `settings` is one of the keys.
    let mut extra: Vec<(String, Option<String>)> = Vec::new();
    let settings = options.settings.as_ref().and_then(|settings| {
        let text = match settings {
            Settings::Path(path) => path.clone(),
            Settings::Inline(value) => talia_json::stringify(value),
        };
        (!text.is_empty()).then_some(("settings".to_owned(), Some(text)))
    });
    for (key, value) in options.extra_args.iter().cloned().chain(settings) {
        match extra.iter_mut().find(|(existing, _)| *existing == key) {
            Some(entry) => entry.1 = value,
            None => extra.push((key, value)),
        }
    }
    for (key, value) in extra {
        match value {
            None => args.push(format!("--{key}")),
            Some(value) => push_pair(&mut args, &format!("--{key}"), &value),
        }
    }
    args
}

/// Variables the SDK removes when the caller gave no environment of its own.
const SDK_OWNED: [&str; 3] = [
    "CLAUDE_CODE_QUESTION_EXTENDED",
    "CLAUDE_CODE_QUESTION_OPTIONAL_DESCRIPTIONS",
    "CLAUDE_CODE_AGENT_PROGRESS_SUMMARIES",
];

fn build_env(given: Option<&Env>) -> Env {
    let mut env = given.cloned().unwrap_or_else(process_env);
    let key = |name: &str| OsString::from(name);
    let set_if_empty = |env: &mut Env, name: &str, value: &str| {
        if env.get(&key(name)).is_none_or(|v| v.is_empty()) {
            env.insert(key(name), value.into());
        }
    };
    set_if_empty(&mut env, "CLAUDE_CODE_ENTRYPOINT", "sdk-ts");
    set_if_empty(&mut env, "CLAUDE_AGENT_SDK_VERSION", SDK_VERSION);
    let has_any_case = |env: &Env, name: &str| {
        env.keys()
            .any(|k| k.to_string_lossy().eq_ignore_ascii_case(name))
    };
    if !has_any_case(&env, "CLAUDE_CODE_SDK_READS_SESSION_STATE") {
        env.insert(key("CLAUDE_CODE_SDK_READS_SESSION_STATE"), "1".into());
    }
    if given.is_none() {
        env.retain(|name, _| {
            let name = name.to_string_lossy();
            !SDK_OWNED
                .iter()
                .any(|owned| name.eq_ignore_ascii_case(owned))
        });
    }
    env.remove(&key("NODE_OPTIONS"));
    let debug = env
        .get(&key("DEBUG_CLAUDE_AGENT_SDK"))
        .is_some_and(|v| is_truthy(&v.to_string_lossy()));
    if debug {
        env.insert(key("DEBUG"), "1".into());
    } else {
        env.remove(&key("DEBUG"));
    }
    env
}

fn is_truthy(value: &str) -> bool {
    matches!(value.to_lowercase().trim(), "1" | "true" | "yes" | "on")
}
