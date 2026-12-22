//! The colours of the clients that look at a thread
//! (`ThreadViewers.watchPreviewTheme`), which `html_preview` draws with once it
//! takes screenshots. Nothing is stored: a client's colours count while it is
//! subscribed, and of several the one that subscribed last.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Registry, RpcError, RpcRequest, RpcSink, Streaming};

type Watching = HashMap<String, Vec<(u64, Value)>>;

#[derive(Default)]
struct State {
    watching: Watching,
    last: u64,
}

/// What [`watch`](PreviewThemes::watch) holds while a client is subscribed.
pub struct Viewer {
    themes: PreviewThemes,
    thread_id: String,
    at: u64,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let mut state = self.themes.state();
        if let Some(viewers) = state.watching.get_mut(&self.thread_id) {
            viewers.retain(|(at, _)| *at != self.at);
            if viewers.is_empty() {
                state.watching.remove(&self.thread_id);
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct PreviewThemes(Arc<Mutex<State>>);

impl PreviewThemes {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts `theme` (a `HtmlPreviewTheme`) for the thread until the answer is
    /// dropped.
    #[must_use]
    pub fn watch(&self, thread_id: &str, theme: Value) -> Viewer {
        let mut state = self.state();
        state.last += 1;
        let at = state.last;
        let viewers = state.watching.entry(thread_id.to_owned()).or_default();
        viewers.push((at, theme));
        Viewer {
            themes: self.clone(),
            thread_id: thread_id.to_owned(),
            at,
        }
    }

    /// The theme of who came last among those looking at the thread.
    #[must_use]
    pub fn theme(&self, thread_id: &str) -> Option<Value> {
        let state = self.state();
        let (_, theme) = state.watching.get(thread_id)?.last()?;
        Some(theme.clone())
    }
}

/// `subscribeHtmlPreviewTheme`: says `true` once and then stays open.
struct Subscribe(PreviewThemes);

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let (Some(thread_id), Some(theme)) = (
            request.payload.get("threadId").and_then(Value::as_str),
            request.payload.get("theme"),
        ) else {
            return Err(RpcError::Die("Invalid theme subscription".to_owned()));
        };
        let _viewer = self.0.watch(thread_id, theme.clone());
        sink.send(vec![json!(true)]).await?;
        request.cancelled.cancelled().await;
        Ok(())
    }
}

pub(crate) fn register(app: &mut Registry) {
    let themes = PreviewThemes::default();
    app.stream("subscribeHtmlPreviewTheme", Subscribe(themes.clone()));
    app.provides::<PreviewThemes>(Arc::new(themes));
}

#[cfg(test)]
mod tests {
    use talia_app::{Feature, assemble};
    use tokio::sync::mpsc;

    use super::*;

    struct Themes;

    impl Feature for Themes {
        fn name(&self) -> &'static str {
            "themes"
        }

        fn register(&self, app: &mut Registry) {
            register(app);
        }
    }

    #[test]
    fn the_last_of_those_looking_decides_and_leaving_gives_the_others_back() {
        let themes = PreviewThemes::default();
        let light = json!({ "appearance": "light", "colors": {} });
        let dark = json!({ "appearance": "dark", "colors": { "--background": "#000000" } });
        let first = themes.watch("thread-1", light.clone());
        let second = themes.watch("thread-1", dark.clone());
        assert_eq!(themes.theme("thread-1"), Some(dark.clone()));
        assert_eq!(themes.theme("thread-2"), None);
        drop(second);
        assert_eq!(themes.theme("thread-1"), Some(light.clone()));
        let third = themes.watch("thread-1", dark.clone());
        // The one in the middle leaves; who came after it still decides.
        drop(first);
        assert_eq!(themes.theme("thread-1"), Some(dark));
        drop(third);
        assert_eq!(themes.theme("thread-1"), None);
        assert!(themes.state().watching.is_empty());
    }

    struct Chunks(mpsc::UnboundedSender<Vec<Value>>);

    #[async_trait]
    impl RpcSink for Chunks {
        async fn send(&mut self, items: Vec<Value>) -> Result<(), talia_app::SinkClosed> {
            self.0.send(items).map_err(|_| talia_app::SinkClosed)
        }
    }

    #[tokio::test]
    async fn a_subscription_says_true_and_counts_until_it_ends() {
        let app = assemble(&[&Themes]).unwrap();
        let theme = json!({ "appearance": "dark", "colors": {} });
        let request = RpcRequest::local(
            "subscribeHtmlPreviewTheme",
            json!({ "threadId": "thread-1", "theme": theme }),
        );
        let cancelled = request.cancelled.clone();
        let (sender, mut chunks) = mpsc::unbounded_channel();
        let mut sink = Chunks(sender);
        let subscription = app.rpc.stream(request, &mut sink);
        let looks = async {
            assert_eq!(chunks.recv().await, Some(vec![json!(true)]));
            cancelled.cancel();
        };
        let (done, ()) = tokio::join!(subscription, looks);
        done.unwrap();
        assert!(chunks.try_recv().is_err());
    }
}
