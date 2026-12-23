//! Every method of `Reads` answers. A method added to the trait has a default
//! body that returns `NotBuilt`, so whatever calls it fails only at run time;
//! this fails first.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use talia_kernel::{ReadError, Reads, RecordFilter};
use talia_model::*;
use talia_reads::SqlReads;
use talia_store::{Options, StateDir, Store};

/// The trait's source, to know which methods it has.
const TRAIT: &str = include_str!("../../../talia-kernel/src/reads.rs");

fn declared() -> Result<BTreeSet<&'static str>> {
    let (_, body) = TRAIT.split_once("pub trait Reads").context("the trait")?;
    let (body, _) = body.split_once("\n}").context("the end of the trait")?;
    Ok(body
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("async fn "))
        .filter_map(|signature| signature.split_once('('))
        .map(|(name, _)| name)
        .collect())
}

#[tokio::test]
async fn no_read_answers_not_built() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    let reads = SqlReads::new(store);
    let thread = ThreadId::new("thread:none")?;
    let run = RunId::new("run:none")?;
    let tail = talia_kernel::ItemTail {
        run_ids: vec![Some(run.clone())],
        types: vec!["user_message"],
        limit: 3,
        before: Some((7, talia_model::TurnItemId::new("turn-item:none")?)),
    };
    let item = TurnItemId::new("item:none")?;
    let provider_thread = ProviderThreadId::new("pt:none")?;
    let command = CommandId::new("command:none")?;
    let node = NodeId::new("node:none")?;
    let message = MessageId::new("message:none")?;

    // Each method once, on an empty database: any answer but `NotBuilt` will do.
    let answers: Vec<(&str, Option<ReadError>)> = vec![
        ("find_thread", reads.find_thread(&thread).await.err()),
        (
            "thread_records",
            reads
                .thread_records(&thread, &[], RecordFilter::default())
                .await
                .err(),
        ),
        (
            "records_as_stored",
            reads
                .records_as_stored(&thread, &[], RecordFilter::default())
                .await
                .err(),
        ),
        ("turn_item", reads.turn_item(&thread, &item).await.err()),
        (
            "next_turn_item_ordinal",
            reads.next_turn_item_ordinal(&thread).await.err(),
        ),
        ("open_remote_tasks", reads.open_remote_tasks().await.err()),
        (
            "app_owned_children",
            reads.app_owned_children(&thread).await.err(),
        ),
        (
            "app_owned_task_thread",
            reads.app_owned_task_thread(&node).await.err(),
        ),
        (
            "has_provider_thread",
            reads
                .has_provider_thread(&thread, &provider_thread)
                .await
                .err(),
        ),
        (
            "has_unsettled_capture",
            reads.has_unsettled_capture(&thread).await.err(),
        ),
        (
            "effect_created_at",
            reads.effect_created_at("effect:none").await.err(),
        ),
        ("turn_start", reads.turn_start(&thread, &run).await.err()),
        ("message_count", reads.message_count(&thread).await.err()),
        (
            "effect_is_unsettled",
            reads.effect_is_unsettled("effect:none").await.err(),
        ),
        (
            "command_has_unsettled_effects",
            reads.command_has_unsettled_effects(&command).await.err(),
        ),
        (
            "live_nested_threads",
            reads.live_nested_threads(&thread).await.err(),
        ),
        ("visible_items", reads.visible_items(&thread).await.err()),
        (
            "fork_source_run_ids",
            reads.fork_source_run_ids(&thread).await.err(),
        ),
        (
            "is_run_shown_by_live_fork",
            reads.is_run_shown_by_live_fork(&thread, &run).await.err(),
        ),
        (
            "thread_attachment_ids",
            reads.thread_attachment_ids(&thread, false).await.err(),
        ),
        (
            "turn_item_tail",
            { reads.turn_item_tail(&thread, tail).await }.err(),
        ),
        ("folder_users", reads.folder_users().await.err()),
        ("group_members", reads.group_members("none").await.err()),
        ("has_provider_work", reads.has_provider_work().await.err()),
        ("threads_to_recover", reads.threads_to_recover().await.err()),
        (
            "recovery_records",
            reads.recovery_records(&thread).await.err(),
        ),
        (
            "command_effects",
            reads.command_effects(&command).await.err(),
        ),
        (
            "first_steers",
            reads.first_steers(&thread, &[message]).await.err(),
        ),
        (
            "threads_with_unread_steers",
            reads.threads_with_unread_steers().await.err(),
        ),
        (
            "threads_with_unsent_results",
            reads.threads_with_unsent_results().await.err(),
        ),
        (
            "threads_with_open_wakes",
            reads.threads_with_open_wakes().await.err(),
        ),
        (
            "owes_delegated_result",
            reads.owes_delegated_result(&thread).await.err(),
        ),
        (
            "stored_effect",
            reads.stored_effect("effect:none").await.err(),
        ),
    ];
    for (name, error) in &answers {
        assert!(
            !matches!(error, Some(ReadError::NotBuilt(_))),
            "{name} is not built"
        );
    }
    let called = answers
        .iter()
        .map(|(name, _)| *name)
        .collect::<BTreeSet<_>>();
    assert_eq!(declared()?, called, "call every method of Reads above");
    Ok(())
}
