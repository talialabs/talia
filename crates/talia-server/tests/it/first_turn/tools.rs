//! The scripted `claude` uses the server's own tools, and the test does what
//! the web app and the person at it do.

use talia_contracts_rpc::{AssetsCreateUrlRpc, SecretsAnswerRequestRpc};

use super::delegated::said;
use super::worktree::{git, make_repository};
use super::*;

/// What a call of a tool returned, as the agent repeats it.
fn returned(items: &[Value], tool: &str) -> Value {
    let answers = said(items);
    let result =
        { answers.first() }.and_then(|answer| answer.strip_prefix(&format!("{tool} returned: ")));
    let result = result.unwrap_or_else(|| panic!("no result of {tool}: {answers:?}"));
    talia_json::parse(result).expect("JSON")
}

/// The head and the body of what a `GET` of the server's gets.
async fn get(server: &Server, path: &str) -> (String, String) {
    let host = server.origin.strip_prefix("http://").expect("an origin");
    let head = format!("GET {path} HTTP/1.0\r\nHost: {host}\r\n\r\n");
    let mut socket = TcpStream::connect(host).await.expect("it listens");
    socket.write_all(head.as_bytes()).await.expect("it reads");
    let mut answer = Vec::new();
    tokio::time::timeout(PATIENCE, socket.read_to_end(&mut answer))
        .await
        .expect("an answer")
        .expect("bytes");
    let answer = String::from_utf8_lossy(&answer);
    let (head, body) = answer.split_once("\r\n\r\n").expect("a head");
    (head.to_ascii_lowercase(), body.to_owned())
}

#[tokio::test]
async fn a_page_the_agent_shows_is_in_the_timeline_and_can_be_loaded() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    // Taller than 80, the least height the timeline keeps of what was measured.
    let page =
        r#"{"html":"<p>Shown to you</p><hr style='height:200px'>","title":"A page","height":120}"#;
    let call = format!("call html_render {page}");
    let run = path.send("first", &call).await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let result = returned(&watch.items, "html_render");
    let page = result["htmlRender"].clone();
    assert_eq!(page["title"], "A page", "{result}");

    // The web app draws the page from the reference on the tool's item.
    let shown = |item: &Value| find(item, "htmlRender") == Some(&page);
    assert!(watch.items.iter().any(shown), "{}", path.trouble());
    let resource = json!({"_tag": "attachment", "attachmentId": page["attachmentId"],
        "mimeType": "text/html", "disposition": "inline"});
    let url = { path.client }
        .call::<AssetsCreateUrlRpc>(json!({ "resource": resource }))
        .await;
    let url = url.unwrap_or_else(|| panic!("no address: {}", server.log.text()));
    let url = serde_json::to_value(url).expect("JSON");
    let (head, body) = get(&server, url["relativeUrl"].as_str().expect("a path")).await;
    assert!(head.starts_with("http/1.0 200"), "{head}");
    assert!(head.contains("content-type: text/html"), "{head}");
    assert!(head.contains("content-security-policy: sandbox"), "{head}");
    assert!(body.contains("<p>Shown to you</p>"), "{body}");

    let log = server.log.clone();
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

#[tokio::test]
async fn a_secret_the_person_types_reaches_a_file_and_nothing_else() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let call = r#"call request_secret {"label":"A token","reason":"To try it","delivery":"file"}"#;
    let run = path.send("first", call).await;
    let card = |items: &[Value]| {
        let payloads = items.iter().map(|item| &item["event"]["payload"]);
        { payloads.filter(|it| it["type"] == "secret_request" && it["secretStatus"] == "pending") }
            .find_map(|it| it["id"].as_str().map(str::to_owned))
    };
    watch
        .until(&mut path.client, "card", |items| card(items).is_some())
        .await;

    let secret = "typed-into-the-card-7d31";
    let answer = json!({"threadId": THREAD, "turnItemId": card(&watch.items),
        "answer": {"type": "save", "secret": secret}});
    let answered = path.client.call::<SecretsAnswerRequestRpc>(answer).await;
    assert!(answered.is_some(), "{}", path.trouble());
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let result = returned(&watch.items, "request_secret");
    assert_eq!(result["status"], "saved", "{result}");
    let file = result["file"].as_str().expect("a file");
    assert_eq!(std::fs::read_to_string(file).expect("it is there"), secret);

    let log = server.log.clone();
    let items = talia_json::stringify(&Value::Array(watch.items.clone()));
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let stored = Stored::read(&home);
    let events: String = { stored.events.iter() }
        .map(|(_, payload)| talia_json::stringify(payload))
        .collect();
    for (place, text) in [("events", events), ("stream", items), ("log", log.text())] {
        assert!(!text.contains(secret), "the value is in the {place}");
    }
    let problems = stored.problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

#[tokio::test]
async fn a_thread_the_agent_launches_runs_its_first_turn() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let call =
        r#"call t3_thread_launch {"title":"Side work","message":"hello","clientRequestId":"side"}"#;
    let run = path.send("first", call).await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let result = returned(&watch.items, "t3_thread_launch");
    let launched = result["threadId"].as_str().expect("a thread");
    let first = result["runId"].as_str().expect("a run");
    assert_eq!(result["projectId"], PROJECT, "{result}");

    let mut other = Watch::open_thread(&home, &mut path.client, launched).await;
    let end = other.ended(&mut path.client, first).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let log = server.log.clone();
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let stored = Stored::read(&home);
    let made =
        |(kind, payload): &&(String, Value)| kind == "thread.created" && payload["id"] == launched;
    let (_, thread) = stored.events.iter().find(made).expect("the new thread");
    assert_eq!(thread["title"], "Side work");
    assert_eq!(thread["createdBy"], "agent");
    assert_eq!(thread["creationSource"], "mcp");
    let problems = stored.problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// The tool reads the status once more, whatever came of the request, and the
/// project's branch is behind and pulls by itself. That pull waits for the
/// checkout, which the tool must have given back.
#[tokio::test]
async fn a_checkout_that_pulls_does_not_hold_up_an_agents_pull_request() {
    let home = Home::new();
    use_fake_claude(&home);
    let file = home.state_dir().join("settings.json");
    let settings = std::fs::read_to_string(&file).expect("the settings");
    let mut settings = talia_json::parse(&settings).expect("JSON");
    settings["defaultAutoPull"] = json!(true);
    std::fs::write(&file, talia_json::stringify(&settings)).expect("the settings");
    make_repository(&home);
    let (project, remote) = (home.project(), home.path().join("remote.git"));
    let remote = remote.display().to_string();
    git(
        home.path(),
        &["init", "-q", "--bare", "-b", "main", &remote],
    );
    git(&project, &["remote", "add", "origin", &remote]);
    git(&project, &["push", "-q", "-u", "origin", "main"]);
    git(&project, &["remote", "set-head", "origin", "main"]);
    // Somebody else's commit, which the project does not know of yet.
    let other = home.path().join("other").display().to_string();
    git(home.path(), &["clone", "-q", &remote, &other]);
    let commit = ["commit", "-q", "--allow-empty", "-m", "Theirs"];
    let by = ["-c", "user.name=Test", "-c", "user.email=test@localhost"];
    git(Path::new(&other), &[&by[..], &commit[..]].concat());
    git(Path::new(&other), &["push", "-q"]);

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let call = r#"call pull_request_create {"title":"Mine","body":"Why."}"#;
    let run = path.send("first", call).await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    // This remote has no pull requests.
    let answers = said(&watch.items);
    let made = answers.first().expect("an answer");
    assert!(!made.contains("\"url\""), "{made}");

    // The checkout is free for the next turn too.
    let run = path.send("second", "hello").await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    // No pull is made while a run works here. The one the server makes as it
    // starts may come before the project does, and the next one is half a
    // minute later, so this asks as the person's refresh does.
    let cwd = json!({"cwd": project.display().to_string()});
    answer(&mut path.client, "vcs.refreshStatus", cwd).await;
    let theirs = git(Path::new(&other), &["rev-parse", "HEAD"]);
    assert_eq!(git(&project, &["rev-parse", "HEAD"]), theirs);
    drop(path);
    server.stop().await;
}
