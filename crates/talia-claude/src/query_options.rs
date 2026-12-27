//! The options a CLI is started with: `makeClaudeQueryOptions`
//! (`ClaudeAdapter.ts:2691-2939`).

use serde_json::{Map, Value, json};
use talia_claude_cli::{
    Env, Options, PermissionMode, Plugin, Settings, SystemPrompt, Thinking, Tools,
};
use talia_provider::RuntimePolicy;

use crate::catalog::Selection;
use crate::instructions::runtime_instructions;
use crate::launch;
use crate::mcp::Mcp;
use crate::old_names::Carried;
use crate::policy::QueryPolicy;
use crate::settings::ClaudeSettings;

pub struct Input<'a> {
    pub settings: &'a ClaudeSettings,
    pub selection: &'a Selection,
    pub policy: &'a QueryPolicy,
    pub runtime: &'a RuntimePolicy,
    pub native_thread_id: &'a str,
    pub title: &'a str,
    pub resume: bool,
    pub resume_session_at: Option<String>,
    pub attachments_dir: &'a str,
    /// The `--settings` launch argument, as [`crate::settings::sdk_settings`]
    /// leaves it.
    pub launch_settings: Option<Map<String, Value>>,
    pub append_file: Option<String>,
    pub mcp: Option<&'a Mcp>,
    /// What the person's settings say of talia's tools by their old names.
    pub carried: &'a Carried,
    /// The agent of this session called tools by their old names.
    pub knows_old_names: bool,
    /// The setting for feedback to the server's makers.
    pub agent_feedback: Option<&'a str>,
    pub tool_search_override: bool,
    pub prompt_suggestions: bool,
    pub env: Env,
}

/// The handlers are the caller's to add.
pub fn build(input: Input<'_>) -> Options {
    // They can lift every limit, and load tools and rules.
    let only_reads = input.runtime.only_reads();
    let launch_args = match only_reads {
        true => "",
        false => &input.settings.launch_args,
    };
    let mut extra = launch::flags(launch_args);
    extra.shift_remove("add-dir");
    extra.shift_remove("settings");
    extra.shift_remove("append-system-prompt-file");
    let plugin_dir = extra.shift_remove("plugin-dir");
    let launch_mode = extra.shift_remove("permission-mode").flatten();
    let skips_permissions = extra
        .shift_remove("dangerously-skip-permissions")
        .is_some_and(|value| value.is_none_or(|value| value == "true"));
    let inline_append = extra.shift_remove("append-system-prompt").flatten();

    let thinking_off = input.selection.settings.get("alwaysThinkingEnabled") == Some(&json!(false));
    let display = extra.get("thinking-display");
    let summaries = !thinking_off && display != Some(&Some("omitted".to_owned()));
    if summaries && display.is_none() {
        extra.insert("thinking-display".into(), Some("summarized".into()));
    }
    // Claude itself reports the missing path.
    if plugin_dir == Some(None) {
        extra.insert("plugin-dir".into(), None);
    }

    let permission_mode = match &launch_mode {
        Some(mode) => mode_named(mode),
        None if skips_permissions => Some(PermissionMode::BypassPermissions),
        None => Some(input.policy.permission_mode),
    };
    let mut extra_args: Vec<_> = extra.into_iter().collect();
    // A mode this version does not know goes through for Claude to judge.
    if let (None, Some(mode)) = (permission_mode, launch_mode) {
        extra_args.push(("permission-mode".to_owned(), Some(mode)));
    }

    let append = [
        input.append_file.map(|text| match text.strip_suffix('\n') {
            Some(text) => text.strip_suffix('\r').unwrap_or(text).to_owned(),
            None => text,
        }),
        inline_append,
    ];
    let feedback = input.agent_feedback.filter(|_| input.mcp.is_some());
    let feedback = feedback.and_then(crate::mcp::feedback_line);
    let mut instructions = runtime_instructions(input.runtime, feedback.as_deref());
    if let Some(mcp) = input.mcp {
        instructions.push_str(&mcp.instructions());
        if input.knows_old_names {
            instructions.push_str(&format!("\n{}\n", talia_agent_names::OLD_NAMES_NOTE));
        }
    }
    let mut prompt = vec![instructions];
    prompt.extend(append.into_iter().flatten().filter(|text| !text.is_empty()));

    let mut directories: Vec<String> = input.runtime.cwd.iter().cloned().collect();
    if let Some(workspace) = &input.runtime.workspace {
        directories.extend(workspace.extra_roots.iter().cloned());
    }
    directories.push(input.attachments_dir.to_owned());
    directories.extend(launch::directories(launch_args));

    let native = input.native_thread_id.to_owned();
    let settings = settings_option(
        input.settings,
        input.selection,
        match input.mcp {
            Some(mcp) => {
                let mut settings = mcp.over(input.launch_settings).unwrap_or_default();
                input.carried.into_settings(&mut settings);
                Some(settings)
            }
            None => input.launch_settings,
        },
        input.tool_search_override,
        summaries,
    );
    let mut allowed_tools = input.policy.allowed_tools.clone().unwrap_or_default();
    if let Some(mcp) = input.mcp {
        allowed_tools.extend(mcp.allowed_tools.iter().cloned());
    }
    Options {
        cwd: input.runtime.cwd.as_ref().map(Into::into),
        env: Some(input.env),
        model: Some(input.selection.api_model_id.clone()),
        title: Some(input.title.to_owned()),
        tools: Some(match &input.policy.tools {
            Some(tools) => Tools::List(tools.clone()),
            None => Tools::Preset,
        }),
        permission_mode,
        include_partial_messages: true,
        prompt_suggestions: Some(input.prompt_suggestions),
        effort: input.selection.effort.clone(),
        session_id: (!input.resume).then(|| native.clone()),
        resume: input.resume.then_some(native),
        resume_session_at: input.resume_session_at,
        allowed_tools,
        allow_dangerously_skip_permissions: input.policy.allow_dangerously_skip_permissions,
        thinking: summaries.then(|| Thinking::Adaptive {
            display: Some("summarized".into()),
        }),
        settings: settings.map(|settings| Settings::Inline(Value::Object(settings))),
        supported_dialog_kinds: Some(vec!["resume_return".into()]),
        system_prompt: SystemPrompt::Preset {
            append: Some(prompt.join("\n\n")),
            exclude_dynamic_sections: None,
        },
        plugins: launch::plugin_directories(launch_args)
            .into_iter()
            .map(|path| Plugin {
                path,
                skip_mcp_discovery: false,
            })
            .collect(),
        additional_directories: directories,
        extra_args,
        // The user's rules, hooks and MCP servers stay out.
        setting_sources: only_reads.then(Vec::new),
        strict_mcp_config: only_reads,
        ..Options::new(input.settings.binary_path.clone())
    }
}

fn mode_named(mode: &str) -> Option<PermissionMode> {
    serde_json::from_value(mode.into()).ok()
}

/// The `--settings` value, merged from the weakest source to the strongest.
fn settings_option(
    own: &ClaudeSettings,
    selection: &Selection,
    launch: Option<Map<String, Value>>,
    tool_search_override: bool,
    summaries: bool,
) -> Option<Map<String, Value>> {
    let window = Some(own.auto_compact_window.as_str()).filter(|window| !window.is_empty());
    let mut settings = match launch {
        None if selection.settings.is_empty()
            && window.is_none()
            && !tool_search_override
            && selection.pinned_alias.is_none()
            && !summaries =>
        {
            return None;
        }
        launch => launch.unwrap_or_default(),
    };
    settings.extend(selection.settings.clone());
    if let Some(window) = window {
        let tokens = window.parse::<u64>().map_or(Value::Null, Value::from);
        settings.insert("autoCompactWindow".into(), tokens);
    }
    if tool_search_override || selection.pinned_alias.is_some() || window.is_some() {
        let mut env = match settings.get("env") {
            Some(Value::Object(env)) => env.clone(),
            _ => Map::new(),
        };
        if let Some(alias) = &selection.pinned_alias {
            // Claude Code would read a bare alias as its own model.
            let name = format!("ANTHROPIC_DEFAULT_{}_MODEL", alias.to_uppercase());
            env.insert(name, alias.as_str().into());
        }
        if let Some(window) = window {
            env.insert("CLAUDE_CODE_AUTO_COMPACT_WINDOW".into(), window.into());
        }
        if tool_search_override {
            env.insert("ENABLE_TOOL_SEARCH".into(), "true".into());
        }
        settings.insert("env".into(), Value::Object(env));
    }
    if summaries {
        settings.insert("showThinkingSummaries".into(), true.into());
    }
    Some(settings)
}
