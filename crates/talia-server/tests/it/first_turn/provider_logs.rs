//! The provider logs of a whole server: what the agent sent and was sent is in
//! the thread's file, and no secret is in any file under the state folder's
//! `logs`.

use talia_contracts_rpc::ServerUpdateSettingsRpc;

use super::*;
use crate::server::mode;

/// Made up, and put together so that no scanner takes them for real ones.
fn made_up(mark: &str) -> String {
    ["made", "up", mark, "quince"].join("-")
}

/// One that looks like a key, whatever its variable is called.
fn shaped() -> String {
    format!("sk-{}", "madeupquince".repeat(2))
}

/// Every file under `folder`, with its content.
fn files(folder: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).expect("a folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            let content = std::fs::read(&path).expect("a file");
            found.push((path, String::from_utf8_lossy(&content).into_owned()));
        }
    }
    found
}

fn settings(home: &Home) {
    use_fake_claude(home);
    let path = home.state_dir().join("settings.json");
    let written = std::fs::read_to_string(&path).expect("the settings");
    let mut settings = talia_json::parse(&written).expect("JSON");
    settings["providerInstances"]["claudeAgent"]["environment"] = json!([
        {"name": "PLAIN_VALUE", "value": made_up("marked"), "sensitive": true},
    ]);
    std::fs::write(path, talia_json::stringify(&settings)).expect("the settings");
}

#[tokio::test]
async fn what_passed_is_recorded_and_no_secret_is_in_the_logs() {
    let home = Home::new();
    settings(&home);
    let secrets = [
        made_up("inherited"),
        made_up("marked"),
        made_up("header"),
        made_up("variable"),
        shaped(),
    ];
    let mut command = command(&home);
    command
        .env("ACME_API_TOKEN", &secrets[0])
        .env("OTHER_VALUE", &secrets[4]);
    let server = Server::start_as(&home, command).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let patch = json!({"patch": {"mcpServers": {
        "tracker": {"transport": {
            "type": "http", "url": "https://mcp.example",
            "headers": [{"name": "Authorization", "value": secrets[2], "sensitive": true}],
        }},
        "notes": {"transport": {
            "type": "stdio", "command": "notes", "args": [],
            "env": [{"name": "NOTES_KEY", "value": secrets[3], "sensitive": true}],
        }},
    }}});
    let saved = path.client.call::<ServerUpdateSettingsRpc>(patch).await;
    assert!(saved.is_some(), "{}", path.client.report);
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    // A tool prints each variable, and the agent then says each secret, where
    // nothing names it.
    let printed = ["ACME_API_TOKEN", "PLAIN_VALUE", "OTHER_VALUE"];
    for (number, name) in printed.iter().enumerate() {
        let name_of_message = format!("print-{number}");
        let run = path
            .send(&name_of_message, &format!("print env {name}"))
            .await;
        let end = watch.ended(&mut path.client, &run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }
    let all = secrets.join(" and ");
    let run = path.send("say", &format!("repeat {all}")).await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    // The agent had the secrets, so there was something to take out.
    // In the whole of each event: the description cuts them short, and how far
    // in a message's text stands depends on what else the event says.
    let stored = Stored::read(&home);
    let has_it =
        |(_, payload): &(String, Value)| talia_json::stringify(payload).contains(&secrets[0]);
    assert!(stored.events.iter().any(has_it), "{}", stored.describe());

    server.stop().await;

    let logs = home.state_dir().join("logs");
    let written = files(&logs);
    for (file, content) in &written {
        for secret in &secrets {
            let at = content.find(secret.as_str());
            let around = at.map(|at| {
                let start = content[..at].rfind('\n').map_or(0, |found| found + 1);
                content[start..].lines().next().unwrap_or_default()
            });
            assert_eq!(around, None, "{secret} is in {}", file.display());
        }
    }

    let thread = logs.join("provider").join(format!("events.{THREAD}.log"));
    let lines = std::fs::read_to_string(&thread).unwrap_or_else(|error| {
        let names: Vec<_> = written.iter().map(|(file, _)| file).collect();
        panic!("{error}: {names:?}")
    });
    for part in [
        r#"NTIVE: {"provider":"claudeAgent","protocol":"claude-agent-sdk.query""#,
        r#""direction":"outgoing""#,
        r#""direction":"incoming""#,
        "mcp_set_servers",
        "tool_result",
        "<redacted>",
        "ORCH: {",
    ] {
        assert!(lines.contains(part), "no {part} in:\n{lines}");
    }
    assert_eq!(mode(&thread), "600");
    assert_eq!(mode(&logs.join("provider")), "700");
}
