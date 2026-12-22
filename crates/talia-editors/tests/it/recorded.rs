use anyhow::{Result, anyhow};
use serde_json::{Map, Value, json};
use talia_contracts_rpc::LaunchEditorInput;
use talia_editors::Plan;

use crate::world::{WORLDS, World};

/// What a start is given of the desktop session.
const GRAPHICAL: [&str; 3] = ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY"];

/// One `launchEditor`, as `editors.mjs` writes it down.
async fn launched(world: &World, input: &Value) -> Result<Value> {
    let editors = world.editors();
    let input: LaunchEditorInput = serde_json::from_value(world.filled(input)?)?;
    let log = format!("{}/gdbus.log", world.root);
    let _ = std::fs::remove_file(&log);
    let mut started = Value::Null;
    let mut failed = None;
    match editors.plan(&input).await {
        Ok(Plan::Shown) => {}
        // Upstream notes a start and does not run it; what cannot run it runs.
        Ok(Plan::Start(launch)) if launch.command != "trae" => {
            let env = editors.environment().await;
            let graphical: Map<String, Value> = GRAPHICAL
                .iter()
                .filter_map(|name| {
                    let value = env.get(std::ffi::OsStr::new(name))?;
                    Some(((*name).to_owned(), value.to_str()?.into()))
                })
                .collect();
            started = json!({ "command": launch.command, "args": launch.args, "env": graphical });
        }
        Ok(Plan::Start(launch)) => failed = editors.start(launch).await.err(),
        Err(error) => failed = Some(error),
    }
    let mut answer = json!({ "started": started });
    if let Ok(said) = std::fs::read_to_string(&log) {
        answer["gdbus"] = said.into();
    }
    if let Some(error) = failed {
        answer["error"] = error.wire();
    }
    world.blanked(&answer)
}

#[tokio::test]
async fn editors_are_found_and_started_as_upstream_does() -> Result<()> {
    let worlds: Vec<Value> = serde_json::from_str(WORLDS)?;
    let expected: Value = serde_json::from_str(include_str!("../upstream/expected/editors.json"))?;
    for given in &worlds {
        let name = given["name"].as_str().ok_or_else(|| anyhow!("a name"))?;
        let theirs = &expected[name];
        let world = World::new(given)?;
        let found = world.editors().look().await;
        assert_eq!(found["availableEditors"], theirs["available"], "{name}");
        let reveal = found.get("shellRevealInFileManagerKind");
        let offered = theirs["available"]
            .as_array()
            .is_some_and(|a| a.contains(&"file-manager".into()));
        // Upstream names the kind only where the file manager is offered.
        let kind = theirs["reveal"].as_str().filter(|_| offered);
        assert_eq!(reveal.and_then(Value::as_str), kind, "{name}");

        let inputs = given["launches"]
            .as_array()
            .ok_or_else(|| anyhow!("launches"))?;
        let answers = theirs["launches"]
            .as_array()
            .ok_or_else(|| anyhow!("answers"))?;
        assert_eq!(inputs.len(), answers.len(), "{name}");
        for (input, theirs) in inputs.iter().zip(answers) {
            let mut theirs = theirs.clone();
            // The wire has no message; it is what the client makes of the rest.
            theirs.as_object_mut().map(|t| t.remove("message"));
            assert_eq!(launched(&world, input).await?, theirs, "{name}: {input}");
        }
    }
    Ok(())
}
