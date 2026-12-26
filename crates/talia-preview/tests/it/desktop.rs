//! What the app says and what it is asked, against upstream's
//! `DesktopBrowserChannel` (`tests/upstream/desktop_channel.record.ts`), and
//! what upstream has no case of: an app that goes while the server runs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_preview::cdp::{BROWSER, Connection, Event};
use talia_preview::desktop::{Change, Desktop, Drawn, Key, Line, Phase};
use talia_prims::ManualClock;
use tokio::sync::mpsc::UnboundedReceiver;

fn key(name: &str) -> Key {
    let (thread, tab) = match name {
        "a" => ("thread-1", "tab-a"),
        "b" => ("thread-1", "tab-b"),
        _ => ("thread-2", "tab-a"),
    };
    (thread.to_owned(), tab.to_owned())
}

/// A page that is driven, until its messages end.
struct Page {
    connection: Connection,
    drawn: Drawn,
    events: UnboundedReceiver<Event>,
    ended: bool,
}

struct Run {
    clock: Arc<ManualClock>,
    desktop: Arc<Desktop>,
    line: Line,
    messages: UnboundedReceiver<String>,
    changes: UnboundedReceiver<Change>,
    pages: HashMap<String, Page>,
    waits: Arc<Mutex<Vec<Value>>>,
}

impl Run {
    fn new() -> Self {
        let clock = Arc::new(ManualClock::at(0));
        let desktop = Desktop::new(clock.clone());
        let changes = desktop.changes();
        let (line, messages) = desktop.connect().expect("the only app");
        Self {
            clock,
            desktop,
            line,
            messages,
            changes,
            pages: HashMap::new(),
            waits: Arc::default(),
        }
    }

    async fn settle(&self) {
        self.clock.advance(Duration::ZERO).await;
    }

    fn sent(&mut self) -> Vec<Value> {
        std::iter::from_fn(|| self.messages.try_recv().ok())
            .map(|text| serde_json::from_str(&text).expect("JSON"))
            .collect()
    }

    fn changed(&mut self) -> Vec<Value> {
        std::iter::from_fn(|| self.changes.try_recv().ok())
            .map(|Change { key, attached }| {
                json!({ "threadId": key.0, "tabId": key.1, "attached": attached })
            })
            .collect()
    }

    /// Does a step; what a `connect` came to.
    async fn step(&mut self, index: usize, step: &Value) -> Option<bool> {
        let name = step["key"].as_str().unwrap_or_default();
        let ms = Duration::from_millis(step["ms"].as_u64().unwrap_or(0));
        let number = |name: &str| step[name].as_f64().unwrap_or_default();
        match step["do"].as_str().unwrap_or_default() {
            "say" => {
                let _ = self.line.hear(step["text"].as_str().unwrap_or_default());
            }
            "await" => {
                let (desktop, waits) = (Arc::clone(&self.desktop), Arc::clone(&self.waits));
                let (key, shown) = (key(name), step["what"] == "shown");
                tokio::spawn(async move {
                    let result = if shown {
                        desktop.await_shown(&key, ms).await
                    } else {
                        desktop.await_attached(&key, ms).await
                    };
                    let said = json!({ "step": index, "result": result });
                    waits.lock().expect("the waits").push(said);
                });
            }
            "advance" => self.clock.advance(ms).await,
            "turn" => {
                let thread = step["threadId"].as_str().unwrap_or_default();
                self.desktop.turn(thread, step["active"] == true);
            }
            "pointer" => {
                let phase = if step["phase"] == "move" {
                    Phase::Move
                } else {
                    Phase::Click
                };
                let (x, y) = (number("x"), number("y"));
                self.desktop.pointer(&key(name), phase, x, y);
            }
            "viewerSize" => {
                let side = |side: &str| {
                    let side = step["size"][side].as_u64()?;
                    u32::try_from(side).ok()
                };
                let size = side("width").zip(side("height"));
                self.desktop.viewer_size(&key(name), size);
            }
            "connect" => {
                let page = self.desktop.page(&key(name));
                let connected = page.is_some();
                if let Some((connection, drawn)) = page {
                    let events = connection.events(BROWSER);
                    let page = Page {
                        connection,
                        drawn,
                        events,
                        ended: false,
                    };
                    self.pages.insert(name.to_owned(), page);
                }
                return Some(connected);
            }
            "ask" => {
                let method = step["method"].as_str().unwrap_or_default();
                let page = &self.pages[name];
                drop(page.connection.send(BROWSER, method, json!({})));
            }
            "disconnect" => {
                let page = &self.pages[name];
                page.connection.close();
                page.drawn.release();
            }
            other => panic!("an unknown step {other}"),
        }
        None
    }

    fn heard(&mut self) -> Vec<Value> {
        let mut heard = Vec::new();
        for page in self.pages.values_mut() {
            while let Ok(event) = page.events.try_recv() {
                heard.push(json!({ "method": event.method, "params": event.params }));
            }
            if page.connection.is_closed() && !page.ended {
                page.ended = true;
                heard.push("closed".into());
            }
        }
        heard
    }
}

#[tokio::test]
async fn the_app_is_heard_and_asked_as_upstreams_is() {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/desktop_channel.json")).unwrap();
    let mut run = Run::new();
    for (index, expected) in recorded.iter().enumerate() {
        let step = &expected["step"];
        // Its channel stands still from here on; ours ends.
        if step["text"] == "{ not json" {
            assert!(!run.line.hear("{ not json"));
            assert_eq!(recorded[index + 1]["changes"], json!([]));
            return;
        }
        let connected = run.step(index, step).await;
        run.settle().await;
        let mut done = json!({ "step": step });
        if let Some(connected) = connected {
            done["connected"] = connected.into();
        }
        let mut about = json!({});
        for name in ["a", "b", "c"] {
            let failure = run.desktop.load_failure(&key(name)).map(|failure| {
                json!({
                    "url": failure.url,
                    "code": failure.code,
                    "description": failure.description,
                })
            });
            about[name] = json!({
                "attached": run.desktop.is_attached(&key(name)),
                "shown": run.desktop.is_shown(&key(name)),
                "loadFailure": failure,
            });
        }
        done["about"] = about;
        done["sent"] = run.sent().into();
        done["changes"] = run.changed().into();
        done["waits"] = std::mem::take(&mut *run.waits.lock().unwrap()).into();
        done["heard"] = run.heard().into();
        assert_eq!(&done, expected, "step {index}: {step}");
    }
    panic!("the recording has no end");
}

#[tokio::test]
async fn an_app_that_goes_takes_its_tabs_along_and_another_may_come() {
    let mut run = Run::new();
    assert!(run.desktop.connect().is_none(), "one app at a time");
    let attached = json!({ "type": "attached", "threadId": "thread-1", "tabId": "tab-a" });
    assert!(run.line.hear(&attached.to_string()));
    let (old, drawn) = run.desktop.page(&key("a")).expect("its page");
    let asked = old.send(BROWSER, "Page.enable", json!({}));
    let waiting = Arc::clone(&run.desktop);
    let waiting =
        tokio::spawn(async move { waiting.await_attached(&key("b"), Duration::MAX).await });
    run.settle().await;
    run.changed();

    let gone = run.line;
    drop(gone);
    // Nobody waits for what cannot come.
    assert!(asked.await.is_err());
    assert_eq!(waiting.await.ok(), Some(false));
    assert!(!run.desktop.available() && run.desktop.expected());
    assert!(!run.desktop.is_attached(&key("a")) && !run.desktop.is_shown(&key("a")));
    let change = run.changes.try_recv().expect("the tab is gone");
    assert_eq!((change.key, change.attached), (key("a"), false));

    // The next one's page is not taken from it by who had the last one's.
    let (line, mut messages) = run.desktop.connect().expect("the next app");
    assert!(line.hear(&attached.to_string()));
    let (_page, _held) = run.desktop.page(&key("a")).expect("its page");
    drop(drawn);
    assert!(messages.try_recv().is_err());
}

#[tokio::test]
async fn a_page_that_is_gone_changes_nothing_of_the_next() {
    let mut run = Run::new();
    let say = |run: &Run, what: &str| {
        let (thread, tab) = key("a");
        let said = json!({ "type": what, "threadId": thread, "tabId": tab });
        assert!(run.line.hear(&said.to_string()));
    };
    say(&run, "attached");
    let (old_connection, old) = run.desktop.page(&key("a")).expect("a page");
    assert!(old.is_held());
    say(&run, "detached");
    // Known at once, while the connection still reads what came before.
    assert!(!old.is_held() && !old_connection.is_closed());
    say(&run, "attached");
    let (_connection, new) = run.desktop.page(&key("a")).expect("the next page");
    assert!(new.is_held() && !old.is_held());
    new.viewer_size(Some((800, 600)));
    old.viewer_size(None);
    new.pointer(Phase::Click, 3.0, 4.0);
    old.pointer(Phase::Move, 5.0, 6.0);
    drop(old);
    run.settle().await;
    let (thread, tab) = key("a");
    assert_eq!(
        run.sent(),
        [
            json!({ "type": "viewerSize", "threadId": thread, "tabId": tab,
                    "size": { "width": 800, "height": 600 } }),
            json!({ "type": "pointer", "threadId": thread, "tabId": tab,
                    "phase": "click", "x": 3.0, "y": 4.0 }),
        ]
    );
}
