//! Being told of threads: what each server's list says is put to a `Watch` of its own, and what
//! one finds worth telling goes to the system as a notification, or is heard as a sound. The number
//! on the Dock icon adds the notifications up.
//!
//! [`tick`] decides and leaves its orders in [`Device::orders`]; [`System`], which only the app a
//! user starts has, carries them out. Without one they stay there.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use rune::{AppHandle, Taskbar, Tx, WakeKey, WindowHandle};
use rune_notify::{Notification, Permission, PermissionOptions};
use talia_native_client::alerts::{Alert, Kind, Preferences, Watch};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::ShellView;
use talia_native_client::time::Millis;

use super::{App, Main, Screen};
use crate::sounds::Sounds;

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
    /// The app's own sound for an alert.
    Sound(Kind),
    Remove {
        of: Told,
    },
    /// The number on the Dock icon.
    Badge(u32),
}

/// What is kept with a server's screen.
#[derive(Default)]
pub struct State {
    watch: Watch,
    /// The list as last put to the watch; none while it is not live.
    listed: Option<Arc<ShellView>>,
    /// A choice made on the settings page, for [`tick`] to take.
    asked: Option<Preferences>,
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
    pub orders: Vec<Order>,
}

/// The system's notifications and the window's place in the Dock.
#[derive(Clone)]
pub struct System {
    window: WindowHandle,
    handle: AppHandle<App>,
    sounds: Arc<Mutex<Sounds>>,
}

impl System {
    #[must_use]
    pub fn new(window: WindowHandle, handle: AppHandle<App>) -> Self {
        Self {
            window,
            handle,
            sounds: Arc::default(),
        }
    }

    fn carry_out(&self, order: Order) {
        match order {
            Order::Post { of, title, body } => {
                // Silent, as the web app's: what is heard is the app's own sound.
                let note = Notification::new(of.id(), title)
                    .body(body)
                    .info(SERVER, of.server)
                    .info(THREAD, of.thread)
                    .sound(false);
                rune_notify::post(&note);
            }
            Order::Sound(kind) => {
                let mut sounds = self.sounds.lock().unwrap_or_else(PoisonError::into_inner);
                sounds.play(kind);
            }
            Order::Remove { of } => rune_notify::remove(&[&of.id()]),
            Order::Badge(count) => {
                let said = format!("{count} threads to look at");
                self.window.set_taskbar(Taskbar::new().badge(count, said));
            }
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
    /// `here`: the user is at the window, where the lists say it themselves. A sound is heard there
    /// too, as in the web app.
    fn tell(&mut self, server: &str, alert: Alert, preferences: Preferences, here: bool) {
        if !preferences.tells(alert.kind) {
            return;
        }
        if preferences.mode.sounds() {
            self.orders.push(Order::Sound(alert.kind));
        }
        if here || !preferences.mode.notifies() {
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

    /// Opens the thread of a notification that was clicked.
    pub fn open_told(&mut self, thread: &str) {
        if self.view.shell.thread(thread).is_some() {
            self.close_settings();
            self.open_thread(thread);
        }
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
        // Only notifications are asked for: a sound needs no permission.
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
                        "Notifications need talia as an app: this one runs outside an app bundle. \
                         Sound only is still available."
                    } else {
                        "No notification service answers here. Sound only is still available."
                    }
                    .to_owned(),
                );
            }
            _ => {
                self.notices.problem = Some(
                    "Allow notifications for talia in your system settings, then choose this \
                     option again. Sound only is still available."
                        .to_owned(),
                );
            }
        }
    }

    fn keep_alerts(&mut self, chosen: Preferences) {
        self.notices.preferences = Some(chosen);
        if let Err(error) = self.store.keep_alerts(chosen) {
            self.notices.problem = Some(format!("Notification settings not saved: {error}"));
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
    // In a window the user is at, the lists say it themselves.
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
    let mut servers = Vec::new();
    let mut due: Option<Millis> = None;
    for (server, main) in shown.into_iter().chain(machines.parked_mut()) {
        for alert in main.watch_threads(now) {
            notices.tell(server, alert, preferences, here);
        }
        notices.close(|of, seen| of.server == server && main.has_read(&of.thread, seen));
        let next = main.alerts.watch.next_due();
        due = due.into_iter().chain(next).min();
        servers.push(server.to_owned());
    }
    if let Some(due) = due {
        tx.wake_at_unix_key(GRACE_OVER, due);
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
            system.carry_out(order);
        }
    }
    asked.is_some()
}

/// A notification was clicked: the window comes forward and shows its server and thread.
pub fn clicked(app: &mut App, of: &Told, tx: &mut Tx) {
    rune_notify::bring_to_front();
    let shown = |app: &App| {
        let current = app.machines.current.as_deref().unwrap_or_default();
        app.main().is_some() && current == of.server
    };
    if !shown(app) {
        // One of a server that has been removed since leads nowhere.
        if !{ app.machines.known.iter() }.any(|one| one.environment_id == of.server) {
            return;
        }
        app.switch_machine(&of.server, tx);
    }
    if shown(app)
        && let Some(main) = app.main_mut()
    {
        main.open_told(&of.thread);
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
