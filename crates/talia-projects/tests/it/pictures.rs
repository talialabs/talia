//! A picture from outside the project's folder as its icon: talia's own.

use std::path::PathBuf;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use talia_app::RpcError;

use crate::fixture::Server;

const RED: &str = "<svg><!-- red --></svg>";
const BLUE: &str = "<svg><!-- blue --></svg>";

async fn with_projects() -> Result<Server> {
    let server = Server::new("a", false).await?;
    for project in ["a", "b"] {
        let made = server.mutate(json!({
            "type": "project.create", "commandId": format!("make-{project}"),
            "projectId": project, "title": project,
            "workspaceRoot": format!("{}/{project}", server.root),
        }));
        made.await.map_err(|error| anyhow!("{error}"))?;
    }
    Ok(server)
}

/// The project's icon after this change.
async fn change(server: &Server, command: &str, project: &str, fields: Value) -> Result<Value> {
    let mut payload = json!({
        "type": "project.update", "commandId": command, "projectId": project,
    });
    for (name, value) in fields.as_object().into_iter().flatten() {
        payload[name] = value.clone();
    }
    match server.mutate(payload).await {
        Ok(project) => Ok(project["faviconPath"].clone()),
        Err(RpcError::Fail(error)) => Err(anyhow!("{}", error["message"])),
        Err(error) => Err(anyhow!("{error}")),
    }
}

fn upload(server: &Server, id: &str, contents: impl AsRef<[u8]>) -> Result<Value> {
    std::fs::write(server.state.join(id), contents)?;
    Ok(json!({ "faviconUpload": id }))
}

fn kept(server: &Server) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(server.state.join("project-icons"));
    let entries = entries.into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).collect()
}

#[tokio::test]
async fn an_uploaded_picture_is_kept_until_no_project_has_it() -> Result<()> {
    let server = with_projects().await?;
    let red = upload(&server, "pending-red", RED)?;
    let path = change(&server, "c1", "a", red.clone()).await?;
    let file = PathBuf::from(path.as_str().unwrap_or_default());
    assert_eq!(std::fs::read_to_string(&file)?, RED);
    assert_eq!(kept(&server), std::slice::from_ref(&file));
    // The answer was lost and the same command comes again.
    assert_eq!(change(&server, "c1", "a", red.clone()).await?, path);
    assert_eq!(change(&server, "c2", "b", red).await?, path);

    // Another one in its place: `b` still has the first.
    let blue = upload(&server, "pending-blue", BLUE)?;
    let other = change(&server, "c3", "a", blue).await?;
    assert_ne!(other, path);
    assert_eq!(kept(&server).len(), 2);
    // An icon of another kind, and a project that is removed.
    let emoji = json!({ "faviconPath": null, "projectIcon": {"kind": "emoji", "emoji": "🚀"} });
    change(&server, "c4", "b", emoji).await?;
    assert!(!file.exists());
    let deleted = json!({ "type": "project.delete", "commandId": "c5", "projectId": "a" });
    let deleted = server.mutate(deleted).await;
    deleted.map_err(|error| anyhow!("{error}"))?;
    assert_eq!(kept(&server), [] as [PathBuf; 0]);
    Ok(())
}

/// The server was started with another path to the same data folder since.
#[tokio::test]
async fn a_picture_stays_when_the_data_folder_has_another_path() -> Result<()> {
    let server = with_projects().await?;
    let red = upload(&server, "pending-red", RED)?;
    let path = change(&server, "c1", "a", red).await?;
    let file = PathBuf::from(path.as_str().unwrap_or_default());
    let link = server.state.with_file_name("link");
    std::os::unix::fs::symlink(&server.state, &link)?;
    let name = file.file_name().unwrap_or_default();
    let linked = link.join("project-icons").join(name);
    change(&server, "c2", "a", json!({ "faviconPath": linked })).await?;
    change(&server, "c3", "b", json!({ "faviconPath": "icon.svg" })).await?;
    assert!(file.exists());
    Ok(())
}

#[tokio::test]
async fn what_is_no_small_picture_is_refused_and_the_icon_stays() -> Result<()> {
    let server = with_projects().await?;
    let red = upload(&server, "pending-red", RED)?;
    let path = change(&server, "c1", "a", red.clone()).await?;
    let mut large = b"GIF89a".to_vec();
    large.resize(10 * 1024 * 1024 + 1, 0);
    // A path is no upload, and neither is one that never arrived.
    std::fs::write(server.state.join("secret.svg"), RED)?;
    let refused = [
        upload(&server, "pending-page", "<html><svg/></html>")?,
        upload(&server, "pending-large", large)?,
        json!({ "faviconUpload": "secret.svg" }),
        json!({ "faviconUpload": server.state.join("secret.svg") }),
        json!({ "faviconUpload": "pending-gone" }),
        json!({ "faviconUpload": null }),
    ];
    for (at, fields) in refused.into_iter().enumerate() {
        let done = change(&server, &format!("r{at}"), "a", fields.clone()).await;
        assert!(done.is_err(), "{fields}");
    }
    // Only an update takes one.
    let mut delete = red.clone();
    delete["type"] = json!("project.delete");
    delete["commandId"] = json!("r");
    delete["projectId"] = json!("a");
    assert!(server.mutate(delete).await.is_err());
    // Of a project that is not there nothing is left.
    let blue = upload(&server, "pending-blue", BLUE)?;
    assert!(change(&server, "c2", "gone", blue).await.is_err());
    let names = kept(&server);
    assert_eq!(names, [PathBuf::from(path.as_str().unwrap_or_default())]);
    Ok(())
}
