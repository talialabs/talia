//! What `agy` may read through its client: the cases of upstream's
//! `AntigravityAdapter.test.ts` under "client file system" and "workspace
//! changes".

use std::os::unix::fs::symlink;
use std::path::Path;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Heard, Session, soon};
use talia_provider::{StartTurn, Workspace};

use crate::session::{agy, flavor, opening, turn};

fn write(path: &Path, bytes: &[u8]) -> String {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.display().to_string()
}

/// What `agy` is answered when it asks for a file.
async fn read(agent: &Agent, path: &str, extra: Value) -> Result<String, (i64, String)> {
    let mut params = json!({ "sessionId": "native-1", "path": path });
    for (key, value) in extra.as_object().into_iter().flatten() {
        params[key] = value.clone();
    }
    let answer = soon("the file", agent.ask(0, "fs/read_text_file", params)).await;
    match answer.get("error") {
        None => Ok(answer["result"]["content"].as_str().unwrap().to_owned()),
        Some(error) => Err((
            error["code"].as_i64().unwrap(),
            error["message"].as_str().unwrap().to_owned(),
        )),
    }
}

fn outside(path: &str) -> (i64, String) {
    (
        -32602,
        format!("Path '{path}' is outside the session workspace."),
    )
}

/// A turn that may work in `cwd` and in the folders added to it.
async fn begin(
    session: &mut Session,
    text: &str,
    cwd: &Path,
    added: &[&Path],
) -> (StartTurn, Heard) {
    let mut next = turn(session, text, "antigravity-default");
    next.runtime_policy.cwd = Some(cwd.display().to_string());
    next.runtime_policy.workspace = (!added.is_empty()).then(|| Workspace {
        folders: Vec::new(),
        extra_roots: added
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
        nested_roots: Vec::new(),
    });
    let prompt = session.start(next.clone()).await;
    (next, prompt)
}

async fn session_in(agent: &Agent, profile: &Path, cwd: &Path) -> Session {
    let mut input = opening(None);
    input.runtime_policy.cwd = Some(cwd.display().to_string());
    Session::open(agent, flavor(profile), input).await.unwrap()
}

#[tokio::test]
async fn reads_are_served_from_the_workspace_and_its_attachments_only() {
    let profile = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let secret = write(&elsewhere.path().join("secret.txt"), b"secret");
    // The profile's folder is where the test's flavor keeps attachments.
    let attachment = write(&profile.path().join("pasted.txt"), b"pasted");
    let inside = write(&workspace.path().join("src/inside.ts"), b"inside");
    let agent = Agent::new(agy());
    let mut session = session_in(&agent, profile.path(), workspace.path()).await;
    let _turn = begin(&mut session, "go", workspace.path(), &[]).await;
    let asked = |path: String, extra: Value| {
        let agent = agent.clone();
        async move { read(&agent, &path, extra).await }
    };
    let whole = |path: &str| asked(path.to_owned(), json!({}));

    assert_eq!(whole(&attachment).await, Ok("pasted".to_owned()));
    write(
        &workspace.path().join("src/inside.ts"),
        "\u{feff}first\né中🙂\nlast".as_bytes(),
    );
    let second = asked(inside.clone(), json!({"line": 2, "limit": 1})).await;
    assert_eq!(second, Ok("é中🙂".to_owned()));
    write(&workspace.path().join("src/inside.ts"), b"inside");

    let image = write(&workspace.path().join("image.png"), b"\x89PNG\r\n\x1a\n");
    let data = write(&workspace.path().join("data.bin"), b"a\0b");
    for binary in [image, data] {
        assert_eq!(whole(&binary).await.map_err(|error| error.0), Err(-32602));
    }
    assert!(whole(&secret).await.is_err());
    let link = workspace.path().join("linked-secret.txt");
    symlink(&secret, &link).unwrap();
    assert!(whole(&link.display().to_string()).await.is_err());
    let link = workspace.path().join("inside-link.ts");
    symlink(&inside, &link).unwrap();
    let linked = whole(&link.display().to_string()).await;
    assert_eq!(linked, Ok("inside".to_owned()));
    assert_eq!(whole("src/inside.ts").await, Ok("inside".to_owned()));
    let dots = write(&workspace.path().join("..notes.txt"), b"dotdot");
    assert_eq!(whole(&dots).await, Ok("dotdot".to_owned()));
    let up = format!(
        "../{}/secret.txt",
        elsewhere.path().file_name().unwrap().display()
    );
    assert!(whole(&up).await.is_err());
}

#[tokio::test]
async fn reads_follow_the_folders_of_the_turn_in_progress() {
    let folder = tempfile::tempdir().unwrap();
    let profile = folder.path().join("profile");
    std::fs::create_dir(&profile).unwrap();
    let with = |name: &str| {
        let note = folder.path().join(name).join("note.txt");
        let file = write(&note, format!("from {name}").as_bytes());
        (folder.path().join(name), file)
    };
    let (primary, primary_file) = with("primary");
    let (added, added_file) = with("added");
    let (replacement, replacement_file) = with("replacement");
    let (target, target_file) = with("link-target");
    let (_, unrelated_file) = with("unrelated");
    let linked = folder.path().join("linked");
    symlink(&target, &linked).unwrap();
    let escape = added.join("escape.txt");
    symlink(&unrelated_file, &escape).unwrap();
    let escape = escape.display().to_string();
    let via_link = linked.join("note.txt").display().to_string();

    let agent = Agent::new(agy());
    let mut session = session_in(&agent, &profile, &primary).await;
    let (_, prompt) = begin(&mut session, "go", &primary, &[&added, &linked]).await;
    let whole = |path: &str| {
        let (agent, path) = (agent.clone(), path.to_owned());
        async move { read(&agent, &path, json!({})).await }
    };
    assert_eq!(whole(&added_file).await, Ok("from added".to_owned()));
    for path in [&via_link, &target_file] {
        assert_eq!(whole(path).await, Ok("from link-target".to_owned()));
    }
    for denied in [&escape, &unrelated_file, &replacement_file] {
        assert_eq!(whole(denied).await, Err(outside(denied)));
    }
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;

    let (_, prompt) = begin(&mut session, "switch", &primary, &[&replacement]).await;
    let got = whole(&replacement_file).await;
    assert_eq!(got, Ok("from replacement".to_owned()));
    for denied in [&added_file, &via_link, &target_file] {
        assert_eq!(whole(denied).await, Err(outside(denied)));
    }
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    session.terminal().await;

    let _turn = begin(&mut session, "clear", &primary, &[]).await;
    let got = whole(&replacement_file).await;
    assert_eq!(got, Err(outside(&replacement_file)));
    assert_eq!(whole(&primary_file).await, Ok("from primary".to_owned()));
}
