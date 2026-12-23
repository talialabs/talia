//! SnapShots through the desktop portal, KDE and GNOME, with all of them stood in: a
//! `dbus-daemon` of the test's own, on which a stand-in answers as each service does, scripts in
//! place of programs, and a temporary home. Nothing of this machine's session is reached.
#![cfg(all(unix, not(target_os = "macos")))]

use std::ffi::OsString;
use std::io::{BufRead as _, BufReader};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use rune_dbus::{
    CallContext, Connection, DbusDecode, Decoder, EncodedBody, Interface, MethodError, ObjectPath,
    PollSource, Signature, Value, VarDict, Wakeup,
};
use talia_native_client::snapshot::linux::{
    Action, Backend, Env, backend, gnome, kde, keys, perform, portal, setup, shortcut,
};
use talia_native_client::snapshot::{Ask, Failure};

const PATIENCE: Duration = Duration::from_secs(20);
const CALL: Duration = Duration::from_secs(5);
const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";

/// The start of a PNG of this size, which is all that is read of one that needs no resizing.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend(width.to_be_bytes());
    png.extend(height.to_be_bytes());
    png.extend(*b"\x08\x06\0\0\0");
    png
}

fn script(folder: &Path, name: &str, body: &str) {
    let path = folder.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// A `dbus-daemon` of this test's own; it ends with the test.
struct Bus {
    daemon: Child,
    address: String,
}

impl Bus {
    fn new(folder: &Path) -> Option<Self> {
        let config = folder.join("bus.conf");
        let text = format!(
            "<busconfig><type>session</type><listen>unix:dir={}</listen>\
             <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
             <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
            folder.display()
        );
        std::fs::write(&config, text).expect("write");
        let mut daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address"])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().expect("piped"))
            .read_line(&mut address)
            .expect("an address");
        Some(Self {
            daemon,
            address: address.trim().to_owned(),
        })
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.daemon.kill().ok();
        self.daemon.wait().ok();
    }
}

/// A home, a folder of programs and a runtime folder, in one that goes away, and a bus.
struct Place {
    root: tempfile::TempDir,
    env: Env,
    _bus: Bus,
}

impl Place {
    fn new(desktop: &str) -> Option<Self> {
        let root = tempfile::tempdir().expect("a folder");
        for name in ["bin", "home", "run"] {
            std::fs::create_dir_all(root.path().join(name)).expect("a folder");
        }
        let Some(bus) = Bus::new(root.path()) else {
            eprintln!("no dbus-daemon here: not tried");
            return None;
        };
        let env = Env {
            current_desktop: desktop.to_owned(),
            wayland_display: Some("wayland-0".to_owned()),
            home: root.path().join("home"),
            runtime_dir: Some(root.path().join("run")),
            tools: Some(root.path().join("bin")),
            bus: Some(bus.address.clone()),
            ..Env::default()
        };
        Some(Self {
            root,
            env,
            _bus: bus,
        })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn program(&self, name: &str, body: &str) {
        script(&self.path("bin"), name, body);
    }

    fn ask(&self, flash: bool) -> Ask {
        Ask {
            folder: self.path("run"),
            id: "window-1".to_owned(),
            running: Arc::new(AtomicBool::new(true)),
            not_process: None,
            flash,
            text: false,
        }
    }
}

/// What the stand-ins were asked, in order.
type Asked = Arc<Mutex<Vec<String>>>;

fn note(asked: &Asked, what: impl Into<String>) {
    asked.lock().expect("a lock").push(what.into());
}

fn said(asked: &Asked) -> Vec<String> {
    asked.lock().expect("a lock").clone()
}

/// Services on the test's bus, served from a thread until dropped.
struct StandIn {
    stop: Arc<Wakeup>,
    thread: Option<std::thread::JoinHandle<()>>,
    bus: Connection,
    names: Vec<String>,
}

impl StandIn {
    fn new(env: &Env, names: &[&str], serve: Vec<(&str, Served)>) -> Self {
        let address = env.bus.as_deref().expect("the test's bus");
        let bus = Connection::connect_address(address, CALL).expect("connected");
        for (path, serve) in serve {
            serve(&bus, path);
        }
        for name in names {
            assert_eq!(bus.request_name(name, 4, CALL).expect("a name"), 1);
        }
        let stop = Arc::new(Wakeup::new().expect("a wakeup"));
        let (mine, stopped) = (bus.clone(), Arc::clone(&stop));
        let thread = std::thread::spawn(move || {
            loop {
                let mut waiting = [
                    PollSource::read(mine.as_fd()),
                    PollSource::read(stopped.as_fd()),
                ];
                if rune_dbus::poll_until(&mut waiting, None).is_err() || waiting[1].is_readable() {
                    return;
                }
                if mine.pump_incoming().is_err() {
                    return;
                }
            }
        });
        Self {
            stop,
            thread: Some(thread),
            bus,
            names: names.iter().map(|&name| name.to_owned()).collect(),
        }
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.stop.wake();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
        // The bus may see the connection go only after the next stand-in has asked for the names.
        for name in &self.names {
            self.bus.release_name(name, CALL).ok();
        }
    }
}

/// Puts one interface on the stand-in's connection, at the path it is given.
type Served = Box<dyn FnOnce(&Connection, &str)>;

/// The session and the id of the shortcut that was bound.
type BoundShortcut = Arc<Mutex<Option<(String, String)>>>;

fn serve(path: &str, iface: impl Interface) -> (&str, Served) {
    (
        path,
        Box::new(move |bus, path| {
            assert!(bus.serve_at(path, iface));
        }),
    )
}

fn decode<T: DbusDecode>(args: &mut Decoder<'_>) -> Result<T, MethodError> {
    T::decode(args).map_err(|error| MethodError::invalid_args(error.to_string()))
}

fn reply<B: rune_dbus::EncodeBody>(body: &B) -> Result<EncodedBody, MethodError> {
    EncodedBody::encode(body).map_err(|error| MethodError::failed(error.to_string()))
}

fn text(options: &VarDict, key: &str) -> String {
    options
        .get(key)
        .cloned()
        .and_then(|value| String::try_from(value).ok())
        .unwrap_or_default()
}

// ---- The portal ----

/// How the stand-in portal answers.
#[derive(Clone)]
struct Portal {
    asked: Asked,
    /// The status of the `Response`, and the address it hands over.
    status: u32,
    uri: String,
    version: u32,
    targets: u32,
    /// How many registrations are refused before one is taken.
    refusals: Arc<AtomicUsize>,
}

/// The person has not answered the question yet.
const UNANSWERED: u32 = u32::MAX;

impl Portal {
    fn respond(
        &self,
        ctx: &CallContext<'_>,
        token: &str,
        results: VarDict,
        status: u32,
    ) -> ObjectPath {
        let sender = ctx.sender().expect("a sender");
        let at = sender.trim_start_matches(':').replace('.', "_");
        let handle = format!("{DESKTOP_PATH}/request/{at}/{token}");
        if status == UNANSWERED {
            return ObjectPath::new(handle).expect("a path");
        }
        ctx.conn
            .emit_signal(
                Some(sender),
                &handle,
                "org.freedesktop.portal.Request",
                "Response",
                &(status, results),
            )
            .expect("a signal");
        ObjectPath::new(handle).expect("a path")
    }
}

struct Screenshot(Portal);

impl Interface for Screenshot {
    fn name(&self) -> &'static str {
        "org.freedesktop.portal.Screenshot"
    }

    fn call(
        &self,
        ctx: &CallContext<'_>,
        member: &str,
        args: &mut Decoder<'_>,
    ) -> Result<EncodedBody, MethodError> {
        assert_eq!(member, "Screenshot");
        let _parent: String = decode(args)?;
        let options: VarDict = decode(args)?;
        let interactive = options.get("interactive").cloned().map(bool::try_from);
        let target = options.get("target").cloned().map(u32::try_from);
        note(
            &self.0.asked,
            format!(
                "screenshot interactive={} target={}",
                interactive.and_then(Result::ok).unwrap_or_default(),
                target.and_then(Result::ok).unwrap_or_default(),
            ),
        );
        let mut results = VarDict::new();
        results.insert("uri".to_owned(), Value::Str(self.0.uri.clone()));
        let handle = self
            .0
            .respond(ctx, &text(&options, "handle_token"), results, self.0.status);
        reply(&(handle,))
    }

    fn get_all_properties(&self, out: &mut VarDict) {
        out.insert("version".to_owned(), Value::U32(self.0.version));
        out.insert("AvailableTargets".to_owned(), Value::U32(self.0.targets));
    }
}

/// As the portal's host registry: an id with no desktop entry of that name is refused.
struct Registry(Asked, PathBuf, Arc<AtomicUsize>);

impl Interface for Registry {
    fn name(&self) -> &'static str {
        "org.freedesktop.host.portal.Registry"
    }

    fn call(
        &self,
        _: &CallContext<'_>,
        _: &str,
        args: &mut Decoder<'_>,
    ) -> Result<EncodedBody, MethodError> {
        let app: String = decode(args)?;
        let _: VarDict = decode(args)?;
        let not_yet = self
            .2
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if not_yet || !self.1.join(format!("{app}.desktop")).is_file() {
            return Err(MethodError::custom(
                "org.freedesktop.portal.Error.Failed",
                format!("App info not found for '{app}'"),
            ));
        }
        note(&self.0, format!("register {app}"));
        reply(&())
    }
}

const SHORTCUT_SESSION: &str = "org.freedesktop.portal.GlobalShortcuts";

struct Shortcuts {
    portal: Portal,
    /// The session and the shortcut that were bound.
    bound: Arc<Mutex<Option<(String, String)>>>,
}

impl Interface for Shortcuts {
    fn name(&self) -> &'static str {
        SHORTCUT_SESSION
    }

    fn call(
        &self,
        ctx: &CallContext<'_>,
        member: &str,
        args: &mut Decoder<'_>,
    ) -> Result<EncodedBody, MethodError> {
        match member {
            "CreateSession" => {
                let options: VarDict = decode(args)?;
                let at = ctx
                    .sender()
                    .expect("a sender")
                    .trim_start_matches(':')
                    .replace('.', "_");
                let token = text(&options, "session_handle_token");
                let mut results = VarDict::new();
                results.insert(
                    "session_handle".to_owned(),
                    Value::Str(format!("{DESKTOP_PATH}/session/{at}/{token}")),
                );
                note(&self.portal.asked, "create session");
                let handle = self
                    .portal
                    .respond(ctx, &text(&options, "handle_token"), results, 0);
                reply(&(handle,))
            }
            "BindShortcuts" => {
                let session: ObjectPath = decode(args)?;
                let shortcuts: Vec<(String, VarDict)> = decode(args)?;
                let _parent: String = decode(args)?;
                let options: VarDict = decode(args)?;
                let (id, about) = shortcuts.into_iter().next().expect("one shortcut");
                note(
                    &self.portal.asked,
                    format!(
                        "bind {} {}",
                        text(&about, "description"),
                        text(&about, "preferred_trigger")
                    ),
                );
                *self.bound.lock().expect("a lock") =
                    Some((session.as_str().to_owned(), id.clone()));
                let label = Value::Str("Press <Super>2".to_owned());
                let described = VarDict::from([("trigger_description".to_owned(), label)]);
                let list = Value::Array(
                    Signature::new("(sa{sv})").expect("a signature"),
                    vec![Value::Struct(vec![Value::Str(id), Value::from(described)])],
                );
                let results = VarDict::from([("shortcuts".to_owned(), list)]);
                let handle = self.portal.respond(
                    ctx,
                    &text(&options, "handle_token"),
                    results,
                    self.portal.status,
                );
                reply(&(handle,))
            }
            "ConfigureShortcuts" => {
                note(&self.portal.asked, "configure");
                reply(&())
            }
            other => Err(MethodError::unknown_method(other)),
        }
    }

    fn get_property(&self, name: &str) -> Option<Result<Value, MethodError>> {
        (name == "version").then(|| Ok(Value::U32(2)))
    }
}

fn portal_stand_in(env: &Env, portal: &Portal) -> (StandIn, BoundShortcut) {
    let bound = Arc::new(Mutex::new(None));
    let program = env.tools.as_ref().expect("tools").join("talia-native");
    if !program.exists() {
        std::fs::write(&program, "").expect("a program");
    }
    let stand_in = StandIn::new(
        env,
        &["org.freedesktop.portal.Desktop"],
        vec![
            serve(
                DESKTOP_PATH,
                Registry(
                    Arc::clone(&portal.asked),
                    env.data_home().join("applications"),
                    Arc::clone(&portal.refusals),
                ),
            ),
            serve(DESKTOP_PATH, Screenshot(portal.clone())),
            serve(
                DESKTOP_PATH,
                Shortcuts {
                    portal: portal.clone(),
                    bound: Arc::clone(&bound),
                },
            ),
        ],
    );
    (stand_in, bound)
}

fn answers(uri: String) -> Portal {
    Portal {
        asked: Asked::default(),
        status: 0,
        uri,
        version: 4,
        targets: 1 | 2 | 8,
        refusals: Arc::default(),
    }
}

#[test]
fn the_portal_takes_the_active_window_and_reads_only_the_file_it_names() {
    let Some(place) = Place::new("sway") else {
        return;
    };
    let file = place.path("shot one.png");
    std::fs::write(&file, png(800, 600)).expect("write");
    let uri = url::Url::from_file_path(&file)
        .expect("an address")
        .to_string();
    let portal = answers(uri);
    let (_stand_in, _) = portal_stand_in(&place.env, &portal);
    assert_eq!(
        backend(&place.env).expect("asked"),
        Backend::ScreenshotPortal
    );
    let taken = portal::take(&place.env, &place.ask(false)).expect("a picture");
    assert_eq!(taken.png, png(800, 600));
    assert_eq!(taken.window_title, "Active window");
    // The portal's file stays.
    assert!(file.exists());
    let asked = said(&portal.asked);
    assert!(asked.contains(&"register dev.talialabs.talia.native".to_owned()));
    assert!(asked.contains(&"screenshot interactive=false target=8".to_owned()));
}

#[test]
fn a_chooser_is_asked_where_the_portal_cannot_take_the_window_in_front() {
    let Some(place) = Place::new("sway") else {
        return;
    };
    let file = place.path("shot.png");
    std::fs::write(&file, png(10, 10)).expect("write");
    let mut portal = answers(
        url::Url::from_file_path(&file)
            .expect("an address")
            .to_string(),
    );
    portal.version = 2;
    let (_stand_in, _) = portal_stand_in(&place.env, &portal);
    assert_eq!(backend(&place.env).expect("asked"), Backend::Picker);
    let taken = portal::pick(&place.env, &place.ask(false)).expect("a picture");
    assert_eq!(taken.window_title, "");
    assert!(said(&portal.asked).contains(&"screenshot interactive=true target=0".to_owned()));
}

#[test]
fn what_the_person_answers_and_what_cannot_be_read() {
    let Some(place) = Place::new("sway") else {
        return;
    };
    let big = place.path("big.png");
    std::fs::File::create(&big)
        .and_then(|file| file.set_len(33 * 1024 * 1024))
        .expect("a large file");
    let not_a_file = url::Url::from_file_path(place.path("home")).expect("an address");
    for (status, uri, want) in [
        (1, "file:///nowhere", "Snapshot was cancelled."),
        (
            2,
            "file:///nowhere",
            "Your desktop did not allow the snapshot.",
        ),
        (
            0,
            "https://example.com/x.png",
            "Could not capture the active window.",
        ),
        (
            0,
            "file://elsewhere/x.png",
            "Could not capture the active window.",
        ),
        (
            0,
            "file:///nowhere/x.png",
            "Could not capture the active window.",
        ),
        (
            0,
            not_a_file.as_str(),
            "Could not capture the active window.",
        ),
        (
            0,
            url::Url::from_file_path(&big).expect("an address").as_str(),
            "Could not capture the active window.",
        ),
    ] {
        let mut portal = answers(uri.to_owned());
        portal.status = status;
        let (_stand_in, _) = portal_stand_in(&place.env, &portal);
        let failure = portal::take(&place.env, &place.ask(false)).expect_err(uri);
        assert_eq!(failure.to_string(), want, "{status} {uri}");
    }
}

#[test]
fn the_shortcut_is_bound_pressed_and_let_go() {
    let Some(place) = Place::new("GNOME") else {
        return;
    };
    let portal = answers(String::new());
    let (stand_in, bound) = portal_stand_in(&place.env, &portal);
    let chord = keys::parse("ctrl+shift+2").expect("a chord");
    let (send, events) = mpsc::channel();
    let send = Mutex::new(send);
    let listener = shortcut::listen(
        &place.env,
        &chord,
        Arc::new(move |event| {
            send.lock().expect("a lock").send(event).ok();
        }),
    );
    let state = |event: shortcut::Event| match event {
        shortcut::Event::State(state) => state,
        shortcut::Event::Pressed => panic!("not pressed yet"),
    };
    assert!(state(events.recv_timeout(PATIENCE).expect("waiting")).pending);
    let ready = state(events.recv_timeout(PATIENCE).expect("bound"));
    assert!(ready.registered, "{ready:?}");
    assert_eq!(ready.label.as_deref(), Some("Press <Super>2"));
    assert_eq!(
        ready.message.as_deref(),
        Some("Desktop shortcut: Press <Super>2")
    );
    assert_eq!(ready.can_retry, Some(true));
    assert!(said(&portal.asked).contains(&"bind Capture a window CTRL+SHIFT+2".to_owned()));

    let (session, id) = bound.lock().expect("a lock").clone().expect("bound");
    let press = |id: &str| {
        let path = ObjectPath::new(session.clone()).expect("a path");
        stand_in
            .bus
            .emit_signal(
                None,
                DESKTOP_PATH,
                SHORTCUT_SESSION,
                "Activated",
                &(&path, id, 1_u64, VarDict::new()),
            )
            .expect("a signal");
    };
    // Another's shortcut is not ours.
    press("something-else");
    press(&id);
    assert_eq!(events.recv_timeout(PATIENCE), Ok(shortcut::Event::Pressed));
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));

    listener.configure();
    // The answer to a press that follows shows that the earlier message was read.
    press(&id);
    assert_eq!(events.recv_timeout(PATIENCE), Ok(shortcut::Event::Pressed));
    assert!(said(&portal.asked).contains(&"configure".to_owned()));

    drop(listener);
    assert_eq!(
        events.recv_timeout(PATIENCE),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn the_portal_is_given_an_entry_of_talia_s_own_before_it_is_asked() {
    let Some(place) = Place::new("sway") else {
        return;
    };
    let (_stand_in, _) = portal_stand_in(&place.env, &answers(String::new()));
    let folder = place.path("home/.local/share/applications");
    let entry = folder.join("dev.talialabs.talia.native.desktop");
    let read = || std::fs::read_to_string(&entry).expect("an entry");
    let ask = || {
        assert_eq!(
            backend(&place.env).expect("asked"),
            Backend::ScreenshotPortal
        )
    };
    ask();
    let text = read();
    let program = place.path("bin/talia-native");
    assert!(
        text.contains(&format!("\nExec=\"{}\"\n", program.display())),
        "{text}"
    );
    assert!(text.ends_with("X-Talia-Portal-Entry=true\n"), "{text}");
    // Ours from before the program moved.
    let moved = text.replace(&program.display().to_string(), "/old/talia-native");
    std::fs::write(&entry, &moved).expect("write");
    ask();
    assert_eq!(read(), text);
    // The person's own is left as it is.
    std::fs::write(&entry, "[Desktop Entry]\nName=mine\n").expect("write");
    ask();
    assert_eq!(read(), "[Desktop Entry]\nName=mine\n");
    // So is a link, and what it leads to.
    let theirs = place.path("theirs.desktop");
    std::fs::write(&theirs, &moved).expect("write");
    std::fs::remove_file(&entry).expect("remove");
    std::os::unix::fs::symlink(&theirs, &entry).expect("a link");
    ask();
    assert!(
        std::fs::symlink_metadata(&entry)
            .expect("there")
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(&theirs).expect("theirs"), moved);
    // Nothing of the writing is left beside it.
    assert_eq!(std::fs::read_dir(&folder).expect("a folder").count(), 1);
    // Where the program is gone from its place, no entry names it.
    std::fs::remove_file(&entry).expect("remove");
    std::fs::remove_file(&program).expect("remove");
    backend(&place.env).expect("asked");
    assert!(!entry.exists());
}

#[test]
fn a_shortcut_s_registration_is_tried_once_more() {
    let Some(place) = Place::new("GNOME") else {
        return;
    };
    let portal = answers(String::new());
    let (_stand_in, _) = portal_stand_in(&place.env, &portal);
    portal.refusals.store(1, Ordering::SeqCst);
    let chord = keys::parse("ctrl+shift+2").expect("a chord");
    let (send, events) = mpsc::channel();
    let send = Mutex::new(send);
    let listener = shortcut::listen(
        &place.env,
        &chord,
        Arc::new(move |event| {
            send.lock().expect("a lock").send(event).ok();
        }),
    );
    let state = || match events.recv_timeout(PATIENCE).expect("an event") {
        shortcut::Event::State(state) => state,
        shortcut::Event::Pressed => panic!("not pressed"),
    };
    assert!(state().pending);
    let ready = state();
    assert!(ready.registered, "{ready:?}");
    drop(listener);
}

#[test]
fn a_refused_registration_does_not_end_the_look_at_the_desktop() {
    let Some(place) = Place::new("sway") else {
        return;
    };
    // A file where the folder of entries goes: no entry can be written.
    std::fs::create_dir_all(place.path("home/.local/share")).expect("folders");
    std::fs::write(place.path("home/.local/share/applications"), "").expect("write");
    let portal = answers(String::new());
    let (_stand_in, _) = portal_stand_in(&place.env, &portal);
    assert_eq!(
        backend(&place.env).expect("asked"),
        Backend::ScreenshotPortal
    );
    assert!(
        !said(&portal.asked)
            .iter()
            .any(|one| one.starts_with("register"))
    );
}

#[test]
fn a_portal_that_restarts_while_it_asks_is_not_waited_for() {
    let Some(place) = Place::new("GNOME") else {
        return;
    };
    let mut portal = answers(String::new());
    portal.status = UNANSWERED;
    let (stand_in, bound) = portal_stand_in(&place.env, &portal);
    let chord = keys::parse("ctrl+shift+2").expect("a chord");
    let (send, events) = mpsc::channel();
    let send = Mutex::new(send);
    let listener = shortcut::listen(
        &place.env,
        &chord,
        Arc::new(move |event| {
            send.lock().expect("a lock").send(event).ok();
        }),
    );
    let message = || match events.recv_timeout(PATIENCE).expect("an event") {
        shortcut::Event::State(state) => state.message.unwrap_or_default(),
        shortcut::Event::Pressed => panic!("nothing is bound"),
    };
    message();
    let asked_at = std::time::Instant::now();
    while bound.lock().expect("a lock").is_none() {
        assert!(asked_at.elapsed() < PATIENCE, "never asked to bind");
        std::thread::yield_now();
    }
    drop(stand_in);
    let said = message();
    assert!(said.contains("restarted"), "{said}");
    drop(listener);
}

// ---- KDE ----

struct Kwin {
    asked: Asked,
    /// What `CaptureWindow` of no window answers with.
    refuses: bool,
}

impl Interface for Kwin {
    fn name(&self) -> &'static str {
        "org.kde.KWin.ScreenShot2"
    }

    fn call(
        &self,
        _: &CallContext<'_>,
        member: &str,
        args: &mut Decoder<'_>,
    ) -> Result<EncodedBody, MethodError> {
        note(&self.asked, member);
        let pipe = |args: &mut Decoder<'_>| -> Result<OwnedFd, MethodError> { decode(args) };
        match member {
            "CaptureWindow" => {
                let handle: String = decode(args)?;
                let _options: VarDict = decode(args)?;
                drop(pipe(args)?);
                if handle == "talia-permission-check-not-a-window" {
                    let name = if self.refuses {
                        "org.kde.KWin.ScreenShot2.Error.NoAuthorized"
                    } else {
                        "org.kde.KWin.ScreenShot2.Error.InvalidWindow"
                    };
                    return Err(MethodError::custom(name, "no"));
                }
                Err(MethodError::failed("no such window"))
            }
            "CaptureActiveWindow" => {
                let _options: VarDict = decode(args)?;
                let mut pipe = std::fs::File::from(pipe(args)?);
                // Two pixels, in the order of `RGBA8888`.
                std::io::Write::write_all(&mut pipe, &[1, 2, 3, 255, 4, 5, 6, 255])
                    .expect("pixels");
                let metadata = VarDict::from([
                    ("type".to_owned(), Value::Str("raw".to_owned())),
                    ("width".to_owned(), Value::U32(2)),
                    ("height".to_owned(), Value::U32(1)),
                    ("stride".to_owned(), Value::U32(8)),
                    ("format".to_owned(), Value::U32(17)),
                ]);
                reply(&(metadata,))
            }
            other => Err(MethodError::unknown_method(other)),
        }
    }

    fn get_all_properties(&self, out: &mut VarDict) {
        out.insert("Version".to_owned(), Value::U32(3));
    }
}

#[test]
fn the_kde_helper_checks_its_leave_and_writes_the_picture() {
    let Some(place) = Place::new("KDE") else {
        return;
    };
    let asked = Asked::default();
    let kwin = |refuses| {
        StandIn::new(
            &place.env,
            &["org.kde.KWin.ScreenShot2"],
            vec![serve(
                "/org/kde/KWin/ScreenShot2",
                Kwin {
                    asked: Arc::clone(&asked),
                    refuses,
                },
            )],
        )
    };
    let command = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    let stand_in = kwin(false);
    assert_eq!(backend(&place.env).expect("asked"), Backend::Kde);
    let ready = kde::answer(&place.env, &command(&["check"])).expect("allowed");
    assert_eq!(ready["ready"], true);
    // No scripting here: the picture is taken all the same, and no app is guessed.
    let folder = place.path("run/shot");
    std::fs::create_dir(&folder).expect("a folder");
    let path = folder.to_str().expect("a name");
    let captured = kde::answer(&place.env, &command(&["capture", path])).expect("taken");
    assert_eq!(captured["window"], serde_json::Value::Null);
    let bytes = std::fs::read(folder.join("capture.png")).expect("a picture");
    let mut decoded = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .expect("a PNG");
    let mut pixels = vec![0; decoded.output_buffer_size().expect("a size")];
    decoded.next_frame(&mut pixels).expect("a frame");
    assert_eq!(pixels, [1, 2, 3, 255, 4, 5, 6, 255]);
    drop(stand_in);

    let _refusing = kwin(true);
    let refused = kde::answer(&place.env, &command(&["check"])).expect_err("refused");
    assert!(refused.contains("NoAuthorized"), "{refused}");
}

#[test]
fn the_kde_helper_is_installed_checked_updated_and_removed() {
    let Some(place) = Place::new("KDE") else {
        return;
    };
    // The copy that is made of the app is a script that answers as the helper does.
    let helper = |body: &str| place.program("talia-native", body);
    helper("echo '{\"ready\":true}'");
    place.program("kbuildsycoca6", "echo refreshed >> \"$0.log\"");
    place.program("systemd-run", "exit 1");
    let home = place.path("home/.local/share");
    let executable = home.join("talia/kde-capture/talia-kde-snapshot");
    let entry = home.join("applications/dev.talialabs.talia.KdeCapture.desktop");
    let status = || kde::state(&place.env).status;
    assert_eq!(status(), setup::HelperStatus::NotInstalled);
    perform(&place.env, Action::InstallKdeHelper).expect("installed");
    assert_eq!(status(), setup::HelperStatus::Ready);
    let text = std::fs::read_to_string(&entry).expect("an entry");
    assert!(text.contains(&format!(
        "Exec=\"{}\" --kde-snapshot check\n",
        executable.display()
    )));
    assert!(text.contains("X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\n"));
    // Another build of the app: the copy is old.
    // Only the program differs, so it is put in place without asking.
    helper("echo '{\"ready\":true}' # newer");
    assert_eq!(status(), setup::HelperStatus::Ready);
    let copy = std::fs::read_to_string(&executable).expect("the copy");
    assert!(copy.contains("# newer"));
    // An entry that is not the one of now still asks for the press, and nothing is replaced.
    std::fs::write(&entry, text.replace("NoDisplay=true\n", "")).expect("write");
    helper("echo '{\"ready\":true}' # newest");
    assert_eq!(status(), setup::HelperStatus::UpdateRequired);
    let copy = std::fs::read_to_string(&executable).expect("the copy");
    assert!(copy.contains("# newer"));
    helper("echo 'error: NoAuthorized' >&2; exit 1");
    perform(&place.env, Action::InstallKdeHelper).expect("installed again");
    let refused = kde::state(&place.env);
    assert_eq!(refused.status, setup::HelperStatus::Error);
    assert!(
        refused
            .message
            .starts_with("KDE hasn't granted capture access.")
    );
    let taken = kde::take(&place.env, &place.ask(false)).expect_err("no leave");
    assert!(matches!(taken, Failure::Setup(_)), "{taken:?}");
    perform(&place.env, Action::RemoveKdeHelper).expect("removed");
    assert!(!executable.exists() && !entry.exists());
    assert_eq!(status(), setup::HelperStatus::NotInstalled);

    // Somebody else's entry of that name is left alone.
    std::fs::write(&entry, "[Desktop Entry]\nName=other\n").expect("write");
    let refused = perform(&place.env, Action::InstallKdeHelper).expect_err("not ours");
    assert!(refused.starts_with("Another desktop entry"), "{refused}");
    // A link where the helper goes is not followed.
    std::fs::remove_file(&entry).expect("remove");
    let victim = place.path("victim");
    std::fs::write(&victim, "mine").expect("write");
    std::fs::create_dir_all(executable.parent().expect("a folder")).expect("folders");
    std::os::unix::fs::symlink(&victim, &executable).expect("a link");
    let refused = perform(&place.env, Action::InstallKdeHelper).expect_err("a link");
    assert!(refused.starts_with("Capture helper files"), "{refused}");
    assert_eq!(
        std::fs::read_to_string(victim).expect("still there"),
        "mine"
    );
}

// ---- GNOME ----

/// What the stand-in Shell says of the extension.
struct Shell {
    asked: Asked,
    info: Mutex<Vec<(u32, f64)>>,
    version: &'static str,
    enabled_at_all: bool,
}

struct Extensions(Arc<Shell>);

impl Interface for Extensions {
    fn name(&self) -> &'static str {
        "org.gnome.Shell.Extensions"
    }

    fn call(
        &self,
        _: &CallContext<'_>,
        member: &str,
        args: &mut Decoder<'_>,
    ) -> Result<EncodedBody, MethodError> {
        let uuid: String = decode(args)?;
        assert_eq!(uuid, gnome::UUID);
        note(&self.0.asked, member);
        match member {
            "GetExtensionInfo" => {
                let mut info = VarDict::new();
                if let Some((state, version)) = self.0.info.lock().expect("a lock").first() {
                    info.insert("state".to_owned(), Value::F64(f64::from(*state)));
                    info.insert("version".to_owned(), Value::F64(*version));
                }
                reply(&(info,))
            }
            "EnableExtension" | "DisableExtension" => reply(&(true,)),
            other => Err(MethodError::unknown_method(other)),
        }
    }

    fn get_all_properties(&self, out: &mut VarDict) {
        out.insert(
            "ShellVersion".to_owned(),
            Value::Str(self.0.version.to_owned()),
        );
        out.insert(
            "UserExtensionsEnabled".to_owned(),
            Value::Bool(self.0.enabled_at_all),
        );
    }
}

/// The running extension: it answers only who holds talia's name.
struct Extension {
    asked: Asked,
}

impl Interface for Extension {
    fn name(&self) -> &'static str {
        "org.gnome.Shell.Extensions.TaliaSnapShot"
    }

    fn call(
        &self,
        ctx: &CallContext<'_>,
        member: &str,
        args: &mut Decoder<'_>,
    ) -> Result<EncodedBody, MethodError> {
        assert_eq!(member, "Capture");
        let flash: bool = decode(args)?;
        let owner: String = ctx
            .conn
            .call(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetNameOwner",
                &("dev.talialabs.talia.native.SnapShot",),
                CALL,
            )
            .map_err(|error| MethodError::failed(error.to_string()))?;
        if Some(owner.as_str()) != ctx.sender() {
            return Err(MethodError::failed("Only talia may request a snapshot."));
        }
        note(&self.asked, format!("capture flash={flash}"));
        let window = r#"{"title":"Notes","appName":"Text Editor","appIdentifier":"org.gnome.TextEditor.desktop"}"#;
        reply(&(png(640, 480), window))
    }

    fn get_all_properties(&self, out: &mut VarDict) {
        out.insert("Version".to_owned(), Value::U32(1));
    }
}

fn gnome_stand_in(env: &Env, shell: &Arc<Shell>) -> StandIn {
    StandIn::new(
        env,
        &[
            "org.gnome.Shell",
            "org.gnome.Shell.Extensions.TaliaSnapShot",
        ],
        vec![
            serve("/org/gnome/Shell", Extensions(Arc::clone(shell))),
            serve(
                "/org/gnome/Shell/Extensions/TaliaSnapShot",
                Extension {
                    asked: Arc::clone(&shell.asked),
                },
            ),
        ],
    )
}

fn shell(version: &'static str, enabled_at_all: bool) -> Arc<Shell> {
    Arc::new(Shell {
        asked: Asked::default(),
        info: Mutex::new(Vec::new()),
        version,
        enabled_at_all,
    })
}

#[test]
fn the_extension_is_installed_beside_turned_on_and_takes_the_window() {
    let Some(place) = Place::new("ubuntu:GNOME") else {
        return;
    };
    let shell = shell("47.2", true);
    let _stand_in = gnome_stand_in(&place.env, &shell);
    let status = || gnome::state(&place.env).status;
    assert_eq!(status(), setup::ExtensionStatus::NotInstalled);
    let folder = place
        .path("home/.local/share/gnome-shell/extensions")
        .join(gnome::UUID);
    perform(&place.env, Action::InstallExtension).expect("installed");
    for name in ["metadata.json", "extension.js", "captureService.js"] {
        let data = std::fs::metadata(folder.join(name)).expect(name);
        assert_eq!(data.permissions().mode() & 0o777, 0o644, "{name}");
    }
    let parent = folder.parent().expect("a folder");
    assert_eq!(
        std::fs::read_dir(parent).expect("read").count(),
        1,
        "nothing left beside"
    );
    // The Shell finds it at the next sign-in.
    assert_eq!(status(), setup::ExtensionStatus::RestartRequired);
    *shell.info.lock().expect("a lock") = vec![(2, 1.0)];
    assert_eq!(status(), setup::ExtensionStatus::Disabled);
    perform(&place.env, Action::EnableExtension).expect("enabled");
    *shell.info.lock().expect("a lock") = vec![(1, 1.0)];
    assert_eq!(status(), setup::ExtensionStatus::Enabled);
    assert!(said(&shell.asked).contains(&"EnableExtension".to_owned()));
    let again = perform(&place.env, Action::InstallExtension).expect_err("nothing to do");
    assert_eq!(again, gnome::state(&place.env).message);
    perform(&place.env, Action::DisableExtension).expect("disabled");
    assert!(said(&shell.asked).contains(&"DisableExtension".to_owned()));

    // Without the portal that takes the window, the extension does.
    assert_eq!(backend(&place.env).expect("asked"), Backend::GnomeExtension);
    let taken = gnome::take(&place.env, &place.ask(true)).expect("a picture");
    assert_eq!(
        (taken.app_name.as_str(), taken.window_title.as_str()),
        ("Text Editor", "Notes")
    );
    assert_eq!(taken.png, png(640, 480));
    assert!(said(&shell.asked).contains(&"capture flash=true".to_owned()));
}

#[test]
fn an_older_extension_is_updated_and_a_newer_one_is_kept() {
    let Some(place) = Place::new("GNOME") else {
        return;
    };
    let shell = shell("47", true);
    *shell.info.lock().expect("a lock") = vec![(1, 0.0)];
    let _stand_in = gnome_stand_in(&place.env, &shell);
    let data = place.path("home/.local/share");
    let folder = data.join("gnome-shell/extensions").join(gnome::UUID);
    std::fs::create_dir_all(&folder).expect("folders");
    let metadata = |version: u32| {
        format!(
            r#"{{"uuid":"{}","version":{version},"shell-version":["47"]}}"#,
            gnome::UUID
        )
    };
    std::fs::write(folder.join("metadata.json"), metadata(0)).expect("write");
    std::fs::write(folder.join("mine.js"), "old").expect("write");
    assert_eq!(
        gnome::state(&place.env).status,
        setup::ExtensionStatus::UpdateRequired
    );
    perform(&place.env, Action::InstallExtension).expect("updated");
    assert!(!folder.join("mine.js").exists());
    // The old one is kept, aside.
    let backups = data.join("talia/extension-backups");
    let kept = std::fs::read_dir(&backups)
        .expect("backups")
        .flatten()
        .next()
        .expect("one");
    assert!(kept.path().join(gnome::UUID).join("mine.js").exists());

    std::fs::write(folder.join("metadata.json"), metadata(9)).expect("write");
    *shell.info.lock().expect("a lock") = vec![(1, 9.0)];
    let kept = perform(&place.env, Action::InstallExtension).expect_err("newer");
    assert_eq!(kept, gnome::state(&place.env).message);
    assert_eq!(
        std::fs::read_to_string(folder.join("metadata.json")).expect("read"),
        metadata(9)
    );
}

#[test]
fn a_shell_of_another_version_and_one_without_extensions() {
    let Some(place) = Place::new("GNOME") else {
        return;
    };
    let old = shell("44.1", true);
    let stand_in = gnome_stand_in(&place.env, &old);
    let state = gnome::state(&place.env);
    assert_eq!(state.status, setup::ExtensionStatus::Unsupported);
    assert!(state.message.ends_with("This session runs GNOME 44."));
    drop(stand_in);
    let off = shell("46", false);
    *off.info.lock().expect("a lock") = vec![(2, 1.0)];
    let _stand_in = gnome_stand_in(&place.env, &off);
    let folder = place
        .path("home/.local/share/gnome-shell/extensions")
        .join(gnome::UUID);
    std::fs::create_dir_all(&folder).expect("folders");
    std::fs::write(
        folder.join("metadata.json"),
        format!(
            r#"{{"uuid":"{}","version":1,"shell-version":["46"]}}"#,
            gnome::UUID
        ),
    )
    .expect("write");
    assert_eq!(
        gnome::state(&place.env).status,
        setup::ExtensionStatus::ExtensionsDisabled
    );
}

#[test]
fn a_set_up_of_another_desktop_is_refused() {
    let Some(place) = Place::new("sway") else {
        return;
    };
    for action in [
        Action::InstallExtension,
        Action::EnableExtension,
        Action::InstallKdeHelper,
    ] {
        assert!(perform(&place.env, action).is_err(), "{action:?}");
    }
}
