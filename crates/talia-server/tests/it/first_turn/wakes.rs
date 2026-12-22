//! Claude goes on by itself: a command that it left in the background ends when
//! its turn is over, and the thread gets a run for what it says to that.

use super::delegated::{records, runs_of, said};
use super::*;

#[tokio::test]
async fn a_command_in_the_background_wakes_the_thread() {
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

    let first = path.send("first", "build in the background").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    watch
        .until(&mut path.client, "answer to the end", |items| {
            said(items).len() == 2
        })
        .await;
    assert_eq!(said(&watch.items), ["It builds.", "It is built."]);

    let runs = runs_of(&Stored::read(&home), THREAD);
    let [_, woken] = &runs[..] else {
        panic!("two runs:\n{}", path.trouble());
    };
    let woken = woken["id"].as_str().expect("an id").to_owned();
    let end = watch.ended(&mut path.client, &woken).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    watch.captured(&mut path.client, &woken).await;

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let stored = Stored::read(&home);
    let messages = records(&stored, &["message.updated"]);
    let sent = { messages.iter() }
        .find(|message| message["runId"] == woken && message["role"] == "user")
        .expect("the message of the wake");
    assert_eq!(sent["createdBy"], "agent", "{sent}");
    assert_eq!(sent["creationSource"], "provider", "{sent}");
    assert_eq!(sent["text"], "Build completed", "{sent}");
    let problems = stored.problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}
