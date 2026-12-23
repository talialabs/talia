//! The driver as the server sees it: `ClaudeDriver.ts` and `makeClaudeAdapter`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use async_trait::async_trait;
use serde_json::Value;
use talia_kernel::{Cause, DriverFactory};
use talia_model::*;
use talia_provider::{
    AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, SelectionTransition,
};

use crate::catalog::Catalog;
use crate::host::Host;
use crate::session;
use crate::settings::{Instance, parse_instance};
use crate::skills::{self, Skills};

pub(crate) const DRIVER: &str = "claudeAgent";

pub(crate) fn driver() -> ProviderDriverKind {
    ProviderDriverKind::try_from(DRIVER.to_owned()).expect("the name is not blank")
}

/// A protocol error, the kind upstream wraps its own findings in.
pub(crate) fn protocol(detail: impl Into<String>) -> AdapterError {
    AdapterError::Protocol {
        driver: driver(),
        detail: detail.into(),
        reason: None,
        payload: None,
        cause: None,
    }
}

/// `ClaudeProviderCapabilities`.
pub fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

pub struct ClaudeFactory {
    host: Host,
}

impl ClaudeFactory {
    pub fn new(host: Host) -> Self {
        Self { host }
    }
}

impl DriverFactory for ClaudeFactory {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    /// Reads Claude's settings files once, for the entrypoint they may set.
    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        let (settings, variables) = parse_instance(config).map_err(talia_kernel::cause)?;
        // Its sessions put talia's own tools' questions to the person.
        self.host.mcp.approvals.shown_by(instance);
        let places = self.host.places.clone();
        let home = Instance::new(settings, &variables, &self.host.process_env, places);
        Ok(Arc::new(ClaudeAdapter(Arc::new(Adapter {
            id: instance.clone(),
            driver: driver(),
            continuation_key: home.continuation_key(),
            instance: Arc::new(home),
            host: self.host.clone(),
            running_skills: Mutex::default(),
            missing: Mutex::default(),
            adopted: Mutex::default(),
            memory: talia_claude_events::Memory::default(),
        }))))
    }
}

/// What all sessions of an instance share.
pub(crate) struct Adapter {
    pub id: ProviderInstanceId,
    pub driver: ProviderDriverKind,
    pub continuation_key: String,
    pub instance: Arc<Instance>,
    pub host: Host,
    /// The skills each running turn began with, so that a queued message can be
    /// checked without the disk (`runningTurnSkills`).
    running_skills: Mutex<HashMap<ProviderThreadId, (ProviderTurnId, Arc<Skills>)>>,
    /// Native threads Claude Code said it does not have, so that resuming one
    /// fails into a new session. Kept here because an idle session closes
    /// before the message is sent again (`missingNativeThreads`).
    pub missing: Mutex<HashSet<String>>,
    /// What its sessions' events know beyond their own end.
    pub memory: talia_claude_events::Memory,
    /// The native threads that moved to a compacted copy, with the context size
    /// Claude first measured there. They are not copied again until they have
    /// grown (`adoptedCompactions`).
    adopted: Mutex<HashMap<String, Option<u64>>>,
}

impl Adapter {
    /// The manifest's models as they are now, with the user's own.
    pub fn loaded_catalog(&self) -> Arc<Catalog> {
        let custom = &self.instance.settings.custom_models;
        Arc::new(self.host.models.catalog().with_custom_models(custom))
    }

    pub fn adopted(&self) -> MutexGuard<'_, HashMap<String, Option<u64>>> {
        self.adopted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn running_skills(
        &self,
    ) -> MutexGuard<'_, HashMap<ProviderThreadId, (ProviderTurnId, Arc<Skills>)>> {
        self.running_skills
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn turn_has_skills(
        &self,
        thread: ProviderThreadId,
        turn: ProviderTurnId,
        skills: Arc<Skills>,
    ) {
        self.running_skills().insert(thread, (turn, skills));
    }

    pub fn turn_ended(&self, turn: &ProviderTurnId) {
        self.running_skills().retain(|_, (of, _)| of != turn);
    }
}

struct ClaudeAdapter(Arc<Adapter>);

#[async_trait]
impl ProviderAdapter for ClaudeAdapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.0.driver
    }

    fn continuation_key(&self) -> String {
        self.0.continuation_key.clone()
    }

    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Ok(capabilities().clone())
    }

    /// `turnScopedSelectionTransition`: a turn starts with its own selection.
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Ok(SelectionTransition::ApplyOnNextTurn)
    }

    /// A skill only expands in a turn of its own, so a steer that names one
    /// would wait for the end of the turn unread.
    async fn needs_own_turn(&self, text: &str, thread: &ProviderThreadId) -> bool {
        let skills = self.0.running_skills();
        let skills = skills.get(thread);
        skills.is_some_and(|(_, skills)| skills::plan(text, skills, 0).is_some())
    }

    async fn open_session(&self, input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        session::open(Arc::clone(&self.0), &input)
    }
}
