//! Marking the elements of a page for a viewer: the script of `pick_element.js`, which runs in a
//! world the page's scripts cannot reach, and what is told to the viewer that asked. talia's own:
//! upstream's desktop app does this in its webview.

use std::time::Duration;

use serde_json::{Value, json};

use super::{Output, Tab, Viewer, number};

const PICK_WORLD: &str = "talia-pick";
const PICK_ELEMENT: &str = include_str!("../../../data/pick_element.js");
/// How long the page has to draw without what the pointer was over, before its picture is taken.
const CALM: Duration = Duration::from_millis(150);

impl Viewer {
    /// `{"type": "pick"}`: begins or ends, or with an `op` does one thing to what is selected.
    pub(super) async fn pick_message(&self, tab: &Tab, message: &Value) {
        let Some(op) = message["op"].as_str() else {
            self.pick(tab, message["on"] == true).await;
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
                    return self.lose_pick();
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
                    return self.lose_pick();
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
                    return self.lose_pick();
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
                    return self.lose_pick();
                }
            }
            _ => return,
        }
        self.tell_selection(tab).await;
    }

    /// Starts or ends it. A page where it cannot start says so at once.
    pub(super) async fn pick(&self, tab: &Tab, on: bool) {
        let before = self.lock().picking.take();
        if let Some(context) = before {
            let _ = self.run_pick(tab, context, "stop", &Value::Null).await;
        }
        if !on {
            return;
        }
        let started = self.start_pick(tab).await;
        self.lock().picking = started;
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
        started.map(|_| context)
    }

    /// What the script answers; none where its world is gone or it failed.
    async fn run_pick(&self, tab: &Tab, context: i64, op: &str, arg: &Value) -> Option<Value> {
        let expression = format!("({PICK_ELEMENT})({}, {arg})", Value::from(op));
        let params =
            json!({ "contextId": context, "expression": expression, "returnByValue": true });
        let answer = self.call(tab, "Runtime.evaluate", params).await.ok()?;
        let value = &answer["result"]["value"];
        (answer["exceptionDetails"].is_null() && value["gone"] != true).then(|| value.clone())
    }

    /// The page went on: there is nothing to pick any more.
    fn lose_pick(&self) {
        self.lock().picking = None;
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
            None => self.lose_pick(),
        }
    }

    /// All of the selection, to go with a message. Picking goes on until the viewer ends it, so the
    /// outlines are on the picture that is taken.
    async fn submit_pick(&self, tab: &Tab, context: i64, attempt: &Value) {
        let Some(mut all) = self.run_pick(tab, context, "submit", &Value::Null).await else {
            return self.lose_pick();
        };
        tab.clock.sleep(CALM).await;
        all["type"] = "picked".into();
        all["try"] = attempt.clone();
        self.push(Output::Message(all));
    }
}
