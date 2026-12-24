//! The page's menu against a real server, whose `gh` is a script.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::issues::scripted_gh;
use crate::server::{now, until};
use crate::{FRAME, enter, settle};

/// The recorded reads, closed or open as what was written since left it.
fn github_says(name: &str, asked: &[(String, Value)]) -> Option<Value> {
    const RECORDED: &str = include_str!("../upstream/pull_page.json");
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recorded answers");
    let written = |wanted: &str| asked.iter().filter(|(name, _)| name == wanted).count();
    let closed = written("ClosePullRequest") > written("ReopenPullRequest");
    let mut answer = match name {
        "PullRequestCore" => recorded["core"].clone(),
        "ViewerPermissions" | "PullRequestViewerAccess" | "ViewerAccess" => {
            recorded["access"].clone()
        }
        "PullRequestNodeId" => {
            return Some(json!({"data": {"repository": {"pullRequest": {"id": "PR_7"}}}}));
        }
        "ClosePullRequest" => return Some(json!({"data": {"closePullRequest": null}})),
        "ReopenPullRequest" => return Some(json!({"data": {"reopenPullRequest": null}})),
        _ => return None,
    };
    if closed {
        answer["data"]["repository"]["pullRequest"]["state"] = "CLOSED".into();
    }
    Some(answer)
}

#[test]
fn the_page_closes_and_reopens_a_pull_request_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    std::fs::create_dir_all(home.path().join("project")).expect("a folder");
    let github = scripted_gh(&home, github_says);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(
        &mut runtime,
        "opening the thread",
        |runtime| matches!(&runtime.state.screen, Screen::Main(main) if main.thread().is_some()),
    );
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_surface(Surface::PullRequest {
                project: None,
                host: Some("github.com".into()),
                repository: "Acme/App".into(),
                number: 7,
            });
        }
    });
    settle(&mut runtime);

    let ready = |key: &'static str| {
        move |runtime: &Runtime<App>| {
            let mut all = runtime.elements().into_iter();
            all.any(|one| one.key.as_deref() == Some(key) && !one.disabled && !one.exiting)
        }
    };
    until(&mut runtime, "the menu", ready("pull-do:close"));
    runtime.click("pull-do:close");
    settle(&mut runtime);
    // The second press of a double click is no answer.
    std::thread::sleep(std::time::Duration::from_millis(800));
    crate::threads::wait_out_a_double_click(&mut runtime);
    until(&mut runtime, "the question", ready("pull-do:close"));
    runtime.click("pull-do:close");
    until(
        &mut runtime,
        "closed, as read again",
        ready("pull-do:reopen"),
    );
    let sent = github.sent("ClosePullRequest").expect("closed on the host");
    assert_eq!(sent["variables"], json!({"pullRequestId": "PR_7"}));

    runtime.click("pull-do:reopen");
    until(&mut runtime, "open again", ready("pull-do:close"));
    assert!(github.sent("ReopenPullRequest").is_some());

    drop(runtime);
    tokio.block_on(server.kill());
}
