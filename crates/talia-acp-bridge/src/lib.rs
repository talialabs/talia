//! `talia acp-mcp-bridge` and `talia acp-mcp-call`: how an agent that takes no
//! MCP over HTTP reaches this server's tools
//! (`apps/server/src/mcp/AcpMcpStdioBridge.ts`).
//!
//! The endpoint and the session's bearer come from the environment, which the
//! server sets for the agent, never from the command line. Nothing is logged,
//! and the bearer goes to the endpoint only.

pub mod call;
pub mod http;
pub mod relay;

use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::process::ExitCode;

/// The command an agent starts as a stdio MCP server.
pub const BRIDGE: &str = "acp-mcp-bridge";
/// The command an agent runs in its terminal to call one tool.
pub const CALL: &str = "acp-mcp-call";

pub const ENDPOINT: &str = "T3_ACP_MCP_ENDPOINT";
pub const AUTHORIZATION: &str = "T3_ACP_MCP_AUTHORIZATION";
pub const TOOL_EXPOSURE: &str = "T3_ACP_MCP_TOOL_EXPOSURE";

/// Whether the program was run as one of the two.
#[must_use]
pub fn is_command(command: &OsStr) -> bool {
    command == BRIDGE || command == CALL
}

fn set(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Runs `command` with the process's own environment and standard streams.
#[must_use]
pub fn run(command: &OsStr, args: impl Iterator<Item = OsString>) -> ExitCode {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let (endpoint, authorization) = (set(ENDPOINT), set(AUTHORIZATION));
    let code = if command == BRIDGE {
        let (Some(endpoint), Some(authorization)) = (endpoint, authorization) else {
            eprintln!("{BRIDGE} requires {ENDPOINT} and {AUTHORIZATION}.");
            return ExitCode::from(2);
        };
        let exposure = set(TOOL_EXPOSURE);
        let options = relay::Options::new(&endpoint, &authorization, exposure.as_deref());
        match options {
            Ok(options) => {
                let input = tokio::io::BufReader::new(tokio::io::stdin());
                runtime.block_on(relay::run(options, input, tokio::io::stdout()));
                0
            }
            Err(error) => {
                eprintln!("{BRIDGE}: {error}");
                2
            }
        }
    } else {
        let args: Vec<String> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
        let call = call::run(endpoint, authorization, args, tokio::io::stdin());
        let outcome = runtime.block_on(call);
        // The reader may have closed its end; the code says how it went.
        let _ = std::io::stdout().write_all(outcome.stdout.as_bytes());
        let _ = std::io::stderr().write_all(outcome.stderr.as_bytes());
        outcome.code
    };
    // A read of standard input that nobody will answer must not hold the exit.
    runtime.shutdown_background();
    ExitCode::from(code)
}
