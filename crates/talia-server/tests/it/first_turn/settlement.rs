//! A thread that nobody came back to settles by itself, and the next message
//! brings it back.

use std::time::Duration;

use serde_json::json;
use talia_store::rusqlite::Connection;

use super::{LONGEST_WAIT, Steps, Stored, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

/// Moves every time the server stored a year back.
fn age(home: &Home) {
    let database = Connection::open(home.state_dir().join("statev2.sqlite")).expect("a database");
    let year: i32 = database
        .query_row(
            "SELECT substr(created_at, 1, 4) FROM orchestration_v2_projection_threads",
            [],
            |row| row.get::<_, String>(0),
        )
        .expect("a thread")
        .parse()
        .expect("a year");
    let columns: Vec<(String, String)> = database
        .prepare(
            "SELECT t.name, c.name FROM sqlite_schema t, pragma_table_info(t.name) c \
             WHERE t.type = 'table' AND t.name LIKE 'orchestration_v2_projection_%' \
             AND c.type = 'TEXT'",
        )
        .expect("the columns")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("the columns")
        .map(|row| row.expect("a column"))
        .collect();
    let (now, then) = (format!("{year}-"), format!("{}-", year - 1));
    for (table, column) in columns {
        let update = format!("UPDATE {table} SET {column} = replace({column}, ?1, ?2)");
        database.execute(&update, [&now, &then]).expect(&update);
    }
}

fn settled(home: &Home) -> bool {
    let stored = Stored::read(home);
    stored
        .events
        .iter()
        .any(|(kind, _)| kind == "thread.settled")
}

#[tokio::test]
async fn a_quiet_thread_settles_by_itself_and_a_message_brings_it_back() {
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
    let run = path.send("first", "Say hello").await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "completed");
    drop(watch);
    assert!(!settled(&home), "{}", path.trouble());
    drop(path);
    server.stop().await;
    age(&home);

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let wait = async {
        while !settled(&home) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::time::timeout(LONGEST_WAIT, wait).await;
    assert!(waited.is_ok(), "{}", path.trouble());
    let stored = Stored::read(&home);
    assert_eq!(stored.refused, [], "{}", path.trouble());

    let mut watch = Watch::open(&home, &mut path.client).await;
    let run = path.send("again", "Say hello").await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "completed");
    let stored = Stored::read(&home);
    let thread = stored
        .events
        .iter()
        .rev()
        .find(|(_, payload)| payload["id"] == THREAD)
        .map(|(_, payload)| payload.clone())
        .expect("the thread");
    assert_eq!(thread["settledOverride"], json!(null), "{}", path.trouble());
    assert_eq!(thread["settledAt"], json!(null), "{}", path.trouble());
}
