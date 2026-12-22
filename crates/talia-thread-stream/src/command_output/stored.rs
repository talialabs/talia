//! The output as a command's row stores it (`persistedCommandOutput` and
//! `commandItemOutput`).

use serde::Deserialize;
use talia_contracts::OrchestrationV2TurnItemCommandExecution as Command;

use super::screen::{TAIL_UNITS, normalize};
use super::unicode::{split_units, units};

/// How much of a stored output is looked at.
const MAX_SOURCE_UNITS: usize = TAIL_UNITS * 4;
/// Only upstream nightlies before 2026-10-08 stored Claude's raw Bash result.
const RAW_BASH_CUTOFF_MILLIS: i64 = 1_791_417_600_000;

/// The frame text of a stored output, and whether it lost its start.
pub(super) fn persisted(output: Option<&str>) -> (String, bool) {
    let Some(output) = output else {
        return (String::new(), false);
    };
    let mut source = output;
    let length = units(output);
    if length > MAX_SOURCE_UNITS {
        source = &output[split_units(output, length - MAX_SOURCE_UNITS).0..];
        // Cut at a newline, so that no escape sequence is split.
        if let Some(newline) = source.find('\n')
            && units(&source[newline + 1..]) >= TAIL_UNITS
        {
            source = &source[newline + 1..];
        }
    }
    let (text, truncated) = normalize(source);
    (text, truncated || source.len() != output.len())
}

#[derive(Deserialize)]
struct BashResult {
    stdout: String,
    stderr: String,
    #[expect(dead_code, reason = "the shape is only taken with it")]
    interrupted: bool,
}

/// The output a command row shows: what is stored, except early Claude rows'
/// raw Bash results.
pub(super) fn shown(command: &Command) -> Option<String> {
    let output = command.output.as_ref()?.as_deref()?;
    let claude = command
        .native_item_ref
        .as_ref()
        .is_some_and(|native| native.driver.as_str() == "claudeAgent");
    let started = command.started_at.unwrap_or(command.updated_at);
    if !claude
        || started.epoch_millis() >= RAW_BASH_CUTOFF_MILLIS
        || !output.trim_start().starts_with("{\"stdout\"")
    {
        return Some(output.to_owned());
    }
    let Ok(result) = serde_json::from_str::<BashResult>(output) else {
        return Some(output.to_owned());
    };
    let kept = |text: String| {
        if text.trim().is_empty() {
            String::new()
        } else {
            text
        }
    };
    let (out, err) = (kept(result.stdout), kept(result.stderr));
    let between = if !out.is_empty() && !err.is_empty() && !out.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    Some(format!("{out}{between}{err}"))
}
