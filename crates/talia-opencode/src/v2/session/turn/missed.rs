//! What the history has of a turn whose events were lost for a while (the part
//! of `backfill` that writes, `v2/adapter.ts`). Everything keeps the id it was
//! shown with, so nothing shows twice.

use serde_json::{Value, json};
use talia_agent_names::stored_label;

use super::{Running, Since, Turn};
use crate::session::Out;

impl Turn {
    /// Where its history begins. `None` when nothing says so.
    pub fn since(&self) -> Option<Since> {
        let prompt = || {
            let asked = self.record.get("nativeTurnRef")?["nativeId"].as_str()?;
            let named = asked.starts_with("msg_");
            named.then(|| Since::With(asked.to_owned()))
        };
        self.began.clone().or_else(prompt)
    }

    /// Whether OpenCode asks the model again, by its newest response.
    pub fn missed_retry(&mut self, out: &mut Out, response: &Value) {
        let retry = &response["retry"];
        if retry.is_object() {
            // When it was announced is not kept, only how long is left.
            let now = out.now.epoch_millis();
            let left = retry["at"].as_i64().unwrap_or(now) - now;
            self.retries(out, retry, left);
            return;
        }
        let says = response["content"]
            .as_array()
            .is_some_and(|it| !it.is_empty());
        if self.retry.is_some() && response["error"].is_null() && says {
            self.retried(out);
        }
    }

    /// `open`: the model still writes the block. OpenCode has none of it then,
    /// so what was shown stays.
    pub fn missed_text(
        &mut self,
        out: &mut Out,
        kind: &'static str,
        message: &str,
        ordinal: i64,
        text: &str,
        open: bool,
    ) {
        self.block(out, kind, message, ordinal, !open, |shown| {
            if !open || text.starts_with(shown.as_str()) {
                text.clone_into(shown);
            }
        });
    }

    /// A tool was called since the last text.
    pub fn called_since(&mut self) {
        self.closing = None;
    }

    /// The call `id` as the history has it. One that ended well is left to
    /// [`Turn::end_call`], as it may only have launched something.
    pub fn missed_call(&mut self, out: &mut Out, id: &str, part: &Value) {
        let state = &part["state"];
        let status = state["status"].as_str();
        let tool = self.tools.entry(id.to_owned()).or_insert_with(|| Running {
            name: stored_label(part["name"].as_str().unwrap_or_default()).into_owned(),
            input: json!({}),
            started: Some(out.now),
            can_background: false,
        });
        if state["input"].is_object() {
            tool.input = state["input"].clone();
        }
        let detachable = match tool.name.as_str() {
            "shell" => tool.input["background"] != true,
            "execute" => state["metadata"]["background"] == true,
            _ => false,
        };
        tool.can_background = status == Some("running") && detachable;
        match status {
            Some("completed") => {}
            Some("error") => {
                let result = json!({ "error": state["error"], "metadata": state["metadata"] });
                self.end_call(out, id, "failed", &result);
            }
            _ => self.tool(out, id, "running", &Value::Null),
        }
    }
}
