//! What a refresh covers, against the events upstream published
//! (`record.sh refresh`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Want;
use talia_prims::SystemClock;
use talia_pull_requests::Listing;
use talia_shell::ProjectShells;

use crate::branch::git_driver;
use crate::fake::Fake;
use crate::list::{Projects, project};

#[tokio::test]
async fn a_refresh_covers_what_upstream_says_it_covers() -> anyhow::Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/refresh.json"))?;
    let projects = vec![
        project("app", "Acme/App")?,
        project("tool", "Acme/Tool")?,
        project("copy", "Acme/App")?,
    ];
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(projects));
    let fake = Fake::start().await?;
    let listing = Listing::new(
        fake.github(),
        git_driver(fake.dir.path()),
        Want::ready(shells),
        Arc::new(SystemClock::default()),
    );
    for step in recorded.as_array().into_iter().flatten() {
        let (input, expected) = (&step["input"], &step["event"]["scope"]);
        let scope = match step["step"].as_str() {
            Some("turn") => {
                let project = input.as_str().unwrap_or_default();
                let (scope, affected) = listing.turn_ended(project).await;
                assert_eq!(json!(affected), expected["projectIds"], "{input}");
                scope
            }
            Some("comment") => listing.scope_of_reference(input).await,
            _ if input["reference"].is_null() => Value::Null,
            _ => listing.scope_of_reference(&input["reference"]).await,
        };
        assert_eq!(&scope, expected, "{}: {input}", step["step"]);
    }
    Ok(())
}
