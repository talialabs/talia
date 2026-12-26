//! Talia Connect in the window. This is the one place that says whether somebody is signed in to
//! it, and as whom ([`App::connect_who`]), and that opens the sign-in ([`App::sign_in_to_connect`]).

use std::time::Duration;

use rune::Tx;
use talia_native_client::connect::{Account, Place, SignIn, Step};

use super::App;

/// How long the app that closes waits for a token that is being renewed: one that is cut off is a
/// lost sign-in.
const LAST_WRITE: Duration = Duration::from_secs(2);

/// Who is signed in, as the service names them. Either can be missing there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub user: Option<String>,
    /// For people to read.
    pub identity: Option<String>,
}

type Then = Box<dyn FnOnce(&mut App, bool, &mut Tx)>;

#[derive(Default)]
pub struct State {
    /// None in a picture, and where the variables of the service are wrong.
    account: Option<Account>,
    /// As of the last look.
    seen: Option<SignIn>,
    /// Somebody asked for the sign-in, which has not begun.
    wanted: bool,
    /// The page that was opened in the browser.
    opened: Option<String>,
    /// No browser opened: the person takes the address to one.
    pub(crate) unopened: bool,
    /// Who waits for the end of the sign-in.
    waits: Vec<Then>,
}

impl App {
    /// The account of this app, for the real app alone: a picture or a test has none, or its own
    /// ([`App::use_connect`]).
    pub(crate) fn open_connect(&mut self) {
        let Some(place) = Place::read(|name| std::env::var(name).ok()) else {
            return;
        };
        let waker = self.waker.clone();
        let wake = move || {
            if let Some(waker) = &waker {
                waker();
            }
        };
        // Without a thread for it there is no account, as in a picture.
        if let Ok(account) = Account::open(self.store.clone(), place, wake) {
            self.use_connect(account);
        }
    }

    pub fn use_connect(&mut self, account: Account) {
        self.connect.seen = Some(account.sign_in_state());
        self.connect.account = Some(account);
    }

    /// Whether somebody is signed in to Talia Connect in this app, and as whom. None also while the
    /// sign-in is read at the start.
    #[must_use]
    pub fn connect_who(&self) -> Option<Who> {
        match self.connect_sign_in()? {
            SignIn::In { user, identity } => Some(Who {
                user: user.clone(),
                identity: identity.clone(),
            }),
            _ => None,
        }
    }

    /// The same with what is under way and why nobody is, for what draws it. None where this app
    /// has no Talia Connect.
    pub(crate) fn connect_sign_in(&self) -> Option<&SignIn> {
        self.connect.seen.as_ref()
    }

    /// Opens the page for signing in to Talia Connect in the browser, unless somebody is signed in.
    /// `then` is called once, when that is over: with true when somebody is signed in, with false
    /// when it was given up or refused; why is in the row of the sign-in. Whoever asks while one is
    /// under way waits for that one.
    pub fn sign_in_to_connect(&mut self, then: impl FnOnce(&mut App, bool, &mut Tx) + 'static) {
        self.connect.wanted = true;
        self.connect.waits.push(Box::new(then));
    }

    pub fn cancel_connect_sign_in(&mut self) {
        self.connect.wanted = false;
        if let Some(account) = &self.connect.account {
            account.cancel();
        }
    }

    /// Signs out on this device: every machine of the account is gone from it.
    pub fn sign_out_of_connect(&mut self) {
        self.connect.wanted = false;
        if let Some(account) = &self.connect.account {
            account.sign_out();
        }
    }

    pub(super) fn connect_tick(&mut self, tx: &mut Tx) -> bool {
        let connect = &mut self.connect;
        let mut now = connect.account.as_ref().map(Account::sign_in_state);
        if let (true, Some(account), Some(SignIn::Out { .. })) =
            (connect.wanted, &connect.account, &now)
        {
            // This thread opens the page, below: the browser is asked for by the window.
            account.sign_in(|_| true);
            now = Some(account.sign_in_state());
        }
        if !matches!(now, Some(SignIn::Loading)) {
            connect.wanted = false;
        }
        if let Some(SignIn::Under(Step::Browser { address, .. })) = &now
            && connect.opened.as_ref() != Some(address)
        {
            connect.opened = Some(address.clone());
            connect.unopened = false;
            let asked = tx.open_url_redacted_then(address, |app: &mut App, opened, _| {
                app.connect.unopened = opened.is_err();
            });
            connect.unopened = asked.is_err();
        }
        let changed = connect.seen != now;
        connect.seen = now;
        let done = match &connect.seen {
            Some(SignIn::Loading | SignIn::Under(_)) => None,
            Some(SignIn::In { .. }) => Some(true),
            Some(SignIn::Out { .. }) | None => Some(false),
        };
        if let Some(signed_in) = done {
            connect.opened = None;
            for then in std::mem::take(&mut connect.waits) {
                then(self, signed_in, tx);
            }
        }
        changed
    }

    /// The app closes.
    pub(super) fn leave_connect(&mut self) {
        if let Some(account) = self.connect.account.take() {
            // What it could not write is asked for again by a sign-in: nothing can be done here.
            let _ = account.finish(LAST_WRITE);
        }
    }
}
