//! Log lines about requests that were turned away. Anybody can send those, so
//! one line for each would let a stranger push everything else out of the log.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap};
use talia_prims::Clock;

const MINUTE: Duration = Duration::from_secs(60);

/// Where a request came from, for a log line and nothing else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sender {
    /// The other end of the connection.
    address: Option<IpAddr>,
    /// Whom Cloudflare names, when a program on this machine, such as its
    /// tunnel, brought the request. That program could name anybody, and so
    /// could any other, so nothing is decided by it.
    said_to_be: Option<IpAddr>,
}

impl Sender {
    /// Whoever opened a connection and said nothing yet.
    #[must_use]
    pub fn at(peer: SocketAddr) -> Self {
        Self {
            address: Some(peer.ip().to_canonical()),
            said_to_be: None,
        }
    }

    #[must_use]
    pub fn of(headers: &HeaderMap, extensions: &Extensions) -> Self {
        let connected = extensions.get::<ConnectInfo<SocketAddr>>();
        let address = connected.map(|connected| connected.0.ip().to_canonical());
        let said_to_be = address
            .filter(IpAddr::is_loopback)
            // As an address, so that the log holds no text of a stranger's.
            .and_then(|_| headers.get("cf-connecting-ip")?.to_str().ok()?.parse().ok());
        Self {
            address,
            said_to_be,
        }
    }
}

/// What came for one reason since its last line.
struct Held {
    count: u64,
    last: Sender,
}

/// Writes a line for the first refusal of each reason and then at most one a
/// minute, with how many there were and where the last came from.
#[derive(Clone)]
pub struct Refusals {
    what: &'static str,
    held: Arc<Mutex<HashMap<&'static str, Held>>>,
}

impl Refusals {
    /// `what` is the text of every line.
    #[must_use]
    pub fn new(what: &'static str) -> Self {
        Self {
            what,
            held: Arc::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, HashMap<&'static str, Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, reason: &str, count: u64, from: Sender) {
        tracing::warn!(
            reason,
            count,
            address = from.address.map(tracing::field::display),
            cf_connecting_ip = from.said_to_be.map(tracing::field::display),
            "{}",
            self.what
        );
    }

    /// Notes one. Call it within a tokio runtime.
    pub fn note(&self, clock: &Arc<dyn Clock>, reason: &'static str, from: Sender) {
        {
            let mut held = self.held();
            if let Some(held) = held.get_mut(reason) {
                held.count += 1;
                held.last = from;
                return;
            }
            let none = Held {
                count: 0,
                last: from,
            };
            held.insert(reason, none);
        }
        self.write(reason, 1, from);
        let (this, clock) = (self.clone(), Arc::clone(clock));
        tokio::spawn(async move {
            loop {
                clock.sleep(MINUTE).await;
                let Some((count, last)) = this.take(reason) else {
                    return;
                };
                this.write(reason, count, last);
            }
        });
    }

    /// What came in the last minute. None ends it: the next is a first again.
    fn take(&self, reason: &'static str) -> Option<(u64, Sender)> {
        let mut all = self.held();
        let held = all.get_mut(reason)?;
        let count = std::mem::take(&mut held.count);
        if count == 0 {
            all.remove(reason);
            return None;
        }
        Some((count, held.last))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use talia_prims::ManualClock;

    use super::*;

    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Lines {
        fn take(&self) -> Vec<String> {
            let bytes = std::mem::take(&mut *self.0.lock().unwrap());
            let text = String::from_utf8(bytes).unwrap();
            text.lines().map(str::to_owned).collect()
        }
    }

    fn sender(peer: [u8; 4], named: &str) -> Sender {
        let mut extensions = Extensions::new();
        extensions.insert(ConnectInfo(SocketAddr::from((peer, 1))));
        let mut headers = HeaderMap::new();
        headers.insert("cf-connecting-ip", named.parse().unwrap());
        Sender::of(&headers, &extensions)
    }

    #[tokio::test]
    async fn a_flood_is_one_line_a_minute() {
        let lines = Lines::default();
        let written = lines.clone();
        let log = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(move || written.clone())
            .finish();
        let _log = tracing::subscriber::set_default(log);
        let manual = ManualClock::at(0);
        let clock: Arc<dyn Clock> = Arc::new(manual.clone());
        let refusals = Refusals::new("Turned away.");
        let near = sender([127, 0, 0, 1], "203.0.113.9");
        for _ in 0..5000 {
            refusals.note(&clock, "a bad code", near);
        }
        refusals.note(
            &clock,
            "a bad ticket",
            sender([192, 0, 2, 7], "203.0.113.9"),
        );
        let said = lines.take();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].contains(r#"reason="a bad code" count=1 address=127.0.0.1"#));
        assert!(said[0].contains("cf_connecting_ip=203.0.113.9"));
        // Only a program on this machine is asked whom it speaks for.
        assert!(said[1].contains("address=192.0.2.7"), "{said:?}");
        assert!(!said[1].contains("cf_connecting_ip"), "{said:?}");

        manual.advance(MINUTE).await;
        let said = lines.take();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("count=4999"), "{said:?}");
        // Quiet for a minute: the next one is told at once again.
        manual.advance(MINUTE * 2).await;
        assert_eq!(lines.take(), Vec::<String>::new());
        assert_eq!(manual.sleepers(), 0);
        refusals.note(&clock, "a bad code", near);
        assert!(lines.take()[0].contains("count=1 "));
    }

    #[test]
    fn a_name_that_is_no_address_is_left_out() {
        let from = sender([127, 0, 0, 1], "forged\tline");
        assert_eq!(from.said_to_be, None);
    }
}
