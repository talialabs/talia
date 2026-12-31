//! Whether the internet answers this computer, as far as the app's own connections show it. Nothing
//! is asked for this: [`crate::transport`] tells what came of the connections that the app makes
//! anyway.
//!
//! A machine of the person that is silent may be off, and two of them may be too: they never show
//! that there is no internet. Only a `Witness` does, and one alone may be out itself. So it is
//! gone when every witness is silent, and nothing on the internet answered since. An answer counts
//! from anywhere.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::time::Instant;
use url::Url;

/// Where something answered this lately, others that do not are at fault themselves.
const ANSWERED: Duration = Duration::from_secs(30);
/// What did not answer longer ago says nothing of now. The list of releases is asked every ten
/// minutes and may take half of one to fail: so the words stay the same through a long outage.
const COUNTS: Duration = Duration::from_secs(11 * 60);
/// A connection that was given up sooner says nothing: it may have been needed no longer.
const PATIENT: Duration = Duration::from_secs(5);

/// A service on the internet that is not the person's own, and that has nothing to do with the
/// other one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Witness {
    /// Talia's own Talia Connect, with its sign-in.
    Connect,
    /// The list of releases.
    Releases,
}

/// All of them have to be silent.
const WITNESSES: [Witness; 2] = [Witness::Connect, Witness::Releases];

type Tells = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Known {
    /// Who did not answer, and when that was last seen. Empty after an answer.
    silent: HashMap<Witness, Instant>,
    answered: Option<Instant>,
    /// How often an answer came after all witnesses were silent, however long before.
    returns: u64,
    /// Counts the networks: what began on one says nothing of the next.
    network: u64,
    tells: Option<Tells>,
}

impl Known {
    /// For how long it still counts as gone.
    fn gone_for(&self, now: Instant) -> Option<Duration> {
        let mut left = COUNTS;
        for witness in &WITNESSES {
            let ago = now.saturating_duration_since(*self.silent.get(witness)?);
            left = left.min(COUNTS.checked_sub(ago)?);
        }
        (!left.is_zero()).then_some(left)
    }
}

/// What is known of it. A clone is the same one.
#[derive(Clone, Default)]
pub struct Internet(Arc<Mutex<Known>>);

impl Internet {
    /// What the connections of this program show.
    #[must_use]
    pub fn of_this_program() -> Self {
        static SHARED: OnceLock<Internet> = OnceLock::new();
        SHARED.get_or_init(Self::default).clone()
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nothing on it answers. For how long that is said, if nothing more is heard.
    #[must_use]
    pub fn gone_for(&self) -> Option<Duration> {
        self.known().gone_for(Instant::now())
    }

    /// How often it came back: something answered after nobody did. Also where [`Internet::gone_for`]
    /// has run out: what is no longer said may still have been so.
    #[must_use]
    pub fn returns(&self) -> u64 {
        self.known().returns
    }

    /// `tells` is called when whether it is gone is changed by what is heard, and when it comes back.
    pub fn on_change(&self, tells: Tells) {
        self.known().tells = Some(tells);
    }

    /// Counts the networks: another number is another one, or the same after a sleep.
    pub(crate) fn network(&self) -> u64 {
        self.known().network
    }

    /// This computer is on another network, or on none, or it slept.
    pub fn new_network(&self) {
        let tells = {
            let mut known = self.known();
            let was = known.gone_for(Instant::now()).is_some();
            known.silent.clear();
            known.answered = None;
            known.network += 1;
            { known.tells.clone() }.filter(|_| was)
        };
        if let Some(tells) = tells {
            tells();
        }
    }

    /// Something at `address` answered.
    pub fn answered(&self, address: &Url) {
        if crate::network::public(address.as_str()) {
            self.hears(None, Instant::now(), None);
        }
    }

    /// For a scene: nobody answers.
    #[doc(hidden)]
    pub fn lose(&self) {
        for witness in WITNESSES {
            self.hears(Some(witness), Instant::now(), None);
        }
    }

    /// For a test: the list of releases did not answer.
    #[cfg(test)]
    pub(crate) fn silent_releases(&self) {
        self.hears(Some(Witness::Releases), Instant::now(), None);
    }

    /// For a test: the silences are so old that they are no longer said.
    #[doc(hidden)]
    pub fn runs_out(&self) {
        for at in self.known().silent.values_mut() {
            *at = at.checked_sub(COUNTS).unwrap_or(*at);
        }
    }

    /// Something answered, or this witness did not.
    fn hears(&self, silent: Option<Witness>, now: Instant, network: Option<u64>) {
        let tells = {
            let mut known = self.known();
            if network.is_some_and(|network| network != known.network) {
                return;
            }
            let was = known.gone_for(now).is_some();
            let mut is_back = false;
            if let Some(witness) = silent {
                let since = known.answered.map(|at| now.saturating_duration_since(at));
                if since.is_none_or(|since| since >= ANSWERED) {
                    known.silent.insert(witness, now);
                }
            } else {
                is_back = WITNESSES.iter().all(|one| known.silent.contains_key(one));
                known.silent.clear();
                known.answered = Some(now);
                known.returns += u64::from(is_back);
            }
            let is = known.gone_for(now).is_some();
            { known.tells.clone() }.filter(|_| is_back || is != was)
        };
        if let Some(tells) = tells {
            tells();
        }
    }

    /// A connection to `address` begins. Without a `witness` only an answer says something.
    pub(crate) fn tries(&self, address: &Url, witness: Option<Witness>) -> Try {
        Try {
            internet: self.clone(),
            waits: crate::network::public(address.as_str()),
            witness,
            network: self.known().network,
            began: Instant::now(),
        }
    }
}

/// A connection that is being made.
pub(crate) struct Try {
    internet: Internet,
    /// Not told yet. Never for an address of this computer, a network at home or a VPN, nor for one
    /// without encryption, where the page of a hotel's network answers in the server's name. Whoever
    /// takes the call counts, before any certificate: a hotel's gateway that does so for every
    /// address passes for the internet, and then nothing is claimed.
    waits: bool,
    witness: Option<Witness>,
    network: u64,
    began: Instant,
}

impl Try {
    /// Whether anything `answered`, with a no as well. None: what came of it says nothing of the
    /// internet.
    pub(crate) fn ends(mut self, answered: Option<bool>) {
        if let Some(answered) = answered {
            self.tells(answered);
        }
        self.waits = false;
    }

    fn tells(&self, answered: bool) {
        let silent = self.witness.filter(|_| !answered);
        if self.waits && (answered || silent.is_some()) {
            self.internet
                .hears(silent, Instant::now(), Some(self.network));
        }
    }
}

/// Whoever waited for it gave up.
impl Drop for Try {
    fn drop(&mut self) {
        if self.began.elapsed() >= PATIENT {
            self.tells(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Witness::{Connect, Releases};
    use super::*;

    fn url(address: &str) -> Url {
        Url::parse(address).expect("an address")
    }

    const SERVICE: &str = "https://service.example.com";
    const LIST: &str = "https://list.example.org";
    const MACHINES: [&str; 2] = ["https://workshop.example.net", "https://tower.example.de"];

    impl Internet {
        fn is_gone(&self) -> bool {
            self.gone_for().is_some()
        }

        fn silent(&self, address: &str, witness: Option<Witness>) {
            self.tries(&url(address), witness).ends(Some(false));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn it_is_gone_when_both_witnesses_are_silent_and_back_with_the_first_answer() {
        let internet = Internet::default();
        internet.silent(SERVICE, Some(Connect));
        internet.silent(SERVICE, Some(Connect));
        assert!(!internet.is_gone(), "it may be out itself");
        internet.silent(LIST, Some(Releases));
        assert!(internet.is_gone());
        assert_eq!(internet.returns(), 0);
        // From a machine as well.
        internet.tries(&url(MACHINES[0]), None).ends(Some(true));
        assert!(!internet.is_gone());
        internet.answered(&url(SERVICE));
        assert_eq!(internet.returns(), 1);
        // The internet answered just now.
        tokio::time::advance(ANSWERED / 2).await;
        internet.lose();
        assert!(!internet.is_gone());
        tokio::time::advance(ANSWERED / 2).await;
        internet.lose();
        assert!(internet.is_gone());
    }

    #[test]
    fn machines_that_are_off_never_show_that_there_is_no_internet() {
        let internet = Internet::default();
        for machine in MACHINES {
            internet.silent(machine, None);
        }
        assert!(!internet.is_gone(), "both are off");
        internet.silent(SERVICE, Some(Connect));
        assert!(!internet.is_gone(), "and Talia Connect is out");
        // A picture in a thread whose server is dead.
        internet.silent("https://pictures.example.info", None);
        assert!(!internet.is_gone());
    }

    #[tokio::test(start_paused = true)]
    async fn it_runs_out_by_itself_and_an_answer_after_that_is_a_return() {
        let internet = Internet::default();
        internet.silent(LIST, Some(Releases));
        tokio::time::advance(COUNTS / 2).await;
        internet.silent(SERVICE, Some(Connect));
        assert_eq!(internet.gone_for(), Some(COUNTS / 2));
        tokio::time::advance(COUNTS / 2).await;
        assert!(!internet.is_gone(), "the first may be back since");
        assert_eq!(internet.returns(), 0);
        let told = Arc::new(Mutex::new(0));
        let count = Arc::clone(&told);
        internet.on_change(Arc::new(move || *count.lock().expect("a count") += 1));
        internet.answered(&url(SERVICE));
        assert_eq!(internet.returns(), 1);
        internet.answered(&url(SERVICE));
        assert_eq!(internet.returns(), 1);
        assert_eq!(*told.lock().expect("a count"), 1);
    }

    /// The list is asked every ten minutes and fails late, Talia Connect more often.
    #[tokio::test(start_paused = true)]
    async fn it_stays_gone_through_a_long_outage() {
        let internet = Internet::default();
        internet.lose();
        for _ in 0..6 {
            for _ in 0..2 {
                tokio::time::advance(Duration::from_secs(5 * 60 + 15)).await;
                assert!(internet.is_gone());
                internet.silent(SERVICE, Some(Connect));
            }
            internet.silent(LIST, Some(Releases));
        }
    }

    #[test]
    fn what_is_near_says_nothing_of_the_internet() {
        let internet = Internet::default();
        internet.lose();
        for near in [
            "https://192.168.1.20:3773",
            "https://workshop.local",
            "https://workshop.lan",
            "https://workshop.home.arpa",
            "http://127.0.0.1:3773",
            "https://box.tail1.ts.net",
            "http://plain.example.net",
        ] {
            internet.answered(&url(near));
            internet.tries(&url(near), None).ends(Some(true));
            assert!(internet.is_gone(), "{near} needs no internet");
        }
        let internet = Internet::default();
        for witness in WITNESSES {
            internet.silent("https://127.0.0.1:1", Some(witness));
        }
        assert!(!internet.is_gone(), "a test's own service");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_hangs_is_a_silence_and_one_of_another_network_is_none() {
        let internet = Internet::default();
        let begin = || WITNESSES.map(|one| internet.tries(&url(SERVICE), Some(one)));
        let tries = begin();
        tokio::time::advance(PATIENT / 2).await;
        drop(tries);
        assert!(!internet.is_gone(), "nobody waited for it");
        let tries = begin();
        tokio::time::advance(PATIENT).await;
        internet.new_network();
        drop(tries);
        assert!(!internet.is_gone(), "it was on the network of before");
        let tries = begin();
        tokio::time::advance(PATIENT).await;
        drop(tries);
        assert!(internet.is_gone());
        internet.new_network();
        assert!(!internet.is_gone());
        // A refusal of this app's own says nothing, however long it took.
        let tries = begin();
        tokio::time::advance(PATIENT).await;
        for one in tries {
            one.ends(None);
        }
        assert!(!internet.is_gone());
    }

    #[test]
    fn whoever_shows_it_is_told_of_each_change_once() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let internet = Internet::default();
        let told = Arc::new(AtomicU32::new(0));
        let count = Arc::clone(&told);
        internet.on_change(Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        }));
        internet.lose();
        internet.lose();
        assert_eq!(told.load(Ordering::Relaxed), 1);
        internet.answered(&url(SERVICE));
        internet.answered(&url(SERVICE));
        assert_eq!(told.load(Ordering::Relaxed), 2);
    }
}
