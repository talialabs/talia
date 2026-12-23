//! Plays `upstream/cases/*.json` and expects what upstream's server sent a web
//! app for them.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::fixture::Server;

/// As `record.mjs` shortens them.
fn short(value: &mut Value) {
    match value {
        Value::String(text) if text.encode_utf16().count() > 4_000 => {
            let digest: String = Sha256::digest(text.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let units = text.encode_utf16().count();
            *value = format!("{units} units, sha256 {digest}").into();
        }
        Value::Object(fields) => fields.values_mut().for_each(short),
        Value::Array(values) => values.iter_mut().for_each(short),
        _ => {}
    }
}

/// Which line of output arrives before the news that a hook ended, or that the
/// next one began, differs from run to run, upstream's too: keeps the order of
/// the other events, and the lines of each stream.
fn by_stream(run: &mut Value) {
    let Some(Value::Array(items)) = run.get_mut("items").map(Value::take) else {
        return;
    };
    let mut events = Vec::new();
    let [mut stdout, mut stderr] = [Vec::new(), Vec::new()];
    for item in items {
        match (item["kind"].as_str(), item["stream"].as_str()) {
            (Some("hook_output"), Some("stdout")) => stdout.push(item["text"].clone()),
            (Some("hook_output"), Some("stderr")) => stderr.push(item["text"].clone()),
            _ => events.push(item),
        }
    }
    run["items"] = json!({ "events": events, "stdout": stdout, "stderr": stderr });
}

/// The name of a worktree's folder ends in 16 digits made of where its
/// repository is, which is another temporary folder each time.
fn without_place(text: &str) -> String {
    let mut parts = text.split("$BASE/worktrees/");
    let mut whole = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part.find(char::is_whitespace).unwrap_or(part.len());
        let (path, rest) = part.split_at(end);
        let path = match path.rsplit_once('-') {
            Some((path, digits)) if digits.len() == 16 => format!("{path}-some"),
            _ => path.to_owned(),
        };
        whole.push_str(&format!("$BASE/worktrees/{path}{rest}"));
    }
    whole
}

/// `git worktree list` pads its paths into a column, by one space more or less
/// from one git to another.
fn unpadded(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| match line.split_once("  ") {
            Some((path, rest)) if path.starts_with('$') && !path.contains(' ') => {
                format!("{path} {}", rest.trim_start_matches(' '))
            }
            _ => line.to_owned(),
        })
        .collect()
}

/// Without what differs for good reasons: times and tokens differ each time,
/// the length of git's messages depends on the temporary paths, and causes hold
/// what each server says of its own insides.
fn comparable(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            // Upstream keeps its parser's complaint there; talia sends none.
            if fields
                .get("_tag")
                .is_some_and(|tag| tag == "TextGenerationError")
            {
                fields.remove("cause");
            }
            if fields.get("durationMs").is_some_and(Value::is_number) {
                fields.insert("durationMs".to_owned(), "some".into());
            }
            for (name, value) in fields.iter_mut() {
                let varies = [
                    "generatedAt",
                    "completionToken",
                    "stderrLength",
                    "stdoutLength",
                ];
                if varies.contains(&name.as_str()) || (name == "cause" && !value.is_array()) {
                    *value = "some".into();
                }
                // A fingerprint ends in what git's settings are, and the diff's
                // hash takes them in. On a Mac git notes more of them about a
                // new repository (`core.ignorecase`, `core.precomposeunicode`).
                if cfg!(target_os = "macos") {
                    if name == "diffHash" {
                        *value = "some".into();
                    }
                    if name == "fingerprint"
                        && let Some((content, said)) =
                            value.as_str().and_then(|it| it.rsplit_once('-'))
                        && let Some((_, status)) = said.split_once(':')
                    {
                        *value = format!("{content}:{status}").into();
                    }
                }
                comparable(value);
            }
        }
        Value::Array(values) => values.iter_mut().for_each(comparable),
        // A newer git writes a `%cI` time in UTC with `Z`, an older one with
        // `+00:00`; upstream and talia both pass on what theirs says.
        Value::String(text) => {
            *text = unpadded(&without_place(text));
            let time = text.strip_suffix("+00:00").filter(|time| {
                time.len() == "2026-01-01T00:00:00".len() && time.as_bytes()[10] == b'T'
            });
            if let Some(time) = time {
                *text = format!("{time}Z");
            }
        }
        _ => {}
    }
}

async fn play(name: &str) -> Result<()> {
    let upstream = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream");
    let case = std::fs::read_to_string(upstream.join(format!("cases/{name}.json")))?;
    let expected = std::fs::read_to_string(upstream.join(format!("expected/{name}.json")))?;
    let wants: Value = serde_json::from_str(&case)?;
    let server = Server::scripted(wants["github"] == true, wants["vcs"] == true).await?;
    let case: Value = serde_json::from_str(
        &case
            .replace("$ROOT", &server.root)
            .replace("$BASE", &server.base),
    )?;
    let mut expected: Vec<Value> = serde_json::from_str(&expected)?;
    for line in case["setup"].as_array().context("setup")? {
        server.sh(line.as_str().context("a line")?)?;
    }
    let steps = case["steps"].as_array().context("steps")?;
    ensure!(steps.len() == expected.len(), "record {name} again");

    let mut variables: Vec<(String, String)> = Vec::new();
    let mut differences = Vec::new();
    for (index, (written, expected)) in steps.iter().zip(&mut expected).enumerate() {
        let mut step = written.to_string();
        for (variable, value) in &variables {
            if written["var"].as_str() != Some(variable.as_str()) {
                step = step.replace(variable, value);
            }
        }
        let step: Value = serde_json::from_str(&step)?;
        let text = |key: &str| step[key].as_str();
        let actual = if let Some(variable) = text("var") {
            let printed = server.sh(text("sh").context("a line")?)?;
            variables.retain(|(known, _)| known != variable);
            variables.push((variable.to_owned(), printed.trim().to_owned()));
            Value::Null
        } else if let Some(line) = text("sh") {
            server.sh(line)?;
            Value::Null
        } else if let Some(line) = text("show") {
            server.sh(line)?.into()
        } else if let Some(patch) = step.get("set") {
            server.set(patch)?;
            Value::Null
        } else if let Some(payload) = step.get("run") {
            server.run(payload.clone()).await
        } else if let Some(thread) = text("thread") {
            let project = text("project").context("a thread has a project")?;
            let worktree = text("worktree");
            server.thread(thread, project, worktree).await?;
            Value::Null
        } else if let Some(project) = text("project") {
            let folder = text("folder").context("a project has a folder")?;
            let tracked = step.get("tracked").cloned().unwrap_or_else(|| json!([]));
            server.project(project, folder, &tracked).await?;
            Value::Null
        } else {
            let method = text("call").context("a step is one of the kinds")?;
            let exit = server.call(method, step["payload"].clone()).await;
            if let Some(save) = step["save"].as_object() {
                for (variable, field) in save {
                    let value = &exit["value"][field.as_str().context("a field")?];
                    let value = value
                        .as_str()
                        .with_context(|| format!("step {index}: {exit}"))?;
                    variables.retain(|(known, _)| known != variable);
                    variables.push((variable.clone(), value.to_owned()));
                }
            }
            exit
        };
        let mut actual: Value = serde_json::from_str(
            &actual
                .to_string()
                .replace(&server.root, "$ROOT")
                .replace(&server.base, "$BASE"),
        )?;
        short(&mut actual);
        comparable(&mut actual);
        comparable(expected);
        by_stream(&mut actual);
        by_stream(expected);
        if actual != *expected {
            differences.push(format!(
                "step {index} {}\n  upstream: {expected}\n  talia:    {actual}",
                written
            ));
        }
    }
    ensure!(
        differences.is_empty(),
        "{} of {} steps differ:\n{}",
        differences.len(),
        steps.len(),
        differences.join("\n")
    );
    Ok(())
}

macro_rules! cases {
    ($($name:ident),*) => {$(
        #[tokio::test(flavor = "multi_thread")]
        async fn $name() -> Result<()> {
            play(stringify!($name)).await
        }
    )*};
}

cases!(changes, limits, states, conversions, workspaces);
cases!(commit, branches, push, hooks, merges, requests, writing);
cases!(pulls, pulls_signed_out);
cases!(
    pr_names,
    pr_local,
    pr_worktree,
    pr_reuse,
    pr_signed_out,
    pr_no_gh
);

#[tokio::test(flavor = "multi_thread")]
async fn reading_leaves_no_trace() -> Result<()> {
    let server = Server::new().await?;
    server.sh(
        "git init -q repo && cd repo && echo a > a && git add -A && git commit -qm Start \
         && echo b >> a && echo u > u && touch -t 202001010000 .git/index",
    )?;
    server.project("p", "repo", &json!([])).await?;
    // `add --intent-to-add` stores the empty blob, as it does upstream.
    let state = "cd repo && git hash-object .git/index && { stat -c %Y .git/index 2>/dev/null \
                 || stat -f %m .git/index; } && git --no-optional-locks status \
                 --porcelain && find .git -type f ! -path '*/e6/9de29*' | sort && ls $TMPDIR";
    let before = server.sh(state)?;
    let cwd = format!("{}/repo", server.root);
    let exit = server
        .call("review.getDiffPreview", json!({ "cwd": cwd }))
        .await;
    ensure!(exit["_tag"] == "Success", "{exit}");
    let diff = exit["value"]["sources"][0]["diff"]
        .as_str()
        .unwrap_or_default();
    ensure!(diff.contains("+u"), "{diff}");
    let after = server.sh(state)?;
    ensure!(before == after, "{before}\nbecame\n{after}");
    Ok(())
}
