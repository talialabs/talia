//! Being told of threads: what the list says is put to `Watch`, and what it finds worth telling
//! goes to the system as a notification and a number on the Dock icon.
//!
//! [`Main`] decides and leaves its orders in [`State::orders`]; [`System`], which only the app a
//! user starts has, carries them out. Without one they stay there.

use std::collections::HashMap;
use std::sync::Arc;

use rune::{AppHandle, Taskbar, Tx, WakeKey, WindowHandle};
use rune_notify::{Notification, Permission, PermissionOptions};
use talia_native_client::alerts::{Alert, Kind, Mode, Preferences, Status, Watch};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::ShellView;
use talia_native_client::time::Millis;

use super::notices::Notice;
use super::{App, Main};

/// The end of a completion's grace.
const GRACE_OVER: WakeKey = WakeKey::new(3);
/// The thread a notification is of, in what the system keeps with it.
const THREAD: &str = "thread";

/// One thing for the system to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    Post {
        thread: String,
        title: &'static str,
        body: String,
        sound: bool,
    },
    Remove {
        thread: String,
    },
    /// The number on the Dock icon.
    Badge(u32),
}

#[derive(Default)]
pub struct State {
    watch: Watch,
    /// The list as last put to the watch; none while it is not live.
    listed: Option<Arc<ShellView>>,
    /// The notifications that are out, each with until when its thread had been seen then.
    pending: HashMap<String, Option<Millis>>,
    /// The messages in the window that tell of a thread.
    toasts: Vec<Toast>,
    /// A choice made on the settings page, for [`tick`] to take.
    asked: Option<Preferences>,
    pub orders: Vec<Order>,
}

/// A message in the window that tells of a thread.
struct Toast {
    thread: String,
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
            Order::Post {
                thread,
                title,
                body,
                sound,
            } => {
                let note = Notification::new(thread.clone(), title)
                    .body(body)
                    .info(THREAD, thread)
                    .sound(sound);
                rune_notify::post(&note);
            }
            Order::Remove { thread } => rune_notify::remove(&[&thread]),
            Order::Badge(count) => {
                let said = format!("{count} threads to look at");
                self.window.set_taskbar(Taskbar::new().badge(count, said));
            }
        }
    }

    /// Asks to be allowed, and keeps the choice if so.
    fn ask(&self, chosen: Preferences) {
        let options = PermissionOptions::new().sound(chosen.mode == Mode::WithSound);
        let handle = self.handle.clone();
        rune_notify::request_permission_with_options(options, move |permission| {
            handle.update(move |app, _| app.permitted(chosen, permission));
        });
    }
}

impl Main {
    /// Looks at the list again, if it is new, and at what has waited out its grace.
    fn watch_threads(&mut self, preferences: Preferences, now: Millis) {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        if !connected || !self.view.shell.loaded {
            self.alerts.watch.pause();
            self.alerts.listed = None;
        } else {
            let shell = &self.view.shell;
            let same = self.alerts.listed.as_ref();
            let mut alerts = Vec::new();
            if !same.is_some_and(|listed| Arc::ptr_eq(listed, shell)) {
                alerts = self.alerts.watch.list(&shell.threads, now);
                self.alerts.listed = Some(Arc::clone(shell));
            }
            alerts.extend(self.alerts.watch.due(now));
            for alert in alerts {
                self.tell(alert, preferences);
            }
        }
        self.close_read(preferences);
        self.close_toasts(preferences);
    }

    /// The settings page chose this.
    pub fn choose_alerts(&mut self, chosen: Preferences) {
        self.alerts.asked = Some(chosen);
    }

    fn tell(&mut self, alert: Alert, preferences: Preferences) {
        // In a window the user is at, a message says it, where one was asked for; no system
        // notification comes then.
        if self.viewing() {
            if preferences.in_app && !self.shows_thread(&alert.thread) {
                self.toast(alert);
            }
            return;
        }
        if !preferences.tells(alert.kind) {
            return;
        }
        self.alerts
            .pending
            .insert(alert.thread.clone(), alert.visited_at);
        self.alerts.orders.push(Order::Post {
            title: alert.title(),
            sound: preferences.mode == Mode::WithSound,
            body: alert.body,
            thread: alert.thread,
        });
    }

    /// Whether the window shows this thread and nothing over it.
    fn shows_thread(&self, thread: &str) -> bool {
        self.settings_page().is_none() && self.page().is_none() && self.thread_id() == Some(thread)
    }

    /// The web app's toast of a thread (`ThreadNotificationCoordinator`), with "Open thread".
    pub(crate) fn toast(&mut self, alert: Alert) {
        let title = alert.title();
        let notice = match (alert.kind, alert.status) {
            (Kind::Completion, _) => Notice::success(title),
            (_, Status::Failed) => Notice::error(title),
            _ => Notice::warning(title),
        };
        let thread = alert.thread.clone();
        let notice = notice
            .text(alert.body)
            .no_copy()
            .action("Open thread", move |main| main.open_told(&thread));
        let notice = self.notify(notice);
        self.alerts.toasts.push(Toast {
            thread: alert.thread,
            notice,
            visited_at: alert.visited_at,
        });
    }

    /// The messages of a thread that has been read go: opened here, visited elsewhere, or gone.
    fn close_toasts(&mut self, preferences: Preferences) {
        let live = self.alerts.listed.is_some();
        let off = preferences.mode == Mode::Off && !preferences.in_app;
        let mut toasts = std::mem::take(&mut self.alerts.toasts);
        toasts.retain(|toast| {
            let watch = &self.alerts.watch;
            let thread = &toast.thread;
            let read = off
                || self.shows_thread(thread)
                || live && (!watch.lists(thread) || watch.visited_at(thread) > toast.visited_at);
            if read {
                self.dismiss_notice(toast.notice);
            }
            !read
        });
        self.alerts.toasts = toasts;
    }

    /// Takes away what has been read: everything once the user is here, one thread's when it was
    /// visited elsewhere or is gone.
    fn close_read(&mut self, preferences: Preferences) {
        let here = self.viewing() || preferences.mode == Mode::Off;
        let state = &mut self.alerts;
        let live = state.listed.is_some();
        state.pending.retain(|thread, seen| {
            let watch = &state.watch;
            let read = here || live && (!watch.lists(thread) || watch.visited_at(thread) > *seen);
            if read {
                state.orders.push(Order::Remove {
                    thread: thread.clone(),
                });
            }
            !read
        });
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
        let turned_on = chosen.mode != Mode::Off && chosen.mode != self.alerts().mode;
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
        self.notices.preferences = Some(chosen);
        if let Err(error) = self.store.keep_alerts(chosen) {
            self.notices.problem = Some(format!("Notification settings not saved: {error}"));
        }
    }
}

/// Run with every poll. Returns whether the settings changed, which is all it draws.
pub fn tick(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    let asked = app.main_mut().and_then(|main| main.alerts.asked.take());
    if let Some(chosen) = asked {
        app.choose_alerts(chosen);
    }
    let preferences = app.alerts();
    let mut orders = Vec::new();
    let mut count = 0;
    if let Some(main) = app.main_mut() {
        main.watch_threads(preferences, now);
        if let Some(due) = main.alerts.watch.next_due() {
            tx.wake_at_unix_key(GRACE_OVER, due);
        }
        count = u32::try_from(main.alerts.pending.len()).unwrap_or(u32::MAX);
        orders = std::mem::take(&mut main.alerts.orders);
    }
    if count != app.notices.badge {
        app.notices.badge = count;
        orders.push(Order::Badge(count));
    }
    let system = app.notices.system.clone();
    match (system, app.main_mut()) {
        (Some(system), _) => {
            orders.into_iter().for_each(|order| system.carry_out(order));
        }
        // Nothing carries them out: they stay where a test can read them.
        (None, Some(main)) => main.alerts.orders = orders,
        (None, None) => {}
    }
    asked.is_some()
}

/// A notification was clicked: the window comes forward and shows its thread.
pub fn clicked(app: &mut App, thread: &str, tx: &mut Tx) {
    rune_notify::bring_to_front();
    if let Some(main) = app.main_mut() {
        main.open_told(thread);
        crate::composer::focus(tx);
    }
}

/// Has clicks on notifications, also ones from before the window was there, brought to the app.
pub fn listen(handle: AppHandle<App>) {
    rune_notify::on_click(move |click| {
        let thread = click.get(THREAD).map(str::to_owned);
        if let Some(thread) = thread {
            handle.update(move |app, tx| clicked(app, &thread, tx));
        }
    });
}
