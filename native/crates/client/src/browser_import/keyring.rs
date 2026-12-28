//! The password of a Chromium in the keyring of a Linux desktop: the Secret Service, asked over the
//! session bus as upstream's helper asks it through libsecret (`native/browser-secret/main.c`).
//!
//! The answer is enciphered, unless the keyring cannot do that: the same as libsecret.

use std::collections::HashMap;
use std::time::Duration;

use rune_dbus::{Connection, DecodeBody, EncodeBody, Error, MatchRule, ObjectPath, Value};

use super::{Reason, Secret};

pub(super) mod session;

use session::{ALGORITHM, Half, Key};

const NAME: &str = "org.freedesktop.secrets";
const PATH: &str = "/org/freedesktop/secrets";
const SERVICE: &str = "org.freedesktop.Secret.Service";
const ITEM: &str = "org.freedesktop.Secret.Item";
const PROMPT: &str = "org.freedesktop.Secret.Prompt";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// For an answer that needs no person.
const CALL: Duration = Duration::from_secs(25);
/// Some keyrings ask before they hand out one password, inside of this call.
const HAND_OUT: Duration = Duration::from_secs(300);
/// How often it is looked whether the keyring that asks is still there.
const LOOK: Duration = Duration::from_secs(2);
/// No question is needed.
const NO_PROMPT: &str = "/";

pub(super) fn secret(application: &str) -> Result<Secret, Reason> {
    let bus = Connection::session().map_err(refusal)?;
    ask(&bus, application)
}

/// The exit codes of upstream's helper.
#[expect(clippy::needless_pass_by_value, reason = "for map_err")]
fn refusal(error: Error) -> Reason {
    match error.error_name() {
        Some(
            "org.freedesktop.DBus.Error.AccessDenied" | "org.freedesktop.Secret.Error.IsLocked",
        ) => Reason::NeedsKeychainApproval,
        _ => Reason::KeychainUnavailable,
    }
}

struct Service<'a> {
    bus: &'a Connection,
    /// The one program that has the name, so that no other one answers in between.
    owner: String,
}

impl Service<'_> {
    fn call<A: EncodeBody, R: DecodeBody>(
        &self,
        path: &str,
        interface: &str,
        member: &str,
        args: &A,
    ) -> Result<R, Reason> {
        self.bus
            .call(Some(&self.owner), path, Some(interface), member, args, CALL)
            .map_err(refusal)
    }

    /// Opens the keyring with its own question, for as long as the person takes.
    fn unlock(&self, item: &ObjectPath) -> Result<(), Reason> {
        let (_, prompt): (Vec<ObjectPath>, ObjectPath) =
            self.call(PATH, SERVICE, "Unlock", &(vec![item.clone()],))?;
        if prompt.as_str() == NO_PROMPT {
            return Ok(());
        }
        // Subscribed first: the answer can come before the call returns.
        let answers = MatchRule::signal()
            .sender(self.owner.clone())
            .path(prompt.as_str())
            .interface(PROMPT)
            .member("Completed");
        let answers = self.bus.subscribe(answers, CALL).map_err(refusal)?;
        let () = self.call(prompt.as_str(), PROMPT, "Prompt", &("",))?;
        let answer = loop {
            match self.bus.wait_signal(answers, Some(LOOK), None) {
                Ok(answer) => break answer,
                Err(Error::TimedOut)
                    if { self.bus.name_has_owner(&self.owner, CALL) }.map_err(refusal)? => {}
                Err(error) => return Err(refusal(error)),
            }
        };
        self.bus.unsubscribe(answers);
        match answer.decode_body::<(bool, Value)>() {
            Ok((false, _)) => Ok(()),
            Ok((true, _)) => Err(Reason::NeedsKeychainApproval),
            Err(error) => Err(refusal(error)),
        }
    }
}

/// Who has the keyring, the session, and the key of what is said in it.
fn open_session(bus: &Connection) -> Result<(String, ObjectPath, Option<Key>), Reason> {
    let opens = |algorithm: &str, input: Value| {
        let args = (algorithm, input);
        let open = "OpenSession";
        bus.call_message_with_options(
            Some(NAME),
            PATH,
            Some(SERVICE),
            open,
            &args,
            CALL,
            None,
            false,
        )
    };
    let half = Half::new().ok_or(Reason::KeychainUnavailable)?;
    let (opened, half) = match opens(ALGORITHM, Value::Bytes(half.public().to_vec())) {
        Err(error) if error.error_name() == Some("org.freedesktop.DBus.Error.NotSupported") => {
            (opens("plain", Value::Str(String::new())), None)
        }
        opened => (opened, Some(half)),
    };
    let opened = opened.map_err(refusal)?;
    let owner = opened.header.sender.clone();
    let (theirs, session): (Value, ObjectPath) = opened.decode_body().map_err(refusal)?;
    let key = match half {
        Some(half) => {
            let theirs = theirs.unwrap_variants().as_bytes();
            let key = theirs.and_then(|theirs| half.key(theirs));
            Some(key.ok_or(Reason::KeychainUnavailable)?)
        }
        None => None,
    };
    let owner = owner.ok_or(Reason::KeychainUnavailable)?;
    Ok((owner, session, key))
}

pub(super) fn ask(bus: &Connection, application: &str) -> Result<Secret, Reason> {
    let (owner, session, key) = open_session(bus)?;
    let service = Service { bus, owner };
    // By this alone, as Chromium finds it: older entries do not name their kind.
    let attributes = HashMap::from([("application".to_owned(), application.to_owned())]);
    let (open, locked): (Vec<ObjectPath>, Vec<ObjectPath>) =
        service.call(PATH, SERVICE, "SearchItems", &(attributes,))?;
    let item = match (open.first(), locked.first()) {
        (Some(item), _) => item,
        (None, Some(item)) => {
            // However that went: what counts is whether it is open then, which is asked below.
            let _ = service.unlock(item);
            item
        }
        (None, None) => return Err(Reason::KeychainItemMissing),
    };
    // A question that was closed can leave it locked without a word.
    let is_locked: Value = service.call(item.as_str(), PROPERTIES, "Get", &(ITEM, "Locked"))?;
    if is_locked.unwrap_variants().as_bool() != Some(false) {
        return Err(Reason::NeedsKeychainApproval);
    }
    type Handed = (ObjectPath, Vec<u8>, Vec<u8>, String);
    let ((_, iv, secret, _),): (Handed,) = bus
        .call_with_options(
            Some(&service.owner),
            item.as_str(),
            Some(ITEM),
            "GetSecret",
            &(session,),
            HAND_OUT,
            None,
            true,
        )
        .map_err(refusal)?;
    let secret = match key {
        Some(key) => key.open(&iv, &secret).ok_or(Reason::KeychainUnavailable)?,
        None if iv.is_empty() => secret,
        // Says of a plain one how it was enciphered: not the password.
        None => return Err(Reason::KeychainUnavailable),
    };
    Secret::new(String::from_utf8_lossy(&secret).into_owned()).ok_or(Reason::KeychainItemMissing)
}
