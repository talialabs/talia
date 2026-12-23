use std::fs;
use std::time::Duration;

use serde_json::{Value, json};
use talia_provider_logs::{Limits, Stream};

use crate::support::{Logs, until};

const SECOND: Duration = Duration::from_secs(1);

fn lines(logs: &Logs, thread: &str) -> usize {
    let content = fs::read_to_string(logs.file(thread)).unwrap_or_default();
    content.lines().count()
}

#[tokio::test]
async fn a_batch_waits_for_its_window() {
    let logs = Logs::new();
    let store = logs.open(Limits::default()).await;
    store.write(Stream::Native, Some("one"), &json!({ "id": 1 }));
    logs.clock.advance(Duration::from_millis(999)).await;
    assert_eq!(logs.clock.sleepers(), 1);
    assert!(!logs.file("one").exists());

    store.write(Stream::Native, Some("one"), &json!({ "id": 2 }));
    logs.clock.advance(Duration::from_millis(1)).await;
    until(|| lines(&logs, "one") == 2).await;
    let content = fs::read_to_string(logs.file("one")).unwrap();
    assert_eq!(
        content,
        "[2030-03-17T17:46:40.000Z] NTIVE: {\"id\":1}\n\
         [2030-03-17T17:46:40.999Z] NTIVE: {\"id\":2}\n"
    );
    store.close().await;
}

#[tokio::test]
async fn a_large_batch_goes_at_once() {
    let logs = Logs::new();
    let store = logs.open(Limits::default()).await;
    for id in 0..512 {
        store.write(Stream::Native, Some("one"), &json!({ "id": id }));
    }
    // The clock does not move.
    until(|| lines(&logs, "one") == 512).await;
    store.close().await;
}

#[tokio::test]
async fn writing_never_waits_and_a_full_buffer_drops() {
    let logs = Logs::new();
    let store = logs.open(Limits::default()).await;
    // The writer does not get to run between these.
    for id in 0..3000 {
        store.write(Stream::Native, Some("one"), &json!({ "id": id }));
    }
    let filler = "a".repeat(60_000);
    for _ in 0..40 {
        store.write(Stream::Native, Some("two"), &json!({ "filler": filler }));
    }
    store.close().await;
    assert_eq!(lines(&logs, "one"), 1024);
    // The records that were dropped came after the buffer was full.
    assert!(!logs.file("two").exists());

    let logs = Logs::new();
    let store = logs.open(Limits::default()).await;
    for _ in 0..40 {
        store.write(Stream::Native, Some("two"), &json!({ "filler": filler }));
    }
    store.close().await;
    let bytes = fs::metadata(logs.file("two")).unwrap().len();
    assert!(bytes <= 2 * 1024 * 1024, "{bytes}");
    assert!(lines(&logs, "two") > 30);
}

#[tokio::test]
async fn a_closed_store_takes_nothing() {
    let logs = Logs::new();
    let store = logs.open(Limits::default()).await;
    let clone = store.clone();
    store.write(Stream::Native, Some("one"), &json!({ "id": 1 }));
    store.close().await;
    clone.write(Stream::Native, Some("one"), &json!({ "id": 2 }));
    clone.close().await;
    assert_eq!(lines(&logs, "one"), 1);
}

/// A full disk, as `/dev/full` answers: the records of that file are lost, and
/// no more than that.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_full_disk_costs_records_only() {
    let logs = Logs::new();
    std::os::unix::fs::symlink("/dev/full", logs.file("full")).unwrap();
    let store = logs.open(Limits::default()).await;
    store.write(Stream::Native, Some("full"), &json!({ "id": 1 }));
    store.write(Stream::Native, Some("fine"), &json!({ "id": 1 }));
    logs.clock.advance(SECOND).await;
    until(|| lines(&logs, "fine") == 1).await;

    // There is room again.
    fs::remove_file(logs.file("full")).unwrap();
    store.write(Stream::Native, Some("full"), &json!({ "id": 2 }));
    logs.clock.advance(SECOND).await;
    until(|| lines(&logs, "full") == 1).await;
    store.close().await;
    let content = fs::read_to_string(logs.file("full")).unwrap();
    assert!(content.ends_with("NTIVE: {\"id\":2}\n"), "{content}");
}

#[tokio::test]
async fn a_folder_that_was_removed_is_made_again() {
    let logs = Logs::new();
    let store = logs.open(Limits::default()).await;
    fs::remove_dir_all(logs.folder.path()).unwrap();
    store.write(Stream::Native, Some("one"), &json!({ "id": 1 }));
    store.close().await;
    assert_eq!(lines(&logs, "one"), 1);
}

#[tokio::test]
async fn a_file_left_alone_for_an_interval_may_go() {
    let logs = Logs::new();
    let store = logs.open(Limits::default()).await;
    store.write(Stream::Native, Some("finished"), &json!({ "id": 1 }));
    logs.clock.advance(SECOND).await;
    until(|| lines(&logs, "finished") == 1).await;
    // The first pass: the file was written since the store opened, so it stays.
    logs.clock.advance(Duration::from_secs(5 * 60)).await;
    store.write(Stream::Native, Some("active"), &json!({ "id": 1 }));
    logs.clock.advance(SECOND).await;
    until(|| lines(&logs, "active") == 1).await;

    let large = fs::OpenOptions::new()
        .write(true)
        .open(logs.file("finished"))
        .unwrap();
    large.set_len(512 * 1024 * 1024 + 1).unwrap();
    logs.clock.advance(Duration::from_secs(5 * 60)).await;
    store.write(Stream::Native, Some("active"), &json!({ "id": 2 }));
    logs.clock.advance(SECOND).await;
    until(|| !logs.file("finished").exists()).await;

    store.write(Stream::Native, Some("finished"), &json!({ "id": 2 }));
    store.close().await;
    assert_eq!(lines(&logs, "finished"), 1);
    assert_eq!(lines(&logs, "active"), 2);
}

/// What an agent's frames can hold, none of which may reach the file.
#[tokio::test]
async fn secrets_do_not_reach_the_file() {
    let records = [
        json!({ "env": [{ "name": "DATABASE", "value": "s3cr3t-1" }] }),
        json!({ "mcpServers": [{ "headers": [{ "name": "X-Team", "value": "s3cr3t-2" }] }] }),
        json!({ "mcp": { "x": { "environment": { "DATABASE": "s3cr3t-3" } } } }),
        json!({ "mcp": { "x": { "headers": { "X-Team": "s3cr3t-4" } } } }),
        json!({ "env": ["DATABASE=s3cr3t-5"] }),
        json!({ "cookie": "s3cr3t-6", "credentials": "s3cr3t-7", "db_passwd": "s3cr3t-8" }),
        json!({ "text": "curl -H 'Authorization: s3cr3t-9' https://u:s3cr3t-10@host/x?sig=s3cr3t-11" }),
        json!({ "text": "export OPENAI_API_KEY=s3cr3t-12 and sk-s3cr3t13s3cr3t13s3cr3t13" }),
        json!({ "text": "token: s3cr3t-14", "next": "kept-1" }),
        json!({ "text": "authorization: s3cr3t-15\"quoted\" and then", "next": "kept-2" }),
        json!({ "text": "it answered {\"apiKey\":\"s3cr3t-16\"} there" }),
        json!({ "args": "{\"env\":{\"DATABASE\":\"s3cr3t-17\"}}" }),
        // Too large, so only a summary is written.
        json!({ "message": "token=s3cr3t-18", "error": "Bearer s3cr3t-19", "filler": "a".repeat(70_000) }),
        json!({ "https://u:s3cr3t-20@host": "kept-3" }),
    ];
    let logs = Logs::new();
    let store = logs.open(Limits::default()).await;
    for record in &records {
        store.write(Stream::Native, Some("one"), record);
    }
    store.close().await;
    let content = fs::read_to_string(logs.file("one")).unwrap();
    assert!(!content.contains("s3cr3t"), "{content}");
    for kept in ["kept-1", "kept-2", "kept-3", "DATABASE", "X-Team"] {
        assert!(content.contains(kept), "{kept}: {content}");
    }
    // Every line is still a record.
    assert_eq!(content.lines().count(), records.len());
    for line in content.lines() {
        let (_, payload) = line.split_once(" NTIVE: ").unwrap();
        serde_json::from_str::<Value>(payload).unwrap();
    }
}
