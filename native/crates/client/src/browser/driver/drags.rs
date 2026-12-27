//! Dragging, as the server does it for an agent with Chromium: the button is held and the pointer moved
//! until the page begins a drag, which is not the system's then but the server's to drop
//! (`Input.setInterceptDrags`). `page.js` calls the engine's off and tells the page where it goes; the
//! engines themselves let none begin from an agent's press in any case, so nothing of a page is ever
//! carried to the person's pointer.

use serde_json::{Value, json};
use tokio::time::timeout;

use super::{Answer, Driver, MOST_FRAMES, PLACED, Press, refused, text};

/// What a page has begun to drag.
pub(super) struct Drag {
    /// The frame that it is from.
    of: String,
    /// What the place where it was let go made of it.
    effect: Value,
}

impl Driver {
    pub(super) async fn catches_drags(&self, on: bool) {
        let frames: Vec<_> = {
            let mut state = self.lock();
            state.drag = None;
            state.files.drags = on;
            state.docs.iter().map(|doc| doc.of.clone()).collect()
        };
        let all = { frames.iter() }.map(|of| self.ask(of, json!({ "do": "catches", "on": on })));
        let _ = timeout(PLACED, futures_util::future::join_all(all)).await;
    }

    /// The server is gone, in the middle of one perhaps. Nobody waits for the pages' answers.
    pub(super) fn leaves_drag(&self) {
        let mut state = self.lock();
        state.drag = None;
        let frames: Vec<_> = state.docs.iter().map(|doc| doc.of.clone()).collect();
        for of in frames {
            let number = state.number();
            if let Some(doc) = state.doc(&of) {
                let off = json!({ "id": number, "do": "catches", "on": false });
                doc.orders.push(off);
                state.hand_over(&of);
            }
        }
        drop(state);
        (self.0.wake)();
    }

    /// The page drags something from this frame.
    pub(super) fn carries(&self, of: &str, drags: &Value) {
        let effect = "none".into();
        let of = of.to_owned();
        {
            let mut state = self.lock();
            // It was called off meanwhile.
            if !state.files.drags {
                return;
            }
            state.drag = Some(Drag { of, effect });
        }
        let items: Vec<_> = { drags["items"].as_array().into_iter().flatten() }
            .map(|item| json!({ "mimeType": item[0], "data": item[1] }))
            .collect();
        // The last is a word of ours, which the server gives back with the others.
        let data = json!({
            "items": items, "dragOperationsMask": 1, "allowed": drags["allowed"],
        });
        self.says("Input.dragIntercepted", &json!({ "data": data }));
    }

    /// Whether the pointer moves only what is dragged, which the page is told by [`Self::drags`].
    pub(super) fn is_carrying(&self, press: Press) -> bool {
        let mut state = self.lock();
        if press == Press::Down {
            state.drag = None;
        }
        press == Press::Move && state.drag.is_some()
    }

    /// The frame that is seen at this place of the page, and where that is in it.
    async fn deepest(&self, (mut x, mut y): (f64, f64)) -> Result<(String, f64, f64), String> {
        let mut of = self.main().await?;
        for _ in 0..MOST_FRAMES {
            let under = json!({ "do": "under", "x": x, "y": y });
            let under = self.ask(&of, under).await?;
            let Some(child) = under["child"].as_u64() else {
                break;
            };
            // One that does not answer takes nothing.
            let Some(inner) = self.inside(&of, child).await else {
                break;
            };
            of = inner;
            x = under["x"].as_f64().unwrap_or_default();
            y = under["y"].as_f64().unwrap_or_default();
        }
        Ok((of, x, y))
    }

    pub(super) async fn drags(&self, given: &Value) -> Answer {
        let kind = text(given, "type");
        if !["dragEnter", "dragOver", "drop"].contains(&kind) {
            return refused("There is no such event");
        }
        let (Some(x), Some(y)) = (given["x"].as_f64(), given["y"].as_f64()) else {
            return refused("The pointer has no place");
        };
        let _turn = self.0.input.lock().await;
        let (of, x, y) = self.deepest((x, y)).await?;
        let data = &given["data"];
        let items: Vec<_> = { data["items"].as_array().into_iter().flatten() }
            // A page sees what it is, and what is in it once it is let go there.
            .map(|item| match kind {
                "drop" => json!([item["mimeType"], item["data"]]),
                _ => json!([item["mimeType"], ""]),
            })
            .collect();
        let over = json!({
            "do": "drags", "type": kind, "x": x, "y": y, "items": items, "allowed": data["allowed"],
        });
        let effect = self.ask(&of, over).await?;
        if kind == "drop"
            && let Some(drag) = &mut self.lock().drag
        {
            drag.effect = effect;
        }
        self.settled().await;
        Ok(json!({}))
    }

    /// The button was let go: the frame that it was dragged from hears what became of it.
    pub(super) async fn ends_drag(&self, x: f64, y: f64) {
        let Some(drag) = self.lock().drag.take() else {
            return;
        };
        let ended = json!({ "do": "dropped", "effect": drag.effect, "x": x, "y": y });
        // The drop may have led the page elsewhere.
        let _ = self.ask(&drag.of, ended).await;
        self.settled().await;
    }
}
