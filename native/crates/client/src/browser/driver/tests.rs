//! The page is played here: what its script and the engine say is said by the tests. The real script
//! runs in the real engines in `native/web-linux/try-tabs` and the trial on a Mac.

use super::*;

const PAGE_OF: &str = "https://a.example/";

struct Stage {
    driver: Driver,
    to_page: mpsc::UnboundedSender<String>,
    from_driver: mpsc::UnboundedReceiver<String>,
    /// What the driver said and nobody asked for yet.
    kept: Vec<Value>,
    numbers: u64,
}

impl Stage {
    fn new() -> Self {
        let (says, from_driver) = mpsc::unbounded_channel();
        let (to_page, messages) = mpsc::unbounded_channel();
        let driver = Driver::new(
            move |text| {
                let _ = says.send(text);
            },
            || {},
        );
        tokio::spawn(driver.clone().run(messages));
        Self {
            driver,
            to_page,
            from_driver,
            kept: Vec::new(),
            numbers: 0,
        }
    }

    /// With a page that is there, whose script waits.
    fn on_a_page() -> Self {
        let mut stage = Self::new();
        stage.loads(1, PAGE_OF, "top");
        stage
    }

    fn loads(&mut self, begun: u32, url: &str, of: &str) {
        self.driver.hears(Heard::Begun {
            begun,
            url: url.into(),
        });
        self.driver.hears(Heard::Came {
            begun,
            url: url.into(),
            status: Some(200),
            back: begun > 1,
            forward: false,
        });
        self.comes(of, &[], url);
    }

    fn comes(&mut self, of: &str, path: &[i64], url: &str) {
        self.said(json!({"of": of, "comes": {"path": path, "url": url, "stage": 0}}));
        self.said(json!({"of": of, "waits": true}));
    }

    fn said(&mut self, words: Value) {
        self.numbers += 1;
        self.driver
            .hears(Heard::Said(self.numbers, words.to_string()));
    }

    fn asks(&mut self, id: u64, method: &str, params: Value) {
        let message = json!({"id": id, "method": method, "params": params, "sessionId": SESSION});
        self.to_page.send(message.to_string()).expect("it listens");
    }

    async fn rest() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    fn hear(&mut self) {
        while let Ok(text) = self.from_driver.try_recv() {
            self.kept.push(serde_json::from_str(&text).expect("JSON"));
        }
    }

    /// The answer to the message of this number, once `page` has done what is ordered.
    async fn answer(&mut self, id: u64, mut page: impl FnMut(&str, &Value) -> Value) -> Value {
        for _ in 0..50 {
            Self::rest().await;
            self.hear();
            if let Some(at) = self.kept.iter().position(|one| one["id"] == id) {
                return self.kept.remove(at);
            }
            for order in self.driver.orders() {
                self.plays(order, &mut page);
            }
        }
        panic!("no answer to {id}");
    }

    fn plays(&mut self, order: Order, page: &mut impl FnMut(&str, &Value) -> Value) {
        match order {
            Order::Reply(_, orders) if orders.len() > 2 => {
                let orders: Vec<Value> = serde_json::from_str(&orders).expect("orders");
                let mut of = String::new();
                for order in orders {
                    let does = order["do"].as_str().expect("a word");
                    let number = order["id"].as_u64().expect("a number");
                    let whom = {
                        let state = self.driver.lock();
                        state.asked.get(&number).map(|(of, _)| of.clone())
                    };
                    let whom = whom.expect("somebody waits");
                    let did = match does {
                        "ping" => Value::Null,
                        _ => page(&whom, &order),
                    };
                    self.said(json!({"of": whom, "id": order["id"], "did": did}));
                    of = whom;
                }
                self.said(json!({"of": of, "waits": true}));
            }
            Order::Reply(..) => {}
            Order::Run(number, _) => {
                let did = page("run", &Value::Null);
                self.driver.hears(Heard::Ran(number, Ok(did.to_string())));
            }
            other => {
                page("engine", &format!("{other:?}").into());
            }
        }
    }

    /// The events said until now.
    fn events(&mut self) -> Vec<(String, Value)> {
        self.hear();
        let events = self.kept.extract_if(.., |one| one.get("method").is_some());
        events
            .map(|one| (text(&one, "method").to_owned(), one["params"].clone()))
            .collect()
    }

    fn named(&mut self) -> Vec<String> {
        let events = self.events().into_iter();
        events
            .map(|(method, params)| match method.as_str() {
                "Page.lifecycleEvent" => {
                    format!("{} {}", text(&params, "name"), text(&params, "loaderId"))
                }
                "Network.loadingFailed" => format!("{method} {}", text(&params, "errorText")),
                _ => method,
            })
            .collect()
    }
}

fn where_is(path: &[i64]) -> Value {
    json!({"path": path, "view": [100, 50]})
}

#[tokio::test(start_paused = true)]
async fn a_load_is_told_as_chromium_tells_it() {
    let mut stage = Stage::on_a_page();
    stage.said(json!({"of": "top", "stage": 1}));
    stage.said(json!({"of": "top", "stage": 2}));
    assert_eq!(
        stage.named(),
        [
            "Page.frameRequestedNavigation",
            "Network.requestWillBeSent",
            "Network.responseReceived",
            "Network.loadingFinished",
            "Page.frameNavigated",
            "DOMContentLoaded load-1",
            "DOMContentLoaded load-1",
            "load load-1",
            "Page.loadEventFired",
            "Page.frameStoppedLoading",
        ]
    );
    // Once is enough, whoever says it.
    stage.driver.hears(Heard::At {
        begun: 1,
        url: PAGE_OF.into(),
        loading: false,
        back: false,
        forward: false,
    });
    assert!(stage.named().is_empty());
}

#[tokio::test(start_paused = true)]
async fn what_does_not_load_is_told_with_chromiums_word_for_it() {
    let mut stage = Stage::on_a_page();
    stage.events();
    stage.asks(1, "Page.navigate", json!({"url": "https://gone.example/"}));
    Stage::rest().await;
    let goes = Order::Go("https://gone.example/".into());
    let orders = stage.driver.orders();
    assert!(orders.contains(&goes));
    for order in orders {
        stage.plays(order, &mut |_, _| Value::Null);
    }
    stage.driver.hears(Heard::Begun {
        begun: 2,
        url: "https://gone.example/".into(),
    });
    stage.driver.hears(Heard::Failed {
        begun: 2,
        description: "ERR_NAME_NOT_RESOLVED".into(),
    });
    let answer = stage.answer(1, |_, _| Value::Null).await;
    assert_eq!(answer["result"]["errorText"], "net::ERR_NAME_NOT_RESOLVED");
    assert_eq!(answer["result"]["loaderId"], "load-2");
    let events = stage.events();
    let shown = events
        .iter()
        .find(|(method, _)| method == "Page.frameNavigated");
    let (_, shown) = shown.expect("Chromium's page for it");
    assert_eq!(shown["frame"]["url"], FAILED);
    // Also for a server that comes only now.
    stage.asks(2, "Page.getFrameTree", json!({}));
    let answer = stage.answer(2, |_, _| where_is(&[])).await;
    let frame = &answer["result"]["frameTree"]["frame"];
    assert_eq!(
        (&frame["url"], &frame["loaderId"]),
        (&json!(FAILED), &json!("load-2"))
    );
}

#[tokio::test(start_paused = true)]
async fn a_load_that_brings_no_page_is_given_up() {
    let mut stage = Stage::on_a_page();
    stage.events();
    stage.driver.hears(Heard::Begun {
        begun: 2,
        url: "https://a.example/file.zip".into(),
    });
    stage.events();
    let at = |loading| Heard::At {
        begun: 2,
        url: PAGE_OF.into(),
        loading,
        back: false,
        forward: false,
    };
    stage.driver.hears(at(true));
    assert!(stage.named().is_empty());
    stage.driver.hears(at(false));
    let given_up = [
        "Network.loadingFailed net::ERR_ABORTED",
        "Page.frameStoppedLoading",
    ];
    assert_eq!(stage.named(), given_up);
}

#[tokio::test(start_paused = true)]
async fn only_addresses_of_the_web_are_gone_to() {
    let mut stage = Stage::on_a_page();
    for (id, url) in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "talia://x",
        "data:text/html,x",
    ]
    .into_iter()
    .enumerate()
    {
        let id = u64::try_from(id).expect("a number");
        stage.asks(id, "Page.navigate", json!({"url": url}));
        let answer = stage.answer(id, |_, _| panic!("nothing is done")).await;
        assert!(answer["error"].is_object(), "{url}");
    }
}

#[tokio::test(start_paused = true)]
async fn what_is_not_known_is_refused() {
    let mut stage = Stage::on_a_page();
    for (id, method) in [
        (1, "Browser.setDownloadBehavior"),
        (2, "DOM.setFileInputFiles"),
        (3, "Network.getAllCookies"),
        (4, "Target.createTarget"),
        (5, "Page.printToPDF"),
    ] {
        stage.asks(id, method, json!({}));
        let answer = stage.answer(id, |_, _| panic!("nothing is done")).await;
        assert!(
            answer["error"]["message"]
                .as_str()
                .is_some_and(|why| why.contains(method))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_frame_in_a_frame_is_found_and_told_from_the_corner_of_the_page() {
    let mut stage = Stage::on_a_page();
    stage.comes("mid", &[1], "https://b.example/");
    stage.comes("low", &[1, 0], "https://c.example/");
    let page = |of: &str, order: &Value| match (of, order["do"].as_str().unwrap_or_default()) {
        ("top", "where") => where_is(&[]),
        ("mid", "where") => where_is(&[1]),
        ("low", "where") => where_is(&[1, 0]),
        (_, "owner") => json!({"number": 7}),
        ("top", "box") => json!([10, 20, 110, 20, 110, 70, 10, 70]),
        // Drawn half as large.
        ("mid", "box") => json!([5, 5, 55, 5, 55, 30, 5, 30]),
        ("low", "quads") => json!([[20, 10, 40, 10, 40, 30, 20, 30]]),
        ("mid", "describe") => json!({"number": 7, "name": "IFRAME", "child": 0}),
        other => panic!("{other:?}"),
    };
    stage.asks(1, "Page.getFrameTree", json!({}));
    let tree = stage.answer(1, page).await["result"]["frameTree"].take();
    assert_eq!(tree["frame"]["id"], MAIN);
    let mid = &tree["childFrames"][0];
    assert_eq!(
        (&mid["frame"]["id"], &mid["frame"]["parentId"]),
        (&json!("mid"), &json!(MAIN))
    );
    assert_eq!(mid["childFrames"][0]["frame"]["parentId"], "mid");

    stage.asks(2, "DOM.getContentQuads", json!({"objectId": "low:3"}));
    let quads = stage.answer(2, page).await["result"]["quads"].take();
    assert_eq!(
        quads,
        json!([[25.0, 30.0, 35.0, 30.0, 35.0, 40.0, 25.0, 40.0]])
    );

    stage.asks(3, "DOM.describeNode", json!({"objectId": "mid:1"}));
    let node = stage.answer(3, page).await["result"]["node"].take();
    assert_eq!(node["frameId"], "low");
    // The number of a node leads back to its document alone.
    let number = node["backendNodeId"].as_i64().expect("a number");
    assert_eq!(stage.driver.node(&number.into()), Ok(("mid".into(), 7)));
}

#[tokio::test(start_paused = true)]
async fn a_frame_that_does_not_answer_is_left_out() {
    let mut stage = Stage::on_a_page();
    stage.said(
        json!({"of": "dead", "comes": {"path": [0], "url": "https://b.example/", "stage": 0}}),
    );
    stage.asks(1, "Page.getFrameTree", json!({}));
    let answer = tokio::time::timeout(PLACED * 2, async {
        loop {
            for order in stage.driver.orders() {
                stage.plays(order, &mut |_, _| where_is(&[]));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            stage.hear();
            if let Some(at) = stage.kept.iter().position(|one| one["id"] == 1) {
                return stage.kept.remove(at);
            }
        }
    });
    let answer = answer.await.expect("in time");
    assert_eq!(answer["result"]["frameTree"]["childFrames"], json!([]));
}

#[tokio::test(start_paused = true)]
async fn what_a_document_was_asked_ends_with_it() {
    let mut stage = Stage::on_a_page();
    stage.asks(1, "Page.createIsolatedWorld", json!({"frameId": MAIN}));
    let world = stage.answer(1, |_, _| Value::Null).await["result"]["executionContextId"].take();
    let ask = json!({"contextId": world, "expression": "1", "awaitPromise": true});
    stage.asks(2, "Runtime.evaluate", ask.clone());
    Stage::rest().await;
    stage.loads(2, "https://b.example/", "other");
    let gone = stage.answer(2, |_, _| Value::Null).await["error"]["message"].take();
    assert_eq!(gone, DESTROYED);
    stage.asks(3, "Runtime.evaluate", ask);
    let gone = stage.answer(3, |_, _| Value::Null).await["error"]["message"].take();
    assert_eq!(gone, NO_CONTEXT);
}

#[tokio::test(start_paused = true)]
async fn a_script_of_an_agents_runs_in_the_pages_world() {
    let mut stage = Stage::on_a_page();
    stage.asks(1, "Runtime.evaluate", json!({"expression": "1 + 1"}));
    let answer = stage
        .answer(1, |of, order| match of {
            "top" => {
                assert_eq!(order["script"], "1 + 1");
                "return [(1 + 1)];".into()
            }
            _ => json!({"result": {"type": "number", "value": 2}}),
        })
        .await;
    assert_eq!(answer["result"]["result"]["value"], 2);
    // One that is no script does not get there.
    stage.asks(2, "Runtime.evaluate", json!({"expression": "1 +"}));
    let wrong = json!({"exceptionDetails": {"exception": {"className": "SyntaxError"}}});
    let answer = stage
        .answer(2, |of, _| {
            if of == "top" {
                wrong.clone()
            } else {
                panic!("it runs")
            }
        })
        .await;
    assert_eq!(answer["result"], wrong);
}

#[tokio::test(start_paused = true)]
async fn presses_wait_for_each_other_and_a_dialog_for_none() {
    let mut stage = Stage::on_a_page();
    let press =
        |kind: &str| json!({"type": kind, "x": 3, "y": 4, "button": "right", "clickCount": 1});
    stage.asks(1, "Input.dispatchMouseEvent", press("mousePressed"));
    stage.asks(2, "Input.dispatchMouseEvent", press("mouseReleased"));
    stage.asks(
        3,
        "Page.handleJavaScriptDialog",
        json!({"accept": true, "promptText": "so"}),
    );
    Stage::rest().await;
    let orders = stage.driver.orders();
    let does: Vec<_> = orders
        .iter()
        .filter(|one| !matches!(one, Order::Reply(..)))
        .collect();
    // The second press waits for the page, which the dialog holds.
    let [Order::Pointer(first), Order::Answer(true, words)] = &does[..] else {
        panic!("{does:?}")
    };
    assert_eq!(
        (first.press, first.button, words.as_str()),
        (Press::Down, 2, "so")
    );
    for order in orders {
        stage.plays(order, &mut |_, _| Value::Null);
    }
    let mut pressed = Vec::new();
    stage
        .answer(2, |of, order| {
            if of == "engine" {
                pressed.push(order.to_string());
            }
            Value::Null
        })
        .await;
    assert!(matches!(&pressed[..], [up] if up.contains("Up")));
}

#[tokio::test(start_paused = true)]
async fn a_page_that_hangs_is_ended_and_comes_back() {
    let mut stage = Stage::on_a_page();
    let _ = stage.driver.orders();
    stage.asks(1, "Runtime.terminateExecution", json!({}));
    Stage::rest().await;
    tokio::time::sleep(STUCK * 2).await;
    assert!(stage.driver.orders().contains(&Order::Kill));
    stage.driver.hears(Heard::Crashed);
    Stage::rest().await;
    assert_eq!(stage.driver.orders(), [Order::Reload { is_hard: false }]);
    // One that answers is left alone.
    stage.loads(2, PAGE_OF, "again");
    stage.asks(2, "Runtime.terminateExecution", json!({}));
    stage
        .answer(2, |of, _| {
            if of == "engine" {
                panic!("ended")
            } else {
                Value::Null
            }
        })
        .await;
}

/// A question holds the page's scripts until it is answered, and the page is not stuck.
#[tokio::test(start_paused = true)]
async fn a_page_that_asks_something_is_not_ended() {
    let mut stage = Stage::on_a_page();
    let _ = stage.driver.orders();
    let script = json!({"expression": "confirm()", "awaitPromise": true});
    stage.asks(1, "Runtime.evaluate", script);
    Stage::rest().await;
    stage.driver.hears(Heard::Asks {
        kind: "confirm".into(),
        message: "Sure?".into(),
        default: String::new(),
    });
    let _ = stage.driver.orders();
    stage.asks(2, "Runtime.terminateExecution", json!({}));
    Stage::rest().await;
    tokio::time::sleep(STUCK * 2).await;
    Stage::rest().await;
    assert!(!stage.driver.orders().contains(&Order::Kill));
    let accept = json!({"accept": true});
    stage.asks(3, "Page.handleJavaScriptDialog", accept);
    Stage::rest().await;
    let answer = Order::Answer(true, String::new());
    assert_eq!(stage.driver.orders(), [answer]);
    // Once it is answered, one that hangs is ended again.
    stage.driver.hears(Heard::Asked);
    stage.asks(4, "Runtime.terminateExecution", json!({}));
    Stage::rest().await;
    tokio::time::sleep(STUCK * 2).await;
    assert!(stage.driver.orders().contains(&Order::Kill));
}

/// The server ends the script and goes elsewhere at once. What the page is told before its process
/// has ended would end with it, and the page before must not come back in its place.
#[tokio::test(start_paused = true)]
async fn who_leaves_a_page_that_hangs_gets_to_the_next() {
    for reloads in [false, true] {
        let mut stage = Stage::on_a_page();
        let _ = stage.driver.orders();
        stage.asks(1, "Runtime.terminateExecution", json!({}));
        let next = "https://b.example/";
        match reloads {
            true => stage.asks(2, "Page.reload", json!({})),
            false => stage.asks(2, "Page.navigate", json!({"url": next})),
        }
        Stage::rest().await;
        let first = stage.driver.orders();
        assert!(
            { first.iter() }.all(|one| matches!(one, Order::Reply(..))),
            "{first:?}"
        );
        tokio::time::sleep(STUCK * 2).await;
        assert_eq!(stage.driver.orders(), [Order::Kill]);
        stage.driver.hears(Heard::Crashed);
        Stage::rest().await;
        if reloads {
            assert_eq!(stage.driver.orders(), [Order::Reload { is_hard: false }]);
            continue;
        }
        assert_eq!(stage.driver.orders(), [Order::Go(next.into())]);
        stage.loads(2, next, "next");
        let answer = stage.answer(2, |_, _| Value::Null).await;
        assert_eq!(answer["result"]["loaderId"], "load-2");
        assert!(answer["result"].get("errorText").is_none());
    }
}

/// Nobody has noticed yet that it hangs.
#[tokio::test(start_paused = true)]
async fn a_page_that_hangs_unseen_is_ended_by_who_leaves_it() {
    let mut stage = Stage::on_a_page();
    let _ = stage.driver.orders();
    let next = "https://b.example/";
    stage.asks(1, "Page.navigate", json!({"url": next}));
    Stage::rest().await;
    let go = Order::Go(next.into());
    assert!(stage.driver.orders().contains(&go));
    // WebKitGTK has the address at once, and goes nowhere.
    stage.driver.hears(Heard::At {
        begun: 1,
        url: next.into(),
        loading: true,
        back: false,
        forward: false,
    });
    tokio::time::sleep(STUCK * 2).await;
    assert_eq!(stage.driver.orders(), [Order::Kill]);
    stage.driver.hears(Heard::Crashed);
    Stage::rest().await;
    assert_eq!(stage.driver.orders(), [go]);
    stage.loads(2, next, "next");
    let answer = stage.answer(1, |_, _| Value::Null).await;
    assert_eq!(answer["result"]["loaderId"], "load-2");
}

/// It lets go just as it is ended, and what it began to load then ends with it.
#[tokio::test(start_paused = true)]
async fn what_a_page_begins_while_it_is_ended_is_sent_again() {
    let next = "https://b.example/";
    let begins = || Heard::Begun {
        begun: 2,
        url: next.into(),
    };
    // Told in one go, or with time between.
    for rests in [false, true] {
        let mut stage = Stage::on_a_page();
        let _ = stage.driver.orders();
        stage.asks(1, "Page.navigate", json!({"url": next}));
        Stage::rest().await;
        tokio::time::sleep(STUCK * 2).await;
        assert!(stage.driver.orders().contains(&Order::Kill));
        stage.driver.hears(begins());
        if rests {
            Stage::rest().await;
        }
        stage.driver.hears(Heard::Crashed);
        Stage::rest().await;
        assert_eq!(stage.driver.orders(), [Order::Go(next.into())]);
        stage.loads(3, next, "next");
        let answer = stage.answer(1, |_, _| Value::Null).await;
        assert_eq!(answer["result"]["loaderId"], "load-3");
        assert!(answer["result"].get("errorText").is_none());
    }
    // Nobody else sends it there when the page went by itself.
    let mut stage = Stage::on_a_page();
    let _ = stage.driver.orders();
    stage.asks(1, "Runtime.terminateExecution", json!({}));
    Stage::rest().await;
    tokio::time::sleep(STUCK * 2).await;
    assert!(stage.driver.orders().contains(&Order::Kill));
    stage.driver.hears(begins());
    stage.driver.hears(Heard::Crashed);
    Stage::rest().await;
    assert_eq!(stage.driver.orders(), [Order::Go(next.into())]);
}

/// Its own farewell never ends: its document has said that it goes, and nothing else comes.
#[tokio::test(start_paused = true)]
async fn a_page_that_hangs_as_it_goes_is_ended() {
    let mut stage = Stage::on_a_page();
    let next = "https://a.example/next";
    stage.driver.hears(Heard::Begun {
        begun: 2,
        url: next.into(),
    });
    stage.said(json!({"of": "top", "goes": true}));
    let _ = stage.driver.orders();
    stage.asks(1, "Runtime.terminateExecution", json!({}));
    Stage::rest().await;
    tokio::time::sleep(STUCK * 2).await;
    assert_eq!(stage.driver.orders(), [Order::Kill]);
    stage.driver.hears(Heard::Crashed);
    Stage::rest().await;
    // Where it was on its way to, not where it was.
    assert_eq!(stage.driver.orders(), [Order::Go(next.into())]);
    // What the page before still says once the next is there is nothing of the next.
    stage.loads(3, next, "next");
    stage.said(json!({"of": "top", "goes": true}));
    assert!(stage.driver.lock().main().is_some());
}

/// The way there had begun before the page before was found to hang.
#[tokio::test(start_paused = true)]
async fn what_was_on_its_way_before_goes_on() {
    let next = "https://slow.example/";
    let mut stage = Stage::on_a_page();
    let _ = stage.driver.orders();
    stage.asks(1, "Page.navigate", json!({"url": next}));
    Stage::rest().await;
    stage.driver.hears(Heard::Begun {
        begun: 2,
        url: next.into(),
    });
    Stage::rest().await;
    let _ = stage.driver.orders();
    stage.asks(2, "Runtime.terminateExecution", json!({}));
    Stage::rest().await;
    tokio::time::sleep(STUCK * 2).await;
    assert!(stage.driver.orders().contains(&Order::Kill));
    stage.driver.hears(Heard::Crashed);
    // A Mac says this right after.
    stage.driver.hears(Heard::At {
        begun: 2,
        url: String::new(),
        loading: false,
        back: false,
        forward: false,
    });
    stage.driver.hears(Heard::Failed {
        begun: 2,
        description: "ERR_ABORTED".into(),
    });
    Stage::rest().await;
    assert_eq!(stage.driver.orders(), [Order::Go(next.into())]);
    stage.loads(3, next, "next");
    let answer = stage.answer(1, |_, _| Value::Null).await;
    assert_eq!(answer["result"]["loaderId"], "load-3");
    assert!(answer["result"].get("errorText").is_none());
}

/// A step in the history that was taken is not taken again; one that was not, is.
#[tokio::test(start_paused = true)]
async fn a_step_back_is_taken_once() {
    let first = "https://a.example/first";
    for came in [true, false] {
        let mut stage = Stage::on_a_page();
        stage.loads(2, "https://a.example/second", "second");
        let _ = stage.driver.orders();
        stage.asks(1, "Page.navigateToHistoryEntry", json!({"entryId": 1}));
        Stage::rest().await;
        tokio::time::sleep(STUCK * 2).await;
        let orders = stage.driver.orders();
        assert!(orders.contains(&Order::Back) && orders.contains(&Order::Kill));
        stage.driver.hears(Heard::Begun {
            begun: 3,
            url: first.into(),
        });
        if came {
            stage.driver.hears(Heard::Came {
                begun: 3,
                url: first.into(),
                status: Some(200),
                back: false,
                forward: true,
            });
        }
        stage.driver.hears(Heard::Crashed);
        Stage::rest().await;
        let again = match came {
            true => Order::Reload { is_hard: false },
            false => Order::Back,
        };
        assert_eq!(stage.driver.orders(), [again]);
    }
}

/// The page hangs before it lets go: the engine has the address already, and nothing has begun.
#[tokio::test(start_paused = true)]
async fn a_step_back_that_was_only_said_is_still_taken() {
    let first = "https://a.example/first";
    let at = |url: &str, loading| Heard::At {
        begun: 2,
        url: url.into(),
        loading,
        back: true,
        forward: false,
    };
    for is_said in [true, false] {
        let mut stage = Stage::on_a_page();
        stage.loads(2, "https://a.example/second", "second");
        let _ = stage.driver.orders();
        stage.asks(1, "Page.navigateToHistoryEntry", json!({"entryId": 1}));
        Stage::rest().await;
        if is_said {
            stage.driver.hears(at(first, true));
        }
        tokio::time::sleep(STUCK * 2).await;
        let orders = stage.driver.orders();
        assert!(orders.contains(&Order::Back) && orders.contains(&Order::Kill));
        stage.driver.hears(Heard::Crashed);
        stage.driver.hears(at("", false));
        Stage::rest().await;
        let again = match is_said {
            true => Order::Go(first.into()),
            false => Order::Back,
        };
        assert_eq!(stage.driver.orders(), [again]);
    }
}

/// After it was ended it loads again, and its site takes its time.
#[tokio::test(start_paused = true)]
async fn a_page_that_is_still_to_come_is_not_stuck() {
    let mut stage = Stage::on_a_page();
    stage.driver.hears(Heard::Crashed);
    let _ = stage.driver.orders();
    let script = json!({"expression": "1", "awaitPromise": true});
    stage.asks(1, "Runtime.evaluate", script);
    stage.asks(2, "Runtime.terminateExecution", json!({}));
    Stage::rest().await;
    tokio::time::sleep(STUCK * 3).await;
    Stage::rest().await;
    assert!(!stage.driver.orders().contains(&Order::Kill));
}

#[tokio::test(start_paused = true)]
async fn words_of_nobody_known_do_nothing() {
    let mut stage = Stage::on_a_page();
    stage.events();
    stage.said(json!({"of": "stranger", "id": 1, "did": 1}));
    stage.said(json!({"of": "stranger", "logs": {"level": "log", "text": "x"}}));
    stage.said(json!({"of": "stranger", "stage": 2}));
    stage.said(json!("no words"));
    stage.said(json!({"of": "x", "comes": {"path": [-1], "url": ""}}));
    assert!(stage.named().is_empty());
}

#[test]
fn a_key_has_the_numbers_of_both_systems() {
    let key = |code: &str, key: &str, modifiers: u8| {
        Key::read(&json!({"type": "rawKeyDown", "code": code, "key": key, "modifiers": modifiers}))
    };
    let enter = key("Enter", "Enter", 0).expect("a key");
    assert_eq!((enter.mac, enter.linux, enter.gdk), (36, 36, "Return"));
    assert_eq!(
        key("KeyA", "a", 4).and_then(|key| key.mac_edit()),
        Some(MacEdit::SelectAll)
    );
    // The person's clipboard stays theirs.
    assert_eq!(key("KeyC", "c", 4).and_then(|key| key.mac_edit()), None);
    assert_eq!(key("Power", "Power", 0), None);
}
