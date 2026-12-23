//! What is fetched, linked and unpacked, against a made-up server.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest as _, Sha256, Sha512};
use talia_app::Need;

use crate::engine::install::{Archive, Engine, Installer, Layout};
use crate::fetch::{Digest as Expected, FetchError, Fetcher, Progress, Remote};
use crate::store::{Corrupt, ModelFile, Store};

/// What the made-up server answers at `<host>/<path>`.
#[derive(Clone)]
enum Answer {
    /// The bytes, or the range of them that is asked for.
    File(Vec<u8>),
    /// The first bytes only, then the connection breaks, this many times.
    Cut(Vec<u8>, usize, u32),
    Redirect(&'static str),
    /// The bytes, after the folders that are being unpacked in this one are
    /// deleted.
    Sweeping(Vec<u8>, PathBuf),
}

#[derive(Default)]
struct Served {
    answers: HashMap<String, Answer>,
    /// The path and `Range` of each request.
    asked: Vec<(String, Option<String>)>,
}

type Shared = Arc<Mutex<Served>>;

async fn answer(State(served): State<Shared>, request: Request) -> Response {
    let path = request.uri().path().trim_start_matches('/').to_owned();
    let range = request.headers().get(header::RANGE);
    let range = range.and_then(|v| v.to_str().ok()).map(str::to_owned);
    let offset = range
        .as_deref()
        .and_then(|range| {
            range
                .strip_prefix("bytes=")?
                .strip_suffix('-')?
                .parse()
                .ok()
        })
        .unwrap_or(0_usize);
    let mut served = served.lock().expect("served");
    served.asked.push((path.clone(), range));
    let answer = served.answers.get(&path).cloned();
    match answer {
        None => StatusCode::NOT_FOUND.into_response(),
        Some(Answer::Redirect(to)) => (StatusCode::FOUND, [(header::LOCATION, to)]).into_response(),
        Some(Answer::File(bytes)) => whole(bytes, offset),
        Some(Answer::Sweeping(bytes, folder)) => {
            for name in names(&folder).iter().filter(|name| {
                Path::new(name).extension().is_some_and(|end| end == "part")
                    && folder.join(name).is_dir()
            }) {
                std::fs::remove_dir_all(folder.join(name)).expect("removed");
            }
            whole(bytes, offset)
        }
        Some(Answer::Cut(bytes, at, times)) => {
            if times == 0 {
                return whole(bytes, offset);
            }
            let left = Answer::Cut(bytes.clone(), at, times - 1);
            served.answers.insert(path, left);
            let length = bytes.len() - offset;
            let sent = Bytes::from(bytes[offset..offset + at].to_vec());
            // The connection waits a turn before it breaks, so that what was
            // sent goes out first.
            let cut = futures_util::stream::unfold(Some(sent), |sent| async move {
                match sent {
                    Some(sent) if !sent.is_empty() => {
                        Some((Ok::<_, std::io::Error>(sent), Some(Bytes::new())))
                    }
                    Some(_) => {
                        tokio::task::yield_now().await;
                        Some((Err(std::io::Error::other("cut")), None))
                    }
                    None => None,
                }
            });
            let status = if offset > 0 {
                StatusCode::PARTIAL_CONTENT
            } else {
                StatusCode::OK
            };
            let range = format!("bytes {offset}-{}/{}", bytes.len() - 1, bytes.len());
            let headers = [
                (header::CONTENT_LENGTH, length.to_string()),
                (header::CONTENT_RANGE, range),
            ];
            (status, headers, Body::from_stream(cut)).into_response()
        }
    }
}

fn whole(bytes: Vec<u8>, offset: usize) -> Response {
    if offset == 0 {
        return bytes.into_response();
    }
    let range = format!("bytes {offset}-{}/{}", bytes.len() - 1, bytes.len());
    let headers = [(header::CONTENT_RANGE, range)];
    (
        StatusCode::PARTIAL_CONTENT,
        headers,
        bytes[offset..].to_vec(),
    )
        .into_response()
}

/// A server with these answers, and a fetcher that sends everything to it.
async fn server(answers: &[(&str, Answer)]) -> (Shared, Fetcher) {
    let served = Shared::default();
    served.lock().expect("served").answers = answers
        .iter()
        .map(|(path, answer)| ((*path).to_owned(), answer.clone()))
        .collect();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("an address"));
    let router = Router::new()
        .fallback(answer)
        .with_state(Arc::clone(&served));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let env = Need::ready(Arc::new(talia_kernel::testing::env()));
    (served, Fetcher::new(Some(origin), env))
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A model of these bytes, at `huggingface.co/owner/model/resolve/abc/m.gguf`.
fn model(bytes: &[u8]) -> ModelFile {
    ModelFile {
        id: "owner/model".to_owned(),
        filename: "m.gguf".to_owned(),
        revision: "abc".to_owned(),
        size: bytes.len() as u64,
        sha256: sha256(bytes),
        url: None,
        superseded: Vec::new(),
    }
}

const AT: &str = "huggingface.co/owner/model/resolve/abc/m.gguf";

fn bytes() -> Vec<u8> {
    (0..10_000_u32).map(|n| (n % 251) as u8).collect()
}

fn store(home: &Path) -> Store {
    Store::new(
        &home.join("state"),
        home.to_owned(),
        Corrupt::default(),
        talia_kernel::testing::env().uuids,
    )
}

async fn get(store: &Store, fetcher: &Fetcher, model: &ModelFile) -> Result<PathBuf, FetchError> {
    store.download(model, fetcher, &Arc::default()).await
}

fn names(directory: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let mut names = entries
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[tokio::test]
async fn a_download_is_followed_resumed_and_checked() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let bytes = bytes();
    let (served, fetcher) = server(&[
        (AT, Answer::Redirect("https://files.example/blob")),
        ("files.example/blob", Answer::Cut(bytes.clone(), 3_000, 2)),
    ])
    .await;
    let store = store(home.path());
    let progress = Arc::new(Progress::default());
    let path = store.download(&model(&bytes), &fetcher, &progress).await?;
    assert_eq!(std::fs::read(&path)?, bytes);
    assert_eq!(progress.downloaded.load(Ordering::Relaxed), 10_000);
    let ranges = served
        .lock()
        .expect("served")
        .asked
        .iter()
        .filter(|(path, _)| path == "files.example/blob")
        .map(|(_, range)| range.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        ranges,
        [None, Some("bytes=3000-"), Some("bytes=6000-")].map(|r| r.map(str::to_owned))
    );
    assert_eq!(
        names(path.parent().expect("a folder")),
        ["m.gguf", "m.gguf.verified"]
    );
    assert!(store.is_ready(&model(&bytes)));
    Ok(())
}

#[tokio::test]
async fn what_does_not_match_is_deleted() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let bytes = bytes();
    let mut other = bytes.clone();
    other[5] ^= 1;
    let (_, fetcher) = server(&[(AT, Answer::File(other))]).await;
    let store = store(home.path());
    let failed = get(&store, &fetcher, &model(&bytes)).await;
    assert!(
        matches!(failed, Err(FetchError::Verification)),
        "{failed:?}"
    );
    assert_eq!(names(&home.path().join("state/speech/models")), [""; 0]);
    Ok(())
}

#[tokio::test]
async fn more_than_the_file_has_is_refused() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let bytes = bytes();
    let mut longer = bytes.clone();
    longer.push(0);
    let (_, fetcher) = server(&[(AT, Answer::File(longer))]).await;
    let failed = get(&store(home.path()), &fetcher, &model(&bytes)).await;
    assert!(matches!(failed, Err(FetchError::Size)), "{failed:?}");
    assert_eq!(names(&home.path().join("state/speech/models")), [""; 0]);
    Ok(())
}

#[tokio::test]
async fn a_redirect_does_not_leave_https_and_an_error_keeps_what_came() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let bytes = bytes();
    let (served, fetcher) = server(&[(AT, Answer::Redirect("http://files.example/blob"))]).await;
    let store = store(home.path());
    let folder = home.path().join("state/speech/models");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("m.gguf.part"), &bytes[..100])?;
    let failed = get(&store, &fetcher, &model(&bytes)).await;
    assert!(
        matches!(failed, Err(FetchError::Unreachable(_))),
        "{failed:?}"
    );
    assert_eq!(served.lock().expect("served").asked.len(), 3);
    assert_eq!(names(&folder), ["m.gguf.part"]);
    Ok(())
}

#[tokio::test]
async fn a_copy_of_the_hugging_face_cache_is_linked_not_fetched() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let bytes = bytes();
    let cache = home
        .path()
        .join(".cache/huggingface/hub/models--owner--model/snapshots/abc");
    std::fs::create_dir_all(&cache)?;
    std::fs::write(cache.join("m.gguf"), &bytes)?;
    let (served, fetcher) = server(&[]).await;
    let store = store(home.path());
    let path = get(&store, &fetcher, &model(&bytes)).await?;
    assert!(std::fs::symlink_metadata(&path)?.is_symlink());
    assert_eq!(served.lock().expect("served").asked.len(), 0);
    Ok(())
}

#[tokio::test]
async fn removing_a_linked_model_leaves_the_file() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let bytes = bytes();
    let theirs = home.path().join("downloads/deep/other-name.bin");
    std::fs::create_dir_all(theirs.parent().expect("a folder"))?;
    std::fs::write(&theirs, &bytes)?;
    // The same size and not the file.
    std::fs::write(
        home.path().join("downloads/wrong.bin"),
        vec![0; bytes.len()],
    )?;
    let store = store(home.path());
    let model = model(&bytes);
    let linked = store
        .link(vec![model.clone()], " ~/downloads ".to_owned(), false)
        .await?;
    assert_eq!(linked, [0]);
    assert_eq!(
        store.linked_from(&model),
        Some(theirs.to_string_lossy().into_owned())
    );
    assert!(store.installed_path(&model).await.is_some());
    store.remove(&model)?;
    assert!(!store.is_ready(&model));
    assert_eq!(std::fs::read(&theirs)?, bytes);
    Ok(())
}

#[tokio::test]
async fn linking_the_store_to_itself_changes_nothing() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let bytes = bytes();
    let store = store(home.path());
    let model = model(&bytes);
    let folder = home.path().join("state/speech/models");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("m.gguf"), &bytes)?;
    let source = folder.to_string_lossy().into_owned();
    assert_eq!(
        store.link(vec![model.clone()], source, false).await?,
        [0; 0]
    );
    assert!(!std::fs::symlink_metadata(folder.join("m.gguf"))?.is_symlink());
    Ok(())
}

#[tokio::test]
async fn a_file_that_changed_is_not_used() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let mut bytes = bytes();
    let (_, fetcher) = server(&[(AT, Answer::File(bytes.clone()))]).await;
    let store = store(home.path());
    let model = model(&bytes);
    let path = get(&store, &fetcher, &model).await?;
    bytes[0] ^= 1;
    std::fs::write(&path, &bytes)?;
    // The record of the check no longer fits the file.
    std::fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(std::time::UNIX_EPOCH)?;
    assert_eq!(store.installed_path(&model).await, None);
    assert!(!store.is_ready(&model));
    Ok(())
}

#[derive(Clone, Copy)]
enum Entry<'a> {
    File(&'a [u8]),
    Link(&'a str),
}

/// A `.tgz` with these entries.
fn package(entries: &[(&str, Entry<'_>)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, body) in entries {
        let mut header = tar::Header::new_gnu();
        // Written past the builder, which would refuse the names under test.
        let field = &mut header.as_old_mut().name;
        field[..name.len()].copy_from_slice(name.as_bytes());
        header.set_mode(0o755);
        let body = match body {
            Entry::File(body) => *body,
            Entry::Link(to) => {
                header.set_entry_type(tar::EntryType::Symlink);
                let field = &mut header.as_old_mut().linkname;
                field[..to.len()].copy_from_slice(to.as_bytes());
                b""
            }
        };
        header.set_size(body.len() as u64);
        header.set_cksum();
        tar.append(&header, body).expect("an entry");
    }
    let mut gzip = tar.into_inner().expect("a tar");
    gzip.flush().expect("flushed");
    gzip.finish().expect("a gzip")
}

fn engine(home: &Path, archives: Vec<Archive>) -> Engine {
    Engine::new(
        &home.join("state"),
        "test-1-here".to_owned(),
        archives,
        talia_kernel::testing::env().uuids,
    )
}

fn listed(into: &str, url: &str, layout: Layout, archive: &[u8]) -> Archive {
    let sha512 = base64::engine::general_purpose::STANDARD.encode(Sha512::digest(archive));
    Archive {
        into: into.to_owned(),
        remote: Remote {
            url: url.to_owned(),
            size: archive.len() as u64,
            digest: Expected::Sha512(sha512),
        },
        layout,
    }
}

const ONE: &str = "https://registry.example/one.tgz";

/// Installs the one archive `served`, listed as `listed_as`.
async fn install_one(
    home: &Path,
    listed_as: &[u8],
    served: &[u8],
    layout: Layout,
) -> (Engine, Result<(), FetchError>) {
    let (_, fetcher) = server(&[("registry.example/one.tgz", Answer::File(served.to_vec()))]).await;
    let engine = engine(home, vec![listed("one", ONE, layout, listed_as)]);
    let installed = Installer::default()
        .install(&engine, &fetcher, &Progress::default())
        .await;
    (engine, installed)
}

#[tokio::test]
async fn an_engine_is_unpacked_into_its_own_folder() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let one = package(&[("package/dist/index.js", Entry::File(b"one"))]);
    let two = package(&[("package/lib.so", Entry::File(b"two"))]);
    let (_, fetcher) = server(&[
        ("registry.example/one.tgz", Answer::File(one.clone())),
        ("registry.example/two.tgz", Answer::File(two.clone())),
    ])
    .await;
    let engine = engine(
        home.path(),
        vec![
            listed("node_modules/one", ONE, Layout::Package, &one),
            listed(
                "node_modules/@scope/two",
                "https://registry.example/two.tgz",
                Layout::Package,
                &two,
            ),
        ],
    );
    let total = (one.len() + two.len()) as u64;
    assert_eq!(engine.missing(), total);
    let progress = Progress::default();
    Installer::default()
        .install(&engine, &fetcher, &progress)
        .await?;
    assert_eq!(progress.downloaded.load(Ordering::Relaxed), total);
    assert_eq!(engine.missing(), 0);
    let modules = engine.root().join("node_modules");
    assert_eq!(std::fs::read(modules.join("one/dist/index.js"))?, b"one");
    assert_eq!(std::fs::read(modules.join("@scope/two/lib.so"))?, b"two");
    assert_eq!(
        names(&home.path().join("state/speech/engine")),
        ["test-1-here"]
    );
    Ok(())
}

/// Node.js would look for a package that is not whole in the folders above the
/// engine's.
#[tokio::test]
async fn an_engine_that_lost_a_file_is_fetched_again() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let one = package(&[
        ("package/package.json", Entry::File(b"{}")),
        ("package/dist/binding.node", Entry::File(b"code")),
    ]);
    let (_, fetcher) = server(&[("registry.example/one.tgz", Answer::File(one.clone()))]).await;
    let engine = engine(
        home.path(),
        vec![listed("node_modules/one", ONE, Layout::Package, &one)],
    );
    let installer = Installer::default();
    installer
        .install(&engine, &fetcher, &Progress::default())
        .await?;
    let lost = engine.root().join("node_modules/one/dist/binding.node");
    std::fs::remove_file(&lost)?;
    assert!(!engine.installed());
    assert_eq!(engine.missing(), one.len() as u64);
    installer
        .install(&engine, &fetcher, &Progress::default())
        .await?;
    assert!(engine.installed());
    assert_eq!(std::fs::read(&lost)?, b"code");
    Ok(())
}

/// The tagger, the formulas and the models are installed beside each other.
#[tokio::test]
async fn an_install_leaves_what_another_unpacks() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let engines = home.path().join("state/speech/engine");
    std::fs::create_dir_all(engines.join("other-1-here.a.part/node_modules"))?;
    std::fs::create_dir_all(engines.join("test-1-here.a.part"))?;
    std::fs::write(engines.join("test-1-here-1.tgz.part"), "begun")?;
    let one = package(&[("package/a.js", Entry::File(b"one"))]);
    let (engine, installed) = install_one(home.path(), &one, &one, Layout::Package).await;
    installed?;
    assert!(engine.installed());
    assert_eq!(
        names(&engines),
        [
            "other-1-here.a.part",
            "test-1-here",
            "test-1-here-1.tgz.part"
        ]
    );
    Ok(())
}

#[tokio::test]
async fn an_engine_that_lost_a_package_while_it_was_unpacked_does_not_count() -> anyhow::Result<()>
{
    let home = tempfile::tempdir()?;
    let engines = home.path().join("state/speech/engine");
    let one = package(&[("package/a.js", Entry::File(b"one"))]);
    let two = package(&[("package/b.js", Entry::File(b"two"))]);
    let (_, fetcher) = server(&[
        ("registry.example/one.tgz", Answer::File(one.clone())),
        (
            "registry.example/two.tgz",
            Answer::Sweeping(two.clone(), engines.clone()),
        ),
    ])
    .await;
    let second = "https://registry.example/two.tgz";
    let archives = vec![
        listed("one", ONE, Layout::Package, &one),
        listed("two", second, Layout::Package, &two),
    ];
    let engine = engine(home.path(), archives);
    let installed = Installer::default()
        .install(&engine, &fetcher, &Progress::default())
        .await;
    assert!(
        matches!(installed, Err(FetchError::Disk(_))),
        "{installed:?}"
    );
    assert!(!engine.installed());
    assert_eq!(names(&engines), [""; 0]);
    Ok(())
}

#[tokio::test]
async fn an_engine_that_is_not_the_one_listed_is_not_unpacked() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let real = package(&[("package/a.js", Entry::File(b"real"))]);
    let mut other = real.clone();
    let last = other.len() - 1;
    other[last] ^= 1;
    let (engine, failed) = install_one(home.path(), &real, &other, Layout::Package).await;
    assert!(
        matches!(failed, Err(FetchError::Verification)),
        "{failed:?}"
    );
    assert!(!engine.installed());
    assert_eq!(names(&home.path().join("state/speech/engine")), [""; 0]);
    Ok(())
}

#[tokio::test]
async fn an_archive_cannot_write_outside_its_folder() -> anyhow::Result<()> {
    let entries: [(&str, Entry<'_>, Layout); 7] = [
        ("package/../../escaped", Entry::File(b"x"), Layout::Package),
        ("/escaped", Entry::File(b"x"), Layout::Package),
        ("../escaped", Entry::File(b"x"), Layout::Package),
        ("package/link", Entry::Link("first"), Layout::Package),
        ("../escaped", Entry::File(b"x"), Layout::Library),
        ("libs/link", Entry::Link("/etc"), Layout::Library),
        ("libs/link", Entry::Link(".."), Layout::Library),
    ];
    for (name, entry, layout) in entries {
        let home = tempfile::tempdir()?;
        let first = ("package/first", Entry::File(b"first"));
        let archive = package(&[first, (name, entry)]);
        let (engine, failed) = install_one(home.path(), &archive, &archive, layout).await;
        assert!(
            matches!(failed, Err(FetchError::Disk(_))),
            "{name}: {failed:?}"
        );
        assert!(!engine.installed());
        assert_eq!(names(&home.path().join("state/speech/engine")), [""; 0]);
        assert_eq!(names(&home.path().join("state/speech")), ["engine"]);
        assert!(!home.path().join("escaped").exists());
    }
    Ok(())
}

#[tokio::test]
async fn the_library_keeps_the_links_between_its_names() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let archive = package(&[
        ("./libs/lib.so.1", Entry::File(b"code")),
        ("./libs/lib.so", Entry::Link("lib.so.1")),
    ]);
    let (engine, installed) = install_one(home.path(), &archive, &archive, Layout::Library).await;
    installed?;
    let linked = engine.root().join("one/libs/lib.so");
    assert_eq!(std::fs::read(linked)?, b"code");
    Ok(())
}
