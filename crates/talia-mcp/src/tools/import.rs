//! `talia_import`: everything of T3 Code on this computer, brought into talia
//! by an agent together with the person. Upstream has no such tool; it is
//! listed only where the other app is there. The import itself is
//! `talia-import`'s: the agent looks, tells, and goes through what is left.
//!
//! SECURITY: the person says yes, not the agent. The question goes the way of
//! those about push hooks, and only an answer given in the app counts, also for
//! an agent that asks nobody else for anything.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Registry, Want};
use talia_kernel::{AppImport, Cause};

use super::access::{Services, unavailable};
use crate::caller::Who;
use crate::client_input::{Approval, Question};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput, add_tool};

const QUESTION: &str = "import-from-other-app";

const AFTER_LOOK: &str = "Tell the user in a few sentences what would come, what would not, that \
    nothing which is here changes, and how much disk space it needs while it runs and afterwards. \
    Then call `import`, which asks them for a yes. If there is too little space, say how much to \
    free and what the report says that they can do, and delete nothing yourself.";
const AFTER_IMPORT: &str = "Tell the user in a few sentences what came, what did not and why. If \
    not all of it is here, say so first. Then go through what is left to do one at a time: say \
    what it is and where, do with them what you can, and wait for their word before the next. Ask \
    before the steps marked as only for moving: do they go on using T3 Code beside talia, or move \
    to talia for good? Do those steps only if they move. Never ask for a key, a token or a \
    password in the chat; they type it in the settings.";

struct Import {
    services: Arc<Services>,
    import: Want<dyn AppImport>,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let tool = Import {
        services: Arc::clone(services),
        import: app.wants(),
    };
    add_tool(app, "talia_import", tool);
}

fn denied(why: &str) -> ToolError {
    ToolError::orchestrator("capability_denied", why)
}

/// What went wrong with all its causes: the agent tells the person.
fn failed(error: &Cause) -> ToolError {
    let mut words = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        let more = error.to_string();
        if !words.contains(&more) {
            words = format!("{words}: {more}");
        }
        source = error.source();
    }
    ToolError::orchestrator("orchestration_error", words)
}

#[async_trait]
impl Tool for Import {
    fn is_available(&self) -> bool {
        self.import.get().is_some_and(|it| it.usual().is_some())
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let import = self.import.get();
        let import = import.ok_or_else(|| unavailable("nothing here imports"))?;
        let Who::Agent(grant) = &call.caller.who else {
            return Err(denied("Only an agent of this talia can import into it."));
        };
        if grant.subagent {
            return Err(denied(
                "Only the agent of the thread that a person writes to can import.",
            ));
        }
        let calling = self.services.acting_caller(&call.caller).await?;
        if calling.link_origin().is_some() {
            return Err(denied(
                "This work was started from another machine; import from an agent there.",
            ));
        }
        let from = call.arguments.get("from").and_then(Value::as_str);
        let home = match from.filter(|from| !from.trim().is_empty()) {
            Some(from) => PathBuf::from(from),
            None => { import.usual() }.ok_or_else(|| {
                let words =
                    "T3 Code is not at its usual place, ~/.t3. Say where it is with `from`.";
                ToolError::orchestrator("invalid_request", words)
            })?,
        };
        let thread = grant.thread_id.as_str();
        let look = import.look(&home, thread).await;
        let look = look.map_err(|error| failed(&error))?;
        if call.arguments.get("action").and_then(Value::as_str) != Some("import") {
            let answer = json!({
                "status": "looked",
                "canImport": look.refused.is_none(),
                "report": look.report,
                "next": AFTER_LOOK,
            });
            return Ok(answer.into());
        }
        if let Some(why) = look.refused {
            return Err(ToolError::orchestrator("orchestration_error", why));
        }
        let input = call.caller.input.as_deref();
        let input = input.filter(|input| input.is_shown()).ok_or_else(|| {
            denied(
                "The app cannot ask the user for a yes through this kind of agent. An agent of \
                 Claude Code or Codex can import, in a new thread.",
            )
        })?;
        // The question names only some of the keys.
        let keys = look.keys.as_deref().unwrap_or_default().join("\n");
        let question = Question {
            key: QUESTION,
            // The answer is to these words about this home and these keys.
            state: format!("{}\n{}\n{keys}", look.home.display(), look.question),
            message: look.question,
            push_hooks: None,
        };
        match input.ask(question).await {
            Approval::Accepted => {}
            // Never read: the question is this call's answer.
            Approval::Asked => return Err(denied("Waiting for approval.")),
            Approval::Unavailable => {
                return Err(denied("This client cannot ask the user for a yes."));
            }
            Approval::Declined | Approval::Unconfirmed => {
                return Err(denied(
                    "The user did not say yes. Nothing was imported. Ask them what they want \
                     before you try again.",
                ));
            }
        }
        let done = import
            .bring(&look.home, thread, look.keys.as_deref())
            .await
            .map_err(|error| failed(&error))?;
        let answer = json!({
            "status": "imported",
            "allOfItIsHere": done.is_complete,
            "report": done.report,
            "next": AFTER_IMPORT,
        });
        Ok(answer.into())
    }
}
