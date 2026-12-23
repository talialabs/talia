//! Tells the server that it is looked at, and at what. See `talia_native_client::activity`.

use rune::{Tx, WakeKey};
use talia_native_client::Call;
use talia_native_client::activity::{Presence, RECENT, REPORT, Reporter, report};
use talia_native_client::client::new_id;
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;

use super::{App, Main, Server};

/// The next report that is due without anything happening.
const SAY_AGAIN: WakeKey = WakeKey::new(4);

#[derive(Default)]
pub struct State {
    reporter: Reporter,
    /// What this device calls itself; read from the store once.
    client: Option<String>,
    /// The last input seen, and when it was seen.
    input: Option<std::time::Instant>,
    used: Option<Millis>,
    /// An answer to a report came with the news just taken. It draws nothing.
    pub(super) answered: bool,
    /// How many reports the server took.
    pub taken: u64,
    /// What a scene or a test would have sent: its requests are compared one by one, and these
    /// would be between them.
    pub said: Vec<serde_json::Value>,
}

impl State {
    /// Whether the app was in use lately; a start counts as use.
    fn recent(&mut self, input: Option<std::time::Instant>, now: Millis) -> bool {
        if input != self.input || self.used.is_none() {
            self.input = input;
            self.used = Some(now);
        }
        self.used.is_some_and(|used| now - used <= RECENT)
    }
}

impl Main {
    fn report_activity(&mut self, visible: bool, now: Millis) {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.activity.reporter.disconnected();
            return;
        }
        let presence = Presence {
            visible,
            focused: visible && self.viewing(),
            recent: self.activity.recent(rune::last_input(), now),
            folder: self.status_folder().map(str::to_owned),
        };
        let Some(client) = self.activity.client.clone() else {
            return;
        };
        let Some(said) = self.activity.reporter.due(presence, now) else {
            return;
        };
        let payload = report(&client, &said, now);
        if matches!(self.server, Server::Scripted(_)) {
            self.activity.said.push(payload);
            return;
        }
        // No press of a person: it may arrive twice.
        let call = Call::change(REPORT, payload).repeatable();
        self.call(call, move |main, answer| {
            main.activity.answered = true;
            match answer {
                Ok(_) => main.activity.taken += 1,
                Err(_) => main.activity.reporter.failed(now),
            }
        });
    }
}

/// Run with every poll.
pub fn tick(app: &mut App, now: Millis, tx: &mut Tx) {
    let store = &app.store;
    let super::Screen::Main(main) = &mut app.screen else {
        return;
    };
    if main.activity.client.is_none() {
        // Without a place to keep it, it is another one at the next start.
        let kept = store.activity_client(|| new_id("client"));
        main.activity.client = Some(kept.unwrap_or_else(|_| new_id("client")));
    }
    main.report_activity(tx.window_visible(), now);
    if let Some(due) = main.activity.reporter.next_due() {
        tx.wake_at_unix_key(SAY_AGAIN, due);
    }
}
