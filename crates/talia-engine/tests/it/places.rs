//! Turns that wait for a launch slot give their place in the worker back.

use std::sync::Arc;

use async_trait::async_trait;
use talia_kernel::testing::id;
use talia_kernel::*;
use talia_model::RunAttemptId;
use tokio_util::sync::CancellationToken;

use crate::support::*;

/// One instance is at its limit; the engine asks for nothing else.
struct AtLimit;

#[async_trait]
impl DelegateLaunches for AtLimit {
    async fn acquire(&self, _: DelegatedLaunch) -> Result<Box<dyn Admission>, LaunchError> {
        Err(LaunchError::NotOurs)
    }
    async fn accepted(&self, _: &RunAttemptId) {}
    async fn finish(&self, _: &RunAttemptId, _: bool) {}
    async fn observe(&self, _: LimitReport<'_>) {}
    async fn restore(&self, _: StoredLimit) {}
    async fn quota_blocks(&self) -> Vec<QuotaBlock> {
        vec![(id("codex"), None)]
    }
}

/// Logs `<id> <capacity> <resend>`, lets its place go and never ends.
struct Waits(Log);

#[async_trait]
impl EffectHandler for Waits {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _: bool,
        _: CancellationToken,
    ) -> Result<(), EffectError> {
        self.0.add(format!("{} without a slot", effect.id));
        Ok(())
    }

    async fn execute_in_slot(
        &self,
        effect: &PendingEffect,
        _: bool,
        _: CancellationToken,
        slot: LaunchSlot,
    ) -> Result<(), EffectError> {
        if let Some(resend) = &slot.resend {
            assert!(resend.set_waiting(true).await.expect("set"));
        }
        self.0.add(format!("{} {}", effect.id, slot.capacity));
        (slot.release)();
        std::future::pending().await
    }
}

fn start(run: &str) -> EffectRequest {
    EffectRequest::TurnStart { run_id: id(run) }
}

async fn server(log: &Log) -> Server {
    let log = log.clone();
    let server = Build::default().with(move |app| {
        app.provides::<dyn DelegateLaunches>(Arc::new(AtLimit));
        app.effect("provider-turn.start", Arc::new(Waits(log.clone())));
    });
    server.start().await;
    settle().await;
    server
}

#[tokio::test]
async fn waiting_turns_leave_the_last_places_to_others() {
    let log = Log::default();
    let server = server(&log).await;
    for n in 0..70 {
        server
            .outbox
            .add(&format!("e{n}"), &format!("t{n}"), start("r"));
    }
    settle().await;
    // No time passed: without the release there would be twenty.
    assert_eq!(log.all().len(), 64);
    assert_eq!(log.all()[0], "e0 19");
    assert_eq!(
        server.outbox.filters(),
        [
            DelegateFilter::None,
            DelegateFilter::Blocked(vec![(id("codex"), None)]),
            DelegateFilter::All,
        ]
    );
}

#[tokio::test]
async fn only_the_first_try_of_a_resent_prompt_is_taken_out_of_its_count() {
    let log = Log::default();
    let server = server(&log).await;
    for (name, command) in [
        ("resent", "command:restart-resend:r"),
        ("tried", "command:restart-resend:r"),
        ("other", "command:restart-resend:x"),
    ] {
        server.outbox.add_silently(name, name, start("r"));
        server.outbox.with(name, |row| {
            row.effect.command_id = id(command);
            row.attempts = u32::from(name == "tried");
        });
    }
    server.outbox.add("last", "last", start("r"));
    settle().await;
    assert_eq!(log.all().len(), 4);
    assert_eq!(server.outbox.resends(), [("resent".to_owned(), true)]);
}
