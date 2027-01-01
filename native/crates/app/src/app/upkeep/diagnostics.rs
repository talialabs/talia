//! The page Diagnostics: what is asked of the server while it is open, signalling a process, and
//! the addresses telemetry is sent to.

use std::collections::HashSet;

use rune::{TextEdit, WakeKey};
use serde_json::{Value, json};
use talia_native_client::attached::Source;
use talia_native_client::settings;
use talia_native_client::time::Millis;
use talia_native_client::upkeep::diagnostics::Query;
use talia_native_client::upkeep::diagnostics::{
    self as figures, OldHistory, Processes, Traces, not_signaled,
};
use talia_native_client::upkeep::export::{self, Checked, Signal};
use talia_native_client::upkeep::telemetry::{self, History, Identity, Snapshot};
use talia_native_client::upkeep::{self};
use talia_native_client::usage::SESSION;
use talia_native_client::{Call, Follow, News};

use super::super::Main;
use super::super::notices::Notice;
use super::super::settings::Page;
use super::DOUBLE_CLICK;

/// The histories are asked again this often while the page is open.
const AGAIN: Millis = 5_000;
/// The key of the wake for it.
pub(crate) const WAKE: WakeKey = WakeKey::new(75);
const DEFAULT_WINDOW: u64 = 15 * 60_000;

/// What the session may do here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    pub read: bool,
    pub maintain: bool,
    pub operate: bool,
}

impl Access {
    #[must_use]
    pub fn read_from(session: &Value) -> Self {
        Self {
            read: upkeep::grants(session, "diagnostics:read", "orchestration:read"),
            maintain: upkeep::grants(session, "environment:maintain", "orchestration:operate"),
            operate: upkeep::grants(session, "orchestration:operate", "orchestration:operate"),
        }
    }
}

/// Which table a signal was pressed in: the two say different things when it fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    Processes,
    Tree,
}

/// The question before a signal.
#[derive(Clone, Debug)]
pub struct Asking {
    pub identity: Identity,
    /// `SIGINT` or `SIGKILL`.
    pub signal: &'static str,
    pub name: String,
    from: From,
    /// When the question was first drawn.
    shown: Option<f64>,
}

/// One address field of the export.
#[derive(Default)]
struct Address {
    text: TextEdit,
    typed: bool,
    /// The last check, of which address.
    check: Option<(String, Checked)>,
}

#[derive(Default)]
pub struct State {
    /// What the session may do; none while it is asked. An error if it could not be.
    access: Option<Result<Access, ()>>,
    pub processes: Query<Processes>,
    pub traces: Query<Traces>,
    pub older: Query<OldHistory>,
    pub history: Query<History>,
    live: Option<u64>,
    pub snapshot: Option<Snapshot>,
    pub live_error: Option<String>,
    window: Option<u64>,
    older_window: Option<u64>,
    /// When the histories are next asked.
    due: Option<Millis>,
    folded: HashSet<u32>,
    folded_tree: HashSet<Identity>,
    signalling: HashSet<Identity>,
    asking: Option<Asking>,
    pub retrying: bool,
    /// Texts that are shown whole.
    expanded: HashSet<String>,
    addresses: [Address; 3],
    pub saving: bool,
    /// What the form last said.
    pub saved: Option<&'static str>,
}

impl Main {
    #[must_use]
    pub fn diagnostics(&self) -> &State {
        &self.upkeep.diagnostics
    }

    #[must_use]
    pub fn diagnostics_access(&self) -> Option<Result<Access, ()>> {
        self.upkeep.diagnostics.access
    }

    /// Called when a page of the settings is opened or left.
    pub(super) fn sync_diagnostics(&mut self) {
        let shown = self.own_settings_page() == Some(Page::Diagnostics);
        let was = self.upkeep.diagnostics.access.is_some() || self.upkeep.diagnostics.due.is_some();
        if !shown {
            if let Some(number) = self.upkeep.diagnostics.live.take() {
                self.unfollow(number);
            }
            self.upkeep.diagnostics = State::default();
            return;
        }
        if was {
            return;
        }
        // Set so that opening the page a second time does not ask twice.
        self.upkeep.diagnostics.due = Some(Millis::MAX);
        self.get_file(
            Source::Own(SESSION.to_owned()),
            |_| None,
            |main, file| {
                if main.own_settings_page() != Some(Page::Diagnostics) {
                    return;
                }
                let session = file
                    .ok()
                    .and_then(|file| serde_json::from_slice(&file.bytes).ok());
                match session {
                    Some(session) => {
                        // The export is saved with the settings.
                        main.upkeep.may_run = upkeep::may_run(&session);
                        main.set_diagnostics_access(&session);
                    }
                    None => main.upkeep.diagnostics.access = Some(Err(())),
                }
            },
        );
    }

    /// What the session may do; then the page is filled. Scenes and tests say it without a server.
    pub fn set_diagnostics_access(&mut self, session: &Value) {
        let access = Access::read_from(session);
        self.upkeep.diagnostics.access = Some(Ok(access));
        if !access.read {
            return;
        }
        self.ask_processes();
        self.ask_traces();
        self.ask_history();
        self.follow_telemetry();
        self.check_addresses();
    }

    /// "Refresh" of the resource monitor: the stream is asked anew.
    pub fn refresh_telemetry(&mut self) {
        let Some(number) = self.upkeep.diagnostics.live.take() else {
            return;
        };
        self.unfollow(number);
        self.follow_telemetry();
    }

    fn follow_telemetry(&mut self) {
        let follow = Follow::always(telemetry::SUBSCRIBE, json!({}));
        let number = self.follow(follow, |main, news| match news {
            News::Again => main.upkeep.diagnostics.live_error = None,
            News::Values(values) => {
                if let Some(value) = values.last() {
                    main.set_telemetry(value);
                }
            }
            News::Ended(refusal) => {
                main.upkeep.diagnostics.live_error = refusal.map(|refusal| refusal.text);
                main.ask_older_if_wanted();
            }
        });
        self.upkeep.diagnostics.live = Some(number);
    }

    /// One reading of the resource monitor.
    pub fn set_telemetry(&mut self, value: &Value) {
        match serde_json::from_value::<Snapshot>(value.clone()) {
            Ok(snapshot) => {
                self.upkeep.diagnostics.snapshot = Some(snapshot);
                self.upkeep.diagnostics.live_error = None;
                self.ask_older_if_wanted();
            }
            Err(error) => self.upkeep.diagnostics.live_error = Some(error.to_string()),
        }
    }

    pub fn ask_processes(&mut self) {
        let number = self.upkeep.diagnostics.processes.start();
        let call = Call::read(figures::PROCESSES, json!({}));
        self.call(call, move |main, answer| {
            let answer = answer.map_err(|refusal| refusal.text);
            main.upkeep.diagnostics.processes.answer(number, answer);
        });
    }

    pub fn ask_traces(&mut self) {
        let number = self.upkeep.diagnostics.traces.start();
        let call = Call::read(figures::TRACES, json!({}));
        self.call(call, move |main, answer| {
            let answer = answer.map_err(|refusal| refusal.text);
            main.upkeep.diagnostics.traces.answer(number, answer);
        });
    }

    /// The native monitor's history.
    pub fn ask_history(&mut self) {
        let window = self.history_window();
        let number = self.upkeep.diagnostics.history.start();
        let call = Call::read(
            telemetry::HISTORY,
            figures::window(&figures::WINDOWS, window),
        );
        self.call(call, move |main, answer| {
            let answer = answer.map_err(|refusal| refusal.text);
            main.upkeep.diagnostics.history.answer(number, answer);
        });
    }

    /// The older monitor's history, which is shown when the native one is not there.
    pub fn ask_older(&mut self) {
        let window = self.older_window();
        let number = self.upkeep.diagnostics.older.start();
        let call = Call::read(
            figures::PROCESS_HISTORY,
            figures::window(&figures::OLD_WINDOWS, window),
        );
        self.call(call, move |main, answer| {
            let answer = answer.map_err(|refusal| refusal.text);
            main.upkeep.diagnostics.older.answer(number, answer);
        });
    }

    /// Whether the older history stands on the page.
    #[must_use]
    pub fn older_shown(&self) -> bool {
        let snapshot = self.upkeep.diagnostics.snapshot.as_ref();
        !snapshot.is_some_and(Snapshot::has_timeline)
    }

    fn ask_older_if_wanted(&mut self) {
        let older = &self.upkeep.diagnostics.older;
        if self.older_shown() && !older.pending && older.data.is_none() && older.error.is_none() {
            self.ask_older();
        }
    }

    /// Asks the histories again when it is time, and says when that is next.
    pub(crate) fn diagnostics_tick(&mut self, now: Millis) -> Option<Millis> {
        let due = self
            .upkeep
            .diagnostics
            .due
            .filter(|_| !self.threads.closed)?;
        self.upkeep.diagnostics.live?;
        if due == Millis::MAX {
            self.upkeep.diagnostics.due = Some(now + AGAIN);
        } else if due <= now {
            self.upkeep.diagnostics.due = Some(now + AGAIN);
            if !self.upkeep.diagnostics.history.pending {
                self.ask_history();
            }
            if self.older_shown() && !self.upkeep.diagnostics.older.pending {
                self.ask_older();
            }
        }
        self.upkeep.diagnostics.due
    }

    #[must_use]
    pub fn history_window(&self) -> u64 {
        self.upkeep.diagnostics.window.unwrap_or(DEFAULT_WINDOW)
    }

    #[must_use]
    pub fn older_window(&self) -> u64 {
        self.upkeep
            .diagnostics
            .older_window
            .unwrap_or(DEFAULT_WINDOW)
    }

    pub fn set_history_window(&mut self, window: u64) {
        if window != self.history_window() {
            self.upkeep.diagnostics.window = Some(window);
            self.upkeep.diagnostics.history.data = None;
            self.ask_history();
        }
    }

    pub fn set_older_window(&mut self, window: u64) {
        if window != self.older_window() {
            self.upkeep.diagnostics.older_window = Some(window);
            self.upkeep.diagnostics.older.data = None;
            self.ask_older();
        }
    }

    /// Scenes and tests give these without a server.
    pub fn set_diagnostics_answers(&mut self, processes: Value, traces: Value, history: Value) {
        let state = &mut self.upkeep.diagnostics;
        let number = state.processes.start();
        state.processes.answer(number, Ok(processes));
        let number = state.traces.start();
        state.traces.answer(number, Ok(traces));
        let number = state.history.start();
        state.history.answer(number, Ok(history));
    }

    pub fn set_older_history(&mut self, history: Value) {
        let number = self.upkeep.diagnostics.older.start();
        self.upkeep.diagnostics.older.answer(number, Ok(history));
    }

    #[must_use]
    pub fn process_folded(&self, pid: u32) -> bool {
        self.upkeep.diagnostics.folded.contains(&pid)
    }

    pub fn fold_process(&mut self, pid: u32) {
        let folded = &mut self.upkeep.diagnostics.folded;
        if !folded.remove(&pid) {
            folded.insert(pid);
        }
    }

    #[must_use]
    pub fn folded_tree(&self) -> &HashSet<Identity> {
        &self.upkeep.diagnostics.folded_tree
    }

    pub fn fold_tree(&mut self, identity: Identity) {
        let folded = &mut self.upkeep.diagnostics.folded_tree;
        if !folded.remove(&identity) {
            folded.insert(identity);
        }
    }

    #[must_use]
    pub fn text_shown_whole(&self, key: &str) -> bool {
        self.upkeep.diagnostics.expanded.contains(key)
    }

    pub fn show_text_whole(&mut self, key: &str) {
        let expanded = &mut self.upkeep.diagnostics.expanded;
        if !expanded.remove(key) {
            expanded.insert(key.to_owned());
        }
    }

    /// Whether a signal can be sent to it.
    #[must_use]
    pub fn may_signal(&self, identity: Identity) -> bool {
        matches!(self.diagnostics_access(), Some(Ok(access)) if access.maintain)
            && !self.upkeep.diagnostics.signalling.contains(&identity)
    }

    #[must_use]
    pub fn asking_signal(&self) -> Option<&Asking> {
        self.upkeep.diagnostics.asking.as_ref()
    }

    /// A signal was pressed: it is asked first, by name.
    pub fn ask_signal(
        &mut self,
        identity: Identity,
        signal: &'static str,
        name: String,
        from: From,
    ) {
        if self.may_signal(identity) {
            self.upkeep.diagnostics.asking = Some(Asking {
                identity,
                signal,
                name,
                from,
                shown: None,
            });
        }
    }

    pub fn signal_question_shown(&mut self, clock: f64) {
        if let Some(asking) = &mut self.upkeep.diagnostics.asking {
            asking.shown.get_or_insert(clock);
        }
    }

    pub fn send_no_signal(&mut self) {
        self.upkeep.diagnostics.asking = None;
    }

    /// Whether the question has stood for the time of a double click: before that nothing agrees to
    /// it, a key neither.
    #[must_use]
    pub fn signal_question_read(&self, clock: f64, double_click: f64) -> bool {
        let shown = { self.upkeep.diagnostics.asking.as_ref() }.and_then(|asking| asking.shown);
        shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
    }

    /// The question's button, pressed at `clock`.
    pub fn confirm_signal(&mut self, clock: f64, double_click: f64) {
        if !self.signal_question_read(clock, double_click) {
            return;
        }
        let Some(asking) = self.upkeep.diagnostics.asking.take() else {
            return;
        };
        if !self.may_signal(asking.identity) {
            return;
        }
        let Asking {
            identity,
            signal,
            from,
            ..
        } = asking;
        self.upkeep.diagnostics.signalling.insert(identity);
        let payload = figures::signal(identity.pid, identity.start_time_ms, signal);
        let call = Call::change(figures::SIGNAL, payload);
        self.call(call, move |main, answer| {
            main.upkeep.diagnostics.signalling.remove(&identity);
            main.signalled(identity.pid, signal, from, answer.map_err(|one| one.text));
        });
    }

    fn signalled(&mut self, pid: u32, signal: &str, from: From, answer: Result<Value, String>) {
        let title = format!("Could not send {signal}");
        let answer = match answer {
            Ok(answer) => answer,
            Err(why) => {
                self.notify(Notice::error(title).text(why));
                return;
            }
        };
        match not_signaled(&answer) {
            None => {}
            Some(message) => {
                if from == From::Processes && figures::already_exited(message.as_deref()) {
                    let words = "The process is not a child of the server. It might already \
                                 have exited.";
                    self.notify(Notice::info("Process already exited").text(words));
                } else {
                    let why = message.unwrap_or_else(|| match from {
                        From::Processes => format!("Failed to send {signal}."),
                        From::Tree => format!("Failed to send {signal} to process {pid}."),
                    });
                    self.notify(Notice::error(title).text(why));
                }
            }
        }
        if self.own_settings_page() == Some(Page::Diagnostics) {
            self.ask_processes();
        }
    }

    /// Starts a resource monitor that has failed again.
    pub fn retry_monitor(&mut self) {
        let allowed = matches!(
            self.diagnostics_access(),
            Some(Ok(access)) if access.maintain && access.read
        );
        if !allowed || self.upkeep.diagnostics.retrying {
            return;
        }
        self.upkeep.diagnostics.retrying = true;
        let call = Call::change(telemetry::RETRY, json!({}));
        self.call(call, |main, answer| {
            main.upkeep.diagnostics.retrying = false;
            match answer {
                Ok(result) => {
                    if main.upkeep.diagnostics.live.is_some() {
                        main.set_telemetry(&result["snapshot"]);
                        main.ask_history();
                    }
                }
                Err(refusal) => {
                    let title = "Could not restart resource monitor";
                    main.notify(Notice::error(title).text(refusal.text));
                }
            }
        });
    }

    /// The folder of the server's logs, when it has said where.
    #[must_use]
    pub fn logs_folder(&self) -> Option<&str> {
        self.server_config().value()["observability"]["logsDirectoryPath"]
            .as_str()
            .filter(|path| !path.is_empty())
    }

    #[must_use]
    pub fn may_open_logs(&self) -> bool {
        matches!(self.diagnostics_access(), Some(Ok(access)) if access.operate)
            && self.logs_folder().is_some()
            && self.preferred_editor().is_some()
    }

    pub fn open_logs_folder(&mut self) {
        if !self.may_open_logs() {
            return;
        }
        if let Some(folder) = self.logs_folder().map(str::to_owned) {
            self.open_path(&folder, None, "Unable to open logs folder.");
        }
    }

    // Where telemetry is sent.

    fn saved_address(&self, signal: Signal) -> &str {
        let settings = self.server_config().settings();
        settings["observability"][signal.key()]
            .as_str()
            .unwrap_or("")
    }

    /// The address that is in force: what overrides the settings, else what stands in the field.
    #[must_use]
    pub fn export_url(&self, signal: Signal) -> String {
        export::overridden(self.server_config().value(), signal).map_or_else(
            || self.export_field(signal).text.trim().to_owned(),
            |one| one.url,
        )
    }

    #[must_use]
    pub fn export_field(&self, signal: Signal) -> &TextEdit {
        &self.upkeep.diagnostics.addresses[signal as usize].text
    }

    pub fn export_field_mut(&mut self, signal: Signal) -> &mut TextEdit {
        &mut self.upkeep.diagnostics.addresses[signal as usize].text
    }

    pub fn export_typed(&mut self, signal: Signal) {
        let saved = self.saved_address(signal).to_owned();
        let address = &mut self.upkeep.diagnostics.addresses[signal as usize];
        address.typed = address.text.text.trim() != saved;
        self.upkeep.diagnostics.saved = None;
    }

    /// Puts the saved addresses into every field nobody has changed.
    pub(super) fn fill_export(&mut self) {
        for signal in Signal::ALL {
            let saved = self.saved_address(signal).to_owned();
            let address = &mut self.upkeep.diagnostics.addresses[signal as usize];
            if !address.typed && address.text.text != saved {
                address.text.replace_text(saved);
            }
        }
    }

    #[must_use]
    pub fn export_changed(&self) -> bool {
        self.upkeep
            .diagnostics
            .addresses
            .iter()
            .any(|one| one.typed)
    }

    #[must_use]
    pub fn may_save_export(&self) -> bool {
        self.upkeep.may_run && !self.upkeep.diagnostics.saving
    }

    #[must_use]
    pub fn may_check_export(&self) -> bool {
        let capabilities = &self.server_config().value()["environment"]["capabilities"];
        self.upkeep.may_run && capabilities["otlpEndpointCheck"] == true
    }

    /// The last check of the address that is in force.
    #[must_use]
    pub fn export_check(&self, signal: Signal) -> Option<&Checked> {
        let url = self.export_url(signal);
        let check = &self.upkeep.diagnostics.addresses[signal as usize].check;
        check
            .as_ref()
            .filter(|(of, _)| *of == url)
            .map(|(_, checked)| checked)
    }

    pub fn check_address(&mut self, signal: Signal) {
        let url = self.export_url(signal);
        if !self.may_check_export()
            || !export::is_http(&url)
            || self.export_check(signal) == Some(&Checked::Asking)
        {
            return;
        }
        let at = signal as usize;
        self.upkeep.diagnostics.addresses[at].check = Some((url.clone(), Checked::Asking));
        let call = Call::read(export::CHECK, export::check_payload(signal, &url));
        self.call(call, move |main, answer| {
            let check = &mut main.upkeep.diagnostics.addresses[at].check;
            if check.as_ref() != Some(&(url.clone(), Checked::Asking)) {
                return;
            }
            let answered = answer.ok().and_then(|value| Checked::read(&value));
            *check = answered.map(|answered| (url, answered));
        });
    }

    /// Asks every address that is in force, once the session is known.
    fn check_addresses(&mut self) {
        self.fill_export();
        for signal in Signal::ALL {
            if self.export_check(signal).is_none() {
                self.check_address(signal);
            }
        }
    }

    /// "Cancel": what was typed goes.
    pub fn discard_export(&mut self) {
        for address in &mut self.upkeep.diagnostics.addresses {
            address.typed = false;
        }
        self.upkeep.diagnostics.saved = None;
        self.check_addresses();
    }

    pub fn save_export(&mut self) {
        if !self.may_save_export() || !self.export_changed() {
            return;
        }
        let changed: serde_json::Map<String, Value> = Signal::ALL
            .into_iter()
            .filter(|signal| self.upkeep.diagnostics.addresses[*signal as usize].typed)
            .map(|signal| {
                let url = self.export_field(signal).text.trim();
                (signal.key().to_owned(), url.into())
            })
            .collect();
        self.upkeep.diagnostics.saving = true;
        self.upkeep.diagnostics.saved = None;
        let payload = settings::patch("observability", Value::Object(changed));
        self.save_settings(payload, |main, refused| {
            if main.own_settings_page() != Some(Page::Diagnostics) {
                return;
            }
            main.upkeep.diagnostics.saving = false;
            match refused {
                None => {
                    for address in &mut main.upkeep.diagnostics.addresses {
                        address.typed = false;
                    }
                    main.upkeep.diagnostics.saved = Some("Saved. Restart the server to apply.");
                    main.fill_export();
                }
                Some(refusal) => {
                    let notice = Notice::error(super::not_saved(refusal));
                    main.notify(notice.text(refusal.text.clone()));
                }
            }
        });
    }
}
