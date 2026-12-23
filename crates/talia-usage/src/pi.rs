//! What one line of a Pi session used (`provider-pi/src/server/usage.ts`), and
//! where Pi keeps its sessions.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_claude::launch;
use talia_prims::{DateTimeUtc, js};

use crate::records::{Names, Provider, Record, Speed, Totals};

/// The arguments of Pi whose next word is their value, not one of ours.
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

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a positive number, cut off as Math.trunc does"
)]
fn count(value: &Value) -> u64 {
    value
        .as_f64()
        .filter(|number| *number > 0.0)
        .map_or(0, |number| number as u64)
}

fn name<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|text| !text.is_empty())
}

pub(crate) fn parse(
    line: &[u8],
    session: &mut Arc<str>,
    names: &mut Names,
    records: &mut Vec<Record>,
) {
    let Ok(entry) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let kind = entry["type"].as_str().unwrap_or_default();
    if kind == "session" {
        if let Some(id) = name(&entry, "id") {
            *session = names.of(id);
        }
        return;
    }
    let (Some(id), Some(timestamp)) = (name(&entry, "id"), entry["timestamp"].as_str()) else {
        return;
    };
    // Where the usage is, and who it is the usage of.
    let (source, attributed) = match kind {
        "message" => {
            let message = &entry["message"];
            match message["role"].as_str() {
                Some("assistant") => (message, true),
                Some("toolResult") => (message, false),
                _ => return,
            }
        }
        "usage" => (&entry, true),
        "compaction" | "branch_summary" => (&entry, false),
        _ => return,
    };
    let usage = &source["usage"];
    let Some(at) = DateTimeUtc::parse(timestamp).filter(|_| usage.is_object()) else {
        return;
    };
    let (model, priced_as) = if attributed {
        let (Some(maker), Some(model)) = (name(source, "provider"), name(source, "model")) else {
            return;
        };
        let rate = name(source, "responseModel").unwrap_or(model);
        (format!("{maker}/{rate}"), Some(names.of(rate)))
    } else {
        ("Tools/summaries".to_owned(), None)
    };
    let output = count(&usage["output"]);
    let created = count(&usage["cacheWrite"]);
    let totals = Totals {
        input: count(&usage["input"]),
        cached: count(&usage["cacheRead"]),
        created,
        created_1h: created.min(count(&usage["cacheWrite1h"])),
        output,
        reasoning: output.min(count(&usage["reasoning"])),
    };
    // Pi writes zero where it knows no price.
    let cost = usage["cost"]["total"].as_f64().filter(|cost| *cost > 0.0);
    if totals.all() == 0 && cost.is_none() {
        return;
    }
    records.push(Record {
        provider: Provider::Pi,
        at: at.millis(),
        key: Some(json!(["pi", id, timestamp, model]).to_string().into()),
        model: names.of(&model),
        priced_as,
        session: Arc::clone(session),
        totals,
        cost,
        speed: Speed::Standard,
        calls: 0,
        unresolved: None,
    });
}

/// `piLaunchSessionDir`
pub(crate) fn launch_session_dir(launch_args: &str) -> Option<String> {
    // Space at the edges goes, unless it is escaped.
    let mut text = launch_args.trim_start_matches(js::is_js_whitespace);
    while let Some(last) = text
        .chars()
        .next_back()
        .filter(|c| js::is_js_whitespace(*c))
    {
        let before = &text[..text.len() - last.len_utf8()];
        if before.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1 {
            break;
        }
        text = before;
    }
    let mut args = launch::tokenize(text).into_iter();
    let mut folder = None;
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--session-dir=") {
            folder = Some(value.to_owned());
        } else if WITH_VALUES.contains(&arg.as_str()) {
            let value = args.next();
            if arg == "--session-dir" {
                folder = value;
            }
        }
    }
    folder.filter(|folder| !folder.is_empty())
}

/// The folders of an instance's sessions: the one T3 Code's launches name, and
/// Pi's own, where the sessions from a terminal are.
pub(crate) fn folders(
    launch_args: &str,
    env: &BTreeMap<OsString, OsString>,
    host_home: &Path,
) -> Vec<PathBuf> {
    let var = |name: &str| {
        let value = env.get(OsStr::new(name)).and_then(|value| value.to_str());
        value.filter(|value| !value.is_empty())
    };
    let home = var("HOME").map_or_else(|| host_home.to_owned(), PathBuf::from);
    let expand = |path: &str| PathBuf::from(launch::expand_home(path, &home));
    let launched = launch_session_dir(launch_args)
        .map(|folder| expand(&folder))
        .filter(|folder| folder.is_absolute());
    let own = var("PI_CODING_AGENT_SESSION_DIR").map_or_else(
        || {
            let agent = var("PI_CODING_AGENT_DIR").map_or_else(|| home.join(".pi/agent"), expand);
            let settings = std::fs::read_to_string(agent.join("settings.json")).unwrap_or_default();
            let settings = serde_json::from_str::<Value>(&settings).unwrap_or_default();
            // A relative folder follows each launch's own.
            let set = settings["sessionDir"]
                .as_str()
                .filter(|dir| !dir.is_empty());
            let set = set.map(expand).filter(|folder| folder.is_absolute());
            set.unwrap_or_else(|| agent.join("sessions"))
        },
        expand,
    );
    launched.into_iter().chain([own]).collect()
}
