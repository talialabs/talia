//! `codex login` and `codex logout` in a terminal, as the provider list and an
//! open session hear of them.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::Want;
use talia_kernel::{DriverFactory, DriverList};
use talia_prims::clock::{Clock, ManualClock, Sleep};
use talia_providers::{Providers, Timeouts};

use crate::codex::{Codex, factory_with, session};
use crate::play::{settle, soon};
use crate::status::Listed;

/// Answers the checks of one app-server, for ever. `email`: whose login is in
/// the home.
async fn answers(codex: &mut Codex, home: &Path, email: Option<&str>) {
    // The models are not waited for.
    let catalog = json!({ "fetched_at": "2999-01-01T00:00:00Z" }).to_string();
    std::fs::write(home.join("models_cache.json"), catalog).unwrap();
    let account = email.map_or(
        Value::Null,
        |email| json!({ "type": "chatgpt", "email": email, "planType": "plus" }),
    );
    codex
        .answers_all(|method| match method {
            "initialize" => json!({ "userAgent": "Codex/0.177.0 (x)", "codexHome": home }),
            "account/read" => json!({ "account": account, "requiresOpenaiAuth": true }),
            "account/rateLimits/read" => json!({ "rateLimits": {}, "accountId": "team" }),
            "config/read" => json!({ "config": {} }),
            _ => json!({ "data": [] }),
        })
        .await;
}

/// How long a rewrite has to settle.
const SETTLED: Duration = Duration::from_millis(250);

/// The clock in hand, but the watcher, which is a real one, has the time it
/// takes. Counts the rewrites that were noticed, and how often they settled.
struct Hand {
    clock: Arc<ManualClock>,
    rewrites: Arc<AtomicUsize>,
    settled: Arc<AtomicUsize>,
}

impl Clock for Hand {
    fn now_millis(&self) -> i64 {
        self.clock.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.clock.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        if duration == talia_watch::LIMIT {
            return Box::pin(std::future::pending());
        }
        let sleep = self.clock.sleep(duration);
        if duration != SETTLED {
            return sleep;
        }
        self.rewrites.fetch_add(1, Ordering::SeqCst);
        let settled = Arc::clone(&self.settled);
        Box::pin(async move {
            sleep.await;
            settled.fetch_add(1, Ordering::SeqCst);
        })
    }
}

struct World {
    home: tempfile::TempDir,
    clock: Arc<ManualClock>,
    rewrites: Arc<AtomicUsize>,
    /// As many of them were checked.
    checked: usize,
    settled: Arc<AtomicUsize>,
    /// As many times the check that follows was seen.
    seen: usize,
    driver: Arc<Listed>,
    providers: Arc<Providers>,
    codexes: std::vec::IntoIter<Codex>,
}

fn world(starts: usize) -> World {
    let home = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::at(0));
    let (rewrites, settled) = <(Arc<AtomicUsize>, Arc<AtomicUsize>)>::default();
    let (factory, codexes) = factory_with(home.path(), starts, |host| {
        host.env.clock = Arc::new(Hand {
            clock: clock.clone(),
            rewrites: rewrites.clone(),
            settled: settled.clone(),
        });
    });
    let driver = Arc::new(Listed(factory));
    let listed: Arc<dyn DriverFactory> = driver.clone();
    let settings = json!({ "providerInstances": { "codex": {
        "driver": "codex", "config": {},
    } } });
    let settings = Arc::new(serde_json::from_value(settings).unwrap());
    let env = [("HOME", home.path().as_os_str())];
    let host = talia_providers::Host {
        env: env.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
        state_dir: home.path().join("state"),
        managed_dir: home.path().join("managed"),
        timeouts: Timeouts::default(),
        models: Arc::new(talia_claude::ClaudeModels::bundled()),
    };
    let ticks = Arc::clone(&clock);
    let providers = Providers::new(
        host,
        Arc::new(move || Arc::clone(&settings)),
        Arc::new(move || DriverList(vec![Arc::clone(&listed)])),
        move || Arc::clone(&ticks) as Arc<dyn talia_prims::Clock>,
        Want::absent(),
    );
    World {
        home,
        clock,
        rewrites,
        checked: 0,
        settled,
        seen: 0,
        driver,
        providers,
        codexes: codexes.into_iter(),
    }
}

impl World {
    fn shown(&self) -> Value {
        let list = self.providers.current();
        let mine = list.into_iter().find(|one| one["instanceId"] == "codex");
        mine.unwrap()["auth"].clone()
    }

    fn is_shown(&self, email: Option<&str>) -> bool {
        let auth = self.shown();
        match email {
            Some(email) => auth["email"] == email,
            None => auth["status"] == "unauthenticated",
        }
    }

    async fn first_check(&mut self, email: Option<&str>) {
        let mut codex = self.codexes.next().unwrap();
        let home = self.home.path().to_owned();
        let asked = self.providers.refresh(Some("codex"));
        soon(async {
            tokio::select! {
                _ = asked => {}
                () = answers(&mut codex, &home, email) => panic!("Codex was let go"),
            }
        })
        .await;
    }

    /// Does `change` until the watch has seen it, which its wait for the
    /// events to settle shows.
    async fn noticed(&self, mut change: impl FnMut()) {
        soon(async {
            while self.clock.sleepers() == 0 {
                change();
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    /// The check that follows what was noticed.
    async fn checked_again(&mut self, email: Option<&str>) {
        let mut codex = self.codexes.next().unwrap();
        let home = self.home.path().to_owned();
        // The watcher answers from a thread of its own. One rewrite is several events, and one that
        // comes while the time moves begins the wait for them to settle anew.
        soon(async {
            loop {
                let rewrites = self.rewrites.load(Ordering::SeqCst);
                if rewrites != self.checked {
                    self.checked = rewrites;
                    self.clock.advance(SETTLED).await;
                }
                if self.settled.load(Ordering::SeqCst) != self.seen {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        self.seen = self.settled.load(Ordering::SeqCst);
        let shown = async {
            while !self.is_shown(email) {
                tokio::task::yield_now().await;
            }
        };
        soon(async {
            tokio::select! {
                () = shown => {}
                () = answers(&mut codex, &home, email) => panic!("Codex was let go"),
            }
        })
        .await;
        settle().await;
    }
}

#[tokio::test]
async fn a_login_in_a_terminal_is_checked_at_once() {
    // A check, a session, and the checks after a login and a logout.
    let mut world = world(4);
    let home = world.home.path().join(".codex");
    std::fs::create_dir(&home).unwrap();
    world.first_check(Some("ann@example.com")).await;
    assert_eq!(world.shown()["email"], "ann@example.com");
    assert_eq!(world.clock.sleepers(), 0);

    let mut codex = world.codexes.next().unwrap();
    let config = json!({ "enabled": true, "config": {} });
    let opened = soon(session(&world.driver.0, "codex", &config, &mut codex)).await;
    assert_eq!(opened.is_usage_login_current(None), Some(true));

    let waiting = world.clock.sleepers();
    soon(async {
        let replaced = opened.viewed_idle_invalidated();
        let login = async {
            while world.clock.sleepers() == waiting {
                std::fs::write(home.join("auth.json"), "{}").unwrap();
                tokio::task::yield_now().await;
            }
        };
        tokio::join!(replaced, login);
    })
    .await;
    // At once, before the events have settled.
    assert_eq!(opened.is_usage_login_current(None), Some(false));
    world.checked_again(Some("ben@example.com")).await;
    assert_eq!(world.shown()["email"], "ben@example.com");
    assert_eq!(opened.is_usage_login_current(None), Some(false));
    drop(opened);
    settle().await;

    // `codex logout` removes the file.
    let logout = || {
        let _ = std::fs::remove_file(home.join("auth.json"));
    };
    world.noticed(logout).await;
    world.checked_again(None).await;
    assert_eq!(world.shown()["status"], "unauthenticated");
}

#[tokio::test]
async fn a_home_that_is_made_or_replaced_later_is_watched() {
    let mut world = world(4);
    let home = world.home.path().join(".codex");
    let catalogs = world.home.path().to_owned();
    world.first_check(None).await;
    // The home is looked for.
    world.noticed(|| {}).await;
    assert_eq!(world.clock.sleepers(), 1);
    std::fs::create_dir(&home).unwrap();
    world.clock.advance(Duration::from_secs(1)).await;
    world.checked_again(Some("ann@example.com")).await;
    assert_eq!(world.shown()["email"], "ann@example.com");
    assert_eq!(world.clock.sleepers(), 0);

    let next = catalogs.join("next");
    std::fs::create_dir(&next).unwrap();
    std::fs::rename(&home, catalogs.join("old")).unwrap();
    std::fs::rename(&next, &home).unwrap();
    // Either the folder is found in place, or it is looked for.
    world.noticed(|| {}).await;
    world.clock.advance(Duration::from_secs(1)).await;
    settle().await;
    world.checked_again(Some("ben@example.com")).await;
    assert_eq!(world.shown()["email"], "ben@example.com");

    world
        .noticed(|| std::fs::write(home.join("auth.json"), "{}").unwrap())
        .await;
    world.checked_again(Some("cat@example.com")).await;
    assert_eq!(world.shown()["email"], "cat@example.com");
}
