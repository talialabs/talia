//! The thread of a workflow's coordinator: its first message is the script, shown as the
//! workflow's plan (`WorkflowOpeningBlock`). The agents it runs are on the thread above, which is
//! followed for as long as such a thread is shown.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::thread::{Item, Kind, ThreadFold};
use talia_native_client::wire::ThreadItem;
use talia_native_client::workflows::tool::{self, Workflow};
use talia_native_client::{Follow, News};

use crate::app::Main;

/// Of one pane.
#[derive(Default)]
pub struct State {
    /// The stream of the thread above, and which thread that is.
    following: Option<(u64, String)>,
    fold: Option<ThreadFold>,
    /// The workflow this thread coordinates, as the thread above tells it.
    workflow: Option<Arc<Workflow>>,
    /// All of the script is shown.
    full: bool,
    /// The thread this was about, so that another one starts folded.
    of: Option<String>,
}

/// What the opening block says besides the script.
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    /// None until the thread above has been read.
    pub workflow: Option<Arc<Workflow>>,
    pub full: bool,
}

impl Main {
    /// The first message of the open thread, if it is a workflow's script, and the thread the
    /// workflow runs under.
    fn script_message(&self) -> Option<(&str, &str)> {
        let parent = self.thread_row()?.runs_under.as_deref()?;
        let first =
            (self.thread()?.items.iter()).find(|item| matches!(item.kind, Kind::User { .. }))?;
        let Kind::User { text, script, .. } = &first.kind else {
            return None;
        };
        (script.unwrap_or_else(|| tool::is_script(text))).then_some((&first.id, parent))
    }

    /// Follows the thread above while the open one opens with a workflow's script.
    pub(crate) fn follow_opening(&mut self) {
        let shown = self.thread_id().map(str::to_owned);
        if self.opening.of != shown {
            self.opening.of = shown;
            self.opening.full = false;
        }
        let parent = self.script_message().map(|(_, parent)| parent.to_owned());
        let followed = { self.opening.following.as_ref() }.map(|(_, parent)| parent.clone());
        if parent != followed {
            if let Some((number, _)) = self.opening.following.take() {
                self.unfollow(number);
            }
            self.opening.fold = None;
            self.opening.workflow = None;
            if let Some(parent) = parent {
                self.follow_parent(parent);
            }
        }
        self.find_coordinator();
    }

    fn follow_parent(&mut self, parent: String) {
        self.opening.fold = Some(ThreadFold::new(parent.as_str()));
        let payload = json!({
            "threadId": parent, "requestCompletionMarker": true, "acceptTextDeltas": true,
        });
        let follow = Follow::retrying("orchestration.subscribeThread", payload);
        let of = parent.clone();
        let number = self.follow(follow, move |main, news| main.parent_news(&of, news));
        self.opening.following = Some((number, parent));
    }

    fn parent_news(&mut self, parent: &str, news: News) {
        let followed = self.opening.following.as_ref();
        if !followed.is_some_and(|(_, one)| one == parent) {
            return;
        }
        match news {
            News::Again => self.opening.fold = Some(ThreadFold::new(parent)),
            News::Values(values) => {
                let fold = self.opening.fold.as_mut();
                if !fold.is_some_and(|fold| apply(fold, values)) {
                    // Something is missing: ask again from the start.
                    if let Some((number, _)) = self.opening.following.take() {
                        self.unfollow(number);
                    }
                }
            }
            // The block stands without the agents.
            News::Ended(_) => {}
        }
        self.refold();
    }

    /// Takes the workflow this thread coordinates from what is read of the thread above. What
    /// was known stays while the stream is asked again.
    fn find_coordinator(&mut self) {
        let Some(view) = self.opening.fold.as_ref().map(ThreadFold::view) else {
            return;
        };
        if !view.loaded {
            return;
        }
        let shown = self.thread_id();
        self.opening.workflow = (view.workflows.iter())
            .find(|workflow| workflow.child_thread.as_deref() == shown)
            .cloned();
    }

    /// What the thread above says of this one's workflow. Scenes give their own.
    pub fn set_opening_workflow(&mut self, subagent: &Value) {
        self.opening.workflow = Workflow::read(subagent).map(Arc::new);
        self.refold();
    }

    /// The block that stands in place of this message, if it is the script.
    pub(crate) fn opening_of(&self, item: &Item) -> Option<Opening> {
        let (first, _) = self.script_message()?;
        (first == item.id).then(|| Opening {
            workflow: self.opening.workflow.clone(),
            full: self.opening.full,
        })
    }

    /// An agent of the open thread's own workflow counts its time.
    pub(super) fn opening_counts(&self) -> bool {
        (self.opening.workflow.as_ref()).is_some_and(|workflow| !workflow.state.is_over())
    }

    /// "Show full script" and "Show less".
    pub fn toggle_opening_script(&mut self) {
        self.opening.full = !self.opening.full;
        self.refold();
    }
}

/// False when the stream has a gap that a new one mends.
fn apply(fold: &mut ThreadFold, values: Vec<Value>) -> bool {
    for value in values {
        let applied = serde_json::from_value::<ThreadItem>(value)
            .ok()
            .is_some_and(|item| fold.apply(item).is_ok());
        if !applied && fold.sequence().is_some() {
            return false;
        }
    }
    true
}
