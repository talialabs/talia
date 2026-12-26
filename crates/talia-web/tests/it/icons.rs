//! A project's icon signed and served, with somebody else finding it. The
//! icons and what upstream served for them are talia-files'
//! (`tests/upstream/record.sh favicon` there).

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::{Feature, Registry, RpcRequest};
use talia_kernel::{Favicon, FaviconSource, ProjectFavicons};

use crate::support::{NOW, Server};

/// The icon of the project `cwd` is its one file, `AppIcon.icns` or
/// `favicon.svg`.
struct Finder(PathBuf);

#[async_trait]
impl ProjectFavicons for Finder {
    async fn locate(&self, resource: &Value) -> Result<Favicon, Value> {
        let project = resource["cwd"].as_str().unwrap_or_default();
        if project == "refused" {
            return Err(json!({ "_tag": "AssetProjectFaviconNotFoundError" }));
        }
        let name = if project == "plain" {
            "favicon.svg"
        } else {
            "AppIcon.icns"
        };
        Ok(Favicon {
            source: FaviconSource::Workspace {
                root: format!("{}/{project}", self.0.display()),
                relative: Some(name.to_owned()),
            },
            name: name.to_owned(),
            source_path: Some(name.to_owned()),
            changed_at: (project == "plain").then_some(1_600_000_000_000),
        })
    }

    async fn file(&self, source: &FaviconSource) -> Option<PathBuf> {
        let FaviconSource::Workspace { root, relative } = source else {
            return None;
        };
        Some(PathBuf::from(root).join(relative.as_ref()?))
    }
}

struct Icons(Arc<Finder>);

impl Feature for Icons {
    fn name(&self) -> &'static str {
        "test icons"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ProjectFavicons>(self.0.clone());
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The image inside each `.icns` upstream was recorded serving, or nothing.
#[tokio::test]
async fn serves_icons_as_upstream_does() {
    let tree: Vec<Value> = serde_json::from_str(include_str!(
        "../../../talia-files/tests/upstream/trees/favicon.json"
    ))
    .expect("a tree");
    let recorded: Vec<Value> = serde_json::from_str(include_str!(
        "../../../talia-files/tests/upstream/expected/favicon.json"
    ))
    .expect("recorded answers");
    let folder = tempfile::tempdir().expect("a temporary folder");
    for project in ["mac", "tiny", "broken"] {
        let entry = tree
            .iter()
            .find(|entry| entry["path"] == format!("favicon/{project}/AppIcon.icns").as_str())
            .expect("the icon");
        let bytes = STANDARD
            .decode(entry["base64"].as_str().expect("its bytes"))
            .expect("base64");
        std::fs::create_dir(folder.path().join(project)).expect("a folder");
        std::fs::write(folder.path().join(project).join("AppIcon.icns"), bytes).expect("written");
    }
    std::fs::create_dir(folder.path().join("plain")).expect("a folder");
    std::fs::write(folder.path().join("plain/favicon.svg"), "<svg/>").expect("written");
    let icons = Icons(Arc::new(Finder(folder.path().to_owned())));
    let server = Server::start_with(None, &[&icons]).await;
    let url = async |project: &str| {
        let resource = json!({ "_tag": "project-favicon", "cwd": project });
        server
            .app
            .rpc
            .call(RpcRequest::local(
                "assets.createUrl",
                json!({ "resource": resource }),
            ))
            .await
    };

    for project in ["mac", "tiny", "broken"] {
        let answer = url(project).await.expect("a URL");
        let served = server
            .get(answer["relativeUrl"].as_str().expect("a URL"))
            .await;
        let ours = match served.status {
            200 => format!(
                "{} {}",
                served.headers["content-type"],
                sha256(&served.body)
            ),
            status => status.to_string(),
        };
        let theirs = recorded
            .iter()
            .find(|case| case["name"] == project)
            .expect("its answer");
        assert_eq!(theirs["after"], ours.as_str(), "{project}");
        if served.status == 200 {
            let etag = format!("W/\"b-{}\"", &sha256(&served.body)[..32]);
            assert_eq!(served.headers["etag"], etag);
            let again = server
                .send(
                    "GET",
                    answer["relativeUrl"].as_str().expect("a URL"),
                    &[("if-none-match".to_owned(), etag)],
                    Vec::new(),
                    false,
                )
                .await;
            assert_eq!((again.status, again.body.len()), (304, 0));
        }
    }

    let answer = url("plain").await.expect("a URL");
    assert_eq!(answer["sourcePath"], "favicon.svg");
    assert_eq!(answer["sourceChangedAt"], 1_600_000_000_000_i64);
    let unknown = url("mac").await.expect("a URL");
    assert!(unknown.get("sourceChangedAt").is_none(), "{unknown}");
    // The end of the next half hour, so a reload asks for the same URL.
    let half_hour = 30 * 60_000;
    assert_eq!(answer["expiresAt"], (NOW / half_hour + 2) * half_hour);
    let path = answer["relativeUrl"].as_str().expect("a URL");
    let served = server.get(path).await;
    assert_eq!(
        (served.status, served.body.as_slice()),
        (200, &b"<svg/>"[..])
    );
    assert_eq!(served.headers["content-type"], "image/svg+xml");
    server
        .clock
        .advance(std::time::Duration::from_secs(3600))
        .await;
    assert_eq!(server.get(path).await.status, 404, "expired");

    let refused = url("refused").await.expect_err("refused");
    assert!(refused.to_string().contains("NotFound"), "{refused:?}");
}
