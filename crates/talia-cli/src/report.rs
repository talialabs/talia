//! `talia report`, `talia report list` and `talia report agents`: faults in
//! talia itself, kept in a folder (`talia-reports`). They need no server, so a
//! server that does not start can be reported too. Nothing is sent.

use serde_json::{Map, Value};
use talia_prims::DateTimeUtc;
use talia_reports::{Circumstances, Draft, FiledBy, Folder, Refusal};

use crate::Around;
use crate::failure::Failure;
use crate::server;
use crate::spec::Line;
use crate::thread::print_json;

pub(crate) fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let folder = Folder::of(&server::options(around, &base_dir).state_dir);
    match line.path.get(1).copied() {
        Some("list") => list(line, &folder),
        Some("agents") => agents(line, &folder),
        _ => file(line, around, &folder),
    }
}

fn file(line: &Line, around: &Around, folder: &Folder) -> Result<(), Failure> {
    let flag = |name: &str| line.get(name).unwrap_or_default().to_owned();
    let draft = Draft {
        kind: flag("kind"),
        place: flag("place"),
        subject: line.get("subject").map(str::to_owned),
        expected: flag("expected"),
        actual: flag("actual"),
        steps: flag("steps"),
    };
    // Where it is run says what the user works on.
    let folder_name = around.cwd.file_name().map(|name| name.to_string_lossy());
    let private = [Some(around.cwd.to_string_lossy()), folder_name];
    let filed_by = Circumstances {
        id: around.env.uuids.v7().to_string(),
        now: DateTimeUtc::now(&*around.env.clock),
        filed_by: FiledBy::Person,
        version: talia_reports::running(),
        system: talia_reports::system(),
        agent: None,
        private: private.into_iter().flatten().map(String::from).collect(),
    };
    let answer = folder.file(&draft, &filed_by).map_err(refused)?;
    crate::print(&format!("{}\n", folder.path().display()));
    print_json(&answer)
}

fn refused(refusal: Refusal) -> Failure {
    Failure::new(refusal.to_string())
}

fn unreadable(error: &std::io::Error) -> Failure {
    Failure::new(format!("Could not use the folder of reports: {error}"))
}

fn agents(line: &Line, folder: &Folder) -> Result<(), Failure> {
    if let Some(set) = line.get("set") {
        let on = set == "on";
        folder.offer_to_agents(on).map_err(|it| unreadable(&it))?;
    }
    crate::print(match folder.offered_to_agents() {
        true => {
            "On: agents have the tool report_app_fault. An agent that already runs may see it only in a new session."
        }
        false => "Off: agents are not told of reports.",
    });
    Ok(())
}

fn list(line: &Line, folder: &Folder) -> Result<(), Failure> {
    let listed = folder.list().map_err(|error| unreadable(&error))?;
    if listed.unreadable > 0 {
        let count = listed.unreadable;
        crate::complain(&format!("{count} files in the folder are no reports."));
    }
    if line.switch("json") {
        let reports = listed.reports.into_iter().map(Value::Object).collect();
        return print_json(&Value::Array(reports));
    }
    for report in &listed.reports {
        crate::print(&shown(report));
    }
    Ok(())
}

/// One report as lines of text.
fn shown(report: &Map<String, Value>) -> String {
    let text = |key: &str| report.get(key).and_then(Value::as_str).unwrap_or("-");
    let seen = report.get("seen").and_then(Value::as_u64).unwrap_or(1);
    let head = [
        text("createdAt"),
        text("kind"),
        text("place"),
        text("subject"),
        text("state"),
    ];
    let mut lines = vec![
        format!("{}  seen {seen}", head.join("  ")),
        format!("  expected: {}", text("expected")),
        format!("  actual: {}", text("actual")),
    ];
    if !matches!(text("steps"), "" | "-") {
        lines.push(format!("  steps: {}", text("steps")));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_shown_as_lines() {
        let report = serde_json::json!({
            "createdAt": "2026-01-01T00:00:00.000Z", "kind": "bug", "place": "server",
            "subject": null, "state": "open", "seen": 2, "expected": "It starts.",
            "actual": "It ends.", "steps": "",
        });
        let Value::Object(report) = report else {
            panic!("an object");
        };
        assert_eq!(
            shown(&report),
            "2026-01-01T00:00:00.000Z  bug  server  -  open  seen 2\n  expected: It starts.\n  actual: It ends."
        );
    }

    #[test]
    fn a_report_can_name_every_command() {
        fn walk(spec: &'static crate::spec::Spec, before: &str) {
            let path = format!("{before} {}", spec.name);
            assert!(
                talia_reports::is_subject(path.trim()),
                "data/commands.txt lacks{path}"
            );
            spec.commands.iter().for_each(|it| walk(it, &path));
        }
        crate::commands::top().for_each(|spec| walk(spec, ""));
    }
}
