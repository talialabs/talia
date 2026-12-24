//! `talia_report`: a fault in talia itself, which an agent met or its user
//! saw. Upstream has no such tool, so agents are told of it only once a person
//! ran `talia report agents --set on`. The report stays in a folder here
//! (`talia-reports`): nothing is sent.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Registry, Want};
use talia_kernel::{ProviderSnapshot, ProviderSnapshots};
use talia_prims::DateTimeUtc;
use talia_reports::{Circumstances, Draft, FiledBy, Folder, Refusal};

use super::access::{Calling, Services, unavailable};
use super::feedback::names_of;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput, add_tool};

struct Report {
    services: Arc<Services>,
    providers: Want<dyn ProviderSnapshots>,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let tool = Report {
        services: Arc::clone(services),
        providers: app.wants(),
    };
    add_tool(app, "talia_report", tool);
}

#[async_trait]
impl Tool for Report {
    fn is_available(&self) -> bool {
        self.folder().offered_to_agents()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let calling = self.services.acting_caller(&call.caller).await?;
        // The words would be another machine's, whose names nobody here knows.
        if calling.link_origin().is_some() {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This work was started from another machine; report the fault there.",
            ));
        }
        let text = |key: &str| {
            let value = call.arguments.get(key).and_then(Value::as_str);
            value.map(str::to_owned)
        };
        let draft = Draft {
            kind: text("kind").unwrap_or_default(),
            place: text("place").unwrap_or_default(),
            subject: text("subject"),
            expected: text("expected").unwrap_or_default(),
            actual: text("actual").unwrap_or_default(),
            steps: text("steps").unwrap_or_default(),
        };
        let providers = self.providers.get().map(|it| it.current());
        let providers = providers.unwrap_or_default();
        let private = self.private(&calling, &providers).await?;
        let own = calling.own("providerInstanceId");
        let own = providers
            .iter()
            .find(|it| Some(it.instance_id.as_str()) == own);
        let env = self.services.env.get();
        let (id, now) = (env.uuids.v7(), DateTimeUtc::now(&*env.clock));
        // The kind of agent. An instance's own name is its user's.
        let agent = own.map(|it| it.driver.to_string());
        let folder = self.folder();
        let filed = tokio::task::spawn_blocking(move || {
            let around = Circumstances {
                id: id.to_string(),
                now,
                filed_by: FiledBy::Agent,
                version: talia_reports::running(),
                system: talia_reports::system(),
                agent,
                private,
            };
            folder.file(&draft, &around)
        });
        match filed.await.map_err(unavailable)? {
            Ok(answer) => Ok(answer.into()),
            Err(Refusal::Invalid(why)) => Err(ToolError::orchestrator("invalid_request", why)),
            Err(Refusal::Io(error)) => Err(unavailable(error)),
        }
    }
}

impl Report {
    fn folder(&self) -> Folder {
        Folder::of(&self.services.options.get().state_dir)
    }

    /// The names this server knows: of every project, not only the caller's,
    /// of the calling thread, and of the user's accounts and machines.
    async fn private(
        &self,
        calling: &Calling,
        providers: &[ProviderSnapshot],
    ) -> Result<Vec<String>, ToolError> {
        let keys = ["id", "projectId", "title", "branch", "worktreePath"];
        let own = keys.into_iter().filter_map(|key| calling.own(key));
        let mut private: Vec<String> = own.map(str::to_owned).collect();
        if let Some(projects) = self.services.projects.get() {
            for project in projects.list().await.map_err(unavailable)? {
                for name in names_of(&project).map_err(unavailable)? {
                    // `owner/name` and a folder's last part are said alone too.
                    let last = name.rsplit('/').next().unwrap_or_default();
                    private.push(last.trim_end_matches(".git").to_owned());
                    if name.split('/').count() == 2 {
                        private.extend(name.split('/').next().map(str::to_owned));
                    }
                    private.push(name);
                }
            }
        }
        for provider in providers {
            let provider = serde_json::to_value(provider).map_err(unavailable)?;
            let auth = &provider["auth"];
            let names = [
                &provider["instanceId"],
                &provider["displayName"],
                &auth["email"],
            ];
            private.extend(names.iter().filter_map(|it| it.as_str().map(str::to_owned)));
        }
        if let Some(linked) = self.services.linked.get() {
            // A link that cannot be read is no reason to let its name through.
            let links = linked.list().await;
            let links = links.map_err(|failure| unavailable(failure.message))?;
            let names = links.iter().filter_map(|link| link["label"].as_str());
            private.extend(names.map(str::to_owned));
        }
        Ok(private)
    }
}
