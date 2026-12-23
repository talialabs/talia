//! Letting go of a thread. Codex lets one app-server write to a thread, for as
//! long as the thread is loaded there: another account, or another program, can
//! go on with it only afterwards.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use talia_model::ProviderThread;
use talia_prims::clock::timeout;
use tokio_util::sync::CancellationToken;

const ONE_SECOND: Duration = Duration::from_secs(1);

use super::{Failed, Shared, State, TEN_SECONDS, required_native_id};

impl Failed {
    /// Codex refuses to load what it is still unloading.
    pub(super) fn is_closing(&self) -> bool {
        regex!(CLOSING, r"(?i)(?-u:\b)thread \S+ is closing(?-u:\b)");
        self.refusal()
            .is_some_and(|error| CLOSING.is_match(&error.message))
    }

    /// Codex has nothing of the thread that it could archive.
    fn has_no_rollout(&self) -> bool {
        regex!(MISSING, r"(?i)(?-u:\b)no rollout found(?-u:\b)");
        self.refusal()
            .is_some_and(|error| MISSING.is_match(&error.message))
    }
}

impl State {
    /// `thread/closed`.
    pub(super) fn closed(&mut self, native: &str) {
        self.loads.remove(native);
        if let Some(closing) = self.closings.remove(native) {
            closing.cancel();
        }
    }
}

impl Shared {
    /// Another writer can take the thread, and its goal with it.
    fn leave(&self, native: &str) {
        let mut state = self.lock();
        state.allowed.remove(native);
        state.events.goal_load_over(native);
    }

    /// `unloadThread`, without an archive.
    pub(super) async fn unload(
        self: &Arc<Self>,
        thread: &ProviderThread,
        await_closed: bool,
    ) -> Result<(), Failed> {
        let native = required_native_id(thread)?;
        self.leave(native);
        let closing = self.unsubscribe(native).await?;
        if await_closed {
            tokio::select! {
                () = closing.cancelled() => {}
                // Its threads went with the app-server.
                () = self.ended.cancelled() => {}
            }
        }
        self.end_what_ran(thread, native).await;
        Ok(())
    }

    /// `unloadThread` with an archive, which unloads the thread at once and
    /// without `thread/closed`. The next turn takes it out again. What another
    /// server goes on with is not talia's to archive, and is only unloaded.
    pub(super) async fn archive(self: &Arc<Self>, thread: &ProviderThread) -> Result<(), Failed> {
        let native = required_native_id(thread)?;
        if self.adapter.host.is_shared(native) {
            return self.unload(thread, false).await;
        }
        self.leave(native);
        let (is_archived, is_loaded) = {
            let state = self.lock();
            let is_loaded = state.loads.contains_key(native);
            (state.archived.contains(native), is_loaded)
        };
        if !is_archived && (is_loaded || !self.is_in_archive(native).await) {
            let params = json!({ "threadId": native });
            let archived = self.client.request("thread/archive", Some(params)).await;
            if let Err(error) = archived {
                let error = Failed::from(error);
                // Asking again would not find it either.
                if error.has_no_rollout() {
                    self.lock().archived.insert(native.to_owned());
                }
                return Err(error);
            }
        }
        {
            let mut state = self.lock();
            state.archived.insert(native.to_owned());
            state.loads.remove(native);
        }
        self.end_what_ran(thread, native).await;
        Ok(())
    }

    /// `wasArchivedByCodex`: by an earlier session, or by the user in another
    /// client. Codex would answer an archive with "no rollout found".
    async fn is_in_archive(&self, native: &str) -> bool {
        let params = json!({
            "archived": true, "includedThreadIds": [native], "modelProviders": [],
            "useStateDbOnly": true, "limit": 1,
        });
        let listed = self.client.request("thread/list", Some(params));
        let clock = &self.adapter.host.env.clock;
        let Some(Ok(listed)) = timeout(&**clock, ONE_SECOND, listed).await else {
            return false;
        };
        let mut threads = listed["data"].as_array().into_iter().flatten();
        threads.any(|thread| thread["id"] == native)
    }

    /// Codex reports no end of a turn in a thread that is gone.
    async fn end_what_ran(self: &Arc<Self>, thread: &ProviderThread, native: &str) {
        self.lock().events.abandon_starting(native);
        self.while_open(|state| !state.events.is_abandoned(native))
            .await;
        self.update(|state, now| state.events.unloaded(&thread.id, native, now));
    }

    /// `unsubscribeNativeThread`. The answer is cancelled once Codex has
    /// unloaded the thread.
    pub(super) async fn unsubscribe(&self, native: &str) -> Result<CancellationToken, Failed> {
        let (closing, waited_for) = {
            let mut state = self.lock();
            let waited_for = state.closings.contains_key(native);
            let closing = state.closings.entry(native.to_owned()).or_default();
            (closing.clone(), waited_for)
        };
        let params = json!({ "threadId": native });
        let answer = { self.client.request("thread/unsubscribe", Some(params)) }.await?;
        let nothing_to_close = match answer["status"].as_str() {
            Some("notLoaded") => true,
            Some("notSubscribed") => !waited_for,
            _ => false,
        };
        if nothing_to_close {
            let mut state = self.lock();
            state.closings.remove(native);
            state.loads.remove(native);
            closing.cancel();
        }
        Ok(closing)
    }

    /// Waits for a thread that is being unloaded, but not for ever.
    pub(super) async fn until_closed(&self, native: &str) {
        let closing = self.lock().closings.get(native).cloned();
        if let Some(closing) = closing {
            let clock = &self.adapter.host.env.clock;
            let _ = timeout(&**clock, TEN_SECONDS, closing.cancelled()).await;
        }
    }

    /// `/feedback`: Codex sends the logs of the thread to OpenAI, and says under
    /// which name.
    pub(super) async fn upload_feedback(
        &self,
        thread: &ProviderThread,
        reason: Option<String>,
    ) -> Result<String, Failed> {
        let native = required_native_id(thread)?;
        let mut params = json!({"classification": "bug", "includeLogs": true});
        if let Some(reason) = reason.filter(|reason| !reason.is_empty()) {
            params["reason"] = json!(reason);
        }
        params["threadId"] = json!(native);
        let answer = { self.client.request("feedback/upload", Some(params)) }.await?;
        let id = answer["threadId"].as_str().map(str::to_owned);
        id.ok_or_else(|| Failed::Refused("Codex named no feedback.".to_owned()))
    }
}
