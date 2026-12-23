//! What an agent's launch sends with its first message.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, ServerOptions, Want};
use talia_kernel::{
    AgentLaunch, DispatchError, DispatchOptions, Dispatched, Dispatcher, LinkedLaunch,
    ServerLaunches as _, ThreadGuard, testing,
};
use talia_launch::{Launcher, Services};
use talia_model::{Command, ThreadId};

use crate::world::{Replay, lock, parse};

/// Keeps the first command and refuses it.
#[derive(Default)]
struct Kept(Mutex<Vec<Value>>);

#[async_trait]
impl Dispatcher for Kept {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Client(client) = &command else {
            panic!("not a client command");
        };
        lock(&self.0).push(json!(client));
        Err(DispatchError::rejected(&command, "enough"))
    }

    async fn lock_thread(&self, _thread_id: &ThreadId) -> ThreadGuard {
        unreachable!("a launch takes no lock")
    }
}

#[tokio::test]
async fn the_schema_of_the_result_and_the_pull_request_to_review_go_with_the_thread() {
    let recorded: Value = serde_json::from_str(include_str!("../launch.json")).unwrap();
    let mut input = recorded[0]["steps"][1]["launch"].clone();
    input["workspaceStrategy"] = json!({ "type": "root", "branch": "main" });
    let schema = json!({ "type": "object", "required": ["answer"] });
    let review = json!({
        "host": "github.com", "repository": "acme/widgets", "number": 7,
        "url": "https://github.com/acme/widgets/pull/7",
    });

    let replay = Arc::new(Replay::new());
    let kept = Arc::new(Kept::default());
    let launcher = Launcher::new(Services {
        dispatcher: Need::ready(kept.clone()),
        sink: Need::ready(Arc::new(replay.sink.clone())),
        reads: Need::ready(replay.reads.clone()),
        env: Need::ready(Arc::new(testing::env())),
        options: Need::ready(Arc::new(ServerOptions {
            host: None,
            port: 0,
            base_dir: "/base".into(),
            state_dir: "/state".into(),
            cwd: "/server".into(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        })),
        projects: Want::ready(Arc::new(Folder)),
        settings: Want::absent(),
        policy: Want::absent(),
        scopes: Want::absent(),
        worktrees: Want::absent(),
        names: Want::absent(),
    });

    let asked = AgentLaunch {
        input: parse(&input),
        sender_thread_id: None,
        tool_overrides: None,
        link: LinkedLaunch::default(),
        output_schema: Some(schema.clone()),
        review_pull_request: Some(review.clone()),
    };
    assert!(launcher.launch_for_agent(asked).await.is_err());

    let sent = lock(&kept.0);
    assert_eq!(sent[0]["initialMessage"]["outputSchema"], schema);
    assert_eq!(sent[0]["reviewPullRequest"], review);
}

struct Folder;

#[async_trait]
impl talia_kernel::ProjectFolders for Folder {
    async fn workspace_root(
        &self,
        _project_id: &talia_model::ProjectId,
    ) -> Result<Option<String>, talia_kernel::Cause> {
        Ok(Some("/workspace".to_owned()))
    }
}
