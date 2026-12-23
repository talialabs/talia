//! A copy of a conversation: `forkThread`, and the copy that is made of a
//! conversation another server goes on with.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_model::*;
use talia_provider::ForkThread;

use super::rollback::{ended_after, native_turn};
use super::{Failed, Shared, required_native_id};
use crate::params::{self, ThreadParams, thread_params};

/// Where the copy ends.
#[derive(Default)]
struct Boundary {
    /// The last native turn in it.
    last: Option<String>,
    /// Without one, how many turns the copy has to forget.
    too_many: usize,
}

/// `resolveCodexForkBoundary`.
fn boundary(input: &ForkThread) -> Result<Boundary, Failed> {
    let Some(turn) = &input.turn else {
        return Ok(Boundary::default());
    };
    let source = &input.source.id;
    let turns = { input.source_turns.iter() }.filter(|it| it.provider_thread_id == *source);
    let after = ended_after(turns.clone(), turn).ok_or_else(|| {
        Failed::Refused(format!(
            "Cannot fork Codex thread from provider turn {turn}: source turn was not found in provider thread {source}."
        ))
    })?;
    let last = { turns.clone().find(|it| it.id == *turn) }.and_then(native_turn);
    Ok(match last {
        Some(last) => Boundary {
            last: Some(last.to_owned()),
            too_many: 0,
        },
        None => Boundary {
            last: None,
            too_many: after.len(),
        },
    })
}

impl Shared {
    /// `forkThread`.
    pub(super) async fn fork(
        self: &Arc<Self>,
        input: &ForkThread,
    ) -> Result<ProviderThread, Failed> {
        let native = required_native_id(&input.source)?;
        let boundary = boundary(input)?;
        let policy = input.runtime_policy.as_ref();
        let cwd = policy.and_then(|policy| policy.cwd.as_deref());
        let config = self.config(cwd, false).await?;
        let mcp = self.mcp(Some(&input.target_thread));
        let selection = input.model_selection.as_ref();
        let effort = selection.and_then(|it| params::effort(&self.adapter.models(), it));
        let mut params = thread_params(&ThreadParams {
            thread: Some(&input.target_thread),
            mcp: mcp.as_deref(),
            config: config.as_ref(),
            model: selection.map(|selection| selection.model.as_str()),
            policy,
            effort: effort.as_deref(),
            compaction: self.compaction(),
        });
        params.insert("threadId".into(), json!(native));
        params.insert("excludeTurns".into(), json!(true));
        if let Some(last) = &boundary.last {
            params.insert("lastTurnId".into(), json!(last));
        }
        let mut answer = self
            .load("thread/fork", native, &params, config.as_ref())
            .await?;
        if boundary.too_many > 0 {
            let copy = answer["thread"]["id"].as_str().unwrap_or_default();
            if !self.metadata(copy).await?.paginated {
                let turn = input
                    .turn
                    .as_ref()
                    .map_or("undefined", |turn| turn.as_str());
                return Err(Failed::Refused(format!(
                    "Cannot fork Codex thread {native} at provider turn {turn}: the source turn has no native Codex turn reference, and the forked thread uses legacy history which Codex 0.156 cannot revert."
                )));
            }
            answer = self.drop_newest(copy, boundary.too_many).await?;
        }
        let mut from = json!({ "providerThreadId": input.source.id });
        if let Some(turn) = &input.turn {
            from["providerTurnId"] = json!(turn);
        }
        let owner = json!(input.owner_node);
        Ok(self.record_of(json!(input.target_thread), &answer["thread"], owner, from)?)
    }

    /// A copy of a conversation that another server goes on with, all of it and
    /// with the model and folder it has. It keeps the ids of the turns. Returns
    /// the id of the copy, which is loaded here.
    pub(super) async fn copy(
        &self,
        thread: &ProviderThread,
        cwd: Option<&str>,
    ) -> Result<String, Failed> {
        let native = required_native_id(thread)?;
        let answer = self.load_as_saved("thread/fork", thread, cwd).await?;
        match answer["thread"]["id"].as_str() {
            Some(id) if id != native => Ok(id.to_owned()),
            _ => Err(Failed::Refused(format!(
                "Codex did not copy its thread {native}."
            ))),
        }
    }

    /// Loads a thread with the model and folder Codex saved for it: the
    /// session's are those of whichever thread came first.
    pub(super) async fn load_as_saved(
        &self,
        method: &'static str,
        thread: &ProviderThread,
        cwd: Option<&str>,
    ) -> Result<Value, Failed> {
        let native = required_native_id(thread)?;
        let config = self.config(cwd, false).await?;
        let app_thread = thread.app_thread_id.as_ref();
        let mcp = self.mcp(app_thread);
        let mut params = thread_params(&ThreadParams {
            thread: app_thread,
            mcp: mcp.as_deref(),
            config: config.as_ref(),
            model: None,
            policy: None,
            effort: None,
            compaction: self.compaction(),
        });
        params.insert("threadId".into(), json!(native));
        params.insert("excludeTurns".into(), json!(true));
        self.load(method, native, &params, config.as_ref()).await
    }
}
