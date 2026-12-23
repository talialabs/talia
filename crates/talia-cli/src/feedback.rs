//! `talia feedback` and `talia feedback list` (`cli/feedback.ts`). Upstream
//! can send a report's outline to T3 Code's telemetry; talia has none, so a
//! report is only ever kept on this machine. Saving one asks the running
//! server through its `t3_feedback`; listing reads the database.

use serde_json::{Map, Value, json};
use talia_kernel::AGENT_FEEDBACK_OFFERED;

use crate::Around;
use crate::failure::Failure;
use crate::server;
use crate::spec::Line;
use crate::thread::{items, print_json, text, with_tools};

/// What the server's `t3_feedback` tells a report of this command by.
const LABEL: &str = "t3 feedback cli";
/// The server hides the tool while the setting is off.
const OFF: &str =
    "Agent feedback is off. Turn it on in talia under Settings > Maintenance, then try again.";

/// A kept report's fields in upstream's order (`FeedbackSubmitResult`).
const FIELDS: &[&str] = &[
    "kind",
    "subject",
    "expected",
    "actual",
    "workaround",
    "userRequested",
    "id",
    "threadId",
    "createdAt",
    "source",
    "sent",
    "note",
    "trace",
];

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    if line.path.get(1) == Some(&"list") {
        return list(line, around);
    }
    let flag = |name: &str| line.get(name).unwrap_or_default().to_owned();
    let arguments = json!({
        "kind": flag("kind"),
        "subject": flag("subject"),
        "expected": flag("expected"),
        "actual": flag("actual"),
        "workaround": flag("workaround"),
    });
    with_tools(around, line.get("base-dir"), LABEL, async |tools| {
        let report = tools.call_if_listed("t3_feedback", arguments).await?;
        let report = report.ok_or_else(|| Failure::new(OFF))?;
        let ordered: Map<String, Value> = FIELDS
            .iter()
            .filter_map(|&name| Some((name.to_owned(), report.get(name)?.clone())))
            .collect();
        print_json(&Value::Object(ordered))
    })
    .await
}

fn list(line: &Line, around: &Around) -> Result<(), Failure> {
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let state = server::options(around, &base_dir).state_dir;
    let unreadable = |error: &dyn std::fmt::Display| {
        let error = error.to_string();
        let first = error.lines().next().unwrap_or_default();
        Failure::new(format!(
            "Could not read this machine's feedback reports: {first}"
        ))
    };
    // The settings first, from the file alone: off never opens the database.
    // While agents are offered nothing the web app hides the setting, and the
    // kept reports are for their person whatever it says.
    if AGENT_FEEDBACK_OFFERED {
        let settings = talia_settings::file_settings(&state.join("settings.json"))
            .map_err(|error| unreadable(&error))?;
        if settings["agentFeedback"]["mode"] == "off" {
            return Err(Failure::new(OFF));
        }
    }
    let database = talia_store::StateDir::new(&state).database();
    let reports = if database.exists() {
        talia_feedback::list(&database).map_err(|error| unreadable(&error))?
    } else {
        Vec::new()
    };
    if line.switch("json") {
        return print_json(&Value::Array(reports));
    }
    for report in &reports {
        crate::print(&shown(report));
    }
    Ok(())
}

/// One report as lines of text.
fn shown(report: &Value) -> String {
    let flag = |name: &str| report[name] == true;
    let subject = text(report, "subject");
    let head = [
        text(report, "createdAt"),
        report["threadId"].as_str().unwrap_or("-"),
        text(report, "kind"),
        if subject.is_empty() { "-" } else { subject },
        if flag("userRequested") {
            "approved"
        } else {
            "unprompted"
        },
        if flag("sent") { "sent" } else { "local" },
    ]
    .join("  ");
    let mut lines = vec![
        head,
        format!("  expected: {}", text(report, "expected")),
        format!("  actual: {}", text(report, "actual")),
    ];
    let workaround = text(report, "workaround");
    if !workaround.is_empty() {
        lines.push(format!("  workaround: {workaround}"));
    }
    let trace = &report["trace"];
    if trace.is_object() {
        let turns = trace["turns"].as_u64().unwrap_or(0);
        let entries = items(trace, "entries").len();
        let written = trace["textTurns"].as_u64().unwrap_or(0);
        lines.push(format!(
            "  trace: outline of {turns} {} ({entries} {}), text of {written}",
            if turns == 1 { "turn" } else { "turns" },
            if entries == 1 { "entry" } else { "entries" },
        ));
    }
    lines.join("\n")
}
