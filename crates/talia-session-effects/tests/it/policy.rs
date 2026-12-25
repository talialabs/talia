//! `tests/upstream/policy.mjs` has the same inputs and records what upstream
//! answers.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_kernel::testing::id;
use talia_kernel::*;
use talia_model::*;
use talia_provider::{RuntimePolicy, Secret, Workspace, WorkspaceFolder};
use talia_session_effects::{Policy, PolicySources};

#[derive(Clone, Deserialize)]
struct Ceiling {
    organization: String,
    max: RuntimeMode,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    project_root: Option<String>,
    #[serde(default)]
    project_error: bool,
    worktree_path: Option<String>,
    runtime_mode: Option<RuntimeMode>,
    interaction_mode: Option<ProviderInteractionMode>,
    /// Without folders and environment.
    #[serde(default)]
    bare: bool,
    workspace: Option<Value>,
    #[serde(default)]
    workspace_error: bool,
    #[serde(default)]
    forge: BTreeMap<String, String>,
    #[serde(default)]
    instance_environment: Vec<String>,
    supported: Option<Vec<RuntimeMode>>,
    ceiling: Option<Ceiling>,
    upstream: Value,
}

#[async_trait]
impl ProjectFolders for Case {
    async fn workspace_root(&self, _project_id: &ProjectId) -> Result<Option<String>, Cause> {
        if self.project_error {
            return Err(cause("the disk is gone"));
        }
        Ok(self.project_root.clone())
    }
}

impl SettingsReader for Case {
    fn current(&self) -> Arc<ServerSettings> {
        let variables = self.instance_environment.iter();
        let variables: Vec<_> = variables
            .map(|name| json!({ "name": name, "value": "v" }))
            .collect();
        let settings = json!({ "providerInstances": {
            "claude-1": { "driver": "claudeAgent", "environment": variables },
        } });
        Arc::new(serde_json::from_value(settings).expect("settings"))
    }
}

impl ManagedCeiling for Case {
    fn runtime_mode(&self) -> Option<RuntimeModeCeiling> {
        self.ceiling.as_ref().map(|ceiling| RuntimeModeCeiling {
            organization: ceiling.organization.clone(),
            max: ceiling.max,
        })
    }
}

#[async_trait]
impl InstanceModes for Case {
    async fn supported_runtime_modes(&self, _instance: &ProviderInstanceId) -> Vec<RuntimeMode> {
        self.supported.clone().unwrap_or_default()
    }
}

#[async_trait]
impl ThreadFolders for Case {
    async fn for_thread(
        &self,
        _project_id: &ProjectId,
        _worktree_path: Option<&str>,
    ) -> Result<Workspace, Cause> {
        if self.workspace_error {
            return Err(cause("no such folder"));
        }
        let Some(json) = &self.workspace else {
            return Ok(Workspace::default());
        };
        let text = |value: &Value| value.as_str().expect("a text").to_owned();
        let folder = |folder: &Value| WorkspaceFolder {
            name: text(&folder["name"]),
            path: text(&folder["path"]),
            is_git_repository: folder["isGitRepository"] == true,
        };
        Ok(Workspace {
            folders: json["folders"]
                .as_array()
                .expect("a list")
                .iter()
                .map(folder)
                .collect(),
            extra_roots: json["extraRoots"]
                .as_array()
                .expect("a list")
                .iter()
                .map(text)
                .collect(),
            nested_roots: Vec::new(),
        })
    }
}

#[async_trait]
impl ForgeEnvironment for Case {
    async fn for_checkout(&self, _cwd: &str) -> BTreeMap<String, Secret> {
        let variables = self.forge.iter();
        variables
            .map(|(name, value)| (name.clone(), Secret::new(value.clone())))
            .collect()
    }
}

fn thread(case: &Case) -> Thread {
    serde_json::from_value(json!({
        "createdBy": "user",
        "creationSource": "web",
        "id": "thread:1",
        "projectId": "project:1",
        "title": "A thread",
        "providerInstanceId": "claude-1",
        "modelSelection": { "instanceId": "claude-1", "model": "claude-test" },
        "runtimeMode": case.runtime_mode.unwrap_or(RuntimeMode::FullAccess),
        "interactionMode": case.interaction_mode.unwrap_or(ProviderInteractionMode::Default),
        "branch": null,
        "worktreePath": case.worktree_path,
        "activeProviderThreadId": null,
        "lineage": {
            "parentThreadId": null, "relationshipToParent": null, "rootThreadId": "thread:1",
        },
        "forkedFrom": null,
        "createdAt": "2026-01-02T03:04:00.000Z",
        "updatedAt": "2026-01-02T03:04:00.000Z",
        "archivedAt": null,
        "settledOverride": null,
        "settledAt": null,
        "lastVisitedAt": null,
        "deletedAt": null,
    }))
    .expect("a thread")
}

/// As upstream's record, with the secrets readable.
fn shown(policy: &RuntimePolicy) -> Value {
    let mut json = json!({
        "runtimeMode": policy.runtime_mode,
        "interactionMode": policy.interaction_mode,
        "cwd": policy.cwd,
    });
    if let Some(max) = policy.max_runtime_mode {
        json["maxRuntimeMode"] = json!(max);
    }
    if let Some(workspace) = &policy.workspace {
        let folders = workspace.folders.iter();
        let folders: Vec<_> = folders
            .map(|f| json!({ "name": f.name, "path": f.path, "isGitRepository": f.is_git_repository }))
            .collect();
        json["workspace"] = json!({ "folders": folders, "extraRoots": workspace.extra_roots });
    }
    let environment = policy.environment.iter();
    let environment: BTreeMap<_, _> = environment.map(|(k, v)| (k, v.reveal())).collect();
    if !environment.is_empty() {
        json["environment"] = json!(environment);
    }
    json
}

#[tokio::test]
async fn resolves_what_upstream_resolves() {
    let cases = include_str!("../upstream/recorded/policy.json");
    let cases: Vec<Case> = serde_json::from_str(cases).expect("the recording");
    assert!(cases.len() > 30);
    for case in cases {
        let of = Arc::new(case.clone());
        let policy = Policy::new(PolicySources {
            projects: Need::ready(of.clone()),
            settings: Need::ready(of.clone()),
            ceiling: Want::ready(of.clone()),
            modes: Want::ready(of.clone()),
            folders: Want::ready(of.clone()),
            forge: Want::ready(of),
        });
        let thread = thread(&case);
        let ours = match policy
            .resolve(&thread, &thread.model_selection, !case.bare)
            .await
        {
            Ok(policy) => json!({ "policy": shown(&policy) }),
            Err(error) => json!({
                "error": error.to_string(),
                "aboveCeiling": error.downcast_ref::<PolicyAboveCeiling>().is_some(),
            }),
        };
        assert_eq!(ours, case.upstream, "{}", case.name);
    }
}

/// Before their crates are built: the project folder and the thread's own modes.
#[tokio::test]
async fn needs_only_projects_and_settings() {
    let case = Arc::new(Case {
        name: String::new(),
        project_root: Some("/project-root".into()),
        project_error: false,
        worktree_path: None,
        runtime_mode: None,
        interaction_mode: None,
        bare: false,
        workspace: None,
        workspace_error: false,
        forge: BTreeMap::new(),
        instance_environment: Vec::new(),
        supported: None,
        ceiling: None,
        upstream: Value::Null,
    });
    let policy = Policy::new(PolicySources {
        projects: Need::ready(case.clone()),
        settings: Need::ready(case.clone()),
        ceiling: Want::absent(),
        modes: Want::absent(),
        folders: Want::absent(),
        forge: Want::absent(),
    });
    let selection = ModelSelection {
        instance_id: id("claude-1"),
        ..thread(&case).model_selection
    };
    let policy = policy.resolve(&thread(&case), &selection, true).await;
    let policy = policy.expect("a policy");
    assert_eq!(policy.cwd.as_deref(), Some("/project-root"));
    assert_eq!(policy.runtime_mode, RuntimeMode::FullAccess);
}

/// The agent of a report box gets a sandbox of reading alone, whatever its
/// thread says, and no provider that cannot keep to it. talia's own.
#[tokio::test]
async fn an_agent_that_writes_a_report_only_reads() {
    let case = Arc::new(Case {
        name: String::new(),
        project_root: Some("/project-root".into()),
        project_error: false,
        worktree_path: None,
        runtime_mode: Some(RuntimeMode::FullAccess),
        interaction_mode: Some(ProviderInteractionMode::Plan),
        bare: false,
        workspace: None,
        workspace_error: false,
        forge: BTreeMap::from([("GH_TOKEN".to_owned(), "secret".to_owned())]),
        instance_environment: Vec::new(),
        supported: None,
        ceiling: None,
        upstream: Value::Null,
    });
    let policy = Policy::new(PolicySources {
        projects: Need::ready(case.clone()),
        settings: Need::ready(case.clone()),
        ceiling: Want::absent(),
        modes: Want::absent(),
        folders: Want::ready(case.clone()),
        forge: Want::ready(case.clone()),
    });
    let with = |instance: &str| ModelSelection {
        instance_id: id(instance),
        ..thread(&case).model_selection
    };
    let mut report = thread(&case);
    report.id = id("report-box:1");
    for instance in ["claude-1", "claudeAgent"] {
        let policy = policy.resolve(&report, &with(instance), true).await;
        let policy = policy.expect("a policy");
        assert!(policy.only_reads(), "{policy:?}");
        assert_eq!(policy.runtime_mode, RuntimeMode::ApprovalRequired);
        assert_eq!(policy.interaction_mode, ProviderInteractionMode::Default);
        assert!(policy.environment.is_empty() && policy.workspace.is_none());
    }
    for instance in ["codex", "cursor", "claude-2"] {
        let refused = policy.resolve(&report, &with(instance), true).await;
        let refused = refused.expect_err(instance);
        assert!(refused.to_string().starts_with("Only Claude can write"));
    }
    let other = policy
        .resolve(&thread(&case), &with("claude-1"), true)
        .await;
    assert!(!other.expect("a policy").only_reads());
}
