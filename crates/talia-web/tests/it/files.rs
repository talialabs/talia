//! Files of the machine through `assets.createUrl` and the asset route, with
//! `talia-files` deciding which: every request of files-cases.json asked over
//! the same folders, and compared with upstream's recorded answer
//! (`tests/upstream/files.mjs`).

use std::collections::HashMap;
use std::fs::{self, File, Permissions};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::{Feature, Registry, RpcError, RpcRequest};
use talia_files::Files;
use talia_kernel::FileAssets;
use talia_store::{Options, Query as _, StateDir, Store};

use crate::support::Server;

const REVISION: &str = "x-talia-file-revision";

/// The port as the server has it, with a home of the test's.
struct FilesUnder {
    store: Store,
    home: String,
}

impl Feature for FilesUnder {
    fn name(&self) -> &'static str {
        "test files"
    }
    fn register(&self, app: &mut Registry) {
        app.provides(std::sync::Arc::new(self.store.clone()));
        let files = Files::new(
            app.needs(),
            app.needs(),
            app.needs(),
            app.wants(),
            self.home.clone(),
            "/".to_owned(),
        );
        app.provides::<dyn FileAssets>(files.assets());
    }
}

/// An entry of a tree, as `talia-files/tests/upstream/tree.mjs` makes them.
fn make(root: &Path, entry: &Value) {
    let path = root.join(entry["path"].as_str().expect("a path"));
    if entry["dir"] == true {
        fs::create_dir_all(&path).expect("a folder");
        return;
    }
    fs::create_dir_all(path.parent().expect("a parent")).expect("its folder");
    if let Some(target) = entry["link"].as_str() {
        symlink(target, &path).expect("a link");
    } else if entry["fifo"] == true {
        let made = Command::new("mkfifo").arg(&path).status().expect("mkfifo");
        assert!(made.success(), "mkfifo failed");
    } else {
        let contents = match entry["base64"].as_str() {
            Some(encoded) => STANDARD.decode(encoded).expect("base64"),
            None => entry["text"].as_str().unwrap_or_default().into(),
        };
        fs::write(&path, contents).expect("a file");
        if let Some(seconds) = entry["mtime"].as_u64() {
            File::options()
                .write(true)
                .open(&path)
                .expect("the file")
                .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
                .expect("its time");
        }
        if let Some(mode) = entry["mode"].as_u64() {
            let mode = u32::try_from(mode).expect("a mode");
            fs::set_permissions(&path, Permissions::from_mode(mode)).expect("its mode");
        }
    }
}

/// The project and threads `files.mjs` makes upstream's server know.
async fn known(root: &str) -> Store {
    let state = StateDir::new(Path::new(root).join("base/userdata"));
    let store = Store::open(Options::new(state)).await.expect("a database");
    let root = root.to_owned();
    store
        .write(move |tx| {
            tx.run(
                "INSERT INTO projection_projects
                   (project_id, title, workspace_root, scripts_json, created_at, updated_at)
                 VALUES ('project:files', 'files', ?1, '[]', 'x', 'x')",
                [format!("{root}/proj")],
            )?;
            for (thread, worktree) in [("root", None), ("tree", Some(format!("{root}/tree")))] {
                tx.run(
                    "INSERT INTO orchestration_v2_projection_threads
                       (thread_id, project_id, title, default_provider, runtime_mode,
                        interaction_mode, created_at, updated_at, payload_json)
                     VALUES (?1, 'project:files', ?1, 'claudeAgent', 'full-access', 'default',
                             'x', 'x', ?2)",
                    [
                        thread.to_owned(),
                        json!({ "worktreePath": worktree }).to_string(),
                    ],
                )?;
            }
            Ok::<_, talia_store::Error>(())
        })
        .await
        .expect("the rows");
    store
}

async fn create_url(server: &Server, resource: Value) -> Result<Value, Value> {
    let request = RpcRequest::local("assets.createUrl", json!({ "resource": resource }));
    server
        .app
        .rpc
        .call(request)
        .await
        .map_err(|error| match error {
            RpcError::Fail(error) => json!({ "_tag": "Fail", "error": error }),
            RpcError::Die(defect) => json!({ "_tag": "Die", "defect": defect }),
            RpcError::Interrupted => json!({ "_tag": "Interrupt" }),
        })
}

/// One fetch of a signed URL, as `files.mjs` records it.
async fn fetch(server: &Server, url: &str, get: &Value) -> Value {
    let mut parts = url.splitn(5, '/').skip(3);
    let (token, file) = (
        parts.next().expect("a token"),
        parts.next().expect("a name"),
    );
    let token = match get["token"].as_str() {
        Some(_) => format!("{}xx", &token[..token.len() - 2]),
        None => token.to_owned(),
    };
    let path = format!(
        "/api/assets/{token}/{}{}",
        get["to"].as_str().unwrap_or(file),
        get["query"].as_str().unwrap_or_default()
    );
    let headers: Vec<(String, String)> = get["headers"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| {
            let value = value.as_str().expect("a header");
            (name.clone(), value.to_owned())
        })
        .collect();
    let method = get["method"].as_str().unwrap_or("GET");
    let answer = server
        .send(method, &path, &headers, Vec::new(), false)
        .await;
    let body = if answer.body.len() <= 120 && !answer.body.contains(&0) {
        answer.body.iter().map(|&b| char::from(b)).collect()
    } else {
        Sha256::digest(&answer.body)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let headers: Map<String, Value> = answer
        .headers
        .into_iter()
        .map(|(name, value)| (name, value.into()))
        .collect();
    json!({ "status": answer.status, "headers": headers, "body": body })
}

/// Takes away what only the two HTTP libraries differ in.
fn comparable(ours: &mut Value, theirs: &Value, get: &Value) {
    // talia's own (`a_part_of_a_video_says_of_which_state_it_is`).
    if let Some(headers) = ours["headers"].as_object_mut() {
        headers.remove(REVISION);
    }
    // Node sends an empty answer in chunks, hyper with a length of zero.
    if theirs["headers"]["content-length"].is_null()
        && ours["headers"]["content-length"] == "0"
        && let Some(headers) = ours["headers"].as_object_mut()
    {
        headers.remove("content-length");
    }
    // A broken escape is refused by upstream's router, before the route.
    if get["to"].as_str().is_some_and(|to| to.contains("%zz")) && ours["status"] == 404 {
        ours.clone_from(theirs);
    }
}

#[tokio::test]
async fn files_as_upstream_does() {
    let cases: Value =
        serde_json::from_str(include_str!("../upstream/files-cases.json")).expect("JSON");
    let expected: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/files.json")).expect("JSON");
    let dir = tempfile::tempdir().expect("a temporary folder");
    let root = fs::canonicalize(dir.path()).expect("its real path");
    let root = root.to_str().expect("a UTF-8 path");
    for entry in cases["tree"].as_array().expect("a tree") {
        make(Path::new(root), entry);
    }
    let files = FilesUnder {
        store: known(root).await,
        home: format!("{root}/home"),
    };
    let server = Server::start_at(&Path::new(root).join("base"), None, &[&files]).await;
    let here = |value: &Value| -> Value {
        serde_json::from_str(&value.to_string().replace("<root>", root)).expect("JSON")
    };

    let cases = cases["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), expected.len());
    let mut wrong = Vec::new();
    for (case, expected) in cases.iter().zip(&expected) {
        let name = case["name"].as_str().expect("a name");
        assert_eq!(expected["name"], name, "record again");
        let exit = create_url(&server, here(&case["resource"])).await;
        let value = match exit {
            Err(cause) => {
                let ours = json!({ "_tag": "Failure", "cause": [cause] });
                let theirs = here(&expected["exit"]);
                if ours != theirs {
                    wrong.push(format!("{name}:\n  talia    {ours}\n  upstream {theirs}"));
                }
                continue;
            }
            Ok(value) => value,
        };
        let url = value["relativeUrl"].as_str().expect("a URL").to_owned();
        let file = url.rsplit('/').next().expect("a name");
        let file = talia_prims::js::decode_uri_component(file).expect("encoded");
        let mut shown = value.clone();
        let shown_fields = shown.as_object_mut().expect("an object");
        shown_fields.remove("relativeUrl");
        shown_fields.remove("expiresAt");
        if shown_fields.remove("fileRevision").is_some() {
            shown_fields.insert("revised".into(), true.into());
        }
        shown_fields.insert("name".into(), file.into());
        let theirs = &here(&expected["exit"])["value"];
        if shown != *theirs {
            wrong.push(format!("{name}: talia {shown}, upstream {theirs}"));
            continue;
        }
        let gets = case["gets"].as_array().expect("fetches");
        for (get, answered) in gets
            .iter()
            .zip(expected["gets"].as_array().expect("answers"))
        {
            let mut ours = fetch(&server, &url, get).await;
            comparable(&mut ours, answered, get);
            if ours != *answered {
                wrong.push(format!(
                    "{name} {get}:\n  talia    {ours}\n  upstream {answered}"
                ));
            }
        }
    }
    wrong.extend(changes(&server, root, &here).await);
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Upstream says nothing on a video that would tell one state of it from the next.
#[tokio::test]
async fn a_part_of_a_video_says_of_which_state_it_is() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let root = fs::canonicalize(dir.path()).expect("its real path");
    let root = root.to_str().expect("a UTF-8 path");
    for folder in ["proj", "tree", "home"] {
        fs::create_dir_all(Path::new(root).join(folder)).expect("a folder");
    }
    let files = FilesUnder {
        store: known(root).await,
        home: format!("{root}/home"),
    };
    let server = Server::start_at(&Path::new(root).join("base"), None, &[&files]).await;
    let video = Path::new(root).join("proj/run.mp4");
    fs::write(&video, "0123456789").expect("a file");
    let resource = json!({ "_tag": "media-file", "threadId": "root", "path": video });
    let value = create_url(&server, resource).await.expect("a URL");
    let url = value["relativeUrl"].as_str().expect("a URL").to_owned();
    let part = async |range: &str| {
        let answer = fetch(&server, &url, &json!({ "headers": { "range": range } })).await;
        assert_eq!(answer["status"], 206, "{answer}");
        let revision = answer["headers"][REVISION].as_str().expect("a revision");
        (revision.to_owned(), answer["body"].clone())
    };
    let (first, _) = part("bytes=0-3").await;
    let (second, body) = part("bytes=4-9").await;
    assert_eq!((&second, body), (&first, "456789".into()));
    // As many bytes at the same address, and the time set back.
    let state = || fs::metadata(&video).expect("the file");
    let before = state();
    // The clock of the files may stand still for some milliseconds.
    while (state().ctime(), state().ctime_nsec()) == (before.ctime(), before.ctime_nsec()) {
        fs::write(&video, "abcdefghij").expect("written");
        let written = File::options().write(true).open(&video).expect("the file");
        let time = before.modified().expect("its time");
        written.set_modified(time).expect("its time");
    }
    let (now, body) = part("bytes=4-9").await;
    assert_eq!(body, "efghij");
    assert_ne!(now, first);
}

/// The room that the app on another machine has for a picture; talia's own.
#[tokio::test]
async fn a_picture_is_sent_as_large_as_it_is_asked_for() {
    const SENT: &str = "root-00000000-0000-4000-8000-000000000001";
    let dir = tempfile::tempdir().expect("a temporary folder");
    let root = fs::canonicalize(dir.path()).expect("its real path");
    let root = root.to_str().expect("a UTF-8 path");
    for folder in ["proj", "tree", "home", "base/userdata/attachments"] {
        fs::create_dir_all(Path::new(root).join(folder)).expect("a folder");
    }
    let files = FilesUnder {
        store: known(root).await,
        home: format!("{root}/home"),
    };
    let server = Server::start_at(&Path::new(root).join("base"), None, &[&files]).await;
    let named = Path::new(root).join("proj/shot.png");
    let sent = Path::new(root).join(format!("base/userdata/attachments/{SENT}.png"));
    fs::write(&named, noise(600, 1)).expect("a picture");
    fs::write(&sent, noise(600, 2)).expect("a picture");
    let whole = |path: &Path| fs::read(path).expect("the picture");

    let ask = async |resource: &Value, fit: Value| {
        let mut payload = json!({ "resource": resource });
        if !fit.is_null() {
            payload["fit"] = fit;
        }
        let request = RpcRequest::local("assets.createUrl", payload);
        let answer = server.app.rpc.call(request).await.expect("a URL");
        let size = &answer["imageDimensions"];
        assert_eq!(
            *size,
            json!({ "width": 600, "height": 600 }),
            "its own size"
        );
        answer["relativeUrl"].as_str().expect("a URL").to_owned()
    };
    let width = |body: &[u8]| u32::from_be_bytes(body[16..20].try_into().expect("a header"));
    let room = json!({ "width": 300, "height": 400 });
    let of_named = json!({ "_tag": "media-file", "threadId": "root", "path": named });
    let of_sent = json!({ "_tag": "attachment", "attachmentId": SENT });
    for (resource, path) in [(&of_named, &named), (&of_sent, &sent)] {
        // As before for who does not ask, or asks for what is no room.
        for fit in [
            Value::Null,
            json!("small"),
            json!({ "width": 0, "height": 9 }),
        ] {
            let url = ask(resource, fit).await;
            assert_eq!(server.get(&url).await.body, whole(path));
        }
        let url = ask(resource, room.clone()).await;
        let small = server.get(&url).await;
        assert_eq!((small.status, width(&small.body)), (200, 300));
        assert!(small.body.len() < whole(path).len() / 2);
        assert_eq!(small.headers["content-type"], "image/png");
        assert_eq!(small.headers["cache-control"], "private, max-age=3600");
        assert_eq!(small.headers["x-content-type-options"], "nosniff");
        // Again, from what is kept, and by its tag.
        assert_eq!(server.get(&url).await.body, small.body);
        let tag = [("if-none-match".to_owned(), small.headers["etag"].clone())];
        let same = server.send("GET", &url, &tag, Vec::new(), false).await;
        assert_eq!((same.status, same.body.len()), (304, 0));
        // A part is one of the whole file.
        let part = [("range".to_owned(), "bytes=0-9".to_owned())];
        let part = server.send("GET", &url, &part, Vec::new(), false).await;
        assert_eq!((part.status, part.body), (206, whole(path)[..10].to_vec()));
    }
    let kept = Path::new(root).join("base/caches/small-pictures");
    let count = || fs::read_dir(&kept).expect("the copies").count();
    assert_eq!(count(), 2);

    // A download is never a copy.
    let mut saved = of_named.clone();
    saved["disposition"] = "attachment".into();
    let request = json!({ "resource": saved, "fit": room });
    let request = RpcRequest::local("assets.createUrl", request);
    let answer = server.app.rpc.call(request).await.expect("a URL");
    let url = answer["relativeUrl"].as_str().expect("a URL");
    assert_eq!(server.get(url).await.body, whole(&named));

    // The room is part of what is signed.
    let url = ask(&of_named, room.clone()).await;
    let (claims, rest) = url
        .strip_prefix("/api/assets/")
        .and_then(|rest| rest.split_once('.'))
        .expect("a token");
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let read = engine.decode(claims).expect("base64");
    let larger = String::from_utf8(read).expect("JSON").replace("300", "299");
    let forged = format!("/api/assets/{}.{rest}", engine.encode(larger));
    assert_eq!(server.get(&forged).await.status, 404);

    // The copy that is here is not handed out once the file may not be read, nor of an older state.
    fs::write(&sent, noise(600, 3)).expect("another one");
    let of_sent = ask(&of_sent, room).await;
    let small = server.get(&of_sent).await.body;
    assert_eq!(width(&small), 300);
    assert_eq!(count(), 2, "it took the place of the old one");
    fs::rename(&named, Path::new(root).join("proj/other.png")).expect("moved");
    assert_eq!(server.get(&url).await.status, 404);
    fs::write(&named, noise(600, 1)).expect("one with its name");
    assert_eq!(server.get(&url).await.status, 404, "but not that file");
}

/// A grey picture that hardly gets smaller by packing.
fn noise(side: u32, seed: u32) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, side, side);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut last = seed;
    let pixels: Vec<u8> = (0..side * side)
        .map(|_| {
            last = last.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
            last.to_be_bytes()[1]
        })
        .collect();
    let mut writer = encoder.write_header().expect("a header");
    writer.write_image_data(&pixels).expect("its pixels");
    writer.finish().expect("its end");
    file
}

/// The steps of files-cases.json: what is changed after a URL was issued is
/// checked again when it is fetched, and a page's revision follows its files.
async fn changes(server: &Server, root: &str, here: &dyn Fn(&Value) -> Value) -> Vec<String> {
    let cases: Value =
        serde_json::from_str(include_str!("../upstream/files-cases.json")).expect("JSON");
    let mut expected: std::vec::IntoIter<Value> =
        serde_json::from_str::<Vec<Value>>(include_str!("../upstream/expected/files-after.json"))
            .expect("JSON")
            .into_iter();
    let mut urls = HashMap::new();
    let mut revisions: Vec<String> = Vec::new();
    let mut wrong = Vec::new();
    let mut compare = |ours: Value| {
        let theirs = expected.next().expect("record again");
        if ours != theirs {
            wrong.push(format!("after:\n  talia    {ours}\n  upstream {theirs}"));
        }
    };
    for step in cases["steps"].as_array().expect("steps") {
        let text = |name: &str| step[name].as_str();
        let at = |name: &str| Path::new(root).join(text(name).expect("a path"));
        if step["url"].is_object() {
            let name = text("as").expect("a name");
            let value = create_url(server, here(&step["url"]))
                .await
                .expect("a URL for every step");
            let url = value["relativeUrl"].as_str().expect("a URL").to_owned();
            urls.insert(name.to_owned(), url);
            if let Some(revision) = value["fileRevision"].as_str()
                && step["url"]["_tag"] == "workspace-file"
            {
                if !revisions.iter().any(|known| known == revision) {
                    revisions.push(revision.to_owned());
                }
                let index = revisions.iter().position(|known| known == revision);
                compare(json!({ "step": name, "revision": index }));
            }
        } else if let Some(of) = text("get") {
            let get = match text("to") {
                Some(to) => json!({ "to": to }),
                None => json!({}),
            };
            let mut answer = fetch(server, &urls[of], &get).await;
            let recorded = json!({});
            comparable(&mut answer, &recorded, &get);
            if let Some(headers) = answer["headers"].as_object_mut() {
                if !headers
                    .get("etag")
                    .and_then(Value::as_str)
                    .is_some_and(|etag| etag.starts_with("W/\"fp-"))
                {
                    headers.remove("etag");
                }
                headers.remove("last-modified");
            }
            answer["step"] = format!("{of} {}", text("to").unwrap_or_default())
                .trim()
                .into();
            compare(answer);
        } else if text("write").is_some() {
            fs::write(at("write"), text("text").expect("text")).expect("written");
        } else if let Some(path) = text("replace") {
            let new = Path::new(root).join(format!("{path}.new"));
            fs::write(&new, text("text").expect("text")).expect("written");
            fs::rename(new, at("replace")).expect("renamed");
        } else if text("relink").is_some() {
            take_away(&at("relink"));
            symlink(text("to").expect("a target"), at("relink")).expect("a link");
        } else {
            take_away(&at("remove"));
        }
    }
    assert!(expected.next().is_none(), "record again");
    wrong
}

fn take_away(path: &Path) {
    let Ok(found) = fs::symlink_metadata(path) else {
        return;
    };
    if found.is_dir() {
        fs::remove_dir_all(path).expect("removed");
    } else {
        fs::remove_file(path).expect("removed");
    }
}
