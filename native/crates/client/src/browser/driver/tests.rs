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
        (1, "Browser.grantPermissions"),
        (2, "DOM.setAttributeValue"),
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

/// The page of a tab whose downloads go into this folder.
async fn that_downloads(folder: &std::path::Path) -> Stage {
    let mut stage = Stage::on_a_page();
    let into = json!({"behavior": "allowAndName", "downloadPath": folder, "eventsEnabled": true});
    stage.asks(1, "Browser.setDownloadBehavior", into);
    let answer = stage.answer(1, |_, _| Value::Null).await;
    assert_eq!(answer["result"], json!({}));
    stage.events();
    stage
}

fn came(path: Option<&std::path::Path>, took: u64) -> Came<'_> {
    Came {
        url: "https://a.example/tide.csv",
        name: "../tide.csv",
        path,
        took: Duration::from_secs(took),
    }
}

/// How the next download began and ended.
async fn a_download(stage: &mut Stage) -> (Value, Value) {
    let mut both = Vec::new();
    while both.len() < 2 {
        // It is written beside this thread.
        let said = stage.from_driver.recv().await.expect("more");
        let said: Value = serde_json::from_str(&said).expect("JSON");
        if text(&said, "method").starts_with("Browser.") {
            assert_eq!(said.get("sessionId"), None);
            both.push(said["params"].clone());
        }
    }
    let ended = both.pop().expect("its end");
    (both.pop().expect("its beginning"), ended)
}

#[tokio::test(start_paused = true)]
async fn what_a_page_downloads_goes_where_the_server_wants_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("7");
    std::fs::write(&file, "words").expect("a file");
    // Without a word of the server's it is the person's alone.
    let stage = Stage::on_a_page();
    assert!(!stage.driver.downloaded(&came(Some(&file), 0)));
    let into = folder.path().join("into");
    std::fs::create_dir(&into).expect("a folder");
    let mut stage = that_downloads(&into).await;
    // Nobody but the person did anything.
    assert!(!stage.driver.downloaded(&came(Some(&file), 0)));
    let (begun, ended) = a_download(&mut stage).await;
    let guid = text(&begun, "guid");
    assert!(
        guid.chars()
            .all(|sign| sign.is_ascii_alphanumeric() || sign == '-')
    );
    assert_eq!(
        (
            &begun["url"],
            &begun["suggestedFilename"],
            &begun["frameId"]
        ),
        (
            &json!("https://a.example/tide.csv"),
            &json!("../tide.csv"),
            &json!(MAIN)
        )
    );
    assert_eq!(
        (&ended["guid"], &ended["state"]),
        (&begun["guid"], &json!("completed"))
    );
    let there = into.join(guid);
    assert_eq!(std::fs::read_to_string(&there).expect("the file"), "words");
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(&there).expect("the file").permissions(),
    );
    assert_eq!(mode & 0o777, 0o600);
    // One that broke off leaves nothing there.
    assert!(!stage.driver.downloaded(&came(None, 0)));
    let (begun, ended) = a_download(&mut stage).await;
    assert_eq!(
        (&ended["guid"], &ended["state"]),
        (&begun["guid"], &json!("canceled"))
    );
    assert_eq!(std::fs::read_dir(&into).expect("the folder").count(), 1);
}

#[tokio::test(start_paused = true)]
async fn what_an_agent_downloads_is_told_from_what_the_person_does() {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("7");
    std::fs::write(&file, "words").expect("a file");
    let mut stage = that_downloads(folder.path()).await;
    stage.asks(2, "Input.insertText", json!({"text": "a"}));
    stage.answer(2, |_, _| json!({})).await;
    let mut is_agents = |took| {
        let is = stage.driver.downloaded(&came(Some(&file), took));
        assert!(stage.from_driver.try_recv().is_ok());
        is
    };
    tokio::time::advance(Duration::from_secs(4)).await;
    assert!(is_agents(0) && is_agents(3));
    // The person's, which was under way when the agent began.
    assert!(!is_agents(60));
    tokio::time::advance(Duration::from_secs(60)).await;
    // The agent's took a minute, and the next is the person's.
    assert!(is_agents(60) && !is_agents(0));
}

#[tokio::test(start_paused = true)]
async fn a_page_gets_the_files_that_the_server_names() {
    let folder = tempfile::tempdir().expect("a folder");
    let name = |name: &str| folder.path().join(name).display().to_string();
    let long = vec![7u8; 4 * 1024 * 1024];
    std::fs::write(name("tide.csv"), "1,2").expect("a file");
    std::fs::write(name("long.bin"), &long).expect("a file");
    let mut stage = Stage::on_a_page();
    let mut given = |files: Vec<String>, id: u64| {
        let files = json!({"files": files, "objectId": "top:3"});
        stage.asks(id, "DOM.setFileInputFiles", files);
        id
    };
    let id = given(vec![name("tide.csv"), name("long.bin")], 1);
    let (mut named, mut bytes, mut ended) = (Value::Null, [Vec::new(), Vec::new()], false);
    // Files are read beside this thread.
    let answer = loop {
        tokio::task::spawn_blocking(|| {}).await.expect("a turn");
        Stage::rest().await;
        stage.hear();
        if let Some(at) = stage.kept.iter().position(|one| one["id"] == id) {
            break stage.kept.remove(at);
        }
        for order in stage.driver.orders() {
            stage.plays(order, &mut |of, order| {
                assert_eq!(of, "top");
                match text(order, "do") {
                    "takes" => {
                        named = order["files"].clone();
                        return json!("top:9");
                    }
                    "part" => {
                        use base64::Engine as _;
                        let engine = base64::engine::general_purpose::STANDARD;
                        let part = engine.decode(text(order, "bytes")).expect("base64");
                        let file = order["file"].as_u64().expect("a number");
                        bytes[usize::from(file == 1)].extend(part);
                    }
                    "gives" => ended = true,
                    other => panic!("{other}"),
                }
                assert_eq!(order["upload"], "top:9");
                Value::Null
            });
        }
    };
    assert_eq!(answer["result"], json!({}));
    assert_eq!(
        (&named[0]["name"], &named[0]["type"]),
        (&json!("tide.csv"), &json!("text/csv"))
    );
    assert!(named[1]["changed"].is_u64());
    assert!(ended && bytes[0] == b"1,2" && bytes[1] == long);
}

#[tokio::test(start_paused = true)]
async fn a_page_gets_nothing_that_is_no_file() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut stage = Stage::on_a_page();
    let all = [
        ("tide.csv".to_owned(), "not a whole path"),
        (folder.path().display().to_string(), "Folders"),
        (folder.path().join("none").display().to_string(), "none: "),
        ("/dev/zero".to_owned(), "not a file"),
    ];
    for (id, (path, why)) in (1..).zip(all) {
        let files = json!({"files": [path], "objectId": "top:3"});
        stage.asks(id, "DOM.setFileInputFiles", files);
        let answer = loop {
            tokio::task::spawn_blocking(|| {}).await.expect("a turn");
            Stage::rest().await;
            stage.hear();
            if let Some(at) = stage.kept.iter().position(|one| one["id"] == id) {
                break stage.kept.remove(at);
            }
        };
        assert!(text(&answer["error"], "message").contains(why), "{answer}");
        assert!(
            stage
                .driver
                .orders()
                .iter()
                .all(|order| *order == Order::Reply(0, String::new())
                    || matches!(order, Order::Reply(..)))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_picker_is_the_servers_while_it_wants_it() {
    let mut stage = Stage::on_a_page();
    stage.comes("frame", &[0], "https://b.example/");
    let is_on = |on: bool| json!({"enabled": on});
    // The person's, of which the server hears nothing.
    assert!(!stage.driver.wants_files(true));
    stage.asks(1, "Page.setInterceptFileChooserDialog", is_on(true));
    stage.answer(1, |_, _| Value::Null).await;
    stage.events();
    // A frame cannot say that it was asked for.
    stage.said(json!({"of": "frame", "picks": 5}));
    assert!(stage.named().is_empty());

    assert!(stage.driver.wants_files(true));
    let mut hides = Vec::new();
    let mut ended = false;
    for _ in 0..10 {
        Stage::rest().await;
        for order in stage.driver.orders() {
            if order == Order::NoFiles {
                assert_eq!(
                    hides.len(),
                    2,
                    "each document knows before the engine's own ends"
                );
                ended = true;
                continue;
            }
            stage.plays(order, &mut |of, order| {
                assert_eq!(order["do"], "hides");
                hides.push(of.to_owned());
                Value::Null
            });
        }
    }
    assert!(ended);
    stage.said(json!({"of": "frame", "picks": 5}));
    stage.said(json!({"of": "top", "picks": 6}));
    let events = stage.events();
    let [(method, opened)] = &events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(method, "Page.fileChooserOpened");
    assert_eq!(
        (&opened["frameId"], &opened["mode"]),
        (&json!("frame"), &json!("selectMultiple"))
    );
    assert_eq!(
        opened["backendNodeId"].as_i64().map(|node| node % NODES),
        Some(5)
    );

    stage.asks(2, "Page.setInterceptFileChooserDialog", is_on(false));
    stage.answer(2, |_, _| Value::Null).await;
    assert!(!stage.driver.wants_files(true));
    // The person opens one while the server's is about to end: that is not ended, and nobody hears.
    stage.asks(4, "Page.setInterceptFileChooserDialog", is_on(true));
    stage.answer(4, |_, _| Value::Null).await;
    assert!(stage.driver.wants_files(false));
    Stage::rest().await;
    stage.asks(5, "Page.setInterceptFileChooserDialog", is_on(false));
    Stage::rest().await;
    assert!(!stage.driver.wants_files(false));
    stage.answer(5, |_, _| Value::Null).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    Stage::rest().await;
    assert!(!stage.driver.orders().contains(&Order::NoFiles));
    stage.said(json!({"of": "top", "picks": 7}));
    assert!(stage.events().is_empty());
    // The server goes while one is open: the page is not left with it.
    stage.asks(3, "Page.setInterceptFileChooserDialog", is_on(true));
    stage.answer(3, |_, _| Value::Null).await;
    assert!(stage.driver.wants_files(false));
    let (nobody, _) = mpsc::unbounded_channel();
    stage.to_page = nobody;
    Stage::rest().await;
    assert!(stage.driver.orders().contains(&Order::NoFiles));
    assert!(!stage.driver.wants_files(false));
}

#[tokio::test(start_paused = true)]
async fn a_page_gets_only_the_last_that_it_was_given() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("tide.csv");
    std::fs::write(&path, "1,2").expect("a file");
    let mut stage = Stage::on_a_page();
    let files = json!({"files": [path], "objectId": "top:3"});
    stage.asks(1, "DOM.setFileInputFiles", files.clone());
    let (mut is_again, mut gives, mut uploads) = (false, 0, 0);
    // The page is slow with the first, and the agent does not wait for it.
    let answers = loop {
        tokio::task::spawn_blocking(|| {}).await.expect("a turn");
        Stage::rest().await;
        stage.hear();
        let ended = |one: &&Value| one["id"] == 1 || one["id"] == 2;
        if stage.kept.iter().filter(ended).count() == 2 {
            break std::mem::take(&mut stage.kept);
        }
        for order in stage.driver.orders() {
            stage.plays(order, &mut |_, order| match text(order, "do") {
                "takes" => {
                    uploads += 1;
                    json!(format!("top:{uploads}"))
                }
                "gives" => {
                    gives += 1;
                    Value::Null
                }
                _ => Value::Null,
            });
            if uploads == 1 && !is_again {
                is_again = true;
                stage.asks(2, "DOM.setFileInputFiles", files.clone());
                Stage::rest().await;
            }
        }
    };
    let of = |id: u64| {
        answers
            .iter()
            .find(|one| one["id"] == id)
            .expect("an answer")
    };
    assert!(
        text(&of(1)["error"], "message").contains("other files"),
        "{answers:?}"
    );
    assert_eq!((&of(2)["result"], gives), (&json!({}), 1));
}

#[tokio::test(start_paused = true)]
async fn who_goes_to_a_file_is_told_that_it_is_one() {
    let mut stage = Stage::on_a_page();
    for (id, begun) in [(1, 2), (2, 3)] {
        let url = "https://a.example/tide.csv";
        stage.asks(id, "Page.navigate", json!({"url": url}));
        Stage::rest().await;
        let url = url.to_owned();
        stage.driver.hears(Heard::Begun { begun, url });
        if id == 1 {
            stage.driver.hears(Heard::Fetches(begun));
        }
        stage.driver.hears(Heard::At {
            begun,
            url: PAGE_OF.into(),
            loading: false,
            back: false,
            forward: false,
        });
        let answer = stage.answer(id, |_, _| Value::Null).await;
        assert_eq!(answer["result"]["errorText"], "net::ERR_ABORTED");
        assert_eq!(answer["result"]["isDownload"], id == 1, "{answer}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_recording_is_the_apps_to_make_and_is_dropped_with_the_server() {
    let mut stage = Stage::on_a_page();
    let film = |orders: Vec<Order>| {
        let is = |order: &Order| matches!(order, Order::Film(..));
        orders.into_iter().filter(is).collect::<Vec<_>>()
    };
    let how = json!({"frameRate": 30, "maxBytes": 1000});
    stage.asks(1, "Talia.startRecording", how);
    Stage::rest().await;
    let began = film(stage.driver.orders());
    let [Order::Film(number, Film::Start { rate, most })] = began[..] else {
        panic!("{began:?}")
    };
    assert_eq!((rate, most), (30, 1000));
    stage.driver.hears(Heard::Filmed(number, Ok(())));
    let answer = stage.answer(1, |_, _| Value::Null).await;
    assert_eq!(answer["result"], json!({}));

    // Nowhere but where the server says, and it says a whole path.
    stage.asks(2, "Talia.stopRecording", json!({"path": "a.mp4"}));
    let answer = stage.answer(2, |_, _| Value::Null).await;
    assert!(answer["error"].is_object(), "{answer}");
    assert!(film(stage.driver.orders()).is_empty());

    // One that it gave up waiting for.
    stage.asks(3, "Talia.dropRecording", json!({}));
    Stage::rest().await;
    assert_eq!(film(stage.driver.orders()), [Order::Film(0, Film::Drop)]);

    // The server is gone, and nobody would end it.
    let how = json!({"frameRate": 30, "maxBytes": 1000});
    stage.asks(4, "Talia.startRecording", how);
    Stage::rest().await;
    let _ = stage.driver.orders();
    let (to_page, _) = mpsc::unbounded_channel();
    stage.to_page = to_page;
    Stage::rest().await;
    assert_eq!(film(stage.driver.orders()), [Order::Film(0, Film::Drop)]);
}

/// The page begins it, the server says where it goes, and the frame that it is from hears of its end.
#[tokio::test(start_paused = true)]
async fn what_an_agent_drags_is_dropped_within_the_page() {
    let mut stage = Stage::on_a_page();
    stage.comes("inner", &[0], "https://b.example/");
    let mut done: Vec<String> = Vec::new();
    let mut plays = |of: &str, order: &Value| {
        let does = text(order, "do");
        match does {
            "where" => return where_is(if of == "inner" { &[0] } else { &[] }),
            // The frame stands at 100, 200.
            "under" if of == "top" && order["y"].as_f64() > Some(200.0) => {
                let (x, y) = (&order["x"], &order["y"]);
                let (x, y) = (x.as_f64().unwrap() - 100.0, y.as_f64().unwrap() - 200.0);
                return json!({"child": 0, "x": x, "y": y});
            }
            "under" => return json!({"child": -1}),
            "engine" => {}
            _ => {}
        }
        if ["drags", "dropped", "catches"].contains(&does) {
            done.push(format!(
                "{of} {does} {} {}{}{}",
                order["type"], order["x"], order["effect"], order["items"][0][1]
            ));
        } else if of == "engine" {
            done.push(order.as_str().unwrap()[..20].to_owned());
        }
        json!("copy")
    };
    let mouse = |kind: &str, x: u32, y: u32| json!({"type": kind, "x": x, "y": y, "button": "left", "buttons": 1});
    stage.asks(1, "Input.setInterceptDrags", json!({"enabled": true}));
    stage.answer(1, &mut plays).await;
    stage.asks(2, "Input.dispatchMouseEvent", mouse("mousePressed", 5, 5));
    stage.answer(2, &mut plays).await;
    let items = json!([["text/plain", "crate"]]);
    stage.said(json!({"of": "top", "drags": {"items": items, "allowed": "move"}}));
    let events = stage.events();
    let (_, told) = { events.iter() }
        .find(|(method, _)| method == "Input.dragIntercepted")
        .expect("the server hears of it");
    let data = &told["data"];
    assert_eq!(
        data["items"],
        json!([{"mimeType": "text/plain", "data": "crate"}])
    );
    // The engine has no part in the way.
    stage.asks(3, "Input.dispatchMouseEvent", mouse("mouseMoved", 50, 50));
    stage.answer(3, &mut plays).await;
    for (id, kind) in [(4, "dragEnter"), (5, "dragOver"), (6, "drop")] {
        let drag = json!({"type": kind, "x": 110, "y": 230, "data": data});
        stage.asks(id, "Input.dispatchDragEvent", drag);
        let answer = stage.answer(id, &mut plays).await;
        assert!(answer["error"].is_null(), "{answer}");
    }
    let release = mouse("mouseReleased", 110, 230);
    stage.asks(7, "Input.dispatchMouseEvent", release);
    stage.answer(7, &mut plays).await;
    let engine = "Pointer(Pointer { pr";
    assert_eq!(
        done,
        [
            "top catches null nullnullnull",
            "inner catches null nullnullnull",
            engine,
            // What it is it hears before, and what is in it only then.
            "inner drags \"dragEnter\" 10.0null\"\"",
            "inner drags \"dragOver\" 10.0null\"\"",
            "inner drags \"drop\" 10.0null\"crate\"",
            engine,
            "top dropped null 110.0\"copy\"null",
        ]
    );

    // The server goes in the middle of one: the person's presses are the page's again.
    stage.said(json!({"of": "top", "drags": {"items": [], "allowed": "move"}}));
    let (nobody, _) = mpsc::unbounded_channel();
    stage.to_page = nobody;
    Stage::rest().await;
    // What it still had to say of it comes too late.
    stage.said(json!({"of": "top", "drags": {"items": [], "allowed": "move"}}));
    assert!(stage.driver.lock().drag.is_none());
    let off = |order: &Order| matches!(order, Order::Reply(_, all) if all.contains("catches") && all.contains("false"));
    let orders = stage.driver.orders();
    assert_eq!(orders.iter().filter(|one| off(one)).count(), 2);
}
