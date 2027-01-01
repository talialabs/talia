//! A thread read over a link. `upstream/threads.mjs` compares the same with
//! upstream on either side, while the thread goes on.

use std::time::Duration;

use serde_json::{Value, json};
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;

use talia_store::WriteTx;

use crate::support::{Expected, Side, ask};

const RIGHT: &str = "right-environment";
const THOUGHT: &str = "First the boats. ";

fn cell(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::String(text) => Sql::Text(text.clone()),
        Value::Number(number) => number.as_i64().map_or(Sql::Null, Sql::Integer),
        other => Sql::Text(other.to_string()),
    }
}

/// A row of names and then the rows, by table.
fn insert(tx: &mut WriteTx<'_>, tables: &Value) {
    let mut tables: Vec<_> = tables.as_object().unwrap().iter().collect();
    // Triggers keep the counts; upstream's own go in last and replace them.
    tables.sort_by_key(|(name, _)| name.ends_with("_counts") || name.ends_with("_buckets"));
    for (name, rows) in tables {
        let mut rows = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row.as_array().unwrap());
        let Some(columns) = rows.next() else { continue };
        let holes = vec!["?"; columns.len()].join(", ");
        let columns: Vec<&str> = columns
            .iter()
            .map(|column| column.as_str().unwrap())
            .collect();
        let columns = columns.join(", ");
        let sql = format!("INSERT OR REPLACE INTO {name} ({columns}) VALUES ({holes})");
        for row in rows {
            tx.execute(&sql, params_from_iter(row.iter().map(cell)))
                .unwrap();
        }
    }
}

/// Two linked servers, and a long thread of the right one.
async fn with_a_thread() -> (Side, Side, String) {
    let (a, b) = (Side::start("left").await, Side::start("right").await);
    a.link(&b).await;
    // Upstream's rows of a thread, recorded for the crate that serves it.
    let fixture = "../talia-thread-stream/tests/fixtures/syn_many_turns.json";
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture);
    let fixture = std::fs::read(fixture).unwrap();
    let fixture: Value = serde_json::from_slice(&fixture).unwrap();
    let id = "SELECT thread_id FROM orchestration_v2_projection_threads LIMIT 1";
    let filled = b.store.write(move |tx| {
        insert(tx, &fixture["rows"]);
        // Long enough for the short form to have only their beginning.
        tx.execute(
            "UPDATE orchestration_v2_projection_turn_items
             SET payload_json = json_set(payload_json, '$.text', ?1) WHERE type = 'reasoning'",
            [THOUGHT.repeat(40)],
        )?;
        Ok::<_, talia_store::Error>(tx.query_row(id, [], |row| row.get(0))?)
    });
    let id = filled.await.unwrap();
    (a, b, id)
}

fn on(thread: &str, more: Value) -> Value {
    let mut payload = json!({ "environmentId": RIGHT, "threadId": thread });
    let more = more.as_object().unwrap().clone();
    payload.as_object_mut().unwrap().extend(more);
    payload
}

const ACCEPTS: [&str; 3] = [
    "acceptCompactTurnItems",
    "acceptDedupedBodies",
    "acceptCompactItemBodies",
];

#[tokio::test]
async fn a_thread_is_what_its_owner_shows() {
    let (a, b, thread) = with_a_thread().await;
    let mut own = json!({ "threadId": thread, "acceptBoundedSnapshot": true });
    let mut asks = on(&thread, json!({ "ifSnapshotMatches": null }));
    for name in ACCEPTS {
        own[name] = true.into();
        asks[name] = true.into();
    }
    let owned = b.first_of("orchestration.subscribeThread", own).await;
    let mut relayed = a.first_of("peerLinks.subscribeThread", asks.clone()).await;
    let hash = relayed["snapshotHash"].take();
    relayed
        .as_object_mut()
        .unwrap()
        .shift_remove("snapshotHash");
    assert_eq!(relayed, owned);

    asks["ifSnapshotMatches"] = hash;
    let again = a.first_of("peerLinks.subscribeThread", asks.clone()).await;
    assert_eq!(again, json!({ "kind": "synchronized" }));
    asks["ifSnapshotMatches"] = "0".repeat(64).into();
    let again = a.first_of("peerLinks.subscribeThread", asks.clone()).await;
    assert_eq!(again["kind"], "snapshot");

    let cursor = &owned["historyCursor"];
    let page = on(&thread, json!({ "cursor": cursor }));
    let page = a.call("peerLinks.threadHistoryPage", page).await;
    let path = "/api/orchestration/threads";
    let url = format!(
        "{}{path}/{thread}/history?cursor={}",
        b.origin(),
        cursor.as_str().unwrap()
    );
    let headers = [
        ("cookie".to_owned(), b.cookie.clone()),
        ("x-t3-orchestration-protocol".to_owned(), "2".to_owned()),
    ];
    assert_eq!(page, ask("GET", &url, &headers, "").await.json());

    // talia's app asks for the short form, and gets what the owner's own client does.
    let asks = json!({ "cursor": cursor, "acceptCompactItemBodies": true });
    let short = a
        .call("peerLinks.threadHistoryPage", on(&thread, asks))
        .await;
    let url = format!("{url}&compactItemBodies=1");
    assert_eq!(short, ask("GET", &url, &headers, "").await.json());
    let thoughts = |page: &Value| {
        let rows = page["items"].as_array().unwrap().iter();
        let thoughts = rows.filter(|row| row["item"]["type"] == "reasoning");
        let texts = thoughts.map(|row| row["item"]["text"].as_str().unwrap().len());
        texts.collect::<Vec<_>>()
    };
    let (long, short) = (thoughts(&page), thoughts(&short));
    assert!(!long.is_empty() && long.len() == short.len());
    assert!(long.iter().all(|length| *length == THOUGHT.len() * 40));
    assert!(short.iter().all(|length| *length < 300), "{short:?}");

    let item = &page["items"][0]["item"]["id"];
    let found = on(&thread, json!({ "itemId": item }));
    let found = a.call("peerLinks.threadItem", found).await;
    assert_eq!(&found["item"]["id"], item);
    let owned = json!({ "threadId": thread, "itemId": item });
    assert_eq!(found, b.call("orchestration.getTurnItem", owned).await);
}

#[tokio::test]
async fn what_cannot_be_read_says_why() {
    let (a, mut b, thread) = with_a_thread().await;
    let mut expected = Expected::read("threads.json");
    let mut check = |step: &str, got: Value, address: &str| {
        let got: Value =
            serde_json::from_str(&got.to_string().replace(address, "<address>")).unwrap();
        assert_eq!(got, expected.take(step)["answer"], "{step}");
    };
    let address = format!("127.0.0.1:{}", b.port);
    let item = "peerLinks.threadItem";
    let nothing = json!({ "itemId": "nothing" });
    let cursor = on(&thread, json!({ "cursor": "x" }));
    check(
        "a cursor that is none",
        a.call("peerLinks.threadHistoryPage", cursor).await,
        &address,
    );
    check(
        "an item that is none",
        a.call(item, on(&thread, nothing.clone())).await,
        &address,
    );
    check(
        "a thread that is none",
        a.call(item, on("nothing", nothing.clone())).await,
        &address,
    );
    let mut elsewhere = on(&thread, nothing.clone());
    elsewhere["environmentId"] = "nobody".into();
    check(
        "an environment that is not linked",
        a.call(item, elsewhere).await,
        &address,
    );

    let mut open = a.listen("peerLinks.subscribeThread", on(&thread, json!({})));
    assert_eq!(open.items.recv().await.unwrap()["kind"], "snapshot");
    b.down().await;
    let lost = open.end.await.unwrap().unwrap_err();
    assert!(lost.to_string().contains("right did not answer."), "{lost}");
    check(
        "an item while the owner is down",
        a.call(item, on(&thread, nothing.clone())).await,
        &address,
    );
    let b = b.again().await;
    b.post("/api/auth/clients/revoke-others", &json!({}), true)
        .await;
    let refused = a.call(item, on(&thread, nothing)).await;
    check("an item after the owner ended the link", refused, &address);
    let listed = a.call("peerLinks.list", json!({})).await;
    check(
        "which the list says",
        listed["links"][0]["lastError"].clone(),
        &address,
    );
}

/// The owner ends the link and nothing else happens: the open stream has to
/// end by itself.
#[tokio::test]
async fn a_revoked_link_reads_no_further() {
    let (a, b, thread) = with_a_thread().await;
    let mut open = a.listen("peerLinks.subscribeThread", on(&thread, json!({})));
    assert_eq!(open.items.recv().await.unwrap()["kind"], "snapshot");
    // Each look at the link is half a minute after the one before.
    let look = Duration::from_secs(30);
    b.clock.begun(look, 1).await;
    b.clock.pass(31_000);
    b.clock.begun(look, 2).await;
    assert!(!open.end.is_finished());
    b.post("/api/auth/clients/revoke-others", &json!({}), true)
        .await;
    b.clock.pass(31_000);
    let lost = open.end.await.unwrap().unwrap_err();
    assert!(lost.to_string().contains("right did not answer."), "{lost}");
}

/// Each use keeps a link for longer, and the side that made it learns so.
#[tokio::test]
async fn reading_keeps_the_link() {
    let (a, b, thread) = with_a_thread().await;
    let expires = async || {
        let listed = a.call("peerLinks.list", json!({})).await;
        listed["links"][0]["expiresAt"].as_str().unwrap().to_owned()
    };
    let before = expires().await;
    for side in [&a, &b] {
        side.clock.pass(10 * crate::support::DAY);
    }
    let input = on(&thread, json!({ "itemId": "nothing" }));
    a.call("peerLinks.threadItem", input).await;
    let after = expires().await;
    assert!(after > before, "{before} {after}");
}
