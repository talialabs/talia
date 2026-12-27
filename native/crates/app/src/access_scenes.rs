//! Letting other devices in: pairing links, the list of devices, revoking: made-up data for its
//! pictures. The codes are invented and pair with nothing.

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::access::{Ask, NewLink, Reply, SCOPES, Secret};
use talia_native_client::connect::SignIn;
use talia_native_client::first_run::{Left, Look as TailnetLook, Stands, Starts};
use talia_native_client::{Action, Event};

use crate::app::access::Choice;
use crate::app::settings::Page;
use crate::app::tailnet::{OwnLines, Question, Shown};
use crate::app::{App, Main, Server};
use crate::scenes::Scene;
use crate::{connect_switch_scenes, settings_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("access", |app| {
        page(app, false, "https://box.example.ts.net")
    }),
    ("access-dark", |app| {
        page(app, true, "https://box.example.ts.net");
    }),
    ("access-this-machine", |app| {
        page(app, false, "http://127.0.0.1:4773");
    }),
    ("access-this-machine-dark", |app| {
        page(app, true, "http://127.0.0.1:4773");
    }),
    ("access-anywhere", |app| anywhere(app, false, true)),
    ("access-anywhere-dark", |app| anywhere(app, true, true)),
    ("access-anywhere-offered", |app| anywhere(app, false, false)),
    ("access-anywhere-offered-dark", |app| {
        anywhere(app, true, false);
    }),
    ("access-network", |app| network(app, false)),
    ("access-network-dark", |app| network(app, true)),
    ("access-tailscale-off", |app| {
        tailscale(app, false, None, None)
    }),
    ("access-tailscale-off-dark", |app| {
        tailscale(app, true, None, None);
    }),
    ("access-tailscale-on", |app| {
        tailscale(app, false, Some(443), None);
    }),
    ("access-tailscale-on-dark", |app| {
        tailscale(app, true, Some(443), None);
    }),
    ("access-tailscale-setup", |app| {
        tailscale(app, false, None, Some(setup(false)));
    }),
    ("access-tailscale-setup-dark", |app| {
        tailscale(app, true, None, Some(setup(false)));
    }),
    ("access-tailscale-refused", |app| {
        tailscale(app, false, None, Some(setup(true)));
    }),
    ("access-tailscale-disable", |app| {
        tailscale(app, false, Some(443), Some(Question::Off));
    }),
    ("access-tailscale-disable-dark", |app| {
        tailscale(app, true, Some(443), Some(Question::Off));
    }),
    ("access-tailscale-managed", managed),
    ("access-tailscale-left", |app| left(app, None, None)),
    ("access-tailscale-network", |app| {
        left(app, Some(443), Some(Stands::OtherNetwork));
    }),
    ("access-tailscale-program", |app| {
        left(app, Some(8443), Some(Stands::OtherProgram));
    }),
    ("access-tailscale-own-lines", own_lines),
    ("access-mcp", |app| {
        agent(app, false, "https://talia.example.com", 0)
    }),
    ("access-mcp-dark", |app| {
        agent(app, true, "https://talia.example.com", 0);
    }),
    ("access-mcp-private", |app| {
        agent(app, false, "https://box.example.ts.net", 0);
    }),
    ("access-mcp-level", |app| {
        agent(app, false, "https://talia.example.com", 1);
    }),
    ("access-mcp-level-dark", |app| {
        agent(app, true, "https://talia.example.com", 1);
    }),
    ("access-mcp-connect", |app| {
        agent(app, false, "https://talia.example.com", 2);
    }),
    ("access-mcp-connect-dark", |app| {
        agent(app, true, "https://talia.example.com", 2);
    }),
    ("access-cloud-off", |app| {
        cloud(app, false, &connect_switch_scenes::unlinked(), 0);
    }),
    ("access-cloud-off-dark", |app| {
        cloud(app, true, &connect_switch_scenes::unlinked(), 0);
    }),
    ("access-cloud-signed-out", |app| {
        cloud(app, false, &connect_switch_scenes::unlinked(), 0);
        app.connect.shows(SignIn::Out { why: None });
    }),
    ("access-cloud-there", |app| {
        cloud(app, false, &connect_switch_scenes::unlinked_for("never"), 0);
    }),
    ("access-cloud-unreached", |app| {
        cloud(app, false, &connect_switch_scenes::linked_unreached(), 0);
    }),
    ("access-cloud-on", |app| {
        cloud(app, false, &connect_switch_scenes::linked_open(), 0);
    }),
    ("access-cloud-claude", |app| {
        cloud(app, false, &connect_switch_scenes::linked_open(), 2);
    }),
    ("access-cloud-claude-dark", |app| {
        cloud(app, true, &connect_switch_scenes::linked_open(), 2);
    }),
    ("access-cloud-url", |app| {
        cloud(app, false, &connect_switch_scenes::linked_open(), 0);
        if let Some(main) = app.main_mut() {
            main.close_mcp_wizard();
        }
    }),
    ("access-new-link", |app| dialog(app, false)),
    ("access-new-link-dark", |app| dialog(app, true)),
    ("access-revoke", |app| revoke(app, false)),
    ("access-revoke-dark", |app| revoke(app, true)),
];

/// The number of the last request about access that was sent.
fn asked(main: &Main) -> Option<u64> {
    let Server::Scripted(actions) = &main.server else {
        return None;
    };
    actions.iter().rev().find_map(|action| match action {
        Action::Access { number, .. } => Some(*number),
        _ => None,
    })
}

fn answer(main: &mut Main, reply: Reply) {
    if let Some(number) = asked(main) {
        let answer = Ok(reply);
        main.heard(Event::Access { number, answer });
    }
}

/// The list as the server's stream sends it first.
#[must_use]
pub fn snapshot() -> Value {
    let standard: Vec<&str> = SCOPES
        .iter()
        .map(|one| one.scope)
        .filter(|scope| *scope != "relay:configure")
        .collect();
    // The scenes' time is 2026-12-21 12:00.
    let device = |id: &str, client: Value, seen: Option<&str>, connected: bool, current: bool| {
        json!({"sessionId": id, "subject": "one-time-token", "scopes": standard,
            "permissions": standard, "method": "bearer-access-token", "client": client,
            "issuedAt": "2026-12-20T12:00:00.000Z", "expiresAt": "2027-01-19T12:00:00.000Z",
            "lastConnectedAt": seen, "connected": connected, "current": current})
    };
    json!({"version": 1, "revision": 1, "type": "snapshot", "payload": {
        "pairingLinks": [
            {"id": "elsewhere", "label": "Spare tablet", "scopes": standard,
             "permissions": standard, "subject": "one-time-token",
             "createdAt": "2026-12-21T11:59:00.000Z", "expiresAt": "2026-12-21T12:02:28.000Z"},
        ],
        "clientSessions": [
            device("this", json!({"label": "talia desktop", "deviceType": "desktop",
                "os": "Linux"}), Some("2026-12-21T11:59:50.000Z"), true, true),
            device("phone", json!({"label": "Phone", "deviceType": "mobile", "os": "iOS",
                "browser": "Safari", "ipAddress": "192.0.2.14"}),
                Some("2026-12-21T10:00:00.000Z"), false, false),
            device("browser", json!({"deviceType": "desktop", "os": "macOS",
                "browser": "Chrome"}), None, false, false),
        ],
        "connectDevices": []}})
}

pub(crate) fn open(app: &mut App, dark: bool, origin: &str) {
    settings_scenes::limits(app, dark, 46);
    // A link's time runs by the app's clock, which is today's when a picture is drawn.
    let clock = app.time();
    if let Some(main) = app.main_mut() {
        main.show_origin(origin);
        main.note_access_time(clock);
        main.open_settings(Page::Access);
        let local = origin.starts_with("http://127.");
        may_everything(
            main,
            if local {
                "loopback-browser"
            } else {
                "remote-reachable"
            },
        );
    }
}

/// The server says what this session may do, which is asked each time the page opens.
pub fn may_everything(main: &mut Main, policy: &str) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Access {
            number,
            ask: Ask::Session,
        } => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let scopes = SCOPES.iter().map(|one| one.scope.to_owned()).collect();
        let policy = Some(policy.to_owned());
        let answer = Ok(Reply::Session { scopes, policy });
        main.heard(Event::Access { number, answer });
    }
}

/// The page with a link just made.
pub(crate) fn page(app: &mut App, dark: bool, origin: &str) {
    open(app, dark, origin);
    if let Some(main) = app.main_mut() {
        main.access_event(&snapshot());
        main.new_pairing_link();
        main.create_pairing_link();
        answer(
            main,
            Reply::Link(NewLink {
                id: "made".into(),
                code: Secret::new("EXAMPLE2CODE"),
                expires: i64::MAX,
            }),
        );
        main.access_event(&json!({"type": "pairingLinkUpserted", "payload": {
            "id": "made", "label": "Living room iPad", "scopes": ["orchestration:read"],
            "subject": "one-time-token", "createdAt": "2026-12-21T12:00:00.000Z",
            "expiresAt": "2026-12-21T12:04:59.000Z"}}));
    }
}

/// A link just made on a machine whose Talia Connect tunnel is open, with that address or before it
/// was chosen.
fn anywhere(app: &mut App, dark: bool, chosen: bool) {
    page(app, dark, "http://192.0.2.10:4773");
    app.connect.shows(connect_switch_scenes::signed_in());
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.ask_connect_state(now);
        connect_switch_scenes::says(main, &connect_switch_scenes::linked_open());
        if chosen {
            main.choose_link_address(
                "made",
                &format!("https://{}", connect_switch_scenes::ANYWHERE),
            );
        }
    }
}

/// A server that others reach: the addresses it lists, all of them shown. The numbers are those
/// set aside for documentation.
fn network(app: &mut App, dark: bool) {
    open(app, dark, "https://box.example.ts.net");
    if let Some(main) = app.main_mut() {
        let mut config = settings_scenes::config(46);
        config["directEndpoints"] = json!([
            {"kind": "lan", "httpBaseUrl": "http://192.0.2.10:4773/"},
            {"kind": "tailnet", "httpBaseUrl": "http://198.51.100.7:4773/"},
            {"kind": "tailnet", "httpBaseUrl": "https://box.example.ts.net/"},
        ]);
        main.set_config(&config);
        main.access_event(&snapshot());
        main.toggle_addresses();
    }
}

/// The switch of this computer's server, published at a port or not, and a question before it.
fn tailscale(app: &mut App, dark: bool, on: Option<u16>, question: Option<Question>) {
    open(app, dark, "http://127.0.0.1:4773");
    app.show_as_own();
    if let Some(main) = app.main_mut() {
        let mut config = settings_scenes::config(46);
        let https = json!({"kind": "tailnet", "httpBaseUrl": "https://box.example.ts.net/"});
        config["directEndpoints"] = on.map_or_else(|| json!([]), |_| json!([https]));
        main.set_config(&config);
        main.access_event(&snapshot());
    }
    app.show_tailnet(Shown::new(Starts::App, on), question);
}

fn setup(funnel: bool) -> Question {
    let look = if funnel {
        TailnetLook {
            refused: Some(
                "Tailscale Funnel is on for port 443: talia would be open to the whole internet, \
                 not only to your tailnet. Switch Funnel off for this port, or choose another one."
                    .to_owned(),
            ),
            ..TailnetLook::default()
        }
    } else {
        TailnetLook {
            address: Some("https://box.example.ts.net".to_owned()),
            ..TailnetLook::default()
        }
    };
    Question::On {
        port: Box::new(TextEdit::new("443")),
        checked: Some((443, look)),
        checking: None,
    }
}

fn managed(app: &mut App) {
    tailscale(app, false, None, None);
    let shown = Shown {
        managed: Some("Example's policy does not allow connecting from other devices.".to_owned()),
        ..Shown::new(Starts::Service, None)
    };
    app.show_tailnet(shown, None);
}

/// Off, with a route that Tailscale did not take down yet.
fn left(app: &mut App, on: Option<u16>, stands: Option<Stands>) {
    tailscale(app, false, None, None);
    let left = Left {
        serve_port: 443,
        local_port: 4773,
        stands,
    };
    let shown = Shown {
        left: Some(left),
        ..Shown::new(Starts::App, on)
    };
    app.show_tailnet(shown, None);
}

/// A service whose file has a line of somebody's own.
fn own_lines(app: &mut App) {
    tailscale(app, false, Some(443), None);
    let shown = Shown {
        own_lines: OwnLines::Go(
            "Note: the unit file is written anew. Lines that go: Nice=5. Lines of your own belong \
             into `systemctl --user edit talia.service`: those are kept."
                .to_owned(),
        ),
        ..Shown::new(Starts::Service, Some(443))
    };
    app.show_tailnet(shown, Some(Question::Off));
}

/// "Use in another app (MCP)" after so many presses of "Next", the last with a code.
fn agent(app: &mut App, dark: bool, origin: &str, steps: u8) {
    open(app, dark, origin);
    wizard(app, steps);
}

/// The same for a machine that this app reaches at its own address, and whose Talia Connect stands so.
fn cloud(app: &mut App, dark: bool, state: &Value, steps: u8) {
    open(app, dark, "http://127.0.0.1:4773");
    app.connect.shows(connect_switch_scenes::signed_in());
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.ask_connect_state(now);
        connect_switch_scenes::says(main, state);
    }
    wizard(app, steps);
}

fn wizard(app: &mut App, steps: u8) {
    if let Some(main) = app.main_mut() {
        let mut config = settings_scenes::config(46);
        config["environment"]["capabilities"]["mcpApprovalCodes"] = json!(true);
        main.set_config(&config);
        main.access_event(&snapshot());
        main.open_mcp_wizard();
        if steps > 0 {
            // Claude.
            main.choose_agent(Choice::App(1));
            main.mcp_next();
        }
        if steps > 1 {
            main.mcp_next();
            main.get_approval_code();
            answer(main, Reply::Code(Secret::new("EXAMPLE2CODE")));
        }
    }
}

fn dialog(app: &mut App, dark: bool) {
    open(app, dark, "https://box.example.ts.net");
    if let Some(main) = app.main_mut() {
        main.access_event(&snapshot());
        main.new_pairing_link();
        main.toggle_customize();
    }
}

fn revoke(app: &mut App, dark: bool) {
    open(app, dark, "https://box.example.ts.net");
    let now = app.now;
    if let Some(main) = app.main_mut() {
        main.access_event(&snapshot());
        main.ask_revoke("phone", now);
    }
}
