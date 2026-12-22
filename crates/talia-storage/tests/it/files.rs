//! Saved browser files and rotated logs.

use anyhow::Result;
use serde_json::json;

use crate::fixture::{Server, rules};

#[tokio::test]
async fn only_old_files_of_the_servers_own_go() -> Result<()> {
    let old = rules(json!({ "browserArtifactsAfterDays": 3, "logsAfterDays": 3 }));
    let server = Server::new(old).await?;
    server.sh(
        "echo mine > mine; mkdir mine.d; echo mine > mine.d/server.log.1; \
         cd $STATE; mkdir -p browser-artifacts/folder logs/terminals; cd browser-artifacts; \
         echo x > old.png; echo x > new.png; echo x > folder/old; ln -s $PWD/../../../root/mine link; \
         cd ../logs; echo x > server.log; echo x > server.log.1; echo x > server.log.2; \
         echo x > terminals/t.ndjson.3; echo x > notes.1; ln -s $PWD/../../../root/mine.d linked; \
         cd ../../..; find root/mine* base/userdata -exec touch -h -d '5 days ago' {} +; \
         touch base/userdata/browser-artifacts/new.png base/userdata/logs/server.log.2",
    )?;
    let outcomes = server.outcomes().await?;
    assert_eq!(
        outcomes["browser-artifacts"],
        "removed: Removed 1 browser artifact"
    );
    assert_eq!(outcomes["logs"], "removed: Removed 2 rotated logs");
    server.sh("test -e mine; test -e mine.d/server.log.1; cd $STATE; \
         test \"$(ls browser-artifacts | tr '\\n' ' ')\" = 'folder link new.png '; \
         test -e browser-artifacts/folder/old; \
         test \"$(ls logs | tr '\\n' ' ')\" = 'linked notes.1 server.log server.log.2 terminals '; \
         test -z \"$(ls logs/terminals)\"")?;
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes["browser-artifacts"], "kept: No expired files");
    assert_eq!(outcomes["logs"], "kept: No expired files");
    Ok(())
}

#[tokio::test]
async fn a_folder_that_leads_elsewhere_is_left_alone() -> Result<()> {
    let old = rules(json!({ "browserArtifactsAfterDays": 3 }));
    let server = Server::new(old).await?;
    server.sh(
        "mkdir pictures; echo x > pictures/old.png; touch -d '5 days ago' pictures/old.png; \
         ln -s $PWD/pictures $STATE/browser-artifacts",
    )?;
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes["browser-artifacts"], "kept: No expired files");
    server.sh("test -e pictures/old.png")
}

#[tokio::test]
async fn a_dry_run_says_what_would_go_and_deletes_nothing() -> Result<()> {
    let old = rules(json!({ "logsAfterDays": 3, "worktreeAfterDays": 7 }));
    let server = Server::with(old, true).await?;
    server.thread("old", 9, json!({})).await?;
    server.sh("mkdir $STATE/logs; echo x > $STATE/logs/server.log.1; \
         touch -d '5 days ago' $STATE/logs/server.log.1")?;
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes["logs"], "kept: Would remove 1 rotated log");
    assert_eq!(
        outcomes["old"],
        "kept: Would be removed: inactive for 9 days"
    );
    assert!(server.is_there("old"));
    server.sh("test -e $STATE/logs/server.log.1")
}
