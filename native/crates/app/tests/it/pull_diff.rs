//! The diff of a pull request, read from a real server and an invented GitHub.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::pull_code::{Code, Withheld};
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::issues::{GitHub, scripted_gh};
use crate::pulls::says;
use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter};

const COMMIT: &str = "1111111111111111111111111111111111111111";
const HUGE: &str = "src/huge.rs";

/// The recorded answers. The first commit's whole patch has the file that its list withholds; the
/// second commit cannot be read.
fn github_says(name: &str, _: &[(String, Value)]) -> Option<Value> {
    let recorded = |text: &str| -> Value { serde_json::from_str(text).expect("recorded answers") };
    if name == format!("DIFF /repos/Acme/App/commits/{COMMIT}") {
        return Some(json!(
            "diff --git a/src/huge.rs b/src/huge.rs\nindex 1111111..2222222 100644\n\
             --- a/src/huge.rs\n+++ b/src/huge.rs\n@@ -1 +1 @@\n-small\n+huge\n"
        ));
    }
    let list = recorded(include_str!("../upstream/pulls.json"));
    let one = recorded(include_str!("../upstream/pull_diff.json"));
    list.get(name).or_else(|| one.get(name)).cloned()
}

fn code(runtime: &Runtime<App>) -> Option<&Code> {
    main_of(runtime).pull_code()
}

fn lists(path: &'static str) -> impl Fn(&Runtime<App>) -> bool {
    move |runtime| {
        let files = code(runtime).map(Code::files).unwrap_or_default();
        files.iter().any(|file| file.path == path)
    }
}

fn shows(key: &str) -> impl Fn(&Runtime<App>) -> bool {
    move |runtime| runtime.find(key).is_some()
}

fn choose_commit(runtime: &mut Runtime<App>, commit: &str) {
    until(runtime, "the choice of commits", shows("pull-code-scope"));
    runtime.click("pull-code-scope");
    let row = format!("pull-scope:{commit}");
    until(runtime, "the commits", shows(&row));
    runtime.click(row.as_str());
}

fn has_read(runtime: &Runtime<App>) -> bool {
    let huge = code(runtime).and_then(|code| code.withheld(HUGE));
    matches!(huge, Some(Withheld::Read(_)))
}

#[test]
fn the_code_tab_shows_the_diff_a_commit_and_a_withheld_file_of_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let github: GitHub = scripted_gh(&home, github_says);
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
    until(&mut runtime, "the entry", shows("open-pulls"));
    runtime.click("open-pulls");
    let seven = "pull:github.com:Acme/App#7";
    until(&mut runtime, "the list", shows(seven));
    runtime.click(seven);
    until(&mut runtime, "its page", shows("pull-tab-code"));
    runtime.click("pull-tab-code");
    until(&mut runtime, "the diff", lists("src/a.rs"));
    assert!(lists("src/long.txt")(&runtime));
    assert!(github.sent("DIFF /repos/Acme/App/pulls/7").is_some());

    choose_commit(&mut runtime, COMMIT);
    until(&mut runtime, "the commit's files", lists("src/moved.rs"));
    assert!(!lists("src/long.txt")(&runtime));

    // Files start folded.
    let files = code(&runtime).map(Code::files).unwrap_or_default();
    let huge = files.iter().position(|file| file.path == HUGE);
    let main = runtime.state.main_mut().expect("the main screen");
    main.toggle_pull_file(huge.expect("the withheld file"));
    // The server goes away with the question and is started again: it is asked once more.
    until(
        &mut runtime,
        "the withheld file",
        shows("pull-load:src/huge.rs"),
    );
    server.freeze();
    runtime.click("pull-load:src/huge.rs");
    for _ in 0..20 {
        runtime.frame(FRAME);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!has_read(&runtime));
    let port = server.port();
    let server = tokio.block_on(async {
        server.kill().await;
        Server::start(&home, port).await
    });
    until(&mut runtime, "the withheld file's lines", has_read);

    // GitHub does not have the second one: its words are on the page.
    choose_commit(&mut runtime, "2222222222222222222222222222222222222222");
    until(&mut runtime, "the refusal", |runtime| {
        says(runtime, "Couldn't load the changes")
    });
    let reason = code(&runtime).and_then(Code::error).unwrap_or_default();
    assert!(reason.contains("GitHub"), "{reason}");
    assert!(says(&runtime, reason));
    assert!(runtime.find("pull-code-again").is_some());
    drop(runtime);
    tokio.block_on(server.kill());
}
