//! The feature as the server assembles it.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Result, anyhow};
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_app::{
    ClientSession, ConfigPart, ConfigParts, Feature, Registry, RpcError, RpcRequest, assemble,
};
use talia_editors::EditorsFeature;
use talia_kernel::Env;
use talia_kernel::testing::CountingUuids;
use talia_prims::ManualClock;

use crate::world::{World, write};

/// Provides the clock and takes the config parts.
struct Around {
    clock: ManualClock,
    parts: Arc<Mutex<Vec<Arc<dyn ConfigPart>>>>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        }));
        let parts = &app.slot::<ConfigParts>().0;
        *self.parts.lock().unwrap_or_else(PoisonError::into_inner) = parts.clone();
    }
}

#[tokio::test]
async fn an_editor_installed_later_is_told_and_opens_a_file() -> Result<()> {
    let world = World::new(&json!({ "platform": "linux", "env": {}, "files": {} }))?;
    let root = &world.root;
    let clock = ManualClock::at(0);
    let parts = Arc::default();
    let editors = EditorsFeature {
        host: Some(world.host.clone()),
    };
    let around = Around {
        clock: clock.clone(),
        parts: Arc::clone(&parts),
    };
    let app = assemble(&[&editors, &around]).map_err(|error| anyhow!("{error}"))?;
    let part = parts
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .first()
        .cloned()
        .ok_or_else(|| anyhow!("no config part"))?;
    let session = ClientSession::default();
    let input = json!({ "discoveryDeltas": true });

    let mut events = part.events(&session, &input);
    let first = events.next().await.ok_or_else(|| anyhow!("no event"))?;
    assert_eq!(first["type"], "discoveryUpdated");
    assert_eq!(first["payload"], json!({ "availableEditors": [] }));
    assert_eq!(
        part.current(&session, &input)["availableEditors"],
        json!([])
    );

    // Seen a minute on, not before.
    let opened = format!("{root}/opened");
    let script = "#!/bin/sh\nprintf '%s ' \"$@\" > '{root}/opened.part'\nmv '{root}/opened.part' '{root}/opened'\n";
    write(&format!("{root}/bin/code"), Some(script), root)?;
    // The script needs `mv`, which the machine's one folder does not have.
    std::os::unix::fs::symlink("/bin/mv", format!("{root}/bin/mv"))?;
    clock.advance(Duration::from_secs(60)).await;
    let mut events = part.events(&session, &input);
    let later = events.next().await.ok_or_else(|| anyhow!("no event"))?;
    assert_eq!(later["payload"], json!({ "availableEditors": ["vscode"] }));

    let open = |editor: &str| {
        let payload = json!({ "cwd": format!("{root}/bin/code:3"), "editor": editor });
        app.rpc
            .call(RpcRequest::local("shell.openInEditor", payload))
    };
    let refused = open("zed").await;
    let Err(RpcError::Fail(error)) = refused else {
        return Err(anyhow!("not refused: {refused:?}"));
    };
    assert_eq!(error["_tag"], "ExternalLauncherCommandNotFoundError");

    let answer = open("vscode").await.map_err(|error| anyhow!("{error}"))?;
    assert_eq!(answer, Value::Null);
    // It runs on its own.
    let said = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(said) = std::fs::read_to_string(&opened) {
                break said;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert_eq!(said, format!("--goto {root}/bin/code:3 "));
    Ok(())
}
