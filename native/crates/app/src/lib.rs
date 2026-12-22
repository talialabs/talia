//! The app as a library, so that the tests can drive it without a window.
//!
//! - [`app`] is the state and all that changes it. The other modules only draw.
//! - [`sidebar`], [`thread`] with [`rows`] and [`composer`], and [`pairing`] are the parts of the
//!   window; [`look`] has the colours and the type.
//! - [`scenes`] fills the state with made-up data, for pictures.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rune::{App as Host, AppSpec, Cx, El, Titlebar, row};
use talia_native_client::Store;
use talia_native_client::time::Millis;

pub mod app;
pub mod composer;
pub mod icons;
pub mod look;
pub mod pairing;
pub mod rows;
pub mod scenes;
pub mod sidebar;
pub mod thread;

use app::{App, Screen};

pub const SIZE: (f32, f32) = (1360.0, 860.0);

/// The app as it starts for the user.
#[must_use]
pub fn host() -> Host<App> {
    host_with(Store::in_home(&home()), clock)
}

/// The app with another home and another clock.
#[must_use]
pub fn host_with(store: Store, clock: fn() -> Millis) -> Host<App> {
    let spec = AppSpec {
        min_size: Some((640.0, 420.0)),
        scenes: scenes::ALL,
        setup: Some(app::setup),
        poll: Some(app::poll),
        ..AppSpec::new("talia", SIZE, || unreachable!("the state is given"), view)
    };
    let host = Host::new_with(spec, move || App::new(store, clock)).titlebar(Titlebar::new(44.0));
    let handle = host.handle();
    // Reading the session and connecting wait until there is something to look at.
    host.on_ready(move |_| {
        handle.update(|app, tx| {
            tx.instant();
            app.resume();
        });
    })
}

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// Now.
#[must_use]
pub fn clock() -> Millis {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| {
        Millis::try_from(now.as_millis()).unwrap_or(Millis::MAX)
    })
}

pub fn view(app: &App, cx: &mut Cx<App>) -> El {
    let dark = app.dark.unwrap_or_else(|| cx.system_dark());
    let look = app.look(dark);
    let main = match &app.screen {
        Screen::Pairing(form) => return pairing::view(app, form, dark),
        Screen::Main(main) => main,
    };
    row()
        .w_full()
        .h_full()
        .fill(look.window)
        .child(sidebar::view(app, main, dark))
        .child(thread::view(app, main, dark))
}
