//! What a letter reads of the older settled threads, counted.

use std::sync::atomic::Ordering;

use anyhow::Result;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

use crate::kept::Older;
use crate::read::{self, Cancelled, Reader};
use crate::subjects::OlderSettled;
use crate::titles::{self, OlderSearch};

struct Letters {
    store: Store,
    reader: Reader,
    kept: Older,
    _directory: TempDir,
}

const THREADS: &str = "
    INSERT INTO projection_projects
      (project_id, title, workspace_root, scripts_json, created_at, updated_at)
    VALUES ('project:a', 'Widgets', '/work/a', '[]',
            '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');
    WITH RECURSIVE n(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM n WHERE n < 5)
    INSERT INTO orchestration_v2_projection_threads
      (thread_id, project_id, title, default_provider, runtime_mode, interaction_mode,
       created_at, updated_at, payload_json, provider_instance_id, fork_run_ids_json)
    SELECT 'thread:' || n, 'project:a', 'release ' || n, 'codex', 'full-access', 'default',
      '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z',
      json_object('id', 'thread:' || n, 'projectId', 'project:a', 'title', 'release ' || n,
        'createdAt', '2026-01-01T00:00:00.000Z', 'settledOverride', 'settled',
        'settledAt', '2026-01-02T00:00:00.000Z', 'lineage', json_object()),
      'codex', '[]'
    FROM n;";

impl Letters {
    async fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
        let letters = Self {
            reader: Reader::new(store.clone(), read::turns()),
            store,
            kept: Older::default(),
            _directory: directory,
        };
        letters.write(THREADS).await?;
        Ok(letters)
    }

    async fn write(&self, statements: &'static str) -> Result<()> {
        self.store
            .write(move |tx| {
                tx.execute_batch(statements)?;
                Ok::<_, talia_store::Error>(())
            })
            .await?;
        Ok(())
    }

    /// One letter: the threads found, sorted, and how many rows were read and
    /// decoded for it.
    async fn type_in(
        &self,
        query: &str,
        label: Option<&str>,
    ) -> Result<(Vec<String>, usize, usize)> {
        let search = OlderSearch {
            query: query.to_owned(),
            older: OlderSettled {
                before: "2026-06-01T00:00:00.000Z".to_owned(),
                project_ids: None,
            },
            environment_label: label.map(str::to_owned),
            message_thread_ids: Vec::new(),
        };
        let cancelled = Cancelled::default();
        let mut found =
            titles::older_settled(&self.reader, &self.kept, &cancelled, 0, search).await?;
        found.sort();
        Ok((
            found,
            self.kept.reads.rows.swap(0, Ordering::SeqCst),
            self.kept.reads.decoded.swap(0, Ordering::SeqCst),
        ))
    }
}

fn threads(numbers: &[u32]) -> Vec<String> {
    numbers.iter().map(|n| format!("thread:{n}")).collect()
}

#[tokio::test]
async fn the_next_letter_reads_nothing_while_nothing_is_written() -> Result<()> {
    let letters = Letters::new().await?;
    let all = threads(&[1, 2, 3, 4, 5]);
    assert_eq!(letters.type_in("re", None).await?, (all.clone(), 5, 5));
    assert_eq!(letters.type_in("rel", None).await?, (all.clone(), 0, 0));
    assert_eq!(letters.type_in("rele", None).await?, (all.clone(), 0, 0));
    // Another name for this environment is another thing to match.
    assert_eq!(letters.type_in("rele", Some("Desk")).await?, (all, 5, 5));
    Ok(())
}

#[tokio::test]
async fn after_a_write_only_what_changed_is_decoded_again() -> Result<()> {
    let letters = Letters::new().await?;
    letters.type_in("release", None).await?;

    letters
        .write(
            "UPDATE orchestration_v2_projection_threads SET payload_json =
               json_set(payload_json, '$.title', 'parser') WHERE thread_id = 'thread:1'",
        )
        .await?;
    let left = threads(&[2, 3, 4, 5]);
    assert_eq!(letters.type_in("release", None).await?, (left, 5, 1));
    assert_eq!(
        letters.type_in("parser", None).await?,
        (threads(&[1]), 0, 0)
    );

    // Deleted, archived and unsettled threads go.
    letters
        .write(
            "UPDATE orchestration_v2_projection_threads
               SET deleted_at = '2026-01-03T00:00:00.000Z' WHERE thread_id = 'thread:2';
             UPDATE orchestration_v2_projection_threads
               SET archived_at = '2026-01-03T00:00:00.000Z' WHERE thread_id = 'thread:3';
             UPDATE orchestration_v2_projection_threads SET payload_json =
               json_set(payload_json, '$.settledOverride', 'active')
             WHERE thread_id = 'thread:4';",
        )
        .await?;
    assert_eq!(
        letters.type_in("release", None).await?,
        (threads(&[5]), 2, 0)
    );

    // Settled again, after the time the client asks before: not an older one.
    letters
        .write(
            "UPDATE orchestration_v2_projection_threads SET payload_json =
               json_set(payload_json, '$.settledOverride', 'settled',
                 '$.settledAt', '2026-07-01T00:00:00.000Z')
             WHERE thread_id = 'thread:4'",
        )
        .await?;
    assert_eq!(
        letters.type_in("release", None).await?,
        (threads(&[5]), 2, 0)
    );
    letters
        .write(
            "UPDATE orchestration_v2_projection_threads SET payload_json =
               json_set(payload_json, '$.settledAt', '2026-01-04T00:00:00.000Z')
             WHERE thread_id = 'thread:4'",
        )
        .await?;
    assert_eq!(
        letters.type_in("release", None).await?,
        (threads(&[4, 5]), 3, 1)
    );

    // A renamed project is every thread's.
    letters
        .write("UPDATE projection_projects SET title = 'Gadgets'")
        .await?;
    assert_eq!(letters.type_in("gadgets", None).await?.2, 3);
    Ok(())
}
