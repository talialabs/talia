//! Playwright's page-side engine (`data/playwright/`), which upstream reads and
//! addresses pages with, in a world of its own in each frame: the page's script
//! cannot reach it.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::frames::Apart;
use super::tab::Tab;
use crate::cdp::CdpError;

const SOURCE: &str = include_str!("../../data/playwright/injected.js");
const WORLD: &str = "talia-preview-engine";

/// The engine of one frame's document.
#[derive(Clone, Debug)]
pub(crate) struct Engine {
    /// The session of its frame, which its world and objects are of.
    pub session: Arc<str>,
    /// The world it runs in.
    pub context: i64,
    object: String,
}

/// The frames of a tab: each has the number its element refs start with, and
/// an engine once one was asked for.
#[derive(Debug, Default)]
pub(crate) struct Frames {
    /// The frames by the order they were seen in; the first is the main one.
    seen: Vec<String>,
    engines: HashMap<String, Engine>,
    /// The frames kept apart, in the order they came.
    pub(super) apart: Vec<Apart>,
}

impl Frames {
    fn seq(&mut self, frame: &str) -> usize {
        self.seen
            .iter()
            .position(|seen| seen == frame)
            .unwrap_or_else(|| {
                self.seen.push(frame.to_owned());
                self.seen.len() - 1
            })
    }

    /// The frame has another document now.
    pub(crate) fn forget(&mut self, frame: &str) {
        self.engines.remove(frame);
    }

    /// The document the engine was made for is gone.
    fn drop_engine(&mut self, session: &str, context: i64) {
        self.engines
            .retain(|_, engine| engine.context != context || &*engine.session != session);
    }

    /// The session is gone, with every world in it.
    pub(super) fn drop_session(&mut self, session: &str) {
        self.engines
            .retain(|_, engine| &*engine.session != session);
    }
}

/// Whether the browser refused because the document asked about is not there
/// any more, as after a navigation.
pub(crate) fn gone(error: &CdpError) -> bool {
    let CdpError::Refused { message, .. } = error else {
        return false;
    };
    [
        "Cannot find context",
        "Execution context was destroyed",
        "Cannot find object",
        "Could not find object",
        "Inspected target navigated",
        "No frame for given id",
        "No frame with given id",
        "same JavaScript world",
        "Session with given id not found",
    ]
    .iter()
    .any(|sign| message.contains(sign))
}

fn thrown(method: &str, answer: &Value) -> Result<(), CdpError> {
    let details = &answer["exceptionDetails"];
    if details.is_null() {
        return Ok(());
    }
    let message = details["exception"]["description"]
        .as_str()
        .or_else(|| details["text"].as_str())
        .unwrap_or_default();
    Err(CdpError::Refused {
        method: method.to_owned(),
        message: message.to_owned(),
    })
}

/// Arguments of `Runtime.callFunctionOn` that are passed by value.
fn values(arguments: &[Value]) -> Vec<Value> {
    arguments
        .iter()
        .map(|value| json!({ "value": value }))
        .collect()
}

impl Tab {
    /// The engine of a frame, made when first asked for and again for a new
    /// document.
    pub(crate) async fn engine(&self, frame: &str) -> Result<Engine, CdpError> {
        let held = self.frames().engines.get(frame).cloned();
        if let Some(engine) = held {
            return Ok(engine);
        }
        let session = self.session_of_frame(frame).await?;
        self.engine_in(frame, session).await
    }

    /// `engine`, of a frame known to be in `session`.
    pub(crate) async fn engine_in(
        &self,
        frame: &str,
        session: Arc<str>,
    ) -> Result<Engine, CdpError> {
        let (seq, held) = {
            let mut frames = self.frames();
            (frames.seq(frame), frames.engines.get(frame).cloned())
        };
        if let Some(engine) = held.filter(|engine| engine.session == session) {
            return Ok(engine);
        }
        let world = self
            .call_in(
                &session,
                "Page.createIsolatedWorld",
                json!({ "frameId": frame, "worldName": WORLD }),
            )
            .await?;
        let context = world["executionContextId"].as_i64().unwrap_or_default();
        let options = json!({
            "isUnderTest": false,
            "sdkLanguage": "javascript",
            "frameSeq": seq,
            "testIdAttributeName": "data-testid",
            "stableRafCount": 1,
            "browserName": "chromium",
            "shouldPrependErrorPrefix": false,
            "isUtilityWorld": true,
            "customEngines": [],
        });
        let expression = format!(
            "(() => {{ const module = {{}};\n{SOURCE}\n\
             return new (module.exports.InjectedScript())(globalThis, {options}); }})()"
        );
        let made = self
            .call_in(
                &session,
                "Runtime.evaluate",
                json!({ "contextId": context, "expression": expression }),
            )
            .await?;
        thrown("Runtime.evaluate", &made)?;
        let engine = Engine {
            session,
            context,
            object: made["result"]["objectId"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        };
        self.frames()
            .engines
            .insert(frame.to_owned(), engine.clone());
        Ok(engine)
    }

    async fn on_engine(
        &self,
        engine: &Engine,
        function: &str,
        arguments: Vec<Value>,
        by_value: bool,
    ) -> Result<Value, CdpError> {
        let answer = self
            .call_in(
                &engine.session,
                "Runtime.callFunctionOn",
                json!({
                    "objectId": engine.object,
                    "functionDeclaration": function,
                    "arguments": arguments,
                    "returnByValue": by_value,
                    "awaitPromise": true,
                }),
            )
            .await;
        // An engine cached for a document that has gone would fail every call.
        if answer.as_ref().is_err_and(gone) {
            self.frames()
                .drop_engine(&engine.session, engine.context);
        }
        let answer = answer?;
        thrown("Runtime.callFunctionOn", &answer)?;
        Ok(answer["result"].clone())
    }

    /// What `function`, called on the engine, returns.
    pub(crate) async fn ask(
        &self,
        engine: &Engine,
        function: &str,
        arguments: &[Value],
    ) -> Result<Value, CdpError> {
        let mut result = self
            .on_engine(engine, function, values(arguments), true)
            .await?;
        Ok(result["value"].take())
    }

    /// `ask`, about one of the nodes the engine holds: the function's first
    /// parameter is the node.
    pub(crate) async fn ask_about(
        &self,
        engine: &Engine,
        function: &str,
        node: &str,
        arguments: &[Value],
    ) -> Result<Value, CdpError> {
        let mut all = vec![json!({ "objectId": node })];
        all.extend(values(arguments));
        let mut result = self.on_engine(engine, function, all, true).await?;
        Ok(result["value"].take())
    }

    /// `hold`, about one of the engine's nodes, as `ask_about` is.
    pub(crate) async fn hold_about(
        &self,
        engine: &Engine,
        function: &str,
        node: &str,
        arguments: &[Value],
    ) -> Result<Option<String>, CdpError> {
        let mut all = vec![json!({ "objectId": node })];
        all.extend(values(arguments));
        let result = self.on_engine(engine, function, all, false).await?;
        Ok(result["objectId"].as_str().map(str::to_owned))
    }

    /// The object `function`, called on the engine, returns; none for no object.
    pub(crate) async fn hold(
        &self,
        engine: &Engine,
        function: &str,
        arguments: &[Value],
    ) -> Result<Option<String>, CdpError> {
        let result = self
            .on_engine(engine, function, values(arguments), false)
            .await?;
        Ok(result["objectId"].as_str().map(str::to_owned))
    }

    /// What an expression is worth in a world of its own in a frame of the
    /// tab's own session.
    pub(crate) async fn read_in(&self, context: i64, expression: &str) -> Result<Value, CdpError> {
        self.read_at(&self.session, context, expression).await
    }

    /// `read_in`, of a world in any of the tab's sessions.
    pub(crate) async fn read_at(
        &self,
        session: &str,
        context: i64,
        expression: &str,
    ) -> Result<Value, CdpError> {
        let mut answer = self
            .call_in(
                session,
                "Runtime.evaluate",
                json!({
                    "contextId": context,
                    "expression": expression,
                    "returnByValue": true,
                }),
            )
            .await?;
        thrown("Runtime.evaluate", &answer)?;
        Ok(answer["result"]["value"].take())
    }
}
