//! Rows that were tried with scripted answers only, against real talia servers.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::device_settings_clouds::{Kind, has_key};
use talia_native_client::usage::iso;
use talia_native_testing::{Home, Server, ask};

use crate::issues::{GitHub, script};
use crate::server::{has_answer, now, until};
use crate::{FRAME, enter, settle};

/// A git repository with one remote, so that two servers' projects of it are one.
fn repository(home: &Home) {
    let folder = home.path().join("project");
    let git = |arguments: &[&str]| {
        let done = Command::new("git")
            .args([
                "-c",
                "user.name=Keeper",
                "-c",
                "user.email=keeper@example.test",
            ])
            .args(arguments)
            .current_dir(&folder)
            .env("HOME", home.path().join("home"))
            .output()
            .expect("git runs");
        assert!(done.status.success(), "{arguments:?}");
    };
    git(&["init", "--initial-branch=main"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://example.invalid/harbour/lighthouse.git",
    ]);
    std::fs::write(folder.join("README.md"), "A lamp.\n").expect("a file");
    git(&["add", "."]);
    git(&["commit", "--message=The lamp"]);
}

fn set(home: &Home, key: &str, value: Value) {
    let path = home.path().join("base/userdata/settings.json");
    let kept = std::fs::read_to_string(&path).expect("the settings");
    let mut settings: Value = serde_json::from_str(&kept).expect("JSON");
    settings[key] = value;
    std::fs::write(path, settings.to_string()).expect("the settings");
}

fn app(home: &Home) -> Runtime<App> {
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

fn paired(runtime: &mut Runtime<App>, link: &str) {
    runtime.click("link");
    enter(runtime, link);
    until(runtime, "pairing", |runtime| runtime.state.main().is_some());
}

#[test]
fn a_new_thread_goes_to_the_other_real_server_by_its_load() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (here, there) = (Home::new(), Home::new());
    set(&here, "environmentName", "Desk".into());
    set(&there, "environmentName", "Tower".into());
    repository(&here);
    repository(&there);
    let (desk, tower, links, desk_id) = tokio.block_on(async {
        let desk = Server::start(&here, 0).await;
        let tower = Server::start(&there, 0).await;
        let mut links = Vec::new();
        let mut desk_id = String::new();
        for (server, home) in [(&desk, &here), (&tower, &there)] {
            let session = server.pair().await;
            server.create_project(home, &session).await;
            server.create_thread(&session, "one", "First thread").await;
            if desk_id.is_empty() {
                let config = ask(&session, "server.getConfig", &json!({})).await;
                let id = &config["environment"]["environmentId"];
                desk_id = id.as_str().expect("an id").to_owned();
            }
            // What the choice is made of, as the server says it.
            let figures = ask(&session, "server.getHostResources", &json!({})).await;
            for key in [
                "sampledAt",
                "cpuUtilization",
                "cpuCount",
                "availableMemoryBytes",
                "totalMemoryBytes",
            ] {
                assert!(figures[key].is_number(), "{key}: {figures}");
            }
            links.push(server.new_pairing_url(&session).await);
        }
        (desk, tower, links, desk_id)
    });
    let mut runtime = app(&here);
    paired(&mut runtime, &links[0]);
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    paired(&mut runtime, &links[1]);
    until(&mut runtime, "both lists", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.environment == "Tower" && main.thread().is_some())
    });
    // Show the Desk, and keep it out of the choice: the thread has to leave it.
    runtime.update(|app, tx| {
        app.set_balancing(true);
        app.set_load_preference(&desk_id, 0);
        app.switch_machine(&desk_id, tx);
    });
    until(&mut runtime, "the Desk", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.environment == "Desk" && main.thread().is_some())
    });
    let threads = |runtime: &mut Runtime<App>| {
        let desk = runtime.state.screen_of_mut(&desk_id).expect("the Desk");
        desk.view.shell.threads.len()
    };
    assert_eq!(threads(&mut runtime), 1);

    // The servers report this machine's real load. A busy one (95%) is given no thread, and
    // then the app has to say so: either is held, whatever the load.
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    let moved = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.environment == "Tower" && main.new_draft().is_some())
    };
    until(&mut runtime, "a choice", |runtime| {
        let facts = runtime.state.spread_facts();
        moved(runtime) || facts.is_some_and(|one| one.needs && !one.pending && !one.failed)
    });
    let chosen = moved(&runtime);
    runtime.frame(FRAME);
    runtime.click("composer");
    enter(&mut runtime, "Is the lamp on?");
    if chosen {
        until(&mut runtime, "its answer", |runtime| {
            has_answer(runtime, "You said: Is the lamp on?")
        });
        let main = runtime.state.main().expect("the screen");
        assert_eq!(main.environment, "Tower");
    } else {
        until(&mut runtime, "why it did not go", |runtime| {
            let main = runtime.state.main().expect("the screen");
            let said = main.notices_said();
            said.iter()
                .any(|(_, title, _)| title == "Choose a machine to continue")
        });
    }
    assert_eq!(threads(&mut runtime), 1, "no thread on the Desk");
    drop(runtime);
    tokio.block_on(desk.kill());
    tokio.block_on(tower.kill());
}

const EXPO_KEY: &str = "made-up-expo-key-0123456789abcdef";
const POOL_KEY: &str = "made-up-pool-key-fedcba9876543210";

/// A Simlock gateway of the test's own, on this machine: it knows one agent. Returns its origin
/// and what it was asked, as `path authorization`.
fn gateway() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("an address"));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let request = lines.next().unwrap_or_default();
            let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
            let authorization = lines
                .take_while(|line| !line.is_empty())
                .filter_map(|line| {
                    let (name, value) = line.split_once(": ")?;
                    let wanted = name.eq_ignore_ascii_case("authorization");
                    wanted.then(|| value.to_owned())
                })
                .last()
                .unwrap_or_default();
            let (status, body) = match path.as_str() {
                "/v1/identity" => ("200 OK", r#"{"name":"harbour-agent","role":"agent"}"#),
                _ => ("404 Not Found", "{}"),
            };
            kept.lock()
                .expect("the list")
                .push(format!("{path} {authorization}"));
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (origin, asked)
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().into_iter().any(|one| {
        [one.text, one.accessible_name]
            .into_iter()
            .flatten()
            .any(|said| said.contains(words))
    })
}

fn hosts(runtime: &Runtime<App>, kind: Kind) -> Vec<Value> {
    let main = runtime.state.main().expect("the screen");
    main.cloud_hosts(kind)
}

/// Presses it once it is there and can be pressed.
fn press(runtime: &mut Runtime<App>, key: &str) {
    until(runtime, key, |runtime| {
        let mut all = runtime.elements().into_iter();
        let off = all.any(|one| one.key.as_deref() == Some(key) && one.disabled);
        runtime.find(key).is_some() && !off
    });
    runtime.click(key);
    runtime.frame(FRAME);
}

fn write_in(runtime: &mut Runtime<App>, key: &str, words: &str) {
    press(runtime, key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    runtime.frame(FRAME);
}

fn closed(runtime: &mut Runtime<App>) {
    until(runtime, "the save", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.cloud_editor().is_none())
    });
    settle(runtime);
}

/// No element says a key, or any part of it that would help.
fn unshown(runtime: &Runtime<App>) {
    for element in runtime.elements() {
        for words in [element.text, element.accessible_name]
            .into_iter()
            .flatten()
        {
            assert!(!words.contains("made-up-expo-key"), "{words}");
            assert!(!words.contains("made-up-pool-key"), "{words}");
        }
    }
}

#[test]
fn an_expo_and_a_simlock_host_are_saved_changed_and_removed_on_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    set(&home, "simlockDeviceHostsEnabled", true.into());
    let (origin, asked) = gateway();
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let kept = || tokio.block_on(ask(&session, "server.getSettings", &json!({})));
    let on_disk = || {
        let path = home.path().join("base/userdata/settings.json");
        std::fs::read_to_string(path).expect("the settings")
    };
    let mut runtime = app(&home);
    paired(&mut runtime, &link);
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the screen")
            .open_settings(Page::Devices);
    });

    // An Expo host. Its key is never checked here: that would ask Expo itself.
    press(&mut runtime, "device-add-eas");
    write_in(&mut runtime, "device-key", EXPO_KEY);
    unshown(&runtime);
    press(&mut runtime, "device-cloud-save");
    closed(&mut runtime);
    let expo = hosts(&runtime, Kind::Eas);
    assert_eq!(expo.len(), 1);
    assert!(has_key(&expo[0]["accessToken"]), "{expo:?}");
    assert!(!expo[0].to_string().contains(EXPO_KEY));
    let id = expo[0]["id"].as_str().expect("an id").to_owned();
    assert_eq!(kept()["easDeviceHosts"][0]["label"], "Expo Simulators");
    assert!(!kept().to_string().contains(EXPO_KEY));
    assert!(!on_disk().contains(EXPO_KEY));
    unshown(&runtime);

    // A Simlock host: the key is tried at the gateway through the server.
    press(&mut runtime, "device-add-simlock");
    write_in(&mut runtime, "device-url", &origin);
    write_in(&mut runtime, "device-key", POOL_KEY);
    press(&mut runtime, "device-key-check");
    let bearer = format!("/v1/identity Bearer {POOL_KEY}");
    until(&mut runtime, "the check", |_| {
        asked.lock().expect("the list").contains(&bearer)
    });
    let signed = |runtime: &Runtime<App>| says(runtime, "harbour-agent");
    until(&mut runtime, "who it is", signed);
    press(&mut runtime, "device-cloud-save");
    closed(&mut runtime);
    let pool = hosts(&runtime, Kind::Simlock);
    assert_eq!(pool.len(), 1);
    assert!(has_key(&pool[0]["agentToken"]), "{pool:?}");
    let pool_id = pool[0]["id"].as_str().expect("an id").to_owned();
    assert_eq!(kept()["simlockDeviceHosts"][0]["gatewayUrl"], origin);
    assert!(!kept().to_string().contains(POOL_KEY));
    assert!(!on_disk().contains(POOL_KEY));
    unshown(&runtime);

    // Changed: the saved key stays on the server and still works.
    press(&mut runtime, &format!("device-edit-{pool_id}"));
    write_in(&mut runtime, "device-cloud-name", "Attic ");
    press(&mut runtime, "device-cloud-save");
    closed(&mut runtime);
    let label = kept()["simlockDeviceHosts"][0]["label"].clone();
    assert!(
        label.as_str().is_some_and(|one| one.contains("Attic")),
        "{label}"
    );
    asked.lock().expect("the list").clear();
    press(&mut runtime, &format!("device-edit-{pool_id}"));
    press(&mut runtime, "device-key-check");
    until(&mut runtime, "the saved key", |_| {
        asked.lock().expect("the list").contains(&bearer)
    });
    until(&mut runtime, "who it is", signed);
    unshown(&runtime);
    press(&mut runtime, "device-cloud-cancel");

    press(&mut runtime, &format!("device-edit-{id}"));
    write_in(&mut runtime, "device-cloud-name", "Cloud ");
    press(&mut runtime, "device-cloud-save");
    closed(&mut runtime);
    let expo = kept()["easDeviceHosts"][0].clone();
    assert!(
        expo["label"]
            .as_str()
            .is_some_and(|one| one.contains("Cloud"))
    );
    assert!(has_key(&expo["accessToken"]), "{expo}");

    // Both removed.
    for id in [&id, &pool_id] {
        press(&mut runtime, &format!("device-remove-{id}"));
        crate::threads::wait_out_a_double_click(&mut runtime);
        press(&mut runtime, "device-remove-yes");
        let edit = format!("device-edit-{id}");
        until(&mut runtime, "it is gone", |runtime| {
            runtime.find(&edit).is_none()
        });
    }
    let end = kept();
    assert_eq!(end["easDeviceHosts"], json!([]));
    assert_eq!(end["simlockDeviceHosts"], json!([]));
    unshown(&runtime);
    drop(runtime);
    drop(session);
    tokio.block_on(server.kill());
}

/// One made-up answer of one session, and a price list new enough to be kept: the server asks
/// nobody outside.
fn spent(home: &Home, id: &str, input: u64) {
    let written = now() - 3_600_000;
    let write = |path: &str, text: String| {
        let path = home.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(path, text).expect("a file");
    };
    let line = json!({"type": "assistant", "timestamp": iso(written), "sessionId": id,
        "requestId": id, "message": {"id": id, "model": "claude-opus-5-5",
        "usage": {"input_tokens": input, "output_tokens": input / 10}}});
    write(
        &format!("home/.claude/projects/lighthouse/{id}.jsonl"),
        format!("{line}\n"),
    );
    let prices = json!({"fetchedAtMs": now(), "document": {"claude-opus-5-5":
        {"input_cost_per_token": 0.000_005, "output_cost_per_token": 0.000_025}}});
    write("base/userdata/usage-model-rates.json", prices.to_string());
}

fn figure(runtime: &Runtime<App>) -> Option<String> {
    let all = runtime.elements().into_iter();
    let found = { all }.find(|element| element.key.as_deref() == Some("usage-figure"));
    found.and_then(|element| element.accessible_name.or(element.text))
}

#[test]
fn usage_of_two_real_servers_is_added_up_and_an_own_price_is_saved_on_both() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (here, there) = (Home::new(), Home::new());
    set(&here, "environmentName", "Desk".into());
    set(&there, "environmentName", "Tower".into());
    spent(&here, "desk-1", 1_000_000);
    spent(&there, "tower-1", 2_000_000);
    let (desk, tower, sessions, links) = tokio.block_on(async {
        let desk = Server::start(&here, 0).await;
        let tower = Server::start(&there, 0).await;
        let (mut sessions, mut links) = (Vec::new(), Vec::new());
        for server in [&desk, &tower] {
            let session = server.pair().await;
            links.push(server.new_pairing_url(&session).await);
            sessions.push(session);
        }
        (desk, tower, sessions, links)
    });
    let mut runtime = app(&here);
    paired(&mut runtime, &links[0]);
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    paired(&mut runtime, &links[1]);
    until(&mut runtime, "the second server", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.environment == "Tower" && main.server_config().loaded())
    });

    press(&mut runtime, "open-usage");
    // Each server's agents are asked about once.
    let start = std::time::Instant::now();
    while figure(&runtime).as_deref() != Some("$22.50") {
        assert!(
            start.elapsed() < talia_native_testing::PATIENCE,
            "the sum: {:?}",
            figure(&runtime)
        );
        // Not there, or off while the last answer is saved: the next round.
        let _ = runtime.try_click("usage-grant");
        runtime.frame(FRAME);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    press(&mut runtime, "usage-machines-trigger");
    press(&mut runtime, "usage-prices-open");
    until(&mut runtime, "leave to write to both", |runtime| {
        let table = runtime.state.main().and_then(|main| main.price_table());
        table.is_some_and(|table| {
            table.targets.len() == 2 && table.targets.iter().all(|one| one.unavailable.is_none())
        })
    });
    press(&mut runtime, "prices-add");
    write_in(&mut runtime, "price-new:1-Model", "claude-opus-5-5");
    write_in(&mut runtime, "price-new:1-Rate(0)", "1");
    write_in(&mut runtime, "price-new:1-Rate(1)", "1");
    press(&mut runtime, "prices-save");
    let price = json!({"inputCostPerMillionTokens": 1, "outputCostPerMillionTokens": 1});
    let kept = |at: usize| {
        let none = json!({});
        let call = ask(&sessions[at], "server.getSettings", &none);
        tokio.block_on(call)["usagePriceOverrides"]["claude-opus-5-5"].clone()
    };
    until(&mut runtime, "the price on both", |_| {
        kept(0) == price && kept(1) == price
    });
    press(&mut runtime, "prices-close");
    until(&mut runtime, "the sum by the own price", |runtime| {
        figure(runtime).as_deref() == Some("$3.30")
    });
    drop(runtime);
    drop(sessions);
    tokio.block_on(desk.kill());
    tokio.block_on(tower.kill());
}

/// `gh` is signed in as `octo`; GitHub makes the one repository it is asked for.
fn makes(name: &str, _: &[(String, Value)]) -> Option<Value> {
    match name {
        "POST /user/repos" => Some(json!({"full_name": "octo/project",
            "html_url": "https://github.com/octo/project",
            "ssh_url": "git@github.com:octo/project.git"})),
        "GET /user" => Some(json!({"login": "octo"})),
        _ => None,
    }
}

#[test]
fn a_folder_is_published_to_a_real_server_s_scripted_github() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    repository(&home);
    let git = |arguments: &[&str]| {
        let done = Command::new("git")
            .args(arguments)
            .current_dir(home.path().join("project"))
            .env("HOME", home.path().join("home"))
            .output()
            .expect("git runs");
        assert!(done.status.success(), "{arguments:?}");
        String::from_utf8_lossy(&done.stdout).trim().to_owned()
    };
    git(&["remote", "remove", "origin"]);
    // Where a push to GitHub ends up: a folder of this test.
    let bare = home.path().join("github.git");
    let bare = bare.display().to_string();
    git(&["init", "--quiet", "--bare", &bare]);
    let address = "git@github.com:octo/project.git";
    let config = format!("[url \"{bare}\"]\n\tinsteadOf = {address}\n");
    std::fs::write(home.path().join("home/.gitconfig"), config).expect("a config");

    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a folder");
    let socket = home.path().join("gh.sock");
    let signed_in = json!({"hosts": {"github.com": [{"state": "success", "active": true,
        "host": "github.com", "login": "octo", "tokenSource": "keyring",
        "gitProtocol": "ssh"}]}});
    script(
        &bin.join("gh"),
        &format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n  \"--version \") echo 'gh version 2.80.0' ;;\n  \
             \"auth status\") echo '{signed_in}' ;;\n  \"auth token\") echo test-token ;;\n  \
             \"config get\")\n    case \"$3\" in\n      http_unix_socket) echo '{}' ;;\n      \
             user) echo octo ;;\n      *) exit 1 ;;\n    esac ;;\n  *) exit 1 ;;\nesac\n",
            socket.display()
        ),
    );
    script(
        &bin.join("ssh"),
        "#!/bin/sh\necho 'no ssh in this test' >&2\nexit 255\n",
    );
    let github = GitHub::start(&socket, makes);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let mut runtime = app(&home);
    paired(&mut runtime, &link);
    // The card's Git rows are off until a person turns them on.
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("gitActions", true);
    });
    // The branch is waited for. Until the checkout is read there is none, and the Git buttons
    // stand in a row of their own; they move to the branch's row when it arrives, and a press in
    // the frame of that move reaches no button (findings 301 and 325). The app still does that: a
    // person has to press again.
    until(&mut runtime, "the branch", |runtime| {
        runtime.find("branch").is_some() && runtime.find("git-push-button").is_some()
    });
    press(&mut runtime, "git-push-button");
    until(&mut runtime, "the account", |runtime| {
        says(runtime, "github.com/octo/")
    });
    write_in(&mut runtime, "publish-name", "project");
    until(&mut runtime, "where it goes", |runtime| {
        says(runtime, "github.com/octo/project")
    });
    press(&mut runtime, "publish-submit");
    until(&mut runtime, "it is there", |runtime| {
        says(runtime, "Open on GitHub")
    });
    let made = github.sent("POST /user/repos").expect("asked to make it");
    assert_eq!(made, json!({"name": "project", "private": true}));
    assert_eq!(git(&["config", "remote.origin.url"]), address);
    let pushed = git(&["--git-dir", &bare, "rev-parse", "refs/heads/main"]);
    assert_eq!(pushed, git(&["rev-parse", "HEAD"]));
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Has the streaming agent keep the address the server gives it for its tools. On the prompt
/// `show a page` it calls `html_render` there as an agent does, saying what came back; on `send two
/// messages` it calls `send_to_user` three times between its own words, once with nothing to send.
const SHOWS: &str = r#"    if request.get("subtype") == "mcp_set_servers":
        TOOLS.update(request.get("servers", {}).get("talia", {}))
    if kind == "user" and prompt_of(frame) == "show a page":
        show_a_page()
        continue
    if kind == "user" and prompt_of(frame) == "send two messages":
        send_two_messages()
        continue
"#;

const SHOW: &str = r#"TOOLS = {}


def tool(method, params, number=None):
    import urllib.request
    body = {"jsonrpc": "2.0", "method": method, "params": params}
    if number is not None:
        body["id"] = number
    headers = {**TOOLS.get("headers", {}), **SESSION_HEADERS, "Content-Type": "application/json",
               "Accept": "application/json, text/event-stream"}
    asked = urllib.request.Request(TOOLS["url"], json.dumps(body).encode(), headers)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(asked, timeout=60) as answer:
        if answer.headers.get("Mcp-Session-Id"):
            SESSION_HEADERS["Mcp-Session-Id"] = answer.headers["Mcp-Session-Id"]
        text = answer.read().decode()
    for line in text.splitlines():
        if line.startswith("data:"):
            text = line[5:]
    return json.loads(text) if text.strip() else {}


SESSION_HEADERS = {}


def connect():
    tool("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                        "clientInfo": {"name": "scripted", "version": "1"}}, 1)
    tool("notifications/initialized", {})
    system("init", cwd=os.getcwd(), model="claude-sonnet-4-6", tools=[], mcp_servers=[],
           permissionMode="bypassPermissions", slash_commands=[], claude_code_version="2.1.353")


def use(number, name, given):
    answer = tool("tools/call", {"name": name, "arguments": given}, number)
    done = answer.get("result", {"isError": True})
    content = done.get("content", [{"type": "text", "text": json.dumps(answer)}])
    called = f"toolu_{number}"
    call = {"type": "tool_use", "id": called, "name": "mcp__talia__" + name, "input": given}
    turn_block(call, {"type": "input_json_delta", "partial_json": json.dumps(given)})
    said = {"type": "tool_result", "tool_use_id": called, "content": content,
            "is_error": bool(done.get("isError"))}
    say({"type": "user", "message": {"role": "user", "content": [said]}})


def words(text):
    turn_block({"type": "text", "text": text}, {"type": "text_delta", "text": text})


def show_a_page():
    connect()
    use(2, "html_render", {"html": "<h1>Lamp hours</h1><p>Seven tonight.</p>", "title": "Lamp hours", "height": 260})
    words("There it is.")
    result("There it is.", False)


def send_two_messages():
    connect()
    words("I look at the lamp first.")
    use(2, "send_to_user", {"message": "**Draft** for the keeper:\n\n> The lamp is lit.\n\n- oil: full\n- wick: `new`"})
    use(3, "send_to_user", {})
    words("Now the log.")
    use(4, "send_to_user", {"message": "The log has [seven nights](https://example.org/log)."})
    words("Which of them do I send?")
    result("Which of them do I send?", False)


for line in sys.stdin:
"#;

/// The app on the first thread of a server whose agent calls the server's tools.
fn with_tools(tokio: &tokio::runtime::Runtime, home: &Home) -> (Server, Runtime<App>) {
    let path = home.path().join("claude.py");
    let agent = std::fs::read_to_string(&path).expect("the agent");
    let limit = "    if kind == \"user\" and prompt_of(frame) == \"meet the limit\":";
    assert!(agent.contains(limit) && agent.contains("for line in sys.stdin:\n"));
    let agent = agent
        .replacen("for line in sys.stdin:\n", SHOW, 1)
        .replacen(limit, &format!("{SHOWS}{limit}"), 1);
    std::fs::write(&path, agent).expect("the agent");
    repository(home);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let mut runtime = app(home);
    paired(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.frame(FRAME);
    (server, runtime)
}

#[test]
fn a_page_an_agent_shows_through_a_real_server_is_drawn_and_enlarged() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().streaming();
    // The server draws the page with a headless browser; without one it would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let (server, mut runtime) = with_tools(&tokio, &home);
    runtime.click("composer");
    enter(&mut runtime, "show a page");
    until(&mut runtime, "the page's picture", |runtime| {
        runtime.find("strip-0").is_some()
    });
    press(&mut runtime, "enlarge");
    until(&mut runtime, "the large one", |runtime| {
        runtime.find("close-page").is_some()
    });
    press(&mut runtime, "close-page");
    until(&mut runtime, "closed", |runtime| {
        runtime.find("close-page").is_none()
    });
    drop(server);
}

#[test]
fn messages_an_agent_sends_through_a_real_server_stand_as_its_own_words() {
    use talia_native_client::thread::{Kind, Status};

    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().streaming();
    let (server, mut runtime) = with_tools(&tokio, &home);
    runtime.click("composer");
    enter(&mut runtime, "send two messages");
    until(&mut runtime, "the end of the turn", |runtime| {
        has_answer(runtime, "Which of them do I send?")
            && !runtime.state.main().is_some_and(|main| main.is_running())
    });
    settle(&mut runtime);

    let main = runtime.state.main().expect("the main screen");
    let items = &main.thread().expect("the thread").items;
    let sent: Vec<(String, String)> = { items.iter() }
        .filter_map(|item| match &item.kind {
            Kind::SentMessage(text) => Some((item.id.clone(), text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(sent.len(), 2, "{items:?}");
    let failed = { items.iter() }.filter(|item| matches!(item.kind, Kind::Tool(_)));
    let failed: Vec<Status> = failed.map(|item| item.status).collect();
    assert_eq!(failed, [Status::Failed], "the empty one is a step");

    // The turn is over and its steps are folded: what it sent stays, in order, over the answer.
    let shown = |runtime: &Runtime<App>, words: &str| {
        let all = runtime.elements();
        let mut found = all.iter().filter(|one| {
            let texts = [&one.accessible_name, &one.text, &one.label];
            { texts.into_iter().flatten() }.any(|text| text.contains(words))
        });
        found.next().map(|one| one.rect[1])
    };
    let places = [
        "Worked for",
        "Draft for the keeper",
        "seven nights",
        "Which of them do I send?",
    ]
    .map(|words| shown(&runtime, words).unwrap_or_else(|| panic!("no {words}")));
    assert!(places.is_sorted(), "{places:?}");
    assert_eq!(shown(&runtime, "Sent a message"), None);
    assert_eq!(shown(&runtime, "Now the log."), None, "it is folded");
    assert_eq!(shown(&runtime, "**Draft**"), None, "it is Markdown");

    // It is quoted as an answer is, by its item, which has no message.
    let key = format!("text:{}", sent[0].0);
    runtime.update(|_, tx| tx.select_all_text(&key));
    until(&mut runtime, "what can be cited", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.citable().is_some())
    });
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.citable().expect("a quote").message, sent[0].0);
    drop(runtime);
    tokio.block_on(server.kill());
}
