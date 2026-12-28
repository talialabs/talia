//! The frames that run in a process of their own, each with a session of its
//! own (Playwright attaches to each for upstream). Chromium keeps a frame apart
//! when it asks to be, as with `Origin-Agent-Cluster`; the headless shell runs
//! other sites' frames in the page's process, whose session reaches them.
//!
//! Such a frame's id is its target's, and stays when it moves between
//! processes. What is added to these sessions goes in `frame_came`, what is
//! heard of them in `heard_apart` and what ends with them in `frame_gone`.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{Value, json};
use talia_prims::timeout;

use super::tab::Tab;
use crate::cdp::{CdpError, Event};
use crate::chrome;

/// How long such a frame may take to answer (`FRAME_ANSWER_MS`).
pub(crate) const FRAME_ANSWER: Duration = Duration::from_secs(1);

/// A frame kept apart.
#[derive(Clone, Debug)]
pub(crate) struct Apart {
    pub frame: String,
    pub session: Arc<str>,
    /// The session of the frame above it that is kept apart, or the tab's.
    pub parent: Arc<str>,
}

/// A frame of the page, and the document it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Framed {
    pub id: String,
    /// The frame it is in; none for the main one.
    pub parent: Option<String>,
    pub loader: String,
    pub session: Arc<str>,
}

/// A frame above another, on the way to it from the main one.
pub(crate) struct Above {
    pub parent: Framed,
    /// The element in it that shows the frame below, by the browser's number.
    pub owner: i64,
    /// Where the parent's content begins in the page.
    pub at: (f64, f64),
}

/// Where a frame is in the page.
#[derive(Default)]
pub(crate) struct Way {
    /// The frames above it, the outermost first; none above the main one.
    pub above: Vec<Above>,
    /// Where its content begins in the page.
    pub at: (f64, f64),
    /// Where the viewport of its process begins in the page, which the
    /// browser tells the places of its elements from.
    pub root: (f64, f64),
    /// Whether a frame kept apart on the way is drawn scaled or turned: the
    /// browser tells places within it as if it were not, so that a place in
    /// the page cannot be worked out.
    pub skewed: bool,
}

/// Whether a frame's box (the corners of its content, from the top left
/// clockwise) is drawn upright and as large as its own viewport.
fn upright(corners: &Value, viewport: &Value) -> bool {
    let (Some(width), Some(height)) = (viewport[0].as_f64(), viewport[1].as_f64()) else {
        return false;
    };
    let apart =
        |to: usize, from: usize, by: f64| match (corners[to].as_f64(), corners[from].as_f64()) {
            (Some(to), Some(from)) => (to - from - by).abs() < 1.5,
            _ => false,
        };
    apart(2, 0, width) && apart(3, 1, 0.0) && apart(6, 0, 0.0) && apart(7, 1, height)
}

fn lost() -> CdpError {
    CdpError::Refused {
        method: "Page.getFrameTree".to_owned(),
        message: "No frame with given id".to_owned(),
    }
}

/// Adds the frames of a `Page.getFrameTree` of `session` that are not there.
fn add_frames(frames: &mut Vec<Framed>, tree: &Value, session: &Arc<str>) {
    for node in frames_in(tree) {
        let Some(id) = node["id"].as_str() else {
            continue;
        };
        if frames.iter().any(|known| known.id == id) {
            continue;
        }
        frames.push(Framed {
            id: id.to_owned(),
            parent: node["parentId"].as_str().map(str::to_owned),
            loader: node["loaderId"].as_str().unwrap_or_default().to_owned(),
            session: Arc::clone(session),
        });
    }
}

/// The frames of a `Page.getFrameTree`, each before the frames in it.
pub(crate) fn frames_in(tree: &Value) -> Vec<&Value> {
    let mut found = Vec::new();
    let mut nodes = vec![&tree["frameTree"]];
    while let Some(node) = nodes.pop() {
        if !node["frame"].is_null() {
            found.push(&node["frame"]);
        }
        if let Some(children) = node["childFrames"].as_array() {
            nodes.extend(children.iter().rev());
        }
    }
    found
}

impl Tab {
    /// A call to one of the tab's sessions.
    pub(crate) async fn call_in(
        &self,
        session: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        self.browser.connection.send(session, method, params).await
    }

    /// `tell`, of one of the tab's sessions.
    pub(super) fn tell_in(&self, session: &str, method: &str, params: Value) {
        drop(self.browser.connection.send(session, method, params));
    }

    /// The frames kept apart, outer ones before the frames in them.
    pub(crate) fn frames_apart(&self) -> Vec<Apart> {
        self.frames().apart.clone()
    }

    /// Asks for a session of each frame below `session` that is kept apart,
    /// and that it waits until it was set up.
    pub(super) fn follow_apart(&self, session: &str) {
        self.tell_in(
            session,
            "Target.setAutoAttach",
            json!({
                "autoAttach": true,
                "waitForDebuggerOnStart": true,
                "flatten": true,
                "filter": [{ "type": "iframe" }],
            }),
        );
    }

    async fn holds(&self, session: &str, frame: &str) -> Result<bool, CdpError> {
        let tree = self
            .call_in(session, "Page.getFrameTree", json!({}))
            .await?;
        Ok(frames_in(&tree).iter().any(|node| node["id"] == frame))
    }

    /// The session that holds the frame's document: the tab's, or that of the
    /// frame kept apart that the frame is or is in.
    pub(crate) async fn session_of_frame(&self, frame: &str) -> Result<Arc<str>, CdpError> {
        let own: Arc<str> = self.session.as_str().into();
        let apart = self.frames_apart();
        // The page's own session first: a frame on its way to another process
        // is still here while it shows its old document.
        if apart.is_empty() || self.holds(&own, frame).await? {
            return Ok(own);
        }
        if let Some(apart) = apart.iter().find(|apart| apart.frame == frame) {
            return Ok(Arc::clone(&apart.session));
        }
        for apart in apart {
            let holds = self.holds(&apart.session, frame);
            if let Some(Ok(true)) = timeout(&*self.clock, FRAME_ANSWER, holds).await {
                return Ok(apart.session);
            }
        }
        // Gone: what is asked about it will say so.
        Ok(own)
    }

    /// Every frame of the page, the main one first, then those of the frames
    /// kept apart that answer in time. A frame on its way to another process
    /// is where its old document is.
    pub(crate) async fn page_frames(&self) -> Result<Vec<Framed>, CdpError> {
        // A frame that has come is read of the events first.
        self.heard().await;
        let tree = self.call("Page.getFrameTree", json!({})).await?;
        let mut frames = Vec::new();
        add_frames(&mut frames, &tree, &self.session.as_str().into());
        let apart = self.frames_apart();
        let trees = join_all(apart.iter().map(|apart| {
            let tree = self.call_in(&apart.session, "Page.getFrameTree", json!({}));
            timeout(&*self.clock, FRAME_ANSWER, tree)
        }))
        .await;
        for (apart, tree) in apart.iter().zip(trees) {
            if let Some(Ok(tree)) = tree {
                add_frames(&mut frames, &tree, &apart.session);
            }
        }
        Ok(frames)
    }

    /// Where the frame is, through every frame above it.
    pub(crate) async fn way_to(&self, frame: &str) -> Result<Way, CdpError> {
        let mut way = Way::default();
        // Nothing to ask for the usual case.
        if self.main_frame().as_deref() == Some(frame) {
            return Ok(way);
        }
        let frames = self.page_frames().await?;
        let found = |id: &str| frames.iter().find(|known| known.id == id);
        let mut links = Vec::new();
        let mut child = found(frame).ok_or_else(lost)?;
        while let Some(parent) = &child.parent {
            let parent = found(parent).ok_or_else(lost)?;
            links.push((parent, child));
            if links.len() > frames.len() {
                return Err(lost());
            }
            child = parent;
        }
        for (parent, child) in links.into_iter().rev() {
            let owner = self
                .call_in(
                    &parent.session,
                    "DOM.getFrameOwner",
                    json!({ "frameId": child.id }),
                )
                .await?["backendNodeId"]
                .as_i64()
                .ok_or_else(lost)?;
            let shown = self
                .call_in(
                    &parent.session,
                    "DOM.getBoxModel",
                    json!({ "backendNodeId": owner }),
                )
                .await?;
            // From the viewport of the parent's process.
            let content = &shown["model"]["content"];
            let (Some(x), Some(y)) = (content[0].as_f64(), content[1].as_f64()) else {
                return Err(lost());
            };
            way.above.push(Above {
                parent: parent.clone(),
                owner,
                at: way.at,
            });
            way.at = (way.root.0 + x, way.root.1 + y);
            if child.session != parent.session {
                let session = Arc::clone(&child.session);
                let engine = self.engine_in(&child.id, session).await?;
                let size = self
                    .read_at(&engine.session, engine.context, "[innerWidth, innerHeight]")
                    .await?;
                way.skewed |= !upright(content, &size);
                way.root = way.at;
            }
        }
        Ok(way)
    }

    /// An event of a frame kept apart, or of one coming or going.
    pub(super) fn heard_apart(self: &Arc<Self>, event: &Event) {
        let params = &event.params;
        match event.method.as_str() {
            "Target.attachedToTarget" => {
                let target = &params["targetInfo"];
                if target["type"] != "iframe" {
                    return;
                }
                if let (Some(frame), Some(session)) =
                    (target["targetId"].as_str(), params["sessionId"].as_str())
                {
                    self.frame_came(Apart {
                        frame: frame.to_owned(),
                        session: session.into(),
                        parent: event.session.as_str().into(),
                    });
                }
            }
            "Target.detachedFromTarget" => {
                if let Some(session) = params["sessionId"].as_str() {
                    self.frame_gone(session);
                }
            }
            "Page.frameNavigated" => self.document_changed(&params["frame"]["id"]),
            "Page.frameDetached" => self.document_changed(&params["frameId"]),
            "Page.fileChooserOpened" => self.chooser_opened(params),
            _ => {}
        }
    }

    /// Sets a new session up, and lets the frame load.
    fn frame_came(&self, apart: Apart) {
        let session = Arc::clone(&apart.session);
        self.browser.connection.join_events(&session, &self.session);
        {
            let mut frames = self.frames();
            frames.forget(&apart.frame);
            frames.apart.push(apart);
        }
        self.refs().end();
        for domain in [
            "Page.enable",
            "Network.enable",
            "Runtime.enable",
            "Log.enable",
        ] {
            self.tell_in(&session, domain, json!({}));
        }
        self.record_copies_apart(&session);
        self.keep_control_wheel_apart(&session);
        self.intercept_apart(&session);
        self.follow_apart(&session);
        if let Some(identity) = chrome::identity(&self.browser.product, &self.browser.user_agent) {
            self.tell_in(&session, "Emulation.setUserAgentOverride", identity);
        }
        if let Some(media) = super::tab::emulated_media(self.color_scheme()) {
            self.tell_in(&session, "Emulation.setEmulatedMedia", media);
        }
        self.tell_in(&session, "Runtime.runIfWaitingForDebugger", json!({}));
    }

    /// A frame is not apart any more, nor are the ones that were in it.
    fn frame_gone(&self, session: &str) {
        let gone = {
            let mut frames = self.frames();
            let mut gone: Vec<Apart> = Vec::new();
            frames.apart.retain(|apart| {
                let left = &*apart.session == session
                    || gone.iter().any(|above| above.session == apart.parent);
                if left {
                    gone.push(apart.clone());
                }
                !left
            });
            for apart in &gone {
                frames.drop_session(&apart.session);
            }
            gone
        };
        for apart in gone {
            // Nothing sent to it is answered any more.
            self.browser.connection.end_session(&apart.session);
            self.refs().end();
            self.close_chooser(Some(&apart.frame));
        }
    }

    /// The tab is closing: its sessions are not listened to any more.
    pub(super) fn forget_apart(&self) {
        for apart in self.frames_apart() {
            self.browser.connection.end_session(&apart.session);
        }
    }
}
