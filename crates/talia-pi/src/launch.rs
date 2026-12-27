//! What `pi` is started with (`mcpInjection.ts`): the user's launch arguments,
//! the arguments of the RPC mode, and the extension this server loads into
//! every Pi.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

use talia_claude::launch::tokenize;
use talia_claude::old_names::renamed_rules;
use talia_contracts::strings::trim_unescaped_cli_arg_edges;
use talia_provider::{McpCapability, McpSession};

use crate::extension;

pub type Env = BTreeMap<OsString, OsString>;

const EXTENSION_FILE: &str = "pi-t3-mcp-extension.ts";

const MCP_URL: &str = "T3_MCP_URL";
const MCP_BEARER: &str = "T3_MCP_BEARER_TOKEN";
const MCP_BROWSER_TOOLS: &str = "T3_MCP_BROWSER_TOOLS";
const RUNTIME_MODE: &str = "T3_PI_RUNTIME_MODE";
const EXTENSION_PATH: &str = "T3_PI_MCP_EXTENSION_PATH";

const RESERVED: [&str; 17] = [
    "--continue",
    "-c",
    "--export",
    "--fork",
    "--help",
    "-h",
    "--list-models",
    "--mode",
    "--no-session",
    "--print",
    "-p",
    "--resume",
    "-r",
    "--session",
    "--session-id",
    "--version",
    "-v",
];

const WITH_VALUES: [&str; 21] = [
    "--api-key",
    "--append-system-prompt",
    "--exclude-tools",
    "-xt",
    "--extension",
    "-e",
    "--model",
    "--models",
    "--name",
    "-n",
    "--prompt-template",
    "--provider",
    "--session-dir",
    "--skill",
    "--system-prompt",
    "--theme",
    "--thinking",
    "--tools",
    "-t",
    "--tui-mode",
    "--use-theme",
];

const WITHOUT_VALUES: [&str; 20] = [
    "--approve",
    "-a",
    "--no-approve",
    "-na",
    "--no-builtin-tools",
    "-nbt",
    "--no-context-files",
    "-nc",
    "--no-extensions",
    "-ne",
    "--no-mcp",
    "--no-prompt-templates",
    "-np",
    "--no-skills",
    "-ns",
    "--no-themes",
    "--no-tools",
    "-nt",
    "--offline",
    "--verbose",
];

/// `resolvePiLaunchArgs`. The error is the message the user sees.
pub fn resolve_launch_args(launch_args: &str) -> Result<Vec<String>, String> {
    // Pi treats equals-form tokens as extension flags; split only known built-ins.
    let args: Vec<String> = tokenize(trim_unescaped_cli_arg_edges(launch_args))
        .into_iter()
        .flat_map(|arg| match arg.find('=') {
            Some(at) if at > 0 && WITH_VALUES.contains(&&arg[..at]) => {
                vec![arg[..at].to_owned(), arg[at + 1..].to_owned()]
            }
            _ => vec![arg],
        })
        .collect();
    let (mut has_provider, mut has_model) = (false, false);
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let reserved = RESERVED.iter().find(|reserved| {
            arg == **reserved
                || (reserved.starts_with("--")
                    && arg
                        .strip_prefix(**reserved)
                        .is_some_and(|rest| rest.starts_with('=')))
        });
        if let Some(reserved) = reserved {
            return Err(format!(
                "Pi launch argument '{reserved}' is controlled by T3 Code and cannot be overridden."
            ));
        }
        if arg == "--" {
            return Err("Pi launch arguments cannot include positional prompts.".to_owned());
        }
        if WITH_VALUES.contains(&arg) {
            if args.get(index + 1).is_none() {
                return Err(format!("Pi launch argument '{arg}' requires a value."));
            }
            has_provider |= arg == "--provider";
            has_model |= arg == "--model";
            index += 2;
            continue;
        }
        if WITHOUT_VALUES.contains(&arg) || (arg.starts_with("--") && arg.contains('=')) {
            index += 1;
            continue;
        }
        if arg.starts_with("--") {
            // Arbitrary extension flags may consume one following non-flag token.
            let takes = args
                .get(index + 1)
                .is_some_and(|next| !next.starts_with('-') && !next.starts_with('@'));
            index += if takes { 2 } else { 1 };
            continue;
        }
        if arg.starts_with('-') {
            return Err(format!(
                "Pi launch argument '{arg}' is not supported by T3 Code."
            ));
        }
        return Err(format!(
            "Pi launch arguments cannot include positional prompt '{arg}'."
        ));
    }
    if has_provider && !has_model {
        return Err("Pi launch argument '--provider' requires '--model'.".to_owned());
    }
    Ok(args)
}

/// What a `pi --mode rpc` is started for.
#[derive(Default)]
pub struct Launch<'a> {
    pub launch_args: &'a [String],
    /// `None`: no extension of this server is loaded.
    pub extension: Option<&'a Path>,
    pub mcp: Option<&'a McpSession>,
    pub session_path: Option<&'a str>,
    /// No session file is written.
    pub ephemeral: bool,
    /// Stopped as soon as it answered, so it must not renew an expired token.
    pub short_lived: bool,
    pub disable_extensions: bool,
    pub disable_tools: bool,
    pub runtime_mode: Option<&'a str>,
}

fn normalized(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_owned()
}

fn without_extensions(args: &[String]) -> Vec<String> {
    let mut kept = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--extension" || arg == "-e" {
            args.next();
        } else if !arg.starts_with("--extension=") && !arg.starts_with("-e=") {
            kept.push(arg.clone());
        }
    }
    kept
}

/// The tools that the person gives or takes in the launch arguments: talia's
/// by the names they had stand there by the new ones too. Pi has a name of its
/// own for the server they had, and `*` for what is left open, as Claude does.
fn rename_selected_tools(args: &mut [String]) {
    let renamed = |list: &str| {
        let mut tools: Vec<String> = list.split(',').map(str::to_owned).collect();
        let named = tools.clone();
        for tool in &named {
            let old = tool.trim().replacen("mcp__t3_code__", "mcp__t3-code__", 1);
            tools.extend(renamed_rules(&old));
        }
        tools.join(",")
    };
    let mut is_list = false;
    for arg in args {
        let selects = |name: &str| ["--tools", "-t", "--exclude-tools", "-xt"].contains(&name);
        if std::mem::replace(&mut is_list, selects(arg)) {
            is_list = false;
            *arg = renamed(arg);
        } else if let Some((name, list)) = arg.split_once('=')
            && selects(name)
        {
            *arg = format!("{name}={}", renamed(list));
        }
    }
}

fn without_tool_selection(args: Vec<String>) -> Vec<String> {
    let mut kept = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--tools" | "-t" | "--exclude-tools" | "-xt" => {
                args.next();
            }
            "--no-tools" | "-nt" | "--no-builtin-tools" | "-nbt" => {}
            other
                if ["--tools=", "-t=", "--exclude-tools=", "-xt="]
                    .iter()
                    .any(|prefix| other.starts_with(prefix)) => {}
            _ => kept.push(arg),
        }
    }
    kept
}

/// `buildPiRpcLaunch`: the arguments and the environment.
pub fn build(launch: &Launch<'_>, environment: &Env) -> (Vec<String>, Env) {
    let extension = launch
        .extension
        .filter(|_| !launch.disable_extensions)
        .map(|path| path.to_string_lossy().into_owned());
    let mcp = launch.mcp.filter(|_| extension.is_some());
    let mut own = if launch.disable_extensions {
        without_extensions(launch.launch_args)
    } else {
        launch.launch_args.to_vec()
    };
    if launch.disable_tools {
        own = without_tool_selection(own);
    }
    rename_selected_tools(&mut own);
    let mut args = vec!["--mode".to_owned(), "rpc".to_owned()];
    if launch.ephemeral {
        args.push("--no-session".to_owned());
    } else if let Some(path) = launch.session_path {
        args.extend(["--session".to_owned(), path.to_owned()]);
    }
    let offline = launch.short_lived && !own.iter().any(|arg| arg == "--offline");
    args.append(&mut own);
    if offline {
        args.push("--offline".to_owned());
    }
    // Restrictions must follow launch args so user flags cannot re-enable
    // unattended tools or extensions.
    if launch.disable_extensions {
        args.push("--no-extensions".to_owned());
    }
    if launch.disable_tools {
        args.push("--no-tools".to_owned());
    }
    if let Some(extension) = &extension {
        let wanted = normalized(extension);
        let named = args.windows(2).any(|pair| {
            (pair[0] == "--extension" || pair[0] == "-e") && normalized(&pair[1]) == wanted
        });
        if !named {
            args.extend(["--extension".to_owned(), extension.clone()]);
        }
    }
    let mut env = environment.clone();
    // The credentials belong to this session; inherited ones are dropped.
    for name in [MCP_URL, MCP_BEARER, MCP_BROWSER_TOOLS, EXTENSION_PATH] {
        env.remove(OsStr::new(name));
    }
    let mut set = |name: &str, value: &str| {
        env.insert(name.into(), value.into());
    };
    if let Some(extension) = &extension {
        set(EXTENSION_PATH, extension);
        match launch.runtime_mode {
            Some("auto") => set(RUNTIME_MODE, "approval-required"),
            Some(mode) => set(RUNTIME_MODE, mode),
            None => {}
        }
    }
    if let Some(session) = mcp {
        set(MCP_URL, &session.endpoint);
        let browser = session.capabilities.contains(&McpCapability::Preview);
        set(MCP_BROWSER_TOOLS, if browser { "1" } else { "0" });
        let header = session.authorization.reveal();
        set(MCP_BEARER, header.strip_prefix("Bearer ").unwrap_or(header));
    }
    (args, env)
}

/// Writes the extension into `dir` unless it is there already. Blocking.
pub fn materialize_extension(dir: &Path, unique: &str) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let destination = dir.join(EXTENSION_FILE);
    if std::fs::read_to_string(&destination).is_ok_and(|held| held == extension::source()) {
        return Ok(destination);
    }
    // Several launches read the file: none may see half of it.
    let staging = dir.join(format!("{EXTENSION_FILE}.{unique}"));
    std::fs::write(&staging, extension::source())?;
    std::fs::rename(&staging, &destination)?;
    Ok(destination)
}
