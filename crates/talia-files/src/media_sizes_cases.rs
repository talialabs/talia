//! The recorded answers of `tests/upstream/media-sizes.mjs`.

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use talia_prims::clock::SystemClock;

#[derive(Deserialize)]
struct Recorded {
    files: BTreeMap<String, String>,
    links: BTreeMap<String, String>,
    cases: Vec<(String, Vec<Picture>)>,
}

/// The path of a picture, its width and its height.
type Picture = (String, u32, u32);

#[tokio::test]
async fn sizes_are_upstreams() {
    let recorded = include_str!("../tests/upstream/expected/media-sizes.json");
    let recorded: Recorded = serde_json::from_str(recorded).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    for (name, bytes) in &recorded.files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, STANDARD.decode(bytes).unwrap()).unwrap();
    }
    for (name, target) in &recorded.links {
        std::os::unix::fs::symlink(target, root.join(name)).unwrap();
    }
    std::fs::create_dir(root.join("folder.png")).unwrap();
    let root = root.to_str().unwrap();
    let clock: Arc<dyn talia_prims::Clock> = Arc::new(SystemClock::default());
    let mut wrong = Vec::new();
    for (markdown, want) in &recorded.cases {
        // Not HTML for upstream's parser with a `/`, nor for ours with a `=`.
        let unquoted = markdown.strip_prefix("<img src=");
        if unquoted.is_some_and(|value| {
            !value.starts_with('"') && value.trim_end_matches("/>").contains(['/', '='])
        }) {
            continue;
        }
        let got = super::read(&clock, &markdown.replace("{root}", root), root).await;
        let got = got.unwrap_or_default();
        let got: Vec<_> = { got.iter() }
            .map(|(key, size)| {
                let size = serde_json::to_value(size).unwrap();
                let side = |name: &str| u32::try_from(size[name].as_u64().unwrap()).unwrap();
                (key.replace(root, "{root}"), side("width"), side("height"))
            })
            .collect();
        if got != *want {
            wrong.push(format!("{markdown:?}\n   got {got:?}\n  want {want:?}"));
        }
    }
    let count = wrong.len();
    assert!(wrong.is_empty(), "{count} differ:\n{}", wrong.join("\n"));
}
