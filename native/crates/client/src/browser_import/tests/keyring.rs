//! A made-up keyring on a bus of its own, which starts no program and knows none of this computer.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockEncryptMut as _, KeyIvInit as _};
use rune_dbus::{
    CallContext, Connection, DbusDecode as _, Decoder, EncodedBody, Interface, MethodError,
    ObjectPath, PollSource, Value, poll_until,
};

use crate::browser_import::Reason;
use crate::browser_import::keyring::ask;
use crate::browser_import::keyring::session::{ALGORITHM, Half};

const CALL: Duration = Duration::from_secs(10);
const ITEM: &str = "/org/freedesktop/secrets/collection/login/1";
const QUESTION: &str = "/org/freedesktop/secrets/prompt/1";

#[derive(Clone, Copy, PartialEq)]
enum Answer {
    /// Opens without a question.
    Unasked,
    Yes,
    No,
    /// Says yes and leaves it locked.
    Lies,
    /// Cannot ask, and stays locked.
    Fails,
    /// Is gone before the person answers.
    Leaves,
}

struct Keyring {
    has_item: bool,
    /// It knows no other way than "plain".
    is_plain: bool,
    key: Mutex<Option<[u8; 16]>>,
    is_locked: AtomicBool,
    answer: Answer,
    /// None: it refuses to hand the password out.
    secret: Option<&'static str>,
    asked: Mutex<Vec<HashMap<String, String>>>,
    /// The person has the question before them.
    is_asking: AtomicBool,
}

struct Service(Arc<Keyring>);
struct Item(Arc<Keyring>);
struct Prompt(Arc<Keyring>);

type Said = Result<EncodedBody, MethodError>;

fn path(text: &str) -> ObjectPath {
    ObjectPath::new(text).unwrap()
}

impl Interface for Service {
    fn name(&self) -> &'static str {
        "org.freedesktop.Secret.Service"
    }

    fn call(&self, _: &CallContext<'_>, member: &str, args: &mut Decoder<'_>) -> Said {
        let it = &self.0;
        if member == "Unlock" {
            assert_eq!(Vec::<ObjectPath>::decode(args)?, [path(ITEM)]);
        }
        match member {
            "OpenSession" => {
                let (algorithm, theirs) = (String::decode(args)?, Value::decode(args)?);
                let session = path("/org/freedesktop/secrets/session/1");
                if algorithm == ALGORITHM {
                    if it.is_plain {
                        let name = "org.freedesktop.DBus.Error.NotSupported";
                        return Err(MethodError::custom(name, "made-up"));
                    }
                    let half = Half::new().unwrap();
                    let key = half.key(theirs.as_bytes().unwrap()).unwrap();
                    *it.key.lock().unwrap() = Some(key.0);
                    let own = Value::Bytes(half.public().to_vec());
                    return Ok(EncodedBody::encode(&(own, session))?);
                }
                assert!(it.is_plain, "it is asked for less than it can");
                assert_eq!((algorithm.as_str(), theirs.as_str()), ("plain", Some("")));
                Ok(EncodedBody::encode(&(Value::Str(String::new()), session))?)
            }
            "SearchItems" => {
                it.asked.lock().unwrap().push(HashMap::decode(args)?);
                let found = |there: bool| if there { vec![path(ITEM)] } else { Vec::new() };
                let is_locked = it.is_locked.load(Ordering::SeqCst);
                let (open, locked) = (it.has_item && !is_locked, it.has_item && is_locked);
                Ok(EncodedBody::encode(&(found(open), found(locked)))?)
            }
            "Unlock" if it.answer == Answer::Unasked => {
                it.is_locked.store(false, Ordering::SeqCst);
                Ok(EncodedBody::encode(&(vec![path(ITEM)], path("/")))?)
            }
            "Unlock" => {
                let none: Vec<ObjectPath> = Vec::new();
                Ok(EncodedBody::encode(&(none, path(QUESTION)))?)
            }
            _ => Err(MethodError::unknown_method(member)),
        }
    }
}

impl Interface for Prompt {
    fn name(&self) -> &'static str {
        "org.freedesktop.Secret.Prompt"
    }

    fn call(&self, ctx: &CallContext<'_>, member: &str, args: &mut Decoder<'_>) -> Said {
        assert_eq!(member, "Prompt");
        assert_eq!(String::decode(args)?, "");
        if self.0.answer == Answer::Fails {
            return Err(MethodError::failed("made-up"));
        }
        if self.0.answer == Answer::Yes {
            self.0.is_locked.store(false, Ordering::SeqCst);
        }
        if self.0.answer == Answer::Leaves {
            self.0.is_asking.store(true, Ordering::SeqCst);
        } else {
            let is_dismissed = self.0.answer == Answer::No;
            let said = (is_dismissed, Value::Str(String::new()));
            // Before the call itself is answered, which is the harder order.
            let sent = ctx
                .conn
                .emit_signal(None, QUESTION, self.name(), "Completed", &said);
            sent.map_err(|error| MethodError::failed(error.to_string()))?;
        }
        Ok(EncodedBody::encode(&())?)
    }
}

impl Interface for Item {
    fn name(&self) -> &'static str {
        "org.freedesktop.Secret.Item"
    }

    fn call(&self, _: &CallContext<'_>, member: &str, args: &mut Decoder<'_>) -> Said {
        assert_eq!(member, "GetSecret");
        assert!(
            !self.0.is_locked.load(Ordering::SeqCst),
            "asked while it is locked"
        );
        let session = ObjectPath::decode(args)?;
        let Some(secret) = self.0.secret else {
            let name = "org.freedesktop.Secret.Error.IsLocked";
            return Err(MethodError::custom(name, "made-up"));
        };
        let (mut iv, mut secret) = (Vec::new(), secret.as_bytes().to_vec());
        if let Some(key) = *self.0.key.lock().unwrap() {
            iv = vec![7; 16];
            let cipher = cbc::Encryptor::<aes::Aes128>::new_from_slices(&key, &iv).unwrap();
            secret = cipher.encrypt_padded_vec_mut::<Pkcs7>(&secret);
        }
        let secret = (session, iv, secret, "text/plain");
        Ok(EncodedBody::encode(&(secret,))?)
    }

    fn get_property(&self, name: &str) -> Option<Result<Value, MethodError>> {
        (name == "Locked").then(|| Ok(Value::Bool(self.0.is_locked.load(Ordering::SeqCst))))
    }
}

struct Bus {
    daemon: Child,
    address: String,
    _folder: tempfile::TempDir,
}

impl Drop for Bus {
    fn drop(&mut self) {
        drop(self.daemon.kill());
        drop(self.daemon.wait());
    }
}

/// None where there is no `dbus-daemon`; GitHub's machines have one.
fn bus() -> Option<Bus> {
    let folder = tempfile::tempdir().unwrap();
    let config = folder.path().join("bus.conf");
    let socket = folder.path().join("bus");
    // No folder of services: nothing real is started for a name that is asked for.
    let text = format!(
        "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \
         \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n\
         <busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>\
         <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
         <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
        socket.display()
    );
    std::fs::write(&config, text).unwrap();
    let daemon = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", config.display()))
        .args(["--nofork", "--print-address"])
        .stdout(Stdio::piped())
        .spawn();
    let Ok(mut daemon) = daemon else {
        assert!(std::env::var_os("CI").is_none(), "no dbus-daemon");
        return None;
    };
    let mut address = String::new();
    let mut said = BufReader::new(daemon.stdout.take().unwrap());
    said.read_line(&mut address).unwrap();
    Some(Bus {
        daemon,
        address: address.trim().to_owned(),
        _folder: folder,
    })
}

struct Serving {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

fn serve(bus: &Bus, keyring: &Arc<Keyring>) -> Serving {
    let own = Connection::connect_address(&bus.address, CALL).unwrap();
    own.serve_at("/org/freedesktop/secrets", Service(Arc::clone(keyring)));
    own.serve_at(ITEM, Item(Arc::clone(keyring)));
    own.serve_at(QUESTION, Prompt(Arc::clone(keyring)));
    own.request_name("org.freedesktop.secrets", 0, CALL)
        .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let (is_over, keyring) = (Arc::clone(&stop), Arc::clone(keyring));
    let thread = std::thread::spawn(move || {
        while !is_over.load(Ordering::SeqCst) {
            let mut waiting = [PollSource::read(own.as_fd())];
            let until = Instant::now().checked_add(Duration::from_millis(50));
            let Ok(is_ready) = poll_until(&mut waiting, until) else {
                return;
            };
            // The question is open and nothing more is asked: it goes. By the question and not by
            // the silence alone, which on a busy computer is there before anything was asked.
            let leaves = !is_ready && keyring.is_asking.load(Ordering::SeqCst);
            if (is_ready && own.pump_incoming().is_err()) || leaves {
                return;
            }
        }
    });
    Serving {
        stop,
        thread: Some(thread),
    }
}

#[test]
fn a_password_comes_from_the_keyring_as_upstreams_helper_gets_it() {
    let keyring = |is_locked, answer, secret| Keyring {
        has_item: true,
        is_plain: false,
        key: Mutex::default(),
        is_locked: AtomicBool::new(is_locked),
        answer,
        secret,
        asked: Mutex::default(),
        is_asking: AtomicBool::new(false),
    };
    let some = Some("made-up \t\n");
    let cases = [
        ("open", keyring(false, Answer::No, some), Ok("made-up \t\n")),
        (
            "unlocked",
            keyring(true, Answer::Yes, some),
            Ok("made-up \t\n"),
        ),
        (
            "unlocked unasked",
            keyring(true, Answer::Unasked, some),
            Ok("made-up \t\n"),
        ),
        (
            "without a cipher",
            Keyring {
                is_plain: true,
                ..keyring(false, Answer::No, some)
            },
            Ok("made-up \t\n"),
        ),
        (
            "cannot ask",
            keyring(true, Answer::Fails, some),
            Err(Reason::NeedsKeychainApproval),
        ),
        (
            "refused",
            keyring(true, Answer::No, some),
            Err(Reason::NeedsKeychainApproval),
        ),
        (
            "still locked",
            keyring(true, Answer::Lies, some),
            Err(Reason::NeedsKeychainApproval),
        ),
        (
            "gone",
            keyring(true, Answer::Leaves, some),
            Err(Reason::KeychainUnavailable),
        ),
        (
            "kept back",
            keyring(false, Answer::Yes, None),
            Err(Reason::NeedsKeychainApproval),
        ),
        (
            "empty",
            keyring(false, Answer::Yes, Some("")),
            Err(Reason::KeychainItemMissing),
        ),
        (
            "without it",
            Keyring {
                has_item: false,
                ..keyring(false, Answer::Yes, some)
            },
            Err(Reason::KeychainItemMissing),
        ),
    ];
    for (name, keyring, expected) in cases {
        let Some(bus) = bus() else { return };
        let keyring = Arc::new(keyring);
        let serving = serve(&bus, &keyring);
        let own = Connection::connect_address(&bus.address, CALL).unwrap();
        let said = ask(&own, "chrome");
        drop(serving);
        let said = said.as_ref().map(|secret| secret.0.as_str());
        assert_eq!(said.map_err(|reason| *reason), expected, "{name}");
        let by = HashMap::from([("application".to_owned(), "chrome".to_owned())]);
        assert_eq!(*keyring.asked.lock().unwrap(), [by], "{name}");
    }
}

#[test]
fn a_desktop_without_a_keyring_says_so() {
    let Some(bus) = bus() else { return };
    let own = Connection::connect_address(&bus.address, CALL).unwrap();
    let said = ask(&own, "chrome").map(|_| ());
    assert_eq!(said, Err(Reason::KeychainUnavailable));
}
