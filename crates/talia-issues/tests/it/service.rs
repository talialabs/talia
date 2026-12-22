//! What the service keeps to itself: a read of an issue is shared and held for
//! half a minute, a write or a `refresh` forgets it, and a project whose
//! identity is not known yet is looked up.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_contracts_rpc::{IssueCommentAudience, IssueDetailInput, IssueReactionContent};
use talia_issues::{
    At, Capabilities, Changes, IssueDetail, IssueService, IssueTracker, ListQuery, NewIssue, Page,
    Scope, TrackerError,
};
use talia_prims::ManualClock;
use tokio::sync::Notify;

use crate::projects::Projects;

#[derive(Default)]
struct Counting {
    reads: AtomicUsize,
    /// A read waits for this while it is set up to.
    held: Option<Arc<Notify>>,
    failing: bool,
}

#[async_trait]
impl IssueTracker for Counting {
    fn kind(&self) -> &'static str {
        "github"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            comment: true,
            ..Capabilities::default()
        }
    }
    async fn viewer(&self, _: &str, _: &str) -> Result<String, TrackerError> {
        unreachable!()
    }
    async fn list(&self, _: ListQuery<'_>) -> Result<Page, TrackerError> {
        unreachable!()
    }
    async fn issue(&self, _: At<'_>) -> Result<IssueDetail, TrackerError> {
        let read = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(held) = &self.held {
            held.notified().await;
        }
        if self.failing {
            return Err(TrackerError::failed("not now"));
        }
        let mut rest = Map::new();
        rest.insert("read".into(), json!(read));
        Ok(IssueDetail {
            summary: Map::new(),
            rest,
        })
    }
    async fn comments(&self, _: At<'_>, _: &str) -> Result<Value, TrackerError> {
        unreachable!()
    }
    async fn templates(&self, _: Scope<'_>) -> Result<Value, TrackerError> {
        unreachable!()
    }
    async fn candidates(&self, _: Scope<'_>, _: Option<&str>) -> Result<Value, TrackerError> {
        unreachable!()
    }
    async fn create(&self, _: NewIssue<'_>) -> Result<Value, TrackerError> {
        unreachable!()
    }
    async fn comment(
        &self,
        _: At<'_>,
        _: &str,
        _: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        // A failed write may have changed something all the same.
        Err(TrackerError::failed("unsure"))
    }
    async fn update(&self, _: At<'_>, _: Changes<'_>) -> Result<(), TrackerError> {
        unreachable!()
    }
    async fn set_state(&self, _: At<'_>, _: &str) -> Result<(), TrackerError> {
        unreachable!()
    }
    async fn react(
        &self,
        _: At<'_>,
        _: Option<&str>,
        _: IssueReactionContent,
        _: bool,
    ) -> Result<(), TrackerError> {
        unreachable!()
    }
}

/// One project, whose identity only a lookup knows.
fn projects() -> Projects {
    let shell = json!({
        "id": "app",
        "title": "app",
        "workspaceRoot": "/work/app",
        "defaultModelSelection": null,
        "scripts": [],
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
    });
    let identity = json!({
        "canonicalKey": "github.com/acme/app",
        "locator": {
            "source": "git-remote",
            "remoteName": "origin",
            "remoteUrl": "https://github.com/Acme/App.git",
        },
        "provider": "github",
        "owner": "Acme",
        "name": "App",
        "displayName": "Acme/App",
    });
    Projects {
        listed: vec![serde_json::from_value(shell).unwrap()],
        looked_up: vec![(
            "/work/app".to_owned(),
            serde_json::from_value(identity).unwrap(),
        )],
    }
}

fn service(tracker: &Arc<Counting>, clock: &ManualClock) -> IssueService {
    let tracker: Arc<dyn IssueTracker> = tracker.clone();
    IssueService::new(Arc::new(projects()), vec![tracker], Arc::new(clock.clone()))
}

fn issue(refresh: bool) -> IssueDetailInput {
    let input = json!({
        "projectId": "app", "tracker": "github", "scope": "Acme/App", "key": "7",
        "refresh": refresh,
    });
    serde_json::from_value(input).unwrap()
}

async fn read(service: &IssueService, refresh: bool) -> Value {
    service.detail(issue(refresh)).await.unwrap()["read"].clone()
}

#[tokio::test]
async fn an_issue_is_read_once_in_half_a_minute_unless_asked_again() {
    let tracker = Arc::new(Counting::default());
    let clock = ManualClock::at(0);
    let service = service(&tracker, &clock);
    assert_eq!(read(&service, false).await, 1);
    clock.advance(Duration::from_millis(29_999)).await;
    assert_eq!(read(&service, false).await, 1);
    clock.advance(Duration::from_millis(1)).await;
    assert_eq!(read(&service, false).await, 2);
    assert_eq!(read(&service, true).await, 3);
    assert_eq!(read(&service, false).await, 3);
}

#[tokio::test]
async fn a_write_that_fails_still_has_the_next_read_look_again() {
    let tracker = Arc::new(Counting::default());
    let clock = ManualClock::at(0);
    let service = service(&tracker, &clock);
    assert_eq!(read(&service, false).await, 1);
    let comment = json!({
        "projectId": "app", "tracker": "github", "scope": "Acme/App", "key": "7", "body": "hi",
    });
    let failed = service
        .comment(serde_json::from_value(comment).unwrap())
        .await;
    assert!(failed.is_err());
    assert_eq!(read(&service, false).await, 2);
}

#[tokio::test]
async fn those_who_ask_together_share_one_read() {
    let held = Arc::new(Notify::new());
    let tracker = Arc::new(Counting {
        held: Some(held.clone()),
        ..Counting::default()
    });
    let clock = ManualClock::at(0);
    let service = service(&tracker, &clock);
    let release = async {
        // Both are waiting once neither can go on.
        tokio::task::yield_now().await;
        held.notify_waiters();
        held.notify_one();
    };
    let (first, second, ()) = tokio::join!(read(&service, false), read(&service, false), release);
    assert_eq!((first, second), (json!(1), json!(1)));
}

#[tokio::test]
async fn a_read_that_failed_is_not_kept() {
    let tracker = Arc::new(Counting {
        failing: true,
        ..Counting::default()
    });
    let clock = ManualClock::at(0);
    let service = service(&tracker, &clock);
    assert!(service.detail(issue(false)).await.is_err());
    assert!(service.detail(issue(false)).await.is_err());
    assert_eq!(tracker.reads.load(Ordering::SeqCst), 2);
}
