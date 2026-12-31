//! Whether the internet answers this computer, as far as the app's own connections show it. Nothing
//! is asked for this: [`crate::transport`] tells what came of the connections that the app makes
//! anyway, to the machines, Talia Connect and the list of releases.
//!
//! It is gone when two places at least that have nothing to do with each other do not answer, and
//! none did for a while. One that is silent may be at fault itself: that says nothing of the rest.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::time::Instant;
use url::{Host, Url};

/// Where a place answered this lately, others that do not are at fault themselves.
const ANSWERED: Duration = Duration::from_secs(30);
/// What did not answer longer ago says nothing of now.
const COUNTS: Duration = Duration::from_secs(10 * 60);
/// A connection that was given up sooner says nothing: it may have been needed no longer.
const PATIENT: Duration = Duration::from_secs(5);

/// How many places have to be silent.
const PLACES: usize = 2;

type Tells = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Known {
    /// The places that did not answer, and when they were last tried.
    silent: HashMap<String, Instant>,
    answered: Option<Instant>,
    gone: bool,
    /// Counts the networks: what began on one says nothing of the next.
    network: u64,
    tells: Option<Tells>,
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

    /// Nothing on it answers.
    #[must_use]
    pub fn is_gone(&self) -> bool {
        self.known().gone
    }

    /// `tells` is called when [`Internet::is_gone`] has changed by itself.
    pub fn on_change(&self, tells: Tells) {
        self.known().tells = Some(tells);
    }

    /// This computer is on another network, or on none.
    pub fn new_network(&self) {
        let mut known = self.known();
        known.silent.clear();
        known.answered = None;
        known.gone = false;
        known.network += 1;
    }

    /// Something at `address` answered.
    pub fn answered(&self, address: &Url, now: Instant) {
        if place(address).is_some() {
            self.hears(None, now, None);
        }
    }

    /// Nothing at `address` did.
    pub fn silent(&self, address: &Url, now: Instant) {
        if let Some(place) = place(address) {
            self.hears(Some(place), now, None);
        }
    }

    /// For a scene: two invented places did not answer.
    #[doc(hidden)]
    pub fn lose(&self) {
        for place in ["example.com", "example.net"] {
            self.hears(Some(place.to_owned()), Instant::now(), None);
        }
    }

    fn hears(&self, silent: Option<String>, now: Instant, network: Option<u64>) {
        let tells = {
            let mut known = self.known();
            if network.is_some_and(|network| network != known.network) {
                return;
            }
            let was = known.gone;
            if let Some(place) = silent {
                known.silent.insert(place, now);
                known.silent.retain(|_, at| now - *at < COUNTS);
                let lately = { known.answered }.is_some_and(|at| now - at < ANSWERED);
                known.gone |= !lately && known.silent.len() >= PLACES;
            } else {
                known.silent.clear();
                known.answered = Some(now);
                known.gone = false;
            }
            { known.tells.clone() }.filter(|_| known.gone != was)
        };
        if let Some(tells) = tells {
            tells();
        }
    }

    /// A connection to `address` begins.
    pub(crate) fn tries(&self, address: &Url) -> Try {
        Try {
            internet: self.clone(),
            place: place(address),
            network: self.known().network,
            began: Instant::now(),
        }
    }
}

/// A connection that is being made.
pub(crate) struct Try {
    internet: Internet,
    /// None: it says nothing, or has been told.
    place: Option<String>,
    network: u64,
    began: Instant,
}

impl Try {
    /// Whether it `answered`. None: what came of it says nothing of the internet.
    pub(crate) fn ends(mut self, answered: Option<bool>) {
        let place = self.place.take();
        if let Some((place, answered)) = place.zip(answered) {
            let silent = (!answered).then_some(place);
            self.internet
                .hears(silent, Instant::now(), Some(self.network));
        }
    }
}

/// Whoever waited for it gave up.
impl Drop for Try {
    fn drop(&mut self) {
        let now = Instant::now();
        if let Some(place) = { self.place.take() }.filter(|_| now - self.began >= PATIENT) {
            self.internet.hears(Some(place), now, Some(self.network));
        }
    }
}

/// Whose server it is, for an address on the internet. Two names of one domain are one place: they
/// mostly fail together. None for an address of this computer, a network at home or a VPN, and for
/// one without encryption, where the page of a hotel's network answers in the server's name.
fn place(address: &Url) -> Option<String> {
    if !crate::network::public(address.as_str()) {
        return None;
    }
    match address.host()? {
        Host::Domain(name) => {
            let name = name.trim_end_matches('.');
            let mut dots = name.rmatch_indices('.').skip(1);
            Some(
                dots.next()
                    .map_or(name, |(at, _)| &name[at + 1..])
                    .to_owned(),
            )
        }
        number => Some(number.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(address: &str) -> Url {
        Url::parse(address).expect("an address")
    }

    const SERVICE: &str = "https://service.example.com";
    const MACHINE: &str = "https://workshop.example.net";

    #[test]
    fn it_is_gone_when_two_places_are_silent_and_back_with_the_first_answer() {
        let (internet, now) = (Internet::default(), Instant::now());
        internet.silent(&url(SERVICE), now);
        internet.silent(&url("https://other.example.com"), now);
        assert!(!internet.is_gone(), "one place");
        internet.silent(&url(MACHINE), now);
        assert!(internet.is_gone());
        // Another failure changes nothing, an answer does.
        internet.silent(&url(SERVICE), now + ANSWERED);
        assert!(internet.is_gone());
        internet.answered(&url(MACHINE), now + ANSWERED);
        assert!(!internet.is_gone());
    }

    #[test]
    fn an_answer_a_moment_ago_and_a_silence_long_ago_count() {
        let (internet, now) = (Internet::default(), Instant::now());
        internet.answered(&url("https://releases.example.org"), now);
        for place in [SERVICE, MACHINE] {
            internet.silent(&url(place), now + ANSWERED / 2);
        }
        assert!(!internet.is_gone(), "the internet answered just now");
        internet.silent(&url(SERVICE), now + ANSWERED);
        assert!(internet.is_gone());

        let internet = Internet::default();
        internet.silent(&url(SERVICE), now);
        internet.silent(&url(MACHINE), now + COUNTS);
        assert!(!internet.is_gone(), "the first may be back since");
    }

    #[test]
    fn what_is_near_says_nothing_of_the_internet() {
        let (internet, now) = (Internet::default(), Instant::now());
        for near in [
            "https://192.168.1.20:3773",
            "https://workshop.local",
            "http://127.0.0.1:3773",
            "https://box.tail1.ts.net",
            "http://plain.example.net",
        ] {
            internet.silent(&url(near), now);
        }
        assert!(!internet.is_gone());
        for place in [SERVICE, MACHINE] {
            internet.silent(&url(place), now);
        }
        internet.answered(&url("https://192.168.1.20:3773"), now);
        assert!(internet.is_gone(), "a machine at home needs no internet");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_hangs_is_a_silence_and_one_of_another_network_is_none() {
        let internet = Internet::default();
        let begin = || [SERVICE, MACHINE].map(|place| internet.tries(&url(place)));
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
        // A refusal of this app's own says nothing.
        for one in begin() {
            one.ends(None);
        }
        assert!(!internet.is_gone());
        for one in begin() {
            one.ends(Some(false));
        }
        assert!(internet.is_gone());
    }

    #[test]
    fn whoever_shows_it_is_told_of_each_change_once() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let (internet, now) = (Internet::default(), Instant::now());
        let told = Arc::new(AtomicU32::new(0));
        let count = Arc::clone(&told);
        internet.on_change(Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        }));
        for place in [SERVICE, MACHINE, SERVICE] {
            internet.silent(&url(place), now);
        }
        assert_eq!(told.load(Ordering::Relaxed), 1);
        internet.answered(&url(SERVICE), now);
        internet.answered(&url(SERVICE), now);
        assert_eq!(told.load(Ordering::Relaxed), 2);
    }
}
