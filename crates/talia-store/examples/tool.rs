//! For upstream/check-interop.mjs and for measuring by hand.
//!
//!   tool migrate <state-dir> [through]   open, print what was applied, close
//!   tool hold <state-dir>                own the database until stdin closes
//!   tool bench <state-dir>               time small write transactions

use std::io::Read;
use std::time::Instant;

use talia_store::{Error, Options, Query, StateDir, Store};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [command, directory, rest @ ..] = arguments.as_slice() else {
        anyhow::bail!("usage: tool migrate|hold|bench <state-dir> [through]");
    };
    let mut options = Options::new(StateDir::new(directory));
    if let Some(through) = rest.first() {
        options.migrate_through = through.parse()?;
    }
    let started = Instant::now();
    let store = Store::open(options).await?;
    match command.as_str() {
        "migrate" => println!(
            "applied {} in {:?}",
            store.applied_migrations().len(),
            started.elapsed()
        ),
        "hold" => {
            println!("held");
            tokio::task::spawn_blocking(|| std::io::stdin().read_to_end(&mut Vec::new())).await??;
        }
        "bench" => bench(&store).await?,
        other => anyhow::bail!("unknown command {other}"),
    }
    store.close().await;
    Ok(())
}

/// One transaction: an event and its receipt, as a small command writes.
fn append(
    store: &Store,
    name: &str,
    n: u32,
) -> impl Future<Output = Result<(), Error>> + use<> {
    let id = format!("{name}-{n}");
    store.write(move |tx| {
        let payload = r#"{"threadId":"bench","text":"a short message of ordinary length"}"#;
        tx.run(
            "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, \
             stream_version, event_type, occurred_at, actor_kind, payload_json, metadata_json) \
             VALUES (?1, 'thread', ?2, ?3, 'bench', '2026-01-01T00:00:00.000Z', 'server', ?4, '{}')",
            (&id, &id, n, payload),
        )?;
        tx.run(
            "INSERT INTO orchestration_command_receipts (command_id, aggregate_kind, \
             aggregate_id, accepted_at, result_sequence, status) \
             VALUES (?1, 'thread', ?1, '2026-01-01T00:00:00.000Z', ?2, 'accepted')",
            (&id, n),
        )?;
        Ok(())
    })
}

async fn bench(store: &Store) -> anyhow::Result<()> {
    const COUNT: u32 = 20_000;
    let started = Instant::now();
    for n in 0..COUNT {
        append(store, "awaited", n).await?;
    }
    report("one at a time", COUNT, started);

    let started = Instant::now();
    let pending: Vec<_> = (0..COUNT).map(|n| append(store, "queued", n)).collect();
    for write in pending {
        write.await?;
    }
    report("queued", COUNT, started);

    // What group commit could gain at most: the same rows, 100 to a commit.
    let started = Instant::now();
    for batch in 0..COUNT / 100 {
        store
            .write(move |tx| -> Result<(), Error> {
                for n in batch * 100..(batch + 1) * 100 {
                    tx.run(
                        "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, \
                         stream_version, event_type, occurred_at, actor_kind, payload_json, \
                         metadata_json) VALUES (?1, 'thread', ?1, ?2, 'bench', 'x', 'server', \
                         '{}', '{}')",
                        (format!("batched-{n}"), n),
                    )?;
                }
                Ok(())
            })
            .await?;
    }
    report("100 rows to a transaction", COUNT, started);
    Ok(())
}

fn report(name: &str, count: u32, started: Instant) {
    let seconds = started.elapsed().as_secs_f64();
    println!("{name}: {:.0}/s", f64::from(count) / seconds);
}
