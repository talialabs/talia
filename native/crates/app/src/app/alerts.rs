//! Being told of threads: what each server's list says is put to a `Watch` of its own, and what
//! one finds worth telling goes to the system as a notification. The number on the Dock icon adds
//! them all up.
//!
//! [`tick`] decides and leaves its orders in [`Device::orders`]; [`System`], which only the app a
//! user starts has, carries them out. Without one they stay there.

use std::collections::HashMap;
use std::sync::Arc;

use super::chimes::Chimes;
use rune::{AppHandle, Taskbar, Tx, WakeKey, WindowHandle};
use rune_notify::{Notification, Permission, PermissionOptions};
use talia_native_client::alerts::{Alert, Kind, Mode, Preferences, Status, Watch};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::ShellView;
use talia_native_client::time::Millis;

use super::notices::Notice;
use super::{App, Main, Screen};

/// The end of a completion's grace.
const GRACE_OVER: WakeKey = WakeKey::new(3);
/// The server and the thread a notification is of, in what the system keeps with it.
const SERVER: &str = "server";
const THREAD: &str = "thread";

/// The thread a notification is of, and the server it is on: two servers can have threads of the
/// same name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Told {
    /// The environment.
    pub server: String,
    pub thread: String,
}

impl Told {
    /// What the system knows the notification by.
    fn id(&self) -> String {
        format!("{} {}", self.server, self.thread)
    }
}

/// One thing for the system to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    Post {
        of: Told,
        title: &'static str,
        body: String,
    },
    Remove {
        of: Told,
    },
    /// The number on the Dock icon.
    Badge(u32),
    /// The app's own sound for this kind of alert.
    Chime(Kind),
}

/// What is kept with a server's screen.
#[derive(Default)]
pub struct State {
    watch: Watch,
    /// The list as last put to the watch; none while it is not live.
    listed: Option<Arc<ShellView>>,
    /// The messages in the window that tell of a thread.
    toasts: Vec<Toast>,
    /// A thread whose message asked to be opened, for [`tick`] to take: it can be of another
    /// server.
    go: Option<Told>,
    /// A choice made on the settings page, for [`tick`] to take.
    asked: Option<Preferences>,
}

/// A message in the window that tells of a thread.
struct Toast {
    of: Told,
    notice: u64,
    visited_at: Option<Millis>,
}

/// The settings of this device, and what the last try to change them came to.
#[derive(Default)]
pub struct Device {
    /// Read from the store when first asked for.
    pub preferences: Option<Preferences>,
    pub problem: Option<String>,
    pub system: Option<System>,
    /// The number the Dock icon shows.
    badge: u32,
    /// The notifications that are out, of all servers, each with until when its thread had been
    /// seen then.
    pending: HashMap<Told, Option<Millis>>,
    chimes: Chimes,
    pub orders: Vec<Order>,
}

/// The system's notifications and the window's place in the Dock.
#[derive(Clone)]
pub struct System {
    window: WindowHandle,
    handle: AppHandle<App>,
}

impl System {
    #[must_use]
    pub fn new(window: WindowHandle, handle: AppHandle<App>) -> Self {
        Self { window, handle }
    }

    fn carry_out(&self, order: Order) {
        match order {
            Order::Post { of, title, body } => {
                // The app's own sound is played beside it, so the system's stays silent.
                let note = Notification::new(of.id(), title)
                    .body(body)
                    .info(SERVER, of.server)
                    .info(THREAD, of.thread)
                    .sound(false);
                rune_notify::post(&note);
            }
            Order::Remove { of } => rune_notify::remove(&[&of.id()]),
            Order::Badge(count) => {
                let said = format!("{count} threads to look at");
                self.window.set_taskbar(Taskbar::new().badge(count, said));
            }
            // Played from [`Device`], which keeps the players.
            Order::Chime(_) => {}
        }
    }

    /// Asks to be allowed, and keeps the choice if so.
    fn ask(&self, chosen: Preferences) {
        let options = PermissionOptions::new().sound(false);
        let handle = self.handle.clone();
        rune_notify::request_permission_with_options(options, move |permission| {
            handle.update(move |app, _| app.permitted(chosen, permission));
        });
    }
}

impl Device {
    fn tell(&mut self, server: &str, alert: Alert, preferences: Preferences) {
        if !preferences.posts(alert.kind) {
            return;
        }
        let of = Told {
            server: server.to_owned(),
            thread: alert.thread.clone(),
        };
        self.pending.insert(of.clone(), alert.visited_at);
        self.orders.push(Order::Post {
            of,
            title: alert.title(),
            body: alert.body,
        });
    }

    /// Takes away what `gone` says is over.
    fn close(&mut self, mut gone: impl FnMut(&Told, Option<Millis>) -> bool) {
        let orders = &mut self.orders;
        self.pending.retain(|of, seen| {
            let gone = gone(of, *seen);
            if gone {
                orders.push(Order::Remove { of: of.clone() });
            }
            !gone
        });
    }
}

impl Main {
    /// Looks at the list again, if it is new, and at what has waited out its grace.
    fn watch_threads(&mut self, now: Millis) -> Vec<Alert> {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let shell = &self.view.shell;
        // The list this computer kept says nothing of what happens now.
        if !connected || !shell.loaded || shell.copied {
            self.alerts.watch.pause();
            self.alerts.listed = None;
            return Vec::new();
        }
        let same = self.alerts.listed.as_ref();
        let mut alerts = Vec::new();
        if !same.is_some_and(|listed| Arc::ptr_eq(listed, shell)) {
            alerts = self.alerts.watch.list(&shell.threads, now);
            self.alerts.listed = Some(Arc::clone(shell));
        }
        alerts.extend(self.alerts.watch.due(now));
        alerts
    }

    /// Whether a thread that was told of has been read elsewhere, or is gone.
    fn has_read(&self, thread: &str, seen: Option<Millis>) -> bool {
        let watch = &self.alerts.watch;
        self.alerts.listed.is_some() && (!watch.lists(thread) || watch.visited_at(thread) > seen)
    }

    /// The settings page chose this.
    pub fn choose_alerts(&mut self, chosen: Preferences) {
        self.alerts.asked = Some(chosen);
    }

    /// Whether a pane shows this thread with nothing over it.
    pub(super) fn shows_thread(&self, thread: &str) -> bool {
        // A new tab is drawn in its own pane: the others stay in sight.
        self.settings_page().is_none()
            && self.pages.open.is_none()
            && self.pane_of(thread).is_some()
    }

    /// The web app's toast of a thread (`ThreadNotificationCoordinator`), with "Open thread".
    pub(crate) fn toast(&mut self, of: Told, alert: Alert) {
        let title = alert.title();
        let notice = match (alert.kind, alert.status) {
            (Kind::Completion, _) => Notice::success(title),
            (_, Status::Failed) => Notice::error(title),
            _ => Notice::warning(title),
        };
        let there = of.clone();
        let notice = notice
            .text(alert.body)
            .no_copy()
            .action("Open thread", move |main| main.alerts.go = Some(there));
        let notice = self.notify(notice);
        self.alerts.toasts.push(Toast {
            of,
            notice,
            visited_at: alert.visited_at,
        });
    }

    /// The messages in `read` go, and all of them where none are wanted.
    fn close_toasts(&mut self, read: &[u64], off: bool) {
        for toast in std::mem::take(&mut self.alerts.toasts) {
            if off || read.contains(&toast.notice) {
                self.dismiss_notice(toast.notice);
            } else if self.has_notice(toast.notice) {
                self.alerts.toasts.push(toast);
            }
        }
    }

    /// Opens the thread of a notification that was clicked.
    pub fn open_told(&mut self, thread: &str) {
        self.show_told(thread);
    }

    /// False where nothing is shown yet: the thread is gone, or the person is asked first.
    fn show_told(&mut self, thread: &str) -> bool {
        if self.view.shell.thread(thread).is_none() {
            return false;
        }
        let shown = thread.to_owned();
        self.leave_for("to open a thread", move |main| main.open_thread(&shown));
        self.thread_id() == Some(thread) && self.settings_page().is_none()
    }
}

impl App {
    /// What is chosen on this device about notifications.
    pub fn alerts(&mut self) -> Preferences {
        let store = &self.store;
        *self
            .notices
            .preferences
            .get_or_insert_with(|| store.alerts())
    }

    /// The same, without keeping it, for drawing.
    #[must_use]
    pub fn alerts_shown(&self) -> Preferences {
        self.notices
            .preferences
            .unwrap_or_else(|| self.store.alerts())
    }

    /// Takes a choice of the settings page. Turning notifications on asks the system first.
    pub fn choose_alerts(&mut self, chosen: Preferences) {
        self.notices.problem = None;
        let turned_on = chosen.mode.notifies() && chosen.mode != self.alerts().mode;
        match &self.notices.system {
            Some(system) if turned_on => system.ask(chosen),
            _ => self.keep_alerts(chosen),
        }
    }

    fn permitted(&mut self, chosen: Preferences, permission: Permission) {
        match permission {
            Permission::Allowed | Permission::Provisional => self.keep_alerts(chosen),
            Permission::Unavailable => {
                self.notices.problem = Some(
                    if cfg!(target_os = "macos") {
                        "Notifications need talia as an app: this one runs outside an app bundle."
                    } else {
                        "No notification service answers here."
                    }
                    .to_owned(),
                );
            }
            _ => {
                self.notices.problem = Some(
                    "Allow notifications for talia in your system settings, then choose this \
                     option again."
                        .to_owned(),
                );
            }
        }
    }

    fn keep_alerts(&mut self, chosen: Preferences) {
        let before = self.alerts();
        match self.store.change_alerts(before, chosen) {
            Ok(kept) => self.notices.preferences = Some(kept),
            Err(error) => {
                self.notices.preferences = Some(chosen);
                self.notices.problem = Some(format!("Notification settings not saved: {error}"));
            }
        }
    }
}

/// Run with every poll: every server's list is looked at, the shown one's and the others'.
/// Returns whether the settings changed, which is all it draws.
pub fn tick(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    let asked = app.main_mut().and_then(|main| main.alerts.asked.take());
    if let Some(chosen) = asked {
        app.choose_alerts(chosen);
    }
    let preferences = app.alerts();
    // "Open thread" is pressed on the message of any server on the window, with the keyboard or
    // without it.
    let go = app.main_mut().and_then(|main| main.alerts.go.take());
    let go = go.or_else(|| {
        let mut parked = app.machines.parked_mut();
        parked.find_map(|(_, main)| main.alerts.go.take())
    });
    let mut went = go.is_some();
    if let Some(of) = go {
        clicked(app, &of, tx);
    }
    // A button of a message of a server out of sight opened something there.
    let asks = app.machines.parked_mut().find_map(|(server, main)| {
        std::mem::take(&mut main.notices.asks_front).then(|| server.to_owned())
    });
    if let Some(server) = asks {
        app.open_there(&server, tx, |_| {});
        went = true;
    }
    // In a window the user is at, the lists say it themselves, and a message in the window where
    // one was asked for.
    let here = app.main().map_or(!app.away, Main::viewing);
    let App {
        screen,
        machines,
        notices,
        ..
    } = app;
    let current = machines.current.clone().unwrap_or_default();
    let shown = match screen {
        Screen::Main(main) => Some((current.as_str(), &mut **main)),
        Screen::Pairing(_) => None,
    };
    // The messages that are out, each with the server whose window holds it: the keyboard may have
    // left that one since.
    let held = shown.iter().map(|(server, main)| (*server, &**main));
    let out: Vec<(String, Told, Option<Millis>, u64)> = held
        .chain(machines.every_parked_by_id())
        .flat_map(|(holder, main)| {
            main.alerts.toasts.iter().map(|toast| {
                let of = toast.of.clone();
                (holder.to_owned(), of, toast.visited_at, toast.notice)
            })
        })
        .collect();
    let mut read = Vec::new();
    let mut told = Vec::new();
    let mut servers = Vec::new();
    let mut due: Option<Millis> = None;
    for (server, main) in shown.into_iter().chain(machines.parked_mut()) {
        for alert in main.watch_threads(now) {
            // Heard wherever the user is, once for all the threads of this look.
            let chime = Order::Chime(alert.kind);
            if preferences.sounds(alert.kind) && !notices.orders.contains(&chime) {
                notices.orders.push(chime);
            }
            if !here {
                notices.tell(server, alert, preferences);
            } else if preferences.in_app {
                let of = Told {
                    server: server.to_owned(),
                    thread: alert.thread.clone(),
                };
                // What is on the screen says it itself.
                if main.aside || !main.shows_thread(&of.thread) {
                    told.push((of, alert));
                }
            }
        }
        // Visited elsewhere, gone, or in sight in a pane of its server.
        let over = out.iter().filter(|(_, of, seen, _)| {
            of.server == server
                && (main.has_read(&of.thread, *seen)
                    || !main.aside && main.shows_thread(&of.thread))
        });
        read.extend(over.map(|(holder, _, _, notice)| (holder.clone(), *notice)));
        notices.close(|of, seen| of.server == server && main.has_read(&of.thread, seen));
        let next = main.alerts.watch.next_due();
        due = due.into_iter().chain(next).min();
        servers.push(server.to_owned());
    }
    if let Some(due) = due {
        tx.wake_at_unix_key(GRACE_OVER, due);
    }
    let off = preferences.mode == Mode::Off && !preferences.in_app;
    let of_holder = |holder: &str| -> Vec<u64> {
        let held = read.iter().filter(|(one, _)| one == holder);
        held.map(|(_, notice)| *notice).collect()
    };
    for (server, main) in machines.parked_mut() {
        main.close_toasts(&of_holder(server), off);
    }
    if let Screen::Main(main) = screen {
        main.close_toasts(&of_holder(&current), off);
        for (of, alert) in told {
            main.toast(of, alert);
        }
    }
    // Everything once the user is here; and what is of a server that was removed.
    let all = here || !preferences.mode.notifies();
    notices.close(|of, _| all || !servers.contains(&of.server));
    let count = u32::try_from(notices.pending.len()).unwrap_or(u32::MAX);
    if count != notices.badge {
        notices.badge = count;
        notices.orders.push(Order::Badge(count));
    }
    // Without a system they stay where a test can read them.
    if let Some(system) = notices.system.clone() {
        for order in std::mem::take(&mut notices.orders) {
            match order {
                Order::Chime(kind) => notices.chimes.play(kind),
                order => system.carry_out(order),
            }
        }
    }
    asked.is_some() || went
}

/// A notification was clicked: the window comes forward and shows its server and thread.
pub fn clicked(app: &mut App, of: &Told, tx: &mut Tx) {
    if app.is_window_going() {
        app.come_forward(tx);
    } else {
        rune_notify::bring_to_front();
    }
    let shown = |app: &App| {
        let current = app.machines.current.as_deref().unwrap_or_default();
        app.main().is_some() && current == of.server
    };
    if !shown(app) {
        // One of a server that has been removed since leads nowhere.
        if !{ app.machines.known.iter() }.any(|one| one.environment_id == of.server) {
            return;
        }
        // A switch drops some of Settings' forms.
        if app.main_mut().is_some_and(|main| main.ask_before_told(of)) {
            return;
        }
        // Opened there and then shown, as a thread picked in the list: what that server had
        // open is no stop of Back, since nobody went there.
        app.open_there(&of.server, tx, |main| {
            main.show_told(&of.thread);
        });
        // One that has no screen yet is only switched to.
        app.go_to_machine(&of.server, tx);
    }
    if shown(app)
        && let Some(main) = app.main_mut()
        // The keyboard stays with what is being written while the person is asked.
        && main.show_told(&of.thread)
    {
        crate::composer::focus(main, tx);
    }
}

/// Has clicks on notifications, also ones from before the window was there, brought to the app.
pub fn listen(handle: AppHandle<App>) {
    rune_notify::on_click(move |click| {
        let of = click.get(SERVER).zip(click.get(THREAD));
        if let Some((server, thread)) = of {
            let of = Told {
                server: server.to_owned(),
                thread: thread.to_owned(),
            };
            handle.update(move |app, tx| clicked(app, &of, tx));
        }
    });
}
