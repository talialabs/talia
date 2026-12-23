//! The parts of the details card: dev servers, automations, tasks, repositories, load, context: what is drawn.

use rune::{Color, El, Icon, Mods, Shadow, Tx, col, el, icon, row, text};
use rune_kit::Spinner;
use talia_native_client::browser::LocalServer;

use crate::app::details_card::{PAGE, SERVERS};
use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY};

/// A section of the card: its heading, which closes it, and what it holds.
fn section(look: &Look, main: &Main, title: &'static str, summary: String, body: Vec<El>) -> El {
    let closed = main.section_closed(title);
    let alpha = if look.kit.dark { 0.24 } else { 0.06 };
    let head = row()
        .key("section-heading")
        .role("button")
        .focusable(true)
        .label(format!("{title}, {summary}"))
        .expanded(!closed)
        .h(28.0)
        .pl(12.0)
        .pr(8.0)
        .items_center()
        .radius(7.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_section(title);
            }
        })
        .child(text(title).font(SMALL_MEDIUM).color(look.muted).grow(1.0))
        .child(text(summary).font(TINY).color(look.muted));
    let body = (!closed).then(|| {
        col()
            .key("section-body")
            .padding(2.0)
            .radius(10.0)
            .fill(look.raised)
            .box_shadow(Shadow {
                y: 1.0,
                blur: 2.0,
                color: Color::BLACK.alpha(alpha),
                ..Shadow::default()
            })
            .children(body)
    });
    col()
        .key(format!("section-{title}"))
        .role("group")
        .label(title)
        .gap(4.0)
        .child(head)
        .children(body)
}

/// The dev servers that the thread's terminals and agent run; none while none runs.
pub fn servers(look: &Look, main: &Main) -> Option<El> {
    let listed = main.thread_servers();
    if listed.is_empty() {
        return None;
    }
    let shown = main.servers_shown();
    let mut rows: Vec<El> = { listed.iter() }
        .take(shown)
        .map(|server| server_row(look, main, server))
        .collect();
    if listed.len() > PAGE {
        let hidden = listed.len().saturating_sub(shown);
        rows.push(more(look, hidden.min(PAGE), hidden == 0));
    }
    let summary = format!("{} running", listed.len());
    Some(section(look, main, SERVERS, summary, rows))
}

fn more(look: &Look, remaining: usize, expanded: bool) -> El {
    let (sign, words) = if expanded {
        (&icons::CHEVRON_UP, "Show less".to_owned())
    } else {
        (&icons::CHEVRON_DOWN, format!("Show {remaining} more"))
    };
    row()
        .key("servers-more")
        .role("button")
        .focusable(true)
        .label(words.clone())
        .expanded(expanded)
        .h(28.0)
        .px(10.0)
        .gap(10.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
        .child(text(words).font(TINY).color(look.muted))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.more_servers();
            }
        })
}

/// Opens it in the browser tab, or `outside` in the system's browser.
fn open(port: u16, url: String, outside: bool) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app: &mut App, tx: &mut Tx| {
        let Some(main) = app.main_mut() else { return };
        if let Some(address) = main.open_server(port, &url, outside)
            && tx.open_url(&address).is_err()
        {
            main.notify(Notice::error("Unable to open in browser").text(address));
        }
    }
}

fn server_row(look: &Look, main: &Main, server: &LocalServer) -> El {
    let port = server.port;
    let address = format!("localhost:{port}");
    let subtitle = match main.forwarded_to(port) {
        Some(local) => format!("Forwarded to :{local}"),
        None => server.process.clone().unwrap_or_else(|| {
            let who = if server.terminal_thread.is_none() {
                "Agent"
            } else {
                "Terminal"
            };
            who.to_owned()
        }),
    };
    let dot = el()
        .absolute(11.0, -1.0)
        .size(6.0, 6.0)
        .radius(3.0)
        .fill(look.done);
    let sign = el()
        .size(16.0, 16.0)
        .child(icon(&icons::GLOBE, 16.0).color(look.muted))
        .child(dot);
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(address.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        )
        .child(
            text(subtitle.clone())
                .font(TINY)
                .color(look.muted)
                .truncate(),
        );
    let help = if main.browser_supported() {
        if cfg!(target_os = "macos") {
            "Open in the browser panel. ⌘-click for your browser."
        } else {
            "Open in the browser panel. Ctrl-click for your browser."
        }
    } else {
        "Open in your browser."
    };
    let mut press = row()
        .key("open-server")
        .role("button")
        .label(format!("{address} {subtitle}"))
        .help(help)
        .grow(1.0)
        .min_w(0.0)
        .px(10.0)
        .py(5.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .child(sign)
        .child(words);
    press = if main.may_open_servers() {
        press
            .focusable(true)
            .hover_fill(look.hover)
            .on_press(open(port, server.url.clone(), false))
            .on_press_with(Mods::CMD, open(port, server.url.clone(), true))
            .on_middle_press(open(port, server.url.clone(), true))
    } else {
        press.disabled(true).opacity(0.5)
    };
    row()
        .key(format!("server:{:?}:{}", server.pid, server.address()))
        .items_center()
        .pr(4.0)
        .child(press)
        .children(
            main.can_forward()
                .then(|| forward_button(look, main, port, &address)),
        )
        .children(
            server
                .pid
                .filter(|_| main.may_stop_server(server))
                .map(|pid| stop_button(look, main, pid, port, &address)),
        )
}

fn action(key: &str, name: String, busy: bool, sign: &'static Icon, ink: Color, look: &Look) -> El {
    let drawn = if busy {
        Spinner::new().size(14.0).color(look.muted).build(&look.kit)
    } else {
        icon(sign, 14.0).color(ink)
    };
    el().key(key.to_owned())
        .role("button")
        .label(name)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .child(drawn)
}

fn forward_button(look: &Look, main: &Main, port: u16, address: &str) -> El {
    let local = main.forwarded_to(port);
    let waiting = main.forwarding();
    let (name, help, ink) = match local {
        Some(local) => (
            format!("Stop forwarding {address}"),
            format!("Forwarded to localhost:{local} on this machine. Click to stop."),
            look.link,
        ),
        None => (
            format!("Forward {address} to this machine"),
            "Forward to this machine, for any app here".to_owned(),
            look.muted,
        ),
    };
    let button = action(
        "forward-server",
        name,
        waiting == Some(port),
        &icons::PLUG,
        ink,
        look,
    )
    .checked(local.is_some())
    .help(help);
    if waiting.is_some() {
        return button.disabled(true);
    }
    button
        .focusable(true)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            let Some(main) = app.main_mut() else { return };
            if main.forwarded_to(port).is_some() {
                main.stop_forwarding(port);
            } else {
                main.forward_port(port, None);
            }
        })
}

fn stop_button(look: &Look, main: &Main, pid: u32, port: u16, address: &str) -> El {
    let stopping = main.stopping_server();
    let button = action(
        "stop-server",
        format!("Stop {address}"),
        stopping == Some((pid, port)),
        &icons::STOP,
        look.muted,
        look,
    )
    .help("Stop server");
    if stopping.is_some() {
        return button.disabled(true);
    }
    button
        .focusable(true)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.stop_server(pid, port);
            }
        })
}
