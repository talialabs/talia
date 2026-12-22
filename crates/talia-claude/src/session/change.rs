//! Changes of an open session: `applyModelSelection` and `applyThreadTitle` of
//! `ClaudeAdapter.ts`.

use talia_claude_cli::Query;
use talia_claude_events::ProcessId;
use talia_model::{ModelSelection, ProviderThread};

use super::{Live, Shared, State, TEN_SECONDS, native_id};
use crate::catalog::Selection;

impl Shared {
    /// `applySelectionLiveUnlocked`; the caller holds [`Shared::turns`]. A
    /// change that fails leaves the model unknown, so it is set again.
    pub(super) async fn apply_selection(
        &self,
        process: ProcessId,
        query: &Query,
        current: &Selection,
        next: &Selection,
    ) -> Result<(), talia_claude_cli::Error> {
        self.with_live(process, |live| live.pending_selection = None);
        let changed = async {
            if current.query_identity.is_empty() || current.api_model_id != next.api_model_id {
                query.set_model(Some(&next.api_model_id)).await?;
            }
            query.apply_flag_settings(next.live_settings()).await
        };
        let changed = changed.await;
        self.with_live(process, |live| match &changed {
            Ok(()) => live.selection = next.clone(),
            Err(_) => live.selection.query_identity.clear(),
        });
        changed
    }

    pub(super) fn with_live(&self, process: ProcessId, change: impl FnOnce(&mut Live)) {
        let mut state = self.lock();
        if let Some(live) = state.live.as_mut().filter(|live| live.process == process) {
            change(live);
        }
    }

    /// `applyModelSelection`: the thread got another model or option.
    pub(super) async fn select(&self, thread: &ProviderThread, wanted: &ModelSelection) {
        let _turns = self.turns.lock().await;
        let place = {
            let mut state = self.lock();
            let live = state.live_of(thread);
            live.map(|live| (live.cwd.clone(), live.launch_settings.clone()))
        };
        let Some((cwd, launch)) = place else {
            return;
        };
        let next = self
            .models_for(cwd.as_deref(), launch.as_ref())
            .compile(wanted);
        let (process, query, current) = {
            let mut state = self.lock();
            let Some(live) = state.live_of(thread) else {
                return;
            };
            let current = &live.selection;
            if current.query_identity == next.query_identity || !current.can_become(&next) {
                live.pending_selection = None;
                return;
            }
            // Another model waits for the end of the turn: a run has one model.
            if current.api_model_id != next.api_model_id {
                let fits = live.opened_mode == live.policy.permission_mode.as_str();
                live.pending_selection = fits.then_some(next);
                return;
            }
            (live.process, live.query.clone(), live.selection.clone())
        };
        if let Err(error) = self.apply_selection(process, &query, &current, &next).await {
            tracing::warn!(%error, "Claude refused the new model selection");
        }
    }

    /// The model that [`Self::select`] kept back, once the turn is over.
    pub(super) async fn select_pending(&self, process: ProcessId) {
        let _turns = self.turns.lock().await;
        let (query, current, next) = {
            let mut state = self.lock();
            // A turn that started meanwhile has its own selection.
            if state.events.active_turn().is_some() {
                return;
            }
            let live = state.live.as_mut();
            let Some(live) = live.filter(|live| live.process == process && !live.stopping) else {
                return;
            };
            let Some(next) = live.pending_selection.take() else {
                return;
            };
            (live.query.clone(), live.selection.clone(), next)
        };
        self.apply_before_wake(process, &query, &current, &next)
            .await;
    }

    /// `applySelectionBeforeWake`: Claude may go on by itself at any moment, and
    /// a change it refuses or does not answer must not cost that.
    pub(super) async fn apply_before_wake(
        &self,
        process: ProcessId,
        query: &Query,
        current: &Selection,
        next: &Selection,
    ) {
        let clock = &self.adapter.host.env.clock;
        let applying = self.apply_selection(process, query, current, next);
        match talia_prims::clock::timeout(&**clock, TEN_SECONDS, applying).await {
            Some(Ok(())) => {}
            Some(Err(error)) => tracing::warn!(%error, "Claude refused the new model selection"),
            None => {
                tracing::warn!("Claude did not answer the new model selection");
                self.with_live(process, |live| live.selection.query_identity.clear());
            }
        }
    }

    /// `applyThreadTitle`: `claude --resume` shows it.
    pub(super) async fn retitle(&self, thread: &ProviderThread, title: &str) {
        let live = {
            let mut state = self.lock();
            let live = state.live_of(thread);
            live.map(|live| (live.query.clone(), live.native.clone()))
        };
        if let Some((query, native)) = live {
            self.apply_title(&query, &native, title).await;
        }
    }

    /// `applySessionTitle`. One that did not take is tried again next turn.
    pub(super) async fn apply_title(&self, query: &Query, native: &str, title: &str) {
        if self.lock().events.applied_title(native) == Some(title) {
            return;
        }
        let clock = &self.adapter.host.env.clock;
        let answer =
            talia_prims::clock::timeout(&**clock, TEN_SECONDS, query.rename_session(title)).await;
        let applied = matches!(answer, Some(Ok(()))).then_some(title);
        self.lock().events.title_applied(native, applied);
    }
}

impl State {
    /// `liveQueryForThread`: the CLI of this thread, unless it is on its way
    /// out.
    fn live_of(&mut self, thread: &ProviderThread) -> Option<&mut Live> {
        let native = self.events.native_thread_id(native_id(thread)?).to_owned();
        let live = self.live.as_mut();
        live.filter(|live| live.native == native && !live.stopping)
    }
}
