//! `talia_import` through the whole server: a talia in use beside a T3 Code, an
//! agent with full access that asks for the import, the card on the web page,
//! and everything in the list of threads once the person says yes. The home is
//! one that the released app made (`talia-import`, `tests/versions`).

use std::path::Path;

use serde_json::{Value, json};
use talia_contracts_rpc::OrchestrationSubscribeShellRpc;

use super::delegated::{records, said};
use super::restarts::stored_until;
use super::{Steps, Stored, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

const RELEASE: &str = "0.1.17";
/// A made-up key.
const IN_CLEAR: &str = "made-up-key-in-clear";

/// The other app as `RELEASE` left it, and what it said it had.
fn other_app(home: &Home) -> Value {
    let homes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../talia-import/tests/versions/homes");
    let packed = std::fs::File::open(homes.join(format!("{RELEASE}.tar.zst"))).expect("a home");
    let plain = zstd::Decoder::new(packed).expect("zstd");
    let to = home.path().join("home/.t3");
    std::fs::create_dir_all(&to).expect("a folder");
    tar::Archive::new(plain).unpack(to).expect("a tar");
    let said = std::fs::read(homes.join(format!("{RELEASE}.json"))).expect("what it said");
    serde_json::from_slice(&said).expect("JSON")
}

/// What the files with secrets of the other app hold.
fn other_secrets(home: &Home) -> Vec<Vec<u8>> {
    let folder = home.path().join("home/.t3/userdata/secrets");
    let files = std::fs::read_dir(folder).expect("the secrets").flatten();
    files
        .map(|file| std::fs::read(file.path()).expect("a secret"))
        .collect()
}

/// Has the agent import, answers the card with `decision`, and returns the
/// card's words and what the agent read.
async fn import(
    path: &mut Steps<'_>,
    watch: &mut Watch<'_>,
    name: &str,
    decision: &str,
) -> (String, String) {
    let prompt = r#"call asking talia_import {"action":"import"}"#;
    let run = path.send(name, prompt).await;
    let open = |stored: &Stored| {
        let mut requests = records(stored, &["runtime-request.updated"]);
        requests.retain(|request| request["status"] == "pending");
        requests.pop()
    };
    // Not that of an earlier question, which the person declined.
    let card = |stored: &Stored| {
        let asked = open(stored)?["id"].take();
        let mut items = records(stored, &["turn-item.updated"]);
        items.retain(|item| item["type"] == "approval_request" && item["requestId"] == asked);
        items.pop()
    };
    let asked = |stored: &Stored| card(stored).is_some();
    let stored = stored_until(path, watch, "question", asked).await;
    let request = open(&stored).expect("a request");
    let card = card(&stored).expect("a card").to_string();
    path.dispatch(json!({
        "type": "runtime-request.respond", "commandId": format!("command-answer-{name}"),
        "threadId": THREAD, "requestId": request["id"], "decision": decision,
        "createdBy": "user", "creationSource": "web",
    }))
    .await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "completed");
    let answers = said(&watch.items);
    let answer = { answers.iter().rev() }.find_map(|it| it.strip_prefix("talia_import returned: "));
    let answer = answer.unwrap_or_else(|| panic!("{}", path.trouble()));
    (card, answer.to_owned())
}

/// The copies of the database that imports made, and the threads there are.
fn kept(home: &Home) -> (usize, i64) {
    let state = home.state_dir();
    let copies = std::fs::read_dir(&state).expect("the state").flatten();
    let copies = copies.filter(|entry| {
        let name = entry.file_name();
        name.to_string_lossy().contains(".before-import-")
    });
    let database = talia_store::rusqlite::Connection::open(state.join("statev2.sqlite"));
    let count = "SELECT count(*) FROM orchestration_v2_projection_threads";
    let threads = database.and_then(|it| it.query_row(count, [], |row| row.get(0)));
    (copies.count(), threads.expect("a count"))
}

/// The place of a made-up API key in the other app's settings, and the name of
/// its secret.
const KEY: &str = "providerInstances.claude_work.environment.WORK_API_KEY";

/// Gives the account of the other app the API key `key`, as that app saves it.
fn save_key(home: &Home, key: &str) -> String {
    let state = home.path().join("home/.t3/userdata");
    let path = state.join("settings.json");
    let text = std::fs::read(&path).expect("the settings");
    let mut settings: Value = serde_json::from_slice(&text).expect("JSON");
    let account = &mut settings["providerInstances"]["claude_work"]["environment"];
    let variable = json!({"name": "WORK_API_KEY", "value": "", "sensitive": true,
        "valueRedacted": true});
    account.as_array_mut().expect("variables").push(variable);
    std::fs::write(&path, talia_json::stringify(&settings)).expect("the settings");
    let [instance, variable] = ["claude_work", "WORK_API_KEY"].map(|name| {
        use base64::Engine as _;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(name)
    });
    let name = format!("secrets/provider-env-{instance}-{variable}.bin");
    std::fs::write(state.join(&name), key).expect("a secret");
    name
}

/// "Also copy API keys" is a call of the app. It counts for one import of one
/// thread, and what the person says yes to names it.
#[tokio::test]
async fn api_keys_come_once_the_person_let_them() {
    let home = Home::new();
    use_fake_claude(&home);
    other_app(&home);
    let name = save_key(&home, "made-up-key");
    let key = || std::fs::read_to_string(home.state_dir().join(&name)).ok();
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    // Off until then. What came is told, and what has to be entered.
    let (card, imported) = import(&mut path, &mut watch, "one", "accept").await;
    assert!(
        card.contains("Keys and sign-ins do not come, unless"),
        "{card}"
    );
    assert!(imported.contains(KEY), "{imported}");
    assert_eq!(key(), None);

    let mut rounds = 0;
    // What is ticked for the thread of another import is nothing to this one.
    // Nor is one that was taken back since.
    for (thread, allows) in [
        ("thread:another", true),
        (THREAD, true),
        (THREAD, false),
        (THREAD, true),
    ] {
        let allow = json!({ "threadId": thread, "allow": allows });
        let asked = path.client.request("appImport.allowKeys", allow.clone());
        let asked = asked.await;
        assert_eq!(path.client.next(&asked).await["exit"]["value"], allow);
        rounds += 1;
        let name = format!("ask-{rounds}");
        let (card, declined) = import(&mut path, &mut watch, &name, "decline").await;
        let comes = card.contains(&format!(
            "API keys come too, as you chose: up to 1 ({KEY})."
        ));
        assert_eq!(comes, thread == THREAD && allows, "{card}");
        assert!(declined.contains("Nothing was imported"), "{declined}");
        assert_eq!(key(), None);
    }
    // The same thread asks again: the card says it again.
    let (card, imported) = import(&mut path, &mut watch, "three", "accept").await;
    assert!(card.contains("API keys come too"), "{card}");
    assert_eq!(key().as_deref(), Some("made-up-key"));
    assert!(imported.contains("API keys that came."), "{imported}");
    assert!(!imported.contains("made-up-key"), "{imported}");
    let settings = std::fs::read_to_string(home.state_dir().join("settings.json"));
    assert!(!settings.expect("the settings").contains("made-up-key"));

    // The next one needs a new word.
    let (card, _) = import(&mut path, &mut watch, "four", "decline").await;
    assert!(
        card.contains("Keys and sign-ins do not come, unless"),
        "{card}"
    );
    // It is for a thread, or for none.
    for wrong in [json!({"allow": true}), json!({ "threadId": THREAD })] {
        let wrong = path.client.request("appImport.allowKeys", wrong).await;
        let wrong = path.client.next(&wrong).await;
        assert_eq!(wrong["exit"]["_tag"], "Failure", "{wrong}");
    }

    drop(watch);
    drop(path);
    server.stop().await;
}

#[tokio::test]
async fn an_agent_imports_the_other_app_once_the_person_agrees() {
    let home = Home::new();
    use_fake_claude(&home);
    let made = other_app(&home);
    // Here every project is pulled, and that must not begin for those that the
    // other app pulls or works in.
    let path = home.state_dir().join("settings.json");
    let settings = || -> Value {
        let text = std::fs::read(&path).expect("the settings");
        serde_json::from_slice(&text).expect("JSON")
    };
    let mut pulling = settings();
    pulling["defaultAutoPull"] = true.into();
    std::fs::write(&path, talia_json::stringify(&pulling)).expect("the settings");
    // There a key is in clear, as nobody marked it as a secret.
    let theirs = home.path().join("home/.t3/userdata/settings.json");
    let text = std::fs::read(&theirs).expect("the settings");
    let mut open: Value = serde_json::from_slice(&text).expect("JSON");
    let account = &mut open["providerInstances"]["claude_work"]["environment"];
    let key = json!({"name": "WORK_API_KEY", "value": IN_CLEAR, "sensitive": false});
    account.as_array_mut().expect("variables").push(key);
    // Another as other agents write one.
    let pasted = json!({"command": "pasted", "env": {"PASTED_TOKEN": IN_CLEAR}});
    open["mcpServers"]["pasted"] = pasted;
    std::fs::write(&theirs, talia_json::stringify(&open)).expect("the settings");
    // An import that ended with an earlier server left its copy.
    let left = home.state_dir().with_file_name("userdata.merging-earlier");
    std::fs::create_dir_all(&left).expect("a folder");
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    // It has full access, and is asked all the same.
    path.create_project_and_thread().await;
    let config = path.client.request("server.getConfig", json!({})).await;
    let config = path.client.next(&config).await["exit"]["value"].take();
    assert_eq!(config["environment"]["capabilities"]["appImport"], true);
    let whole = json!({"requestCompletionMarker": true});
    let shell = path.client.open::<OrchestrationSubscribeShellRpc>(whole);
    let shell = shell.await;
    let (shell, _) = shell.expect("the thread list");
    let mut watch = Watch::open(&home, &mut path.client).await;
    assert_eq!(kept(&home), (0, 1));

    let (card, declined) = import(&mut path, &mut watch, "one", "decline").await;
    let threads = made["threads"].as_array().expect("threads");
    let words = format!("{} threads", threads.len());
    assert!(card.contains("Import from T3 Code"), "{card}");
    assert!(card.contains(&words), "{card}");
    let keys = "Keys and sign-ins do not come, unless one is written into";
    assert!(card.contains(keys), "{card}");
    assert!(declined.contains("Nothing was imported"), "{declined}");
    assert_eq!(kept(&home), (0, 1));
    assert!(!left.exists());

    let (_, imported) = import(&mut path, &mut watch, "two", "accept").await;
    let imported = talia_json::parse(&imported).expect("the result");
    assert_eq!(imported["status"], "imported", "{imported}");
    assert_eq!(imported["allOfItIsHere"], true, "{imported}");
    let report = imported["report"].as_str().expect("a report");
    assert!(report.contains(&words), "{report}");
    assert!(report.contains("Left to do for a person:"), "{report}");
    let (copies, there) = kept(&home);
    assert_eq!(copies, 1);
    assert!(there > threads.len() as i64, "{there}");
    assert!(report.contains("\"Automatically pull\""), "{report}");
    let settings = settings();
    for project in ["made-shop", "made-notes"] {
        let own = &settings["projectSettingsOverrides"][project];
        assert_eq!(own["defaultAutoPull"], false, "{settings}");
    }
    // The entry of an account came, its key did not, and the report says so.
    let account = &settings["providerInstances"]["claude_work"];
    assert_eq!(account["displayName"], "Work", "{settings}");
    assert!(report.contains("claude_work"), "{report}");
    for named in [
        "providerInstances.claude_work.environment.WORK_API_KEY",
        "mcpServers.pasted.env.PASTED_TOKEN",
    ] {
        assert!(report.contains(named), "{report}");
    }
    let secrets = other_secrets(&home);
    assert!(secrets.len() > 2, "{secrets:?}");
    let base = home.state_dir().with_file_name("");
    let mut folders = vec![base];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("a folder").flatten() {
            let path = entry.path();
            if entry.file_type().expect("a kind").is_dir() {
                folders.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                assert!(!secrets.contains(&bytes), "{} came", path.display());
                let has_it = bytes
                    .windows(IN_CLEAR.len())
                    .any(|it| it == IN_CLEAR.as_bytes());
                assert!(!has_it, "the key in clear is in {}", path.display());
            }
        }
    }

    // The person sees them without reloading, with their projects. What is
    // archived has a list of its own.
    let mut seen = String::new();
    let mut missing: Vec<&str> = { threads.iter() }
        .filter(|thread| thread["archived"] == false)
        .chain(made["projects"].as_array().expect("projects"))
        .map(|one| one["id"].as_str().expect("an id"))
        .collect();
    while !missing.is_empty() {
        let next = tokio::time::timeout(crate::server::PATIENCE, path.client.next(&shell)).await;
        let next = next.unwrap_or_else(|_| panic!("{missing:?} never came: {seen}"));
        let next = next.to_string();
        missing.retain(|id| !next.contains(&format!("\"{id}\"")));
        seen.push_str(&next);
    }

    drop(watch);
    drop(path);
    server.stop().await;
}
