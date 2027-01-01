//! Talia Connect: made-up accounts and machines for the pictures.

use std::sync::Arc;

use rune::TextEdit;
use talia_native_client::Machine;
use talia_native_client::client::{InUse, Unencrypted};
use talia_native_client::connect::{Apps, Linked, Listed, Reach, Roster, SignIn, Step, saved};
use talia_native_client::failure::Cause;
use talia_native_client::machines_map::{Focus, node_id};
use talia_native_client::routes::{Beside, Found, FoundWays};

use crate::app::settings::Page;
use crate::app::ssh::Form;
use crate::app::{App, Main, Pairing, Screen};
use crate::environments;
use crate::scenes::Scene;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("connect-settings", |app| settings(app, false)),
    ("connect-settings-dark", |app| settings(app, true)),
    ("connect-settings-in", |app| {
        signed_in(app, false, Page::Home)
    }),
    ("connect-settings-in-dark", |app| {
        signed_in(app, true, Page::Home)
    }),
    ("connect-signed-out", |app| signed_out(app, false)),
    ("connect-signed-out-dark", |app| signed_out(app, true)),
    ("connect-browser", |app| browser(app, false)),
    ("connect-browser-dark", |app| browser(app, true)),
    ("connect-environments", |app| listed(app, false)),
    ("connect-environments-dark", |app| listed(app, true)),
    ("connect-out", |app| out(app, false)),
    ("connect-out-dark", |app| out(app, true)),
    ("connect-apart", |app| apart(app, false)),
    ("connect-apart-dark", |app| apart(app, true)),
    ("connect-remove", |app| remove(app, false)),
    ("connect-remove-dark", |app| remove(app, true)),
    ("connect-account", |app| account(app, false)),
    ("connect-account-dark", |app| account(app, true)),
    ("connect-account-before", |app| account_before(app, false)),
    ("connect-account-before-dark", |app| {
        account_before(app, true);
    }),
    ("connect-account-out", |app| account_out(app, false)),
    ("connect-account-out-dark", |app| account_out(app, true)),
    ("connect-account-ended", |app| account_ended(app, false)),
    ("connect-account-ended-dark", |app| account_ended(app, true)),
    ("connect-no-other", |app| no_other(app, false)),
    ("connect-no-other-dark", |app| no_other(app, true)),
    ("connect-deregister", |app| deregister(app, false)),
    ("connect-deregister-dark", |app| deregister(app, true)),
    ("connect-sign-out", |app| sign_out(app, false)),
    ("connect-sign-out-dark", |app| sign_out(app, true)),
    ("connect-map", |app| on_map(app, false)),
    ("connect-map-dark", |app| on_map(app, true)),
    ("connect-routes", |app| routes(app, false)),
    ("connect-routes-dark", |app| routes(app, true)),
    ("connect-routes-map", |app| routes_on_map(app, false)),
    ("connect-routes-map-dark", |app| routes_on_map(app, true)),
    ("connect-own-shut", |app| own_shut(app, false)),
    ("connect-own-shut-dark", |app| own_shut(app, true)),
    ("connect-routes-list", |app| routes_list(app, false)),
    ("connect-routes-list-dark", |app| routes_list(app, true)),
    ("connect-routes-details", |app| routes_details(app, false)),
    ("connect-routes-details-dark", |app| {
        routes_details(app, true)
    }),
    ("connect-routes-found", |app| routes_found(app, false)),
    ("connect-routes-found-dark", |app| routes_found(app, true)),
    ("connect-routes-at-home", |app| routes_at_home(app, false)),
    ("connect-routes-at-home-dark", |app| {
        routes_at_home(app, true)
    }),
    ("connect-routes-out", |app| routes_out(app, false)),
    ("connect-routes-out-dark", |app| routes_out(app, true)),
    ("connect-routes-paired", |app| routes_paired(app, false)),
    ("connect-routes-paired-dark", |app| routes_paired(app, true)),
    ("connect-routes-refused", |app| routes_refused(app, false)),
    ("connect-routes-refused-dark", |app| {
        routes_refused(app, true);
    }),
    ("connect-routes-asks", |app| routes_ask(app, false)),
    ("connect-routes-asks-dark", |app| routes_ask(app, true)),
    ("connect-routes-ssh", |app| routes_ssh(app, false)),
    ("connect-routes-ssh-dark", |app| routes_ssh(app, true)),
    ("connect-routes-ssh-map", |app| {
        routes_ssh(app, false);
        app.machines.map.as_list = false;
    }),
    ("connect-routes-ssh-away", |app| {
        routes_ssh_away(app, false);
    }),
    ("connect-routes-ssh-away-dark", |app| {
        routes_ssh_away(app, true);
    }),
    ("connect-routes-ssh-away-map", |app| {
        routes_ssh_away(app, false);
        app.machines.map.as_list = false;
    }),
    ("connect-routes-ssh-removed", |app| {
        routes_ssh_removed(app, false);
    }),
    ("connect-routes-ssh-removed-dark", |app| {
        routes_ssh_removed(app, true);
    }),
    ("connect-routes-ssh-older", |app| {
        routes_ssh_older(app, false);
    }),
    ("connect-routes-ssh-older-dark", |app| {
        routes_ssh_older(app, true);
    }),
    ("connect-routes-remove", |app| routes_remove(app, false)),
    ("connect-routes-remove-dark", |app| routes_remove(app, true)),
    ("connect-route-add", |app| route_add(app, false)),
    ("connect-route-add-dark", |app| route_add(app, true)),
    ("connect-route-add-ssh", |app| route_add_ssh(app, false)),
    ("connect-route-add-ssh-dark", |app| route_add_ssh(app, true)),
    ("connect-first", |app| first(app, false)),
    ("connect-first-dark", |app| first(app, true)),
];

const SIGN_IN: &str = "a-sign-in";

pub(crate) fn machine(id: &str, label: &str, linked_at: &str, reach: Reach) -> Listed {
    Listed {
        linked: Linked {
            environment_id: id.to_owned(),
            label: label.to_owned(),
            origin: format!("https://{id}.example.org"),
            linked_at: talia_native_client::time::millis(linked_at),
            tunnel: true,
        },
        reach,
        named: None,
        other_version: None,
    }
}

/// The account has this many machines, each with a tunnel, and may have `limit`.
pub(crate) fn has_tunnels(app: &mut App, used: usize, limit: usize) {
    let names = ["Studio", "Attic", "Barn", "Shed", "Loft"];
    let machines = names.into_iter().take(used).map(|name| {
        let id = name.to_lowercase();
        machine(&id, name, "2026-12-20T09:00:00Z", Reach::Online)
    });
    app.connect.roster = Arc::new(Roster {
        sign_in: Some(SIGN_IN.to_owned()),
        machines: machines.collect(),
        unusable: Vec::new(),
        tunnels: Some(limit),
        apps: None,
        asking: false,
        problem: None,
    });
}

fn open(app: &mut App, dark: bool, page: Page) {
    environments::scene(app, dark);
    app.machines.map.as_list = true;
    if let Some(main) = app.main_mut() {
        main.open_settings(page);
    }
}

fn settings(app: &mut App, dark: bool) {
    open(app, dark, Page::Home);
    app.connect.shows(SignIn::Out { why: None });
}

fn signed_out(app: &mut App, dark: bool) {
    open(app, dark, Page::Environments);
    app.connect.shows(SignIn::Out { why: None });
}

fn browser(app: &mut App, dark: bool) {
    open(app, dark, Page::Environments);
    app.connect.shows(SignIn::Under(Step::Browser {
        address: "https://app.example.org/connect#state=made-up".to_owned(),
        opened: true,
    }));
}

/// "Studio" is of the account and saved, "Attic" was removed here, and "Barn" is off.
pub(crate) fn signed_in(app: &mut App, dark: bool, page: Page) {
    open(app, dark, page);
    let studio = machine("studio", "Studio", "2026-12-20T09:00:00Z", Reach::Online);
    let session = saved(SIGN_IN, &studio.linked);
    app.machines.known.push(Machine {
        environment_id: session.environment_id,
        label: session.label,
        origin: session.origin,
        current: false,
    });
    app.connect.shows(SignIn::In {
        id: SIGN_IN.to_owned(),
        user: Some("user_1".to_owned()),
        identity: Some("robin@example.org".to_owned()),
    });
    app.connect.roster = Arc::new(Roster {
        sign_in: Some(SIGN_IN.to_owned()),
        machines: vec![
            studio,
            machine("attic", "Attic", "2026-12-21T09:00:00Z", Reach::Online),
            machine(
                "barn",
                "Barn",
                "2026-12-21T10:00:00Z",
                Reach::Offline { why: None },
            ),
        ],
        unusable: Vec::new(),
        tunnels: Some(5),
        apps: Some(Apps {
            confirmed: true,
            ended: Vec::new(),
        }),
        asking: false,
        problem: None,
    });
}

fn listed(app: &mut App, dark: bool) {
    signed_in(app, dark, Page::Environments);
}

/// Talia Connect is out, and "Studio" lets this device in without it.
fn out(app: &mut App, dark: bool) {
    listed(app, dark);
    let until = app.time() + 20 * 60 * 60 * 1000;
    app.connect.shows_without("studio", until);
}

/// "Attic" has an older talia than this app can talk to, and "Barn" a newer one.
fn apart(app: &mut App, dark: bool) {
    listed(app, dark);
    let machines = &mut Arc::make_mut(&mut app.connect.roster).machines;
    machines[1].other_version = Some(Cause::Outdated);
    machines[2].other_version = Some(Cause::Newer);
}

fn remove(app: &mut App, dark: bool) {
    signed_in(app, dark, Page::Environments);
    app.ask_to_remove(Some("studio"));
}

pub(crate) fn account(app: &mut App, dark: bool) {
    signed_in(app, dark, Page::Connect);
    let roster = Arc::make_mut(&mut app.connect.roster);
    roster.machines.truncate(2);
}

/// This app was signed in before the browser told the service of the apps.
fn account_before(app: &mut App, dark: bool) {
    account(app, dark);
    app.knows_apps_scripted(Some(Apps::default()));
}

fn account_out(app: &mut App, dark: bool) {
    open(app, dark, Page::Connect);
    app.connect.shows(SignIn::Out { why: None });
}

/// This computer was signed out from another device.
fn account_ended(app: &mut App, dark: bool) {
    open(app, dark, Page::Connect);
    let why = "Signed out from another device. Sign in again to use Talia Connect in this app. Servers you paired directly have to be paired again.";
    app.connect.shows(SignIn::Out {
        why: Some(why.to_owned()),
    });
}

/// "Use another account" was given up in the browser.
fn no_other(app: &mut App, dark: bool) {
    account_out(app, dark);
    app.connect.no_other = true;
}

fn deregister(app: &mut App, dark: bool) {
    signed_in(app, dark, Page::Connect);
    app.ask_to_deregister(Some("attic"));
}

/// "Studio" has something on its screen that is nowhere else.
fn sign_out(app: &mut App, dark: bool) {
    account(app, dark);
    app.connect.signing_out = Some(vec![
        "“Studio”: notes.txt; what is written on 1 issue".to_owned(),
    ]);
}

fn on_map(app: &mut App, dark: bool) {
    signed_in(app, dark, Page::Environments);
    app.machines.map.as_list = false;
}

/// The workshop is reached over the account while its own address is away; the laptop could be too.
fn routes(app: &mut App, dark: bool) {
    signed_in(app, dark, Page::Environments);
    let online = |id, label| machine(id, label, "2026-12-20T09:00:00Z", Reach::Online);
    let (workshop, laptop) = (online("workshop", "Workshop"), online("laptop", "Laptop"));
    let over_account = saved(SIGN_IN, &workshop.linked).origin;
    let mut known = app.machines.known.iter_mut();
    if let Some(laptop) = known.find(|one| one.environment_id == "laptop") {
        "http://192.168.1.20:3773".clone_into(&mut laptop.origin);
    }
    let own = "https://workshop.example.ts.net:8443".to_owned();
    app.machines
        .has_ways("workshop", vec![own, over_account.clone()]);
    let origin = workshop.linked.origin.clone();
    let roster = Arc::make_mut(&mut app.connect.roster);
    roster.machines.truncate(1);
    roster.machines.extend([workshop, laptop]);
    if let Some(main) = app.main_mut() {
        main.view.way = Some(InUse {
            saved: over_account,
            origin,
            refused: Vec::new(),
            pairs: true,
            quick: false,
        });
    }
}

fn routes_on_map(app: &mut App, dark: bool) {
    routes(app, dark);
    app.machines.map.as_list = false;
}

/// The Keychain did not give the workshop's token, so it is reached over the account.
fn own_shut(app: &mut App, dark: bool) {
    routes(app, dark);
    if let Some(main) = app.main_mut() {
        main.shuts_own_way("https://workshop.example.ts.net:8443", "The Keychain did not give the token: The user name or passphrase you entered is not correct.");
    }
}

const TAILNET: &str = "https://workshop.example.ts.net:8443";
const LAN: &str = "http://192.168.1.20:3773";

/// The workshop has two addresses of its own beside the account, and one takes no sign-in.
fn routes_list(app: &mut App, dark: bool) {
    routes(app, dark);
    let mut over_account = None;
    if let Some(way) = app.main_mut().and_then(|main| main.view.way.as_mut()) {
        way.refused = vec![LAN.to_owned()];
        over_account = Some(way.saved.clone());
    }
    let ways = [LAN, TAILNET].map(str::to_owned).into_iter();
    app.machines
        .has_ways("workshop", ways.chain(over_account).collect());
    app.toggle_ways("workshop");
}

/// The workshop told two addresses itself. The one at home is not encrypted, so it waits for the
/// person's yes.
fn routes_ask(app: &mut App, dark: bool) {
    routes(app, dark);
    if let Some(main) = app.main_mut()
        && let Some(way) = &main.view.way
    {
        main.view.found = Arc::new(two_found(&way.saved));
        main.view.unencrypted.answers = Some(LAN.into());
    }
    app.toggle_ways("workshop");
}

/// The shown machine is reached over the port that it opened at home for the devices of its account.
pub(crate) fn at_the_port_at_home(main: &mut Main) {
    let mut found = two_found("https://relay.example.org");
    found.found[0].account_only = true;
    main.view.found = Arc::new(found);
    main.view.way = Some(InUse {
        saved: LAN.to_owned(),
        origin: LAN.to_owned(),
        refused: Vec::new(),
        pairs: false,
        quick: true,
    });
}

fn two_found(account: &str) -> FoundWays {
    let one = |origin: &str, tailscale| Found {
        origin: origin.to_owned(),
        tailscale,
        held: false,
        sure: false,
        account_only: false,
    };
    FoundWays {
        account: account.to_owned(),
        found: vec![one(LAN, false), one("http://100.80.1.2:3773", true)],
        ..FoundWays::default()
    }
}

/// The person said yes, and the workshop is reached at home.
fn routes_found(app: &mut App, dark: bool) {
    routes(app, dark);
    if let Some(main) = app.main_mut()
        && let Some(way) = main.view.way.as_mut()
    {
        let account = std::mem::replace(&mut way.saved, LAN.to_owned());
        main.view.found = Arc::new(two_found(&account));
        main.view.unencrypted = Unencrypted {
            allowed: true,
            answers: None,
        };
        LAN.clone_into(&mut way.origin);
    }
    app.toggle_ways("workshop");
}

/// The one at home was paired once, and the workshop lets only the devices of its account in there
/// now.
fn routes_at_home(app: &mut App, dark: bool) {
    routes_found(app, dark);
    if let Some(main) = app.main_mut() {
        let found = Arc::make_mut(&mut main.view.found);
        found.paired = vec![found.found[0].clone()];
        found.found[0].account_only = true;
    }
}

/// The workshop lets this device in at home although Talia Connect is out. Nothing is paired then.
fn routes_out(app: &mut App, dark: bool) {
    routes_found(app, dark);
    let until = app.time() + 20 * 60 * 60 * 1000;
    app.connect.shows_without("workshop", until);
}

/// The one at home was paired directly, and the other is being paired.
fn routes_paired(app: &mut App, dark: bool) {
    routes_found(app, dark);
    if let Some(main) = app.main_mut() {
        let found = Arc::make_mut(&mut main.view.found);
        found.paired = vec![found.found[0].clone()];
        main.view.pairing = Some(found.found[1].origin.as_str().into());
    }
}

/// Both were paired directly. The one at home takes no sign-in any more, and over the other nothing
/// can be paired.
fn routes_refused(app: &mut App, dark: bool) {
    routes_found(app, dark);
    if let Some(main) = app.main_mut()
        && let Some(way) = main.view.way.as_mut()
    {
        let found = Arc::make_mut(&mut main.view.found);
        found.paired.clone_from(&found.found);
        way.saved.clone_from(&found.found[1].origin);
        way.origin.clone_from(&way.saved);
        way.refused = vec![LAN.to_owned()];
        way.pairs = false;
    }
}

const SSH: &str = "http://0123456789abcdef.ssh.invalid";

/// Nobody is signed in. The workshop is reached over SSH, told its address on Tailscale there, and
/// is used at that.
fn routes_ssh(app: &mut App, dark: bool) {
    signed_out(app, dark);
    let mut known = app.machines.known.iter_mut();
    if let Some(workshop) = known.find(|one| one.environment_id == "workshop") {
        SSH.clone_into(&mut workshop.origin);
    }
    app.machines.has_ways("workshop", vec![SSH.to_owned()]);
    if let Some(main) = app.main_mut() {
        let found = on_tailscale();
        main.view.way = Some(InUse {
            saved: found.origin.clone(),
            origin: found.origin.clone(),
            refused: Vec::new(),
            pairs: true,
            quick: false,
        });
        main.view.found = Arc::new(given_on_tailscale());
    }
    app.toggle_ways("workshop");
}

fn given_on_tailscale() -> FoundWays {
    FoundWays {
        beside: vec![Beside {
            found: on_tailscale(),
            own: SSH.to_owned(),
        }],
        ..FoundWays::default()
    }
}

fn on_tailscale() -> Found {
    Found {
        origin: "https://workshop.example.ts.net".to_owned(),
        tailscale: true,
        held: true,
        sure: true,
        account_only: false,
    }
}

fn over_ssh_with(app: &mut App, dark: bool, found: FoundWays) {
    routes_ssh(app, dark);
    if let Some(main) = app.main_mut()
        && let Some(way) = main.view.way.as_mut()
    {
        SSH.clone_into(&mut way.saved);
        "http://127.0.0.1:41000".clone_into(&mut way.origin);
        main.view.found = Arc::new(found);
    }
}

/// Tailscale does not get there now, so SSH is used until it does.
fn routes_ssh_away(app: &mut App, dark: bool) {
    over_ssh_with(app, dark, given_on_tailscale());
}

/// The person took that address away.
fn routes_ssh_removed(app: &mut App, dark: bool) {
    let found = FoundWays {
        removed: vec![on_tailscale()],
        ..FoundWays::default()
    };
    over_ssh_with(app, dark, found);
}

/// Its server is too old to let this device in there.
fn routes_ssh_older(app: &mut App, dark: bool) {
    let found = FoundWays {
        older: true,
        ..FoundWays::default()
    };
    over_ssh_with(app, dark, found);
}

/// The same in the details of the map.
fn routes_details(app: &mut App, dark: bool) {
    routes_list(app, dark);
    app.machines.map.as_list = false;
    app.choose_on_map(Focus::Node(node_id("workshop")));
}

fn routes_remove(app: &mut App, dark: bool) {
    routes_list(app, dark);
    app.ask_to_remove_way(Some(("workshop", TAILNET)));
}

/// "Add route" of the laptop, which is in the account too.
fn route_add(app: &mut App, dark: bool) {
    routes(app, dark);
    let mut page = Pairing::default();
    page.expected = Some(("laptop".to_owned(), "Laptop".to_owned()));
    page.adds_route = true;
    // Where "Cancel" leads.
    app.put_aside_scripted("workshop");
    app.screen = Screen::Pairing(Box::new(page));
}

/// The same with the form for SSH, and what came of a try.
fn route_add_ssh(app: &mut App, dark: bool) {
    route_add(app, dark);
    app.connect.roster = Arc::default();
    app.ssh.form = Some(Form {
        host: TextEdit::new("laptop"),
        user: TextEdit::new(""),
        port: TextEdit::new(""),
        found: Vec::new(),
        problem: Some(
            "That host reaches Barn, a different machine. Add it as its own environment instead."
                .to_owned(),
        ),
    });
}

/// The first screen of an app that has no server yet.
fn first(app: &mut App, dark: bool) {
    app.dark = Some(dark);
    app.connect.shows(SignIn::Out { why: None });
}
