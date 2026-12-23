//! Marking the elements of a page for a viewer: the script of `pick_element.js`, which runs in a
//! world the page's scripts cannot reach, and what is told to the viewer that asked. talia's own:
//! upstream's desktop app does this in its webview.

use std::time::Duration;

use serde_json::{Value, json};

use super::{Output, REACT_GRAB, Tab, Viewer, number, text};

const PICK_WORLD: &str = "talia-pick";
const PICK_ELEMENT: &str = include_str!("../../../data/pick_element.js");
const REACT_CONTEXT: &str = include_str!("../../../data/react_context.js");
/// How long the page has to draw without what the pointer was over, before its picture is taken.
const CALM: Duration = Duration::from_millis(150);
/// How long the page has to answer about picking.
const PICK_LIMIT: Duration = Duration::from_secs(2);
/// The longest answer about React components that is read: its fields are cut to far less.
const REACT_MOST: usize = 256 * 1024;
/// How long the page has to say what React components the picked elements are of.
const REACT_ANSWER: Duration = Duration::from_secs(2);

impl Viewer {
    /// `{"type": "pick"}`: begins or ends, or with an `op` does one thing to what is selected.
    pub(super) async fn pick_message(&self, tab: &Tab, message: &Value) {
        let Some(op) = message["op"].as_str() else {
            return;
        };
        let Some(context) = self.lock().picking else {
            return;
        };
        let at = |name: &str| number(&message[name], 0.0);
        match op {
            "submit" => return self.submit_pick(tab, context, &message["try"]).await,
            "erase" => {
                let at = json!({ "x": at("x"), "y": at("y") });
                let Some(removed) = self.run_pick(tab, context, "erase", &at).await else {
                    return self.lose_pick(tab);
                };
                self.push(Output::Message(json!({
                    "type": "erased", "element": removed == true, "x": at["x"], "y": at["y"],
                })));
            }
            "rect" => {
                let rect = json!({
                    "x": at("x"), "y": at("y"), "width": at("width"), "height": at("height"),
                });
                let Some(found) = self.run_pick(tab, context, "rect", &rect).await else {
                    return self.lose_pick(tab);
                };
                self.push(Output::Message(json!({
                    "type": "boxed", "found": found.as_u64().unwrap_or(0), "rect": rect,
                })));
            }
            "style" => {
                let change = json!({
                    "property": message["property"].as_str(),
                    "value": message["value"].as_str(),
                });
                if self
                    .run_pick(tab, context, "style", &change)
                    .await
                    .is_none()
                {
                    return self.lose_pick(tab);
                }
            }
            // "look" asks whether the page is still the one that was marked; "calm" takes the
            // outline under the pointer away.
            "look" | "calm" => {
                if self
                    .run_pick(tab, context, op, &Value::Null)
                    .await
                    .is_none()
                {
                    return self.lose_pick(tab);
                }
            }
            _ => return,
        }
        self.tell_selection(tab).await;
    }

    /// Ends picking. It waits for nothing: the page may be busy or showing a dialog, and whoever
    /// lets the tab go must not wait for it.
    pub(super) fn stop_pick(&self, tab: &Tab) {
        let Some(context) = self.lock().picking.take() else {
            return;
        };
        self.send_stop(tab, context);
    }

    fn send_stop(&self, tab: &Tab, context: i64) {
        drop(tab.browser.connection.send(
            &self.session,
            "Runtime.evaluate",
            pick_call(context, "stop", &Value::Null, true),
        ));
    }

    /// Ends picking for good: also one that is waiting to begin.
    pub(super) fn end_pick(&self, tab: &Tab) {
        self.lock().offs += 1;
        self.stop_pick(tab);
    }

    /// Starts it. A page where it cannot start says so. `offs` is how often picking had been
    /// ended when it was asked for.
    pub(super) async fn pick(&self, tab: &Tab, offs: u64) {
        self.stop_pick(tab);
        let started = tokio::select! {
            started = self.start_pick(tab) => started,
            () = tab.clock.sleep(PICK_LIMIT) => None,
        };
        let ended = {
            let mut state = self.lock();
            if state.offs == offs {
                state.picking = started;
            }
            state.offs != offs
        };
        if ended {
            if let Some(context) = started {
                self.send_stop(tab, context);
            }
            return;
        }
        // Only the viewer that asked hears of it, so one that never asks (the web app) never does.
        self.push(Output::Message(match started {
            Some(_) => json!({ "type": "picking", "many": true }),
            None => json!({ "type": "picked", "element": null }),
        }));
    }

    async fn start_pick(&self, tab: &Tab) -> Option<i64> {
        let tree = self.call(tab, "Page.getFrameTree", json!({})).await.ok()?;
        let world = json!({
            "frameId": tree["frameTree"]["frame"]["id"],
            "worldName": PICK_WORLD,
        });
        let world = self
            .call(tab, "Page.createIsolatedWorld", world)
            .await
            .ok()?;
        let context = world["executionContextId"].as_i64()?;
        let started = self.run_pick(tab, context, "start", &Value::Null).await;
        (started? == true).then_some(context)
    }

    /// What the script answers; none where its world is gone (the page went on), it failed or the
    /// page does not answer in time.
    async fn run_pick(&self, tab: &Tab, context: i64, op: &str, arg: &Value) -> Option<Value> {
        let params = pick_call(context, op, arg, true);
        let answer = tokio::select! {
            answer = self.call(tab, "Runtime.evaluate", params) => answer.ok()?,
            () = tab.clock.sleep(PICK_LIMIT) => return None,
        };
        let value = &answer["result"]["value"];
        (answer["exceptionDetails"].is_null() && value["gone"] != true).then(|| value.clone())
    }

    /// The pointer while picking, which the page gets nothing of: a move outlines what is under
    /// it, a press of the main button selects it, the release tells what is selected.
    pub(super) async fn pick_mouse(&self, tab: &Tab, context: i64, message: &Value) {
        let op = match message["action"].as_str() {
            Some("up") => return self.tell_selection(tab).await,
            Some("down") if message["button"] == "left" => "press",
            Some("down") => return,
            _ => "move",
        };
        let at = json!({
            "x": number(&message["x"], 0.0),
            "y": number(&message["y"], 0.0),
            // The bit of the shift key, as the protocol has it.
            "shift": message["modifiers"].as_u64().is_some_and(|keys| keys & 8 != 0),
        });
        if self.run_pick(tab, context, op, &at).await.is_none() {
            self.lose_pick(tab);
        }
    }

    /// The page went on, or does not answer: there is nothing to pick any more.
    fn lose_pick(&self, tab: &Tab) {
        self.stop_pick(tab);
        self.push(Output::Message(
            json!({ "type": "picked", "element": null }),
        ));
    }

    /// Tells what is selected, where that changed since it was last told.
    pub(super) async fn tell_selection(&self, tab: &Tab) {
        let Some(context) = self.lock().picking else {
            return;
        };
        match self.run_pick(tab, context, "state", &Value::Null).await {
            Some(Value::Null) => {}
            Some(mut summary) => {
                summary["type"] = "selection".into();
                self.push(Output::Message(summary));
            }
            None => self.lose_pick(tab),
        }
    }

    /// All of the selection, to go with a message. Picking goes on until the viewer ends it, so the
    /// outlines are on the picture that is taken.
    async fn submit_pick(&self, tab: &Tab, context: i64, attempt: &Value) {
        let Some(mut all) = self.run_pick(tab, context, "submit", &Value::Null).await else {
            return self.lose_pick(tab);
        };
        let count = all["elements"].as_array().map_or(0, Vec::len);
        let react = async {
            for n in 0..count {
                let Some(react) = self.react_context(tab, context, n).await else {
                    continue;
                };
                let element = all["elements"][n].get_mut("element");
                if let Some(Value::Object(record)) = element {
                    record.extend(react_fields(&react));
                }
            }
        };
        // Where the page has no React or does not answer, the records stay as they are.
        tokio::select! {
            () = react => {}
            () = tab.clock.sleep(REACT_ANSWER) => {}
        }
        tab.clock.sleep(CALM).await;
        all["type"] = "picked".into();
        all["try"] = attempt.clone();
        self.push(Output::Message(all));
    }

    /// The `n`th selected node's number in the page, which every world of it knows.
    async fn picked_node(&self, tab: &Tab, context: i64, n: usize) -> Option<i64> {
        let params = pick_call(context, "node", &json!(n), false);
        let answer = self.call(tab, "Runtime.evaluate", params).await.ok()?;
        let object = json!({ "objectId": answer["result"]["objectId"].as_str()? });
        let node = self.call(tab, "DOM.describeNode", object).await.ok()?;
        node["node"]["backendNodeId"].as_i64()
    }

    /// The component and source of a node, read by react-grab in the page's own world: React's
    /// fibers are not seen from another. The answer is the page's words.
    async fn react_context(&self, tab: &Tab, context: i64, n: usize) -> Option<Value> {
        let node = self.picked_node(tab, context, n).await?;
        let resolve = json!({ "backendNodeId": node });
        let object = self.call(tab, "DOM.resolveNode", resolve).await.ok()?;
        // A document older than the tab's setting up has not got it yet.
        let hook = json!({ "expression": REACT_GRAB });
        self.call(tab, "Runtime.evaluate", hook).await.ok()?;
        let params = json!({
            "objectId": object["object"]["objectId"].as_str()?,
            "functionDeclaration": REACT_CONTEXT,
            "awaitPromise": true,
            "returnByValue": true,
        });
        let connection = &tab.browser.connection;
        let call =
            connection.send_capped(&self.session, "Runtime.callFunctionOn", params, REACT_MOST);
        let answer = call.await.ok()?;
        answer["exceptionDetails"]
            .is_null()
            .then(|| answer["result"]["value"].clone())
    }
}

/// `Runtime.evaluate` of the picking script in its world.
fn pick_call(context: i64, op: &str, arg: &Value, by_value: bool) -> Value {
    let expression = format!("({PICK_ELEMENT})({}, {arg})", Value::from(op));
    json!({ "contextId": context, "expression": expression, "returnByValue": by_value })
}

/// A field of the page's answer: text, or nothing.
fn words(value: &Value, most: usize) -> Option<&str> {
    value.as_str().map(|one| text::cut(one, most))
}

/// The component and source of what the page's own world answered: these fields, each of its
/// type and cut, whatever else the page put there.
fn react_fields(answer: &Value) -> serde_json::Map<String, Value> {
    let source = &answer["source"];
    let source = source.is_object().then(|| {
        json!({
            "functionName": words(&source["functionName"], 4_096),
            "fileName": words(&source["fileName"], 16_384),
            "lineNumber": source["lineNumber"].as_u64(),
            "columnNumber": source["columnNumber"].as_u64(),
        })
    });
    let mut fields = serde_json::Map::new();
    fields.insert(
        "componentName".to_owned(),
        json!(words(&answer["componentName"], 4_096)),
    );
    fields.insert("source".to_owned(), json!(source));
    fields
}

#[cfg(test)]
mod pick_tests {
    use super::*;

    #[test]
    fn a_pages_answer_about_react_is_cut_and_typed() {
        let answer = json!({
            "componentName": "G".repeat(100_000),
            "source": {"fileName": "f".repeat(100_000), "functionName": {"a": 1}, "lineNumber": "7"},
            "more": "x".repeat(100_000),
        });
        let fields = react_fields(&answer);
        assert_eq!(fields.len(), 2);
        assert!(
            fields["componentName"]
                .as_str()
                .is_some_and(|one| one.len() == 4_096)
        );
        assert!(
            fields["source"]["fileName"]
                .as_str()
                .is_some_and(|one| one.len() == 16_384)
        );
        assert!(fields["source"]["functionName"].is_null());
        assert!(fields["source"]["lineNumber"].is_null());
    }
}
