//! The catalog against upstream's answers to one index
//! (`tests/oracle/catalog.mjs`), and what it does when the registry is gone.

use std::collections::VecDeque;
use std::future::Future as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp_registry::catalog::Catalog;
use talia_acp_registry::fetch::{Body, Fetch, FetchError};
use talia_claude_cli::Env;
use talia_prims::ManualClock;

const URL: &str = "https://registry.test/registry.json";

/// Answers each request with the next of its bodies; `None` is a network that
/// is gone.
#[derive(Default)]
struct Served(Mutex<VecDeque<Option<Vec<u8>>>>, Mutex<usize>);

impl Served {
    fn new<const N: usize>(answers: [Option<&str>; N]) -> Arc<Self> {
        let answers = answers.map(|answer| answer.map(|text| text.as_bytes().to_vec()));
        Arc::new(Self(Mutex::new(answers.into()), Mutex::default()))
    }

    fn asked(&self) -> usize {
        *self.1.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Whole(Option<Vec<u8>>);

#[async_trait]
impl Body for Whole {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, FetchError> {
        Ok(self.0.take())
    }
}

#[async_trait]
impl Fetch for Served {
    async fn get(&self, _url: &str) -> Result<Box<dyn Body>, FetchError> {
        *self.1.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        let next = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        match next.flatten() {
            Some(body) => Ok(Box::new(Whole(Some(body)))),
            None => Err(FetchError::Status(500)),
        }
    }
}

fn expected() -> Value {
    serde_json::from_str(include_str!("../fixtures/catalog.json")).expect("the fixture")
}

fn catalog(caches: &Path, served: &Arc<Served>, clock: &ManualClock) -> Catalog {
    let fetch = Arc::clone(served) as Arc<dyn Fetch>;
    Catalog::new(URL, caches, fetch, Arc::new(clock.clone())).on("linux-x86_64")
}

/// A `PATH` with these package managers on it.
fn path_with(folder: &Path, managers: &[&str]) -> Env {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::create_dir_all(folder).expect("a folder");
    for name in managers {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o755)
            .open(folder.join(name))
            .expect("a program");
    }
    [("PATH".into(), folder.as_os_str().to_owned())]
        .into_iter()
        .collect()
}

#[tokio::test]
async fn searches_as_upstream_does() {
    let expected = expected();
    let index = expected["index"].as_str().expect("the index");
    let temp = tempfile::tempdir().expect("a folder");
    let clock = ManualClock::at(0);
    let served = Served::new([Some(index)]);
    let catalog = catalog(temp.path(), &served, &clock);
    for (number, case) in expected["searches"]
        .as_array()
        .expect("cases")
        .iter()
        .enumerate()
    {
        let managers: Vec<&str> = case["managers"]
            .as_array()
            .expect("managers")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let env = path_with(&temp.path().join(format!("bin{number}")), &managers);
        let input = &case["input"];
        let query = input["query"].as_str().expect("a query");
        let answer = catalog
            .search(query, input["limit"].as_u64(), &env)
            .await
            .expect("an answer");
        assert_eq!(answer, case["result"], "{input} with {managers:?}");
    }
    assert_eq!(served.asked(), 1, "one index answers them all");
}

#[tokio::test]
async fn refuses_what_is_no_index_in_upstreams_words() {
    for case in expected()["refusals"].as_array().expect("cases") {
        let temp = tempfile::tempdir().expect("a folder");
        let clock = ManualClock::at(0);
        let served = Served::new([case["text"].as_str()]);
        let refusal = catalog(temp.path(), &served, &clock)
            .search("", None, &Env::default())
            .await
            .expect_err("no index");
        assert_eq!(refusal.wire(), case["error"], "{}", case["name"]);
    }
}

#[tokio::test]
async fn answers_from_the_last_index_that_came_when_the_network_is_gone() {
    let index = json!({"version": "1", "agents": [{
        "id": "one", "name": "One", "version": "1.0.0", "description": "",
        "distribution": {"binary": {"linux-x86_64": {
            "archive": "https://example.com/one.tar.gz", "cmd": "one"
        }}}
    }]})
    .to_string();
    let temp = tempfile::tempdir().expect("a folder");
    let clock = ManualClock::at(0);
    let served = Served::new([Some(index.as_str()), None]);
    let first = catalog(temp.path(), &served, &clock);
    let env = Env::default();
    let answer = first
        .search("", None, &env)
        .await
        .expect("from the network");
    assert_eq!(answer["agents"][0]["id"], "one");

    // Fresh for five minutes, then asked for again.
    clock
        .advance(Duration::from_millis(5 * 60 * 1000 - 1))
        .await;
    first.search("", None, &env).await.expect("still fresh");
    assert_eq!(served.asked(), 1);
    clock.advance(Duration::from_millis(1)).await;
    let answer = first.search("", None, &env).await.expect("from before");
    assert_eq!(
        (served.asked(), &answer["agents"][0]["id"]),
        (2, &json!("one"))
    );

    // A server that starts without a network reads it from disk.
    let gone = Served::new([None]);
    let second = catalog(temp.path(), &gone, &clock);
    let answer = second.search("", None, &env).await.expect("from disk");
    assert_eq!(
        (gone.asked(), &answer["agents"][0]["id"]),
        (1, &json!("one"))
    );

    let empty = tempfile::tempdir().expect("a folder");
    let third = catalog(empty.path(), &Served::new([None]), &clock);
    let refusal = third
        .search("", None, &env)
        .await
        .expect_err("nothing to say");
    assert_eq!(
        refusal.message,
        "Could not fetch ACP Registry index from https://registry.test/registry.json."
    );
}

/// The first request is answered, the next one never is.
struct Once(Vec<u8>, AtomicUsize);

#[async_trait]
impl Fetch for Once {
    async fn get(&self, _url: &str) -> Result<Box<dyn Body>, FetchError> {
        match self.1.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(Box::new(Whole(Some(self.0.clone())))),
            _ => std::future::pending().await,
        }
    }
}

#[tokio::test]
async fn a_held_index_is_given_while_a_newer_one_is_on_its_way() {
    let index = json!({"version": "1", "agents": []}).to_string();
    let temp = tempfile::tempdir().expect("a folder");
    let clock = ManualClock::at(0);
    let fetch = Arc::new(Once(index.into_bytes(), AtomicUsize::new(0)));
    let catalog = Arc::new(Catalog::new(
        URL,
        temp.path(),
        Arc::clone(&fetch) as _,
        Arc::new(clock.clone()),
    ));
    catalog.recent().await.expect("the first");
    clock.advance(Duration::from_secs(5 * 60)).await;
    let slow = Arc::clone(&catalog);
    let search = tokio::spawn(async move { slow.recent().await.map(|_| ()) });
    while fetch.1.load(Ordering::SeqCst) < 2 {
        tokio::task::yield_now().await;
    }
    let mut loaded = std::pin::pin!(catalog.loaded());
    let polled = loaded
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()));
    assert!(matches!(polled, Poll::Ready(Ok(_))), "a start waits for it");
    search.abort();
}

#[tokio::test]
async fn a_check_renews_an_old_index_and_leaves_a_dead_registry_alone() {
    let index = json!({"version": "1", "agents": []}).to_string();
    let temp = tempfile::tempdir().expect("a folder");
    let clock = ManualClock::at(0);
    let served = Served::new([Some(index.as_str()), None, Some(index.as_str())]);
    let catalog = catalog(temp.path(), &served, &clock);
    catalog.renew().await;
    catalog.renew().await;
    assert_eq!(served.asked(), 1);
    clock.advance(Duration::from_secs(15 * 60)).await;
    catalog.renew().await;
    catalog.renew().await;
    assert_eq!(served.asked(), 2, "it did not answer: not at once again");
    clock.advance(Duration::from_secs(60)).await;
    catalog.renew().await;
    assert_eq!(served.asked(), 3);
}
