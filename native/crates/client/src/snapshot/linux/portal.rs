//! The desktop portal (`xdg-desktop-portal`): its screenshot, its chooser, and the global
//! shortcut (`LinuxSnapShot.ts`, `PortalCaptureShortcut.ts`).
//!
//! A picture the portal hands over is read from the address it gave and from nowhere else, with a
//! limit; it is the portal's file and is never deleted, as upstream's.

use std::fs::Permissions;
use std::io::Read as _;
use std::os::fd::BorrowedFd;
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rune_dbus::{
    Connection, Error, MatchRule, Message, ObjectPath, PollSource, SubscriptionId, Value, VarDict,
    Wakeup,
};
use sha2::{Digest as _, Sha256};

use super::keys::{self, Chord};
use super::setup;
use super::shortcut::{self, Event, Events};
use super::take::{CALL, connect};
use super::{APP_ID, Env, HYPRLAND_CAPTURE_ACTION, MAX_PNG_BYTES, fit};
use crate::snapshot::{Ask, Failure, Taken};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SCREENSHOT: &str = "org.freedesktop.portal.Screenshot";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const REGISTRY: &str = "org.freedesktop.host.portal.Registry";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
/// How long a person has to answer the desktop's question.
const CONSENT: Duration = Duration::from_secs(120);
/// Before the portal is asked the same once more.
const MOMENT: Duration = Duration::from_millis(500);
/// `AvailableTargets`: the window in front.
const ACTIVE_WINDOW: u32 = 8;

/// The errors that say that there is no such thing here, and nothing went wrong.
fn gone(error: &Error) -> bool {
    error.error_name().is_some_and(|name| {
        [
            "ServiceUnknown",
            "NameHasNoOwner",
            "UnknownObject",
            "UnknownInterface",
            "UnknownMethod",
        ]
        .iter()
        .any(|known| name == format!("{DBUS}.Error.{known}"))
    })
}

fn failed(error: Error) -> Failure {
    Failure::Failed(format!("the portal: {error}"))
}

/// The desktop entry that names this app to the portal. Its marker says that this app wrote it.
fn own_entry(program: &str) -> String {
    [
        "[Desktop Entry]".to_owned(),
        "Type=Application".to_owned(),
        "Name=talia".to_owned(),
        format!("Exec={}", super::kde::exec_argument(program)),
        "NoDisplay=true".to_owned(),
        "Terminal=false".to_owned(),
        "StartupNotify=false".to_owned(),
        "X-Talia-Portal-Entry=true".to_owned(),
        String::new(),
    ]
    .join("\n")
}

/// Whether `text` is what this app writes, but for the program, which moves with an update.
fn ours(text: &str, entry: &str) -> bool {
    fn plain(text: &str) -> impl Iterator<Item = &str> {
        text.split('\n')
            .map(|line| if line.starts_with("Exec=") { "" } else { line })
    }
    plain(text).eq(plain(entry))
}

/// The portal takes an id only with a desktop entry of that name (the web app writes its own at
/// start). One of the person's own, or a link, is left as it is; nothing here removes it.
fn keep_entry(env: &Env) -> std::io::Result<()> {
    let program = match &env.tools {
        Some(tools) => tools.join("talia-native"),
        None => std::env::current_exe()?,
    };
    // Replaced while it runs, `current_exe` names a file that is not there.
    if !program.is_file() {
        return Ok(());
    }
    let entry = own_entry(&program.to_string_lossy());
    let folder = env.data_home().join("applications");
    let path = folder.join(format!("{APP_ID}.desktop"));
    let there = match std::fs::symlink_metadata(&path) {
        Ok(data) if !data.is_file() || data.len() > 64 * 1024 => return Ok(()),
        Ok(_) => Some(std::fs::read(&path)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if let Some(there) = &there {
        let there = String::from_utf8_lossy(there);
        if there == entry || !ours(&there, &entry) {
            return Ok(());
        }
    }
    std::fs::create_dir_all(&folder)?;
    let staging = super::act::fresh(&folder, ".talia-entry-")?;
    // Not named `.desktop`: nothing reads it before it is whole.
    let staged = staging.join("entry");
    let done = std::fs::write(&staged, &entry)
        .and_then(|()| std::fs::set_permissions(&staged, Permissions::from_mode(0o644)))
        .and_then(|()| {
            if there.is_some() {
                std::fs::rename(&staged, &path)
            } else {
                // Unlike a rename, this never takes the place of a file that came meanwhile.
                std::fs::hard_link(&staged, &path)
            }
        });
    std::fs::remove_dir_all(&staging).ok();
    done
}

/// Tells the portal who calls (`org.freedesktop.host.portal.Registry`); one that has no registry
/// is not an error.
pub fn register(env: &Env, bus: &Connection) -> Result<(), Failure> {
    if let Err(error) = keep_entry(env) {
        eprintln!("talia: the desktop entry for the portal was not written: {error}");
    }
    let said = bus.call::<_, ()>(
        Some(PORTAL),
        PATH,
        Some(REGISTRY),
        "Register",
        &(APP_ID, VarDict::new()),
        CALL,
    );
    match said {
        Err(error) if !gone(&error) => Err(failed(error)),
        _ => Ok(()),
    }
}

/// Whether the screenshot portal can take the active window without asking which.
pub fn takes_the_active_window(bus: &Connection) -> Result<bool, Failure> {
    let said = bus.call::<_, VarDict>(
        Some(PORTAL),
        PATH,
        Some(PROPERTIES),
        "GetAll",
        &(SCREENSHOT,),
        CALL,
    );
    let mut properties = match said {
        Ok(properties) => properties,
        Err(error) if gone(&error) => return Ok(false),
        Err(error) => return Err(failed(error)),
    };
    let mut number = |name: &str| {
        properties
            .remove(name)
            .and_then(|value| u32::try_from(value).ok())
    };
    let version = number("version").ok_or_else(|| {
        Failure::Failed("the portal did not say which screenshot it has".to_owned())
    })?;
    Ok(version >= 3 && number("AvailableTargets").unwrap_or(0) & ACTIVE_WINDOW != 0)
}

pub fn take(env: &Env, ask: &Ask) -> Result<Taken, Failure> {
    let png = screenshot(env, ask, false)?;
    Ok(Taken {
        png,
        app_name: String::new(),
        window_title: "Active window".to_owned(),
        app_identifier: None,
    })
}

/// The desktop asks the person what to capture. The file it hands over is the desktop's and stays.
pub fn pick(env: &Env, ask: &Ask) -> Result<Taken, Failure> {
    let png = screenshot(env, ask, true)?;
    Ok(Taken {
        png,
        app_name: String::new(),
        window_title: String::new(),
        app_identifier: None,
    })
}

/// A token of the portal's: letters, digits and `_`.
fn token(id: &str) -> String {
    let id: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
    format!("talia_{id}")
}

/// Where the objects of this connection's requests or sessions are.
fn namespace(bus: &Connection, kind: &str) -> Result<String, Failure> {
    let name = bus
        .unique_name()
        .ok_or_else(|| Failure::Failed("the bus gave this app no name".to_owned()))?;
    let sender = name.trim_start_matches(':').replace('.', "_");
    Ok(format!("{PATH}/{kind}/{sender}/"))
}

fn owner(bus: &Connection) -> Result<String, Error> {
    bus.call(
        Some(DBUS),
        DBUS_PATH,
        Some(DBUS),
        "GetNameOwner",
        &(PORTAL,),
        CALL,
    )
}

fn close(bus: &Connection, to: &str, path: &str, interface: &str) {
    drop(bus.call_noreply(Some(to), path, Some(interface), "Close", &()));
}

fn screenshot(env: &Env, ask: &Ask, interactive: bool) -> Result<Vec<u8>, Failure> {
    let bus = connect(env)?;
    if !env.sandboxed
        && let Err(refused) = register(env, &bus)
    {
        eprintln!("talia: registering with {refused}");
    }
    let owner = owner(&bus).map_err(failed)?;
    let namespace = namespace(&bus, "request")?;
    let token = token(&ask.id);
    // Subscribed before the question: the answer may come before the call returns.
    let answers = bus
        .subscribe(
            MatchRule::signal()
                .sender(owner.clone())
                .interface(REQUEST)
                .member("Response")
                .path_namespace(namespace.trim_end_matches('/')),
            CALL,
        )
        .map_err(failed)?;
    let mut options = VarDict::new();
    options.insert("handle_token".to_owned(), Value::Str(token.clone()));
    options.insert("interactive".to_owned(), Value::Bool(interactive));
    options.insert("modal".to_owned(), Value::Bool(false));
    if !interactive {
        options.insert("target".to_owned(), Value::U32(ACTIVE_WINDOW));
    }
    let asked = bus.call::<_, ObjectPath>(
        Some(&owner),
        PATH,
        Some(SCREENSHOT),
        "Screenshot",
        &("", options),
        CALL,
    );
    let expected = format!("{namespace}{token}");
    let handle = match asked {
        Ok(handle) => handle.as_str().to_owned(),
        Err(error) => {
            close(&bus, &owner, &expected, REQUEST);
            return Err(failed(error));
        }
    };
    if !handle.starts_with(&namespace) {
        close(&bus, &owner, &expected, REQUEST);
        return Err(Failure::Failed(
            "the portal named a strange request".to_owned(),
        ));
    }
    let answer = response(&bus, answers, &handle, CONSENT, None);
    if answer.is_err() {
        // Nobody answered: the question goes away.
        close(&bus, &owner, &handle, REQUEST);
    }
    let (status, mut results) = answer.map_err(failed)?;
    match status {
        0 => {}
        1 => return Err(Failure::Cancelled),
        _ => return Err(Failure::Refused),
    }
    let uri = results
        .remove("uri")
        .and_then(|value| String::try_from(value).ok())
        .ok_or_else(|| Failure::Failed("the portal gave no picture".to_owned()))?;
    read_portal_png(&uri)
}

/// The `Response` of the request at `handle`; others' are passed over.
fn response(
    bus: &Connection,
    answers: SubscriptionId,
    handle: &str,
    within: Duration,
    stop: Option<BorrowedFd<'_>>,
) -> Result<(u32, VarDict), Error> {
    let started = std::time::Instant::now();
    loop {
        let left = within
            .checked_sub(started.elapsed())
            .ok_or(Error::TimedOut)?;
        let signal = bus.wait_signal(answers, Some(left), stop)?;
        if signal.header.path.as_ref().map(ObjectPath::as_str) == Some(handle) {
            return signal.decode_body();
        }
    }
}

/// The picture at the `file:` address the portal gave: a plain file, not too large.
pub(super) fn read_portal_png(uri: &str) -> Result<Vec<u8>, Failure> {
    let invalid = |why: &str| Failure::Failed(format!("the portal's picture: {why}"));
    let address = url::Url::parse(uri).map_err(|_| invalid("not an address"))?;
    if address.scheme() != "file" {
        return Err(invalid("not a file"));
    }
    let path = address
        .to_file_path()
        .map_err(|()| invalid("not a file of this machine"))?;
    read_png(&path)
}

/// The picture in the plain file at `path`, not too large.
pub(super) fn read_png(path: &Path) -> Result<Vec<u8>, Failure> {
    let invalid = |why: &str| Failure::Failed(format!("the picture's file: {why}"));
    // Not waiting: a pipe in the file's place would hold the capture for ever.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(path)
        .map_err(|error| invalid(&error.kind().to_string()))?;
    let data = file
        .metadata()
        .map_err(|error| invalid(&error.kind().to_string()))?;
    if !data.is_file() || data.len() > MAX_PNG_BYTES {
        return Err(invalid("not a plain file of a sane size"));
    }
    let mut png = Vec::new();
    file.take(MAX_PNG_BYTES + 1)
        .read_to_end(&mut png)
        .map_err(|error| invalid(&error.kind().to_string()))?;
    fit(png)
}

// ---- The global shortcut ----

/// What the shortcut says while the desktop has not answered.
fn waiting(hyprland: bool) -> setup::Shortcut {
    setup::Shortcut {
        pending: true,
        can_retry: Some(false),
        message: Some(if hyprland {
            "Connecting to Hyprland shortcuts…".to_owned()
        } else {
            "Waiting for shortcut permission. Approve the desktop prompt if one appears.".to_owned()
        }),
        ..setup::Shortcut::default()
    }
}

/// Why the session ended.
enum End {
    /// The listener was dropped.
    Stopped,
    /// The portal restarted: once more.
    Restarted,
    Failed(String),
}

impl From<Error> for End {
    fn from(error: Error) -> Self {
        match error {
            Error::Cancelled => Self::Stopped,
            Error::TimedOut => {
                Self::Failed("Shortcut permission request timed out. Try again.".to_owned())
            }
            error => Self::Failed(error.to_string()),
        }
    }
}

/// The portal's global shortcut (`PortalCaptureShortcut.ts`). `hyprland`: the binding is the
/// person's own config, which names [`HYPRLAND_CAPTURE_ACTION`].
pub fn shortcut(env: &Env, chord: &Chord, hyprland: bool, events: Events) -> shortcut::Listener {
    let failed = move |events: &Events, message: String| {
        events(Event::State(setup::Shortcut {
            can_retry: Some(!hyprland),
            message: Some(if hyprland {
                "Couldn't connect to Hyprland shortcuts. Make sure xdg-desktop-portal-hyprland is \
                 running, then restart talia."
                    .to_owned()
            } else {
                message
            }),
            ..setup::Shortcut::default()
        }));
    };
    // Nothing listens after these two, so there is nothing to ask again.
    let never = |events: &Events, message: String| {
        events(Event::State(setup::Shortcut {
            can_retry: Some(false),
            message: Some(message),
            ..setup::Shortcut::default()
        }));
    };
    let trigger = match keys::portal_trigger(chord) {
        Ok(trigger) => trigger,
        Err(unfit) => {
            never(&events, unfit.0);
            return shortcut::Listener::default();
        }
    };
    let (wake, configure) = match (Wakeup::new(), Wakeup::new()) {
        (Ok(wake), Ok(configure)) => (Arc::new(wake), Arc::new(configure)),
        _ => {
            never(
                &events,
                "Could not register the capture shortcut.".to_owned(),
            );
            return shortcut::Listener::default();
        }
    };
    events(Event::State(waiting(hyprland)));
    let env = env.clone();
    let stop = Arc::clone(&wake);
    let ask = Arc::clone(&configure);
    std::thread::spawn(move || {
        let id = if hyprland {
            HYPRLAND_CAPTURE_ACTION.to_owned()
        } else {
            let digest = Sha256::digest(trigger.as_bytes());
            let short: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
            format!("talia-snap-shot-{short}")
        };
        let listening = Listening {
            env,
            id,
            trigger,
            hyprland,
            events,
            stop: wake,
            configure,
        };
        loop {
            match listening.session() {
                Ok(()) | Err(End::Stopped) => return,
                Err(End::Restarted) => {
                    (listening.events)(Event::State(setup::Shortcut {
                        message: Some(
                            "The desktop shortcut service restarted. Reconnecting…".to_owned(),
                        ),
                        ..waiting(hyprland)
                    }));
                    // One that fails at every start is not asked in a tight loop.
                    if !listening.paused() {
                        return;
                    }
                }
                Err(End::Failed(why)) => {
                    failed(&listening.events, why);
                    if !listening.asked_again() {
                        return;
                    }
                    (listening.events)(Event::State(waiting(hyprland)));
                }
            }
        }
    });
    shortcut::Listener::new(move || stop.wake()).with_configure(move || ask.wake())
}

struct Listening {
    env: Env,
    id: String,
    trigger: String,
    hyprland: bool,
    events: Events,
    stop: Arc<Wakeup>,
    /// "Open shortcut permissions".
    configure: Arc<Wakeup>,
}

/// One session of the portal's, with the signals it sends.
struct Session<'a> {
    bus: &'a Connection,
    owner: String,
    signals: SubscriptionId,
    /// `NameOwnerChanged` of the portal's name.
    names: SubscriptionId,
}

impl Session<'_> {
    /// A call that the portal answers with a `Response` signal: `CreateSession`, `BindShortcuts`.
    fn request<A: rune_dbus::EncodeBody>(
        &self,
        listening: &Listening,
        member: &str,
        token: &str,
        args: &A,
        within: Duration,
    ) -> Result<(u32, VarDict), End> {
        let namespace =
            namespace(self.bus, "request").map_err(|error| End::Failed(error.to_string()))?;
        let expected = format!("{namespace}{token}");
        let done = (|| -> Result<(u32, VarDict), End> {
            let handle: ObjectPath =
                self.bus
                    .call(Some(&self.owner), PATH, Some(SHORTCUTS), member, args, CALL)?;
            let handle = handle.as_str().to_owned();
            if !handle.starts_with(&namespace) {
                return Err(Error::Protocol("strange request handle".to_owned()).into());
            }
            let started = std::time::Instant::now();
            loop {
                // Read first: what is read after the queues are emptied would lie there unheard.
                self.bus.pump_incoming()?;
                self.restarted()?;
                while let Some(signal) = self.bus.try_next_signal(self.signals) {
                    if signal.header.member.as_deref() == Some("Response")
                        && signal.header.path.as_ref().map(ObjectPath::as_str) == Some(&handle)
                    {
                        return Ok(signal.decode_body::<(u32, VarDict)>()?);
                    }
                }
                if self.bus.is_closed() {
                    return Err(End::Failed(
                        "The connection to your desktop closed.".to_owned(),
                    ));
                }
                let left = within
                    .checked_sub(started.elapsed())
                    .ok_or(Error::TimedOut)?;
                let mut waiting = [
                    PollSource::read(self.bus.as_fd()),
                    PollSource::read(listening.stop.as_fd()),
                ];
                rune_dbus::poll_until(&mut waiting, std::time::Instant::now().checked_add(left))?;
                if waiting[1].is_readable() {
                    return Err(End::Stopped);
                }
            }
        })();
        done.inspect_err(|_| close(self.bus, &self.owner, &expected, REQUEST))
    }

    /// Ends the session when the portal that has it is gone.
    fn restarted(&self) -> Result<(), End> {
        while let Some(signal) = self.bus.try_next_signal(self.names) {
            let (name, old, _new): (String, String, String) = signal.decode_body()?;
            if name == PORTAL && old == self.owner {
                return Err(End::Restarted);
            }
        }
        Ok(())
    }
}

impl Listening {
    /// After a failure: true when the person asks again ("Shortcut permissions"), false when the
    /// listener is let go.
    fn asked_again(&self) -> bool {
        let mut waiting = [
            PollSource::read(self.stop.as_fd()),
            PollSource::read(self.configure.as_fd()),
        ];
        if rune_dbus::poll_until(&mut waiting, None).is_err() || waiting[0].is_readable() {
            return false;
        }
        self.configure.clear();
        true
    }

    /// Waits a moment; false when the listener is let go meanwhile.
    fn paused(&self) -> bool {
        let mut waiting = [PollSource::read(self.stop.as_fd())];
        let until = std::time::Instant::now().checked_add(MOMENT);
        matches!(rune_dbus::poll_until(&mut waiting, until), Ok(false))
    }

    fn session(&self) -> Result<(), End> {
        let bus = connect(&self.env).map_err(|error| End::Failed(error.to_string()))?;
        if !self.env.sandboxed && register(&self.env, &bus).is_err() {
            // The portal may not have seen yet the entry that was just written.
            if !self.paused() {
                return Err(End::Stopped);
            }
            register(&self.env, &bus).map_err(|error| End::Failed(error.to_string()))?;
        }
        let owner = owner(&bus)?;
        let version: Value = bus.call(
            Some(&owner),
            PATH,
            Some(PROPERTIES),
            "Get",
            &(SHORTCUTS, "version"),
            CALL,
        )?;
        let version = u32::try_from(version)?;
        let signals = bus.subscribe(
            MatchRule::signal()
                .sender(owner.clone())
                .path_namespace(PATH),
            CALL,
        )?;
        let names = bus.subscribe(
            MatchRule::signal()
                .sender(DBUS)
                .interface(DBUS)
                .member("NameOwnerChanged")
                .arg(0, PORTAL),
            CALL,
        )?;
        let portal = Session {
            bus: &bus,
            owner,
            signals,
            names,
        };
        let mine = namespace(&bus, "session").map_err(|error| End::Failed(error.to_string()))?;
        let request = token(&format!("s{}", self.id));
        let mut options = VarDict::new();
        options.insert("handle_token".to_owned(), Value::Str(request.clone()));
        options.insert(
            "session_handle_token".to_owned(),
            Value::Str(token(&format!("capture{}", self.id))),
        );
        let (status, mut results) =
            portal.request(self, "CreateSession", &request, &(options,), CALL)?;
        let session = results
            .remove("session_handle")
            .and_then(|value| String::try_from(value).ok());
        let session = match session {
            Some(session) if status == 0 && session.starts_with(&mine) => session,
            _ => {
                return Err(End::Failed(
                    "Your desktop could not create a capture shortcut session.".to_owned(),
                ));
            }
        };
        let done = self.bind_and_listen(&portal, &session, version);
        close(&bus, &portal.owner, &session, SESSION);
        done
    }

    fn bind_and_listen(
        &self,
        portal: &Session<'_>,
        session: &str,
        version: u32,
    ) -> Result<(), End> {
        let request = token(&format!("b{}", self.id));
        let mut shortcut = VarDict::new();
        shortcut.insert(
            "description".to_owned(),
            Value::Str("Capture a window".to_owned()),
        );
        if !self.hyprland {
            shortcut.insert(
                "preferred_trigger".to_owned(),
                Value::Str(self.trigger.clone()),
            );
        }
        let mut options = VarDict::new();
        options.insert("handle_token".to_owned(), Value::Str(request.clone()));
        let session_path =
            ObjectPath::new(session).map_err(|error| End::Failed(error.to_string()))?;
        // Every session binds, even when the desktop remembers that it was allowed.
        let (status, mut results) = portal.request(
            self,
            "BindShortcuts",
            &request,
            &(
                &session_path,
                vec![(self.id.clone(), shortcut)],
                "",
                options,
            ),
            CONSENT,
        )?;
        let mut bound = false;
        let tell = |state: setup::Shortcut| {
            (self.events)(Event::State(setup::Shortcut {
                can_retry: Some(!self.hyprland && version >= 2),
                ..state
            }));
        };
        if status == 0 {
            // An answer without the list still ends the wait.
            let state = results.remove("shortcuts").map_or_else(
                || setup::Shortcut {
                    message: Some("Your desktop did not say what it bound.".to_owned()),
                    ..setup::Shortcut::default()
                },
                |list| self.stands(&list, version),
            );
            bound = state.registered || state.action_registered == Some(true);
            tell(state);
        } else {
            tell(setup::Shortcut {
                message: Some(if version >= 2 {
                    "Shortcut permission wasn't granted. Open shortcut permissions to allow it."
                        .to_owned()
                } else {
                    "Shortcut permission wasn't granted. Allow talia in your desktop's shortcut \
                     settings."
                        .to_owned()
                }),
                ..setup::Shortcut::default()
            });
        }
        loop {
            // Read first: what is read after the queues are emptied would lie there unheard.
            portal.bus.pump_incoming()?;
            portal.restarted()?;
            while let Some(signal) = portal.bus.try_next_signal(portal.signals) {
                self.heard(&signal, session, version, &mut bound, &tell)?;
            }
            let mut waiting = [
                PollSource::read(portal.bus.as_fd()),
                PollSource::read(self.stop.as_fd()),
                PollSource::read(self.configure.as_fd()),
            ];
            rune_dbus::poll_until(&mut waiting, None)?;
            if waiting[1].is_readable() {
                return Err(End::Stopped);
            }
            if waiting[2].is_readable() {
                self.configure.clear();
                self.open_settings(portal, session, version);
            }
            if portal.bus.is_closed() {
                return Err(End::Failed(
                    "The connection to your desktop closed.".to_owned(),
                ));
            }
        }
    }

    /// The desktop's own settings of the shortcut, where its portal has them.
    fn open_settings(&self, portal: &Session<'_>, session: &str, version: u32) {
        if self.hyprland || version < 2 {
            return;
        }
        let Ok(session) = ObjectPath::new(session) else {
            return;
        };
        let said = portal.bus.call::<_, ()>(
            Some(&portal.owner),
            PATH,
            Some(SHORTCUTS),
            "ConfigureShortcuts",
            &(&session, "", VarDict::new()),
            CALL,
        );
        if let Err(error) = said {
            eprintln!("talia: shortcut permissions: {error}");
        }
    }

    fn heard(
        &self,
        signal: &Message,
        session: &str,
        version: u32,
        bound: &mut bool,
        tell: &dyn Fn(setup::Shortcut),
    ) -> Result<(), End> {
        let header = &signal.header;
        let path = header.path.as_ref().map(ObjectPath::as_str);
        let interface = header.interface.as_deref();
        match header.member.as_deref() {
            Some("Closed") if interface == Some(SESSION) && path == Some(session) => {
                Err(End::Failed(
                    "Your desktop closed the capture shortcut. Retry the shortcut request."
                        .to_owned(),
                ))
            }
            Some("Activated") if interface == Some(SHORTCUTS) && path == Some(PATH) => {
                let (of, id, _, _): (ObjectPath, String, u64, VarDict) = signal.decode_body()?;
                if *bound && of.as_str() == session && id == self.id {
                    (self.events)(Event::Pressed);
                }
                Ok(())
            }
            Some("ShortcutsChanged") if interface == Some(SHORTCUTS) && path == Some(PATH) => {
                let (of, list): (ObjectPath, Value) = signal.decode_body()?;
                if of.as_str() == session {
                    let state = self.stands(&list, version);
                    *bound = state.registered || state.action_registered == Some(true);
                    tell(state);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// How the shortcut stands, from the portal's list `a(sa{sv})`.
    fn stands(&self, list: &Value, version: u32) -> setup::Shortcut {
        let found = bound_shortcut(list, &self.id);
        if self.hyprland {
            return setup::Shortcut {
                action_registered: Some(found.is_some()),
                message: Some(if found.is_some() {
                    "Managed by Hyprland. Add the binding to your config and save it.".to_owned()
                } else {
                    "Hyprland did not register the capture action. Check that \
                     xdg-desktop-portal-hyprland is running, then restart talia."
                        .to_owned()
                }),
                ..setup::Shortcut::default()
            };
        }
        let label = found
            .map(|label| label.trim().to_owned())
            .filter(|label| !label.is_empty());
        let message = match &label {
            Some(label) => format!("Desktop shortcut: {label}"),
            None if version >= 2 => {
                "No shortcut is assigned. Open shortcut permissions to choose one.".to_owned()
            }
            None => "No shortcut is assigned. Choose one in your desktop's shortcut settings."
                .to_owned(),
        };
        setup::Shortcut {
            registered: label.is_some(),
            label,
            message: Some(message),
            ..setup::Shortcut::default()
        }
    }
}

/// The `trigger_description` of the shortcut `id` in `a(sa{sv})`; empty when it has none, none
/// when the list does not have it.
fn bound_shortcut(list: &Value, id: &str) -> Option<String> {
    let mut list = list;
    while let Value::Variant(inner) = list {
        list = inner;
    }
    let Value::Array(_, entries) = list else {
        return None;
    };
    entries.iter().find_map(|entry| {
        let Value::Struct(fields) = entry else {
            return None;
        };
        let [Value::Str(name), options] = fields.as_slice() else {
            return None;
        };
        if name != id {
            return None;
        }
        let mut options = VarDict::try_from(options.clone()).ok()?;
        let label = options
            .remove("trigger_description")
            .and_then(|value| String::try_from(value).ok());
        Some(label.unwrap_or_default())
    })
}
