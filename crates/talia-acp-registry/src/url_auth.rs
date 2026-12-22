//! Pages an agent asks a person to open before it goes on
//! (`requestUrlAuthentication` and its neighbours in
//! `AcpRegistryRuntimeCoordinator.ts`). One request stands per instance, in its
//! entry of the provider list, for ten minutes; the person continues it with
//! `server.acceptAcpRegistryUrlAuth`.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::js::Object;
use talia_acp::runtime::Runtime;
use talia_contracts::DateTimeUtc;
use talia_prims::Clock;
use tokio::sync::oneshot;

use crate::configuration::{bounded, opaque, web_url};

const TTL: Duration = Duration::from_secs(10 * 60);

/// A page that can be shown.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Page {
    id: String,
    url: String,
    message: String,
}

impl Page {
    /// The page of an elicitation in a session talia opened for itself
    /// (`probe.ts`): an id that is not usable as it is declines.
    pub(crate) fn of_test(params: &Object) -> Option<Self> {
        let (url, id, message) = Self::fields(params)?;
        let id = opaque(id, 128)?.to_owned();
        Some(Self {
            id,
            url: web_url(url)?,
            message: bounded(message, 1_024),
        })
    }

    /// The page of an elicitation in a thread's session (`onUrlElicitation` in
    /// `adapter.ts`), which cuts a long id.
    pub(crate) fn of_thread(params: &Object) -> Option<Self> {
        let (url, id, message) = Self::fields(params)?;
        let id = bounded(id, 256);
        (!id.is_empty()).then_some(())?;
        Some(Self {
            id,
            url: web_url(url)?,
            message: bounded(message, 1_024),
        })
    }

    fn fields(params: &Object) -> Option<(&str, &str, &str)> {
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        (text("mode") == Some("url")).then_some(())?;
        Some((
            text("url")?,
            text("elicitationId")?,
            text("message").unwrap_or(""),
        ))
    }
}

struct Pending {
    serial: u64,
    id: String,
    action: Value,
    expires: i64,
    /// Gone once it has been answered.
    consent: Option<oneshot::Sender<bool>>,
}

#[derive(Default)]
struct State {
    serial: u64,
    pending: HashMap<String, Pending>,
}

pub(crate) struct UrlAuth {
    state: Mutex<State>,
    /// Tells that the request of an instance is another.
    changed: Box<dyn Fn(&str) + Send + Sync>,
}

/// Takes its request out of the list when nobody waits for it any more.
struct Standing {
    all: Arc<UrlAuth>,
    instance: String,
    serial: u64,
}

impl Drop for Standing {
    fn drop(&mut self) {
        let mine = {
            let mut state = self.all.state();
            let mine = state
                .pending
                .get(&self.instance)
                .is_some_and(|it| it.serial == self.serial);
            if mine {
                state.pending.remove(&self.instance);
            }
            mine
        };
        if mine {
            (self.all.changed)(&self.instance);
        }
    }
}

fn iso(millis: i64) -> String {
    DateTimeUtc::from_epoch_millis(millis)
        .unwrap_or_default()
        .to_string()
}

impl UrlAuth {
    pub(crate) fn new(changed: impl Fn(&str) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            changed: Box::new(changed),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the entry of an instance shows (`auth.action`).
    pub(crate) fn action(&self, instance: &str) -> Option<Value> {
        let state = self.state();
        state.pending.get(instance).map(|it| it.action.clone())
    }

    /// Asks the person. The request is in the list at once; the answer is
    /// whether they continued before ten minutes passed or another request of
    /// the instance took its place. Dropping the answer takes the request back.
    pub(crate) fn ask(
        self: &Arc<Self>,
        instance: &str,
        page: Page,
        clock: &dyn Clock,
    ) -> impl Future<Output = bool> + Send + 'static + use<> {
        let (consent, continued) = oneshot::channel();
        let now = clock.now_millis();
        let expires = now.saturating_add(TTL.as_millis() as i64);
        let action = json!({
            "elicitationId": page.id,
            "url": page.url,
            "message": page.message,
            "createdAt": iso(now),
            "expiresAt": iso(expires),
        });
        let serial = {
            let mut state = self.state();
            state.serial += 1;
            let pending = Pending {
                serial: state.serial,
                id: page.id,
                action,
                expires,
                consent: Some(consent),
            };
            // The one before hears no: its sender is dropped.
            state.pending.insert(instance.to_owned(), pending);
            state.serial
        };
        (self.changed)(instance);
        let standing = Standing {
            all: Arc::clone(self),
            instance: instance.to_owned(),
            serial,
        };
        let expired = clock.sleep(TTL);
        async move {
            let _standing = standing;
            tokio::select! {
                answer = continued => answer.unwrap_or(false),
                () = expired => false,
            }
        }
    }

    /// The person continued. False: the request is not the one that stands, or
    /// no longer.
    pub(crate) fn accept(&self, instance: &str, id: &str, now: i64) -> bool {
        let (consent, in_time) = {
            let mut state = self.state();
            let Some(pending) = state.pending.get_mut(instance).filter(|it| it.id == id) else {
                return false;
            };
            (pending.consent.take(), now < pending.expires)
        };
        consent.is_some_and(|consent| consent.send(in_time).is_ok() && in_time)
    }

    /// Answers an elicitation of a session talia opened for itself: a page
    /// waits for the person, anything else is declined.
    pub(crate) fn answer(
        self: &Arc<Self>,
        instance: &str,
        clock: &dyn Clock,
        runtime: &Arc<Runtime>,
        id: Value,
        params: &Object,
    ) {
        let Some(page) = Page::of_test(params) else {
            runtime.respond(id, Ok(json!({"action": "decline"})));
            return;
        };
        let asked = self.ask(instance, page, clock);
        let ended = runtime.until_gone();
        // Held weakly: a session that is given up takes its agent with it.
        let runtime = Arc::downgrade(runtime);
        tokio::spawn(async move {
            let accepted = tokio::select! {
                () = ended => return,
                accepted = asked => accepted,
            };
            if let Some(runtime) = runtime.upgrade() {
                let action = if accepted { "accept" } else { "decline" };
                runtime.respond(id, Ok(json!({"action": action})));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use talia_prims::ManualClock;

    use super::*;

    fn page(id: &str) -> Page {
        Page {
            id: id.to_owned(),
            url: "https://example.test/".to_owned(),
            message: "Sign in".to_owned(),
        }
    }

    fn listed() -> (Arc<UrlAuth>, Arc<Mutex<u32>>) {
        let told = Arc::new(Mutex::new(0));
        let counted = Arc::clone(&told);
        let auth = UrlAuth::new(move |_| *counted.lock().unwrap() += 1);
        (auth, told)
    }

    #[tokio::test]
    async fn a_person_continues_the_request_that_stands() {
        let clock = ManualClock::default();
        let (auth, told) = listed();
        let first = auth.ask("one", page("a"), &clock);
        let second = auth.ask("one", page("b"), &clock);
        assert!(!first.await, "the second took its place");
        assert_eq!(auth.action("one").unwrap()["elicitationId"], "b");
        let now = clock.now_millis();
        assert!(!auth.accept("one", "a", now));
        assert!(!auth.accept("two", "b", now));
        assert!(auth.accept("one", "b", now));
        assert!(!auth.accept("one", "b", now), "only once");
        assert!(second.await);
        assert!(auth.action("one").is_none());
        // Two requests and the end of the second.
        assert_eq!(*told.lock().unwrap(), 3);
    }

    #[tokio::test]
    async fn a_request_ends_after_ten_minutes_or_when_nobody_waits() {
        let clock = ManualClock::default();
        let (auth, _) = listed();
        let asked = auth.ask("one", page("a"), &clock);
        let late = clock.now_millis() + 600_000;
        assert!(!auth.accept("one", "a", late), "too late");
        assert!(!asked.await);

        let asked = auth.ask("one", page("a"), &clock);
        clock.advance(TTL).await;
        assert!(!asked.await);
        assert!(auth.action("one").is_none());

        drop(auth.ask("one", page("a"), &clock));
        assert!(auth.action("one").is_none());
    }

    #[test]
    fn a_page_is_a_web_address_with_an_id() {
        let params = |id: &str, url: &str| {
            let value = json!({"mode": "url", "url": url, "elicitationId": id});
            value.as_object().unwrap().clone()
        };
        let good = "https://example.test/a";
        assert!(Page::of_test(&params("a", good)).is_some());
        assert!(Page::of_test(&params(" a", good)).is_none());
        assert_eq!(Page::of_thread(&params(" a", good)).unwrap().id, "a");
        assert!(Page::of_thread(&params("  ", good)).is_none());
        assert!(Page::of_test(&params("a", "file:///etc")).is_none());
        let form = json!({"mode": "form", "url": good, "elicitationId": "a"});
        assert!(Page::of_test(form.as_object().unwrap()).is_none());
    }
}
