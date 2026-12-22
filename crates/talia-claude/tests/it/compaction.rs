//! What is read out of a transcript for a compaction in the background, on
//! upstream's answers for the same sessions (`tests/oracle/compaction.mjs`).

use serde_json::{Value, json};
use talia_claude::compaction::retained_budget;
use talia_claude::compaction::transcript::{self, Entry, ReadOptions, Reader, Transcript};

const FIXTURE: &str = include_str!("../fixtures/compaction.json");

fn read(text: &str, options: ReadOptions) -> Transcript {
    let mut reader = Reader::new(options);
    for piece in text.as_bytes().chunks(89) {
        reader.push(piece);
    }
    reader.end()
}

fn uuids(entries: &[&Entry]) -> Vec<Option<String>> {
    let uuid = |entry: &&Entry| entry.uuid().map(str::to_owned);
    entries.iter().map(uuid).collect()
}

fn answer(case: &Value) -> Value {
    let text = |key: &str| case[key].as_str();
    let (source, copy) = (text("source").unwrap(), text("copy").unwrap());
    let (cut, cursor) = (text("cut"), text("cursor"));
    let parsed = read(
        source,
        ReadOptions {
            live: true,
            keep_after: cut.map(str::to_owned),
            digest: true,
        },
    );
    let copied = read(copy, ReadOptions::default());
    let entries = parsed.entries.as_deref();
    let copy_entries = copied.entries.as_deref();
    let tail = cut.zip(copy_entries).and_then(|(cut, copy)| {
        transcript::tail(&transcript::TailInput {
            source: entries,
            settled_cursor: cursor,
            copy,
            source_session: "src",
            copy_session: "copy",
            cut_point: cut,
        })
    });
    let tail = tail.map(|tail| {
        let mut made = 0;
        let lines = tail.lines(|| {
            made += 1;
            format!("n{made}")
        });
        let retained = tail.retained.as_deref();
        let budget = retained.map(|kept| {
            let used = retained_budget(kept);
            json!({ "bytesUsed": used.bytes, "pagesUsed": used.pages })
        });
        json!({
            "size": tail.size(),
            "lines": lines,
            "retained": retained.map(uuids),
            "budget": budget,
        })
    });
    let looked_for = cursor.unwrap_or("none");
    let (found, sources) = transcript::cursor_in(copy_entries, looked_for);
    let detached: Vec<Value> = copy
        .split('\n')
        .filter(|line| line.contains("\"backgroundTaskId\""))
        .map(|line| {
            let detached = transcript::detach_task(line, "src").unwrap();
            detached.unwrap_or_else(|| line.to_owned()).into()
        })
        .collect();
    json!({
        "entries": entries.map(<[Entry]>::len),
        "backgroundTasks": parsed.background_tasks,
        "endsWithNewline": parsed.ends_with_newline,
        "digest": parsed.digest,
        "cutPoint": transcript::cut_point(entries),
        "unused": [
            transcript::is_unused_copy(copy_entries, None),
            transcript::is_unused_copy(copy_entries, cut),
        ],
        "tail": tail,
        "cursor": { "found": found, "sources": sources },
        "copyOf": transcript::copy_of(copy_entries, "src", looked_for),
        "detached": detached,
    })
}

#[test]
fn transcripts_are_read_as_upstream_reads_them() {
    let cases: Vec<Value> = serde_json::from_str(FIXTURE).unwrap();
    assert!(cases.len() > 150);
    let mut wrong = Vec::new();
    for case in &cases {
        let ours = answer(case);
        let theirs = &case["expected"];
        for (key, theirs) in theirs.as_object().unwrap() {
            if ours[key] != *theirs {
                let name = &case["name"];
                wrong.push(format!("{name} {key}: {} and not {theirs}", ours[key]));
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}
