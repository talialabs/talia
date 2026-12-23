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
         cd ../../..; find root/mine* base/userdata -exec touch -h -t $(date -v-5d +%Y%m%d%H%M 2>/dev/null || date -d '5 days ago' +%Y%m%d%H%M) {} +; \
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
        "mkdir pictures; echo x > pictures/old.png; touch -t $(date -v-5d +%Y%m%d%H%M 2>/dev/null || date -d '5 days ago' +%Y%m%d%H%M) pictures/old.png; \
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
         touch -t $(date -v-5d +%Y%m%d%H%M 2>/dev/null || date -d '5 days ago' +%Y%m%d%H%M) $STATE/logs/server.log.1")?;
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes["logs"], "kept: Would remove 1 rotated log");
    assert_eq!(
        outcomes["old"],
        "kept: Would be removed: inactive for 9 days"
    );
    assert!(server.is_there("old"));
    server.sh("test -e $STATE/logs/server.log.1")
}

/// The folder of a thread without a project. Upstream deletes the file under
/// this setting; here nothing says that it goes, would go or counts.
#[tokio::test]
async fn a_file_in_a_folder_without_a_project_is_never_counted() -> Result<()> {
    for dry_run in [true, false] {
        let settings = rules(json!({
            "worktreeAfterDays": 7, "worktreeOnDelete": true, "worktreeKeepWhen": "tracked-changes",
        }));
        let server = Server::with(settings, dry_run).await?;
        for id in ["old", "gone"] {
            server.sh(&format!(
                "mkdir -p $BASE/scratch/{id}; echo x > $BASE/scratch/{id}/notes.md"
            ))?;
            let own =
                json!({ "worktreePath": server.base.join("scratch").join(id), "branch": null });
            server.thread(id, 9, own).await?;
        }
        server.delete("gone").await?;
        let report = server.run().await?;
        assert_eq!(
            report["counts"],
            json!({ "removed": 0, "kept": 2, "failed": 0 })
        );
        assert_eq!(report["bytesFreed"], 0);
        for entry in report["entries"].as_array().expect("entries") {
            assert_eq!(entry["outcome"], "kept");
            assert_eq!(entry["reason"], "Has local files (notes.md)");
            assert_eq!(entry["bytes"], json!(null));
        }
        server.sh("cd $BASE/scratch; test -e old/notes.md; test -e gone/notes.md")?;
    }
    Ok(())
}
