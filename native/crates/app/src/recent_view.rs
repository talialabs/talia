//! The list of recent threads, over the window while Ctrl is held (`RecentThreadList`).

use rune::{Color, El, ScrollSpec, Tx, col, el, row, text};
use talia_native_client::glance;
use talia_native_client::recent_threads::Event;
use talia_native_client::shell::ThreadRow;
use talia_native_client::time::age;

use crate::app::recent::Stop;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::project_setup_view::icon;
use crate::{glance_view, palette_view};

const WIDTH: f32 = 520.0;

pub fn overlay(app: &App, main: &Main, dark: bool) -> Option<El> {
    let switcher = app.recent.drawn()?;
    let look = app.look(dark);
    let all = app.openable(main);
    let count = switcher.order.len();
    let mut list = Vec::with_capacity(count);
    let mut read = String::new();
    for (at, stop) in switcher.order.iter().enumerate() {
        // A thread that went away while the list is open leaves its row out.
        let Some(thread) = all.get(stop) else {
            continue;
        };
        let lit = at == switcher.highlight;
        let current = at == 0 && !switcher.covered;
        let line = line(app, main, look, stop, thread, current);
        let spoken = format!("{}, {} of {count}", line.1, at + 1);
        if lit {
            read.clone_from(&spoken);
        }
        let mut drawn = line.0.role("option").checked(lit).label(spoken);
        if lit {
            drawn = drawn.fill(look.hover);
        }
        list.push(drawn.on_press(move |app: &mut App, tx: &mut Tx| {
            app.recent_event(Event::Choose(at), tx);
        }));
    }
    let ctrl = if cfg!(target_os = "macos") {
        "⌃"
    } else {
        "Ctrl"
    };
    let hint = |key: &str, words: &str| {
        row()
            .gap(6.0)
            .items_center()
            .child(palette_view::keycap(look, key))
            .child(text(words.to_owned()).font(TINY).color(look.muted))
    };
    let panel = col()
        .key("recent-threads")
        .role("dialog")
        .label("Recent threads")
        .w(WIDTH)
        .max_w_full()
        .max_h_full()
        .radius(16.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        // A press on the list is not one outside it.
        .hit()
        .child(
            row()
                .px(16.0)
                .pt(10.0)
                .pb(4.0)
                .child(text("Recent threads").font(TINY_MEDIUM).color(look.muted)),
        )
        .child(
            col()
                .key("recent-threads-list")
                .role("listbox")
                .label("Recent threads")
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .px(8.0)
                .pb(8.0)
                .children(list),
        )
        .child(el().key("recent-threads-read").role("status").label(read))
        .child(
            row()
                .px(16.0)
                .py(8.0)
                .gap(12.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                .child(hint(ctrl, "Release to open"))
                .child(hint("Esc", "Cancel")),
        );
    // A press beside the list leaves it.
    let scrim = el()
        .key("recent-threads-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if dark { 0.45 } else { 0.2 }))
        .label("Close recent threads")
        .on_press(|app: &mut App, tx: &mut Tx| app.recent_event(Event::Cancel, tx));
    Some(
        col()
            .key("recent-threads-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(16.0)
            .py(96.0)
            .child(scrim)
            .child(panel),
    )
}

pub(crate) fn row_key((server, thread): &Stop) -> String {
    format!("recent-{server}-{thread}")
}

/// A thread's row, and what is read of it.
fn line(
    app: &App,
    main: &Main,
    look: &Look,
    stop: &Stop,
    thread: &ThreadRow,
    current: bool,
) -> (El, String) {
    let shown = glance::shown(thread, None);
    // Which server it is of is said where there is more than one.
    let server = app.several_servers().then(|| {
        let mut screens = app.every_screen(main);
        let found = screens.find(|(server, _)| *server == &*stop.0);
        found.map_or_else(String::new, |(_, screen)| screen.environment.clone())
    });
    let corner = if current {
        text("Current").font(TINY).color(look.muted)
    } else {
        glance_view::corner(look, shown, &age(thread.at, app.now), app.now)
    };
    let dim = |words: String| text(words).font(TINY).color(look.muted).truncate();
    let under = row()
        .gap(6.0)
        .items_center()
        .child(dim(thread.project.clone()))
        .children(server.clone().map(&dim))
        .child(palette_view::mark(
            look,
            app.server_screen(&stop.0).unwrap_or(main),
            &thread.provider,
        ));
    let sign = match app.server_screen(&stop.0) {
        Some(screen) => icon::of(look, screen, &thread.project_id, 16.0),
        None => el().size(16.0, 16.0),
    };
    let drawn = row()
        .key(row_key(stop))
        .gap(8.0)
        .px(8.0)
        .py(6.0)
        .items_start()
        .radius(8.0)
        .child(sign)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(thread.title.clone())
                        .font(SMALL)
                        .color(look.text)
                        .truncate(),
                )
                .child(under),
        )
        .child(corner);
    let mut spoken = vec![thread.title.clone(), thread.project.clone()];
    spoken.extend(server);
    spoken.extend(shown.mark.map(|mark| mark.words().to_owned()));
    spoken.extend(current.then(|| "current".to_owned()));
    (drawn, spoken.join(", "))
}
