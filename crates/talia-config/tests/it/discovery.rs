//! The addresses and SSH targets of made-up machines, against what upstream
//! finds on the same ones (`tests/upstream/discovery.sh`), and in the config.

use std::collections::HashSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures_util::stream::{self, BoxStream};
use serde_json::{Map, Value, json};
use talia_app::{Feature, HomeDoor, Registry, Route, RpcRequest, ServedAddress};
use talia_config::discovery::direct::{Bound, bound_endpoints, drop_shadowed, isolated_bridges};
use talia_config::discovery::machine::{Machine, ThisMachine};
use talia_config::discovery::{HomeNetwork, Interface, remote_open};
use talia_config::{ConfigFeature, Host};
use talia_prims::ManualClock;
use tokio::sync::watch;

use super::{Server, server_on, server_publishing, started};

#[derive(Clone, Default)]
struct Made {
    interfaces: Vec<Interface>,
    status: Option<String>,
    prefs: Option<String>,
    listening: Vec<String>,
    local_host_name: String,
    hostname: String,
    username: Option<String>,
    linux: bool,
    cloud: bool,
    /// What `tailscale` was asked, one line a call.
    asked: Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl Machine for Made {
    fn interfaces(&self) -> Vec<Interface> {
        self.interfaces.clone()
    }
    fn sysfs_net(&self) -> &Path {
        Path::new("/nonexistent")
    }
    async fn resolved_addresses(&self) -> Vec<IpAddr> {
        Vec::new()
    }
    async fn listens(&self, address: &str, port: u16) -> bool {
        port == 22 && self.listening.iter().any(|a| a == address)
    }
    async fn tailscale(&self, args: &[&str]) -> Option<String> {
        self.asked
            .lock()
            .expect("not poisoned")
            .push(args.join(" "));
        if args[0] == "debug" {
            self.prefs.clone()
        } else {
            self.status.clone()
        }
    }
    async fn local_host_name(&self) -> Option<String> {
        (!self.local_host_name.is_empty()).then(|| self.local_host_name.clone())
    }
    async fn in_a_cloud(&self) -> bool {
        self.cloud
    }
    fn hostname(&self) -> String {
        self.hostname.clone()
    }
    fn username(&self) -> Option<String> {
        self.username.clone()
    }
    fn linux(&self) -> bool {
        self.linux
    }
}

fn read(path: &str) -> Value {
    let path = format!("{}/tests/upstream/{path}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_slice(&std::fs::read(path).expect("a recording")).expect("JSON")
}

fn address(value: &Value) -> IpAddr {
    value.as_str().expect("an address").parse().expect("an IP")
}

/// As Node's `os.networkInterfaces()` writes them.
fn interfaces(value: &Value) -> Vec<Interface> {
    value
        .as_object()
        .expect("by name")
        .iter()
        .map(|(name, entries)| {
            let entries = entries.as_array().expect("entries");
            let mac = entries[0]["mac"].as_str().expect("a mac");
            let mac: Vec<u8> = mac
                .split(':')
                .map(|byte| u8::from_str_radix(byte, 16).expect("hex"))
                .collect();
            Interface {
                name: name.clone(),
                addresses: entries.iter().map(|e| address(&e["address"])).collect(),
                mac: mac.try_into().expect("six bytes"),
                internal: entries[0]["internal"] == true,
            }
        })
        .collect()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("a list")
        .iter()
        .map(|item| item.as_str().expect("text").to_owned())
        .collect()
}

#[test]
fn direct_endpoints_are_those_upstream_tells() {
    let cases = read("discovery/cases.json");
    let expected = read("expected/discovery.json");
    let cases = cases["direct"].as_array().expect("cases");
    assert_eq!(
        cases.len(),
        expected["direct"].as_array().map_or(0, Vec::len)
    );
    for (case, expected) in cases
        .iter()
        .zip(expected["direct"].as_array().expect("answers"))
    {
        let interfaces = interfaces(&case["interfaces"]);
        let isolated: HashSet<String> = strings(&case["isolatedBridges"]).into_iter().collect();
        let found = bound_endpoints(&Bound {
            host: case["host"].as_str(),
            port: 3773,
            linux: case["platform"] == "linux",
            interfaces: &interfaces,
            on_cloud_vm: case["onCloudVm"] == true,
            isolated_bridges: &isolated,
        });
        assert_eq!(
            Value::Array(found),
            expected["endpoints"],
            "{}",
            case["name"]
        );
    }
}

#[tokio::test]
async fn ssh_targets_are_those_upstream_finds() {
    let cases = read("discovery/cases.json");
    let expected = read("expected/discovery.json");
    let cases = cases["remote"].as_array().expect("cases");
    assert_eq!(
        cases.len(),
        expected["remote"].as_array().map_or(0, Vec::len)
    );
    for (case, expected) in cases
        .iter()
        .zip(expected["remote"].as_array().expect("answers"))
    {
        let tunnel = strings(&case["tunnel"]);
        let machine = Made {
            // One interface an address, without a link layer for a tunnel's.
            interfaces: strings(&case["addresses"])
                .iter()
                .enumerate()
                .map(|(index, a)| Interface {
                    name: format!("net{index}"),
                    addresses: vec![a.parse().expect("an IP")],
                    mac: if tunnel.contains(a) { [0; 6] } else { [2; 6] },
                    internal: false,
                })
                .collect(),
            status: case["status"].as_str().map(ToOwned::to_owned),
            prefs: case["prefs"].as_str().map(ToOwned::to_owned),
            listening: strings(&case["listening"]),
            local_host_name: if case["platform"] == "darwin" {
                case["localHostName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            } else {
                String::new()
            },
            hostname: case["hostname"].as_str().unwrap_or_default().to_owned(),
            username: case["username"].as_str().map(ToOwned::to_owned),
            ..Made::default()
        };
        let found = remote_open::discover(&machine).await;
        assert_eq!(Value::Array(found), expected["targets"], "{}", case["name"]);
    }
}

/// A folder as `/sys/class/net` is: `br-lan` holds the card, `br-docker` only a
/// virtual pair, `br-vlan` a VLAN on the card.
#[test]
fn a_bridge_without_a_network_card_is_left_out() {
    let root = tempfile::tempdir().expect("a folder");
    let dir = |path: &str| std::fs::create_dir_all(root.path().join(path)).expect("made");
    dir("eth0/device");
    dir("br-lan/bridge");
    dir("br-lan/brif/eth0");
    dir("br-docker/bridge");
    dir("br-docker/brif/veth1");
    dir("veth1");
    dir("br-vlan/bridge");
    dir("br-vlan/brif/eth0.5");
    dir("eth0.5/lower_eth0");
    dir("br-empty/bridge");
    let names = ["eth0", "br-lan", "br-docker", "br-vlan", "br-empty"];
    let mut found: Vec<_> = isolated_bridges(root.path(), &names).into_iter().collect();
    found.sort();
    assert_eq!(found, ["br-docker", "br-empty"]);
}

/// `tailscale` of the tests: a script.
fn scripted(folder: &Path, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let program = folder.join("tailscale");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("written");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("set");
    program
}

#[tokio::test]
async fn tailscale_is_asked_and_its_failure_is_no_answer() {
    let folder = tempfile::tempdir().expect("a folder");
    let said = ThisMachine::with_tailscale(scripted(folder.path(), "echo \"$1 $2\""));
    assert_eq!(
        said.tailscale(&["status", "--json"]).await.as_deref(),
        Some("status --json\n")
    );
    let other = tempfile::tempdir().expect("a folder");
    let failed = ThisMachine::with_tailscale(scripted(other.path(), "echo half; exit 1"));
    assert_eq!(failed.tailscale(&["status"]).await, None);
    let none = ThisMachine::with_tailscale(folder.path().join("missing"));
    assert_eq!(none.tailscale(&["status"]).await, None);
}

fn network() -> Made {
    Made {
        interfaces: vec![
            Interface {
                name: "lo".to_owned(),
                addresses: vec![IpAddr::from([127, 0, 0, 1])],
                mac: [0; 6],
                internal: true,
            },
            Interface {
                name: "eth0".to_owned(),
                addresses: vec![IpAddr::from([192, 168, 1, 20])],
                mac: [2; 6],
                internal: false,
            },
        ],
        listening: vec!["192.168.1.20".to_owned()],
        hostname: "box".to_owned(),
        username: Some("ann".to_owned()),
        linux: true,
        ..Made::default()
    }
}

fn server(host: &str, machine: Made, private_only: bool) -> Server {
    let config = ConfigFeature::with_machine(Host::default(), Arc::new(machine))
        .private_network_only(private_only);
    server_on(Map::new(), false, Some(host), Some(config))
}

fn lan() -> Value {
    json!([{ "kind": "lan", "httpBaseUrl": "http://192.168.1.20:3773/" }])
}

fn mdns() -> Value {
    json!([{ "kind": "mdns", "host": "box.local", "username": "ann" }])
}

#[tokio::test]
async fn the_config_tells_what_reaches_the_server() {
    let server_ = server("0.0.0.0", network(), false);
    let config = server_.call("server.getConfig").await;
    assert_eq!(config["directEndpoints"], lan());
    assert_eq!(config["remoteOpenTargets"], mdns());

    // A server on this machine alone has no address to tell, but its machine
    // can still be opened over SSH.
    let loopback = server("127.0.0.1", network(), false);
    let config = loopback.call("server.getConfig").await;
    assert_eq!(config["directEndpoints"], json!([]));
    assert_eq!(config["remoteOpenTargets"], mdns());
}

#[tokio::test]
async fn a_cloud_machine_that_was_not_asked_to_listen_offers_no_lan_address() {
    let cloud = Made {
        cloud: true,
        ..network()
    };
    let config = server("0.0.0.0", cloud.clone(), true)
        .call("server.getConfig")
        .await;
    assert_eq!(config["directEndpoints"], json!([]));
    // Named by the user, the address is told.
    let config = server("0.0.0.0", cloud, false)
        .call("server.getConfig")
        .await;
    assert_eq!(config["directEndpoints"], lan());
}

/// A made-up publication, as `--tailscale-serve` has one.
#[derive(Clone)]
struct Published(Arc<watch::Sender<Option<String>>>);

impl ServedAddress for Published {
    fn current(&self) -> Option<String> {
        self.0.borrow().clone()
    }
    fn changes(&self) -> BoxStream<'static, Option<String>> {
        Box::pin(stream::unfold(
            (self.0.subscribe(), true),
            |(mut address, first)| async move {
                if !first {
                    address.changed().await.ok()?;
                }
                let now = address.borrow_and_update().clone();
                Some((now, (address, false)))
            },
        ))
    }
}

impl Feature for Published {
    fn name(&self) -> &'static str {
        "test publication"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ServedAddress>(Arc::new(self.clone()));
    }
}

#[tokio::test]
async fn the_published_address_is_one_more_of_the_direct_ones() {
    let url = "https://box.tail.ts.net/";
    let tailnet = json!({ "kind": "tailnet", "httpBaseUrl": url });
    let both = json!([lan()[0], tailnet]);
    let published = Published(Arc::new(watch::Sender::new(Some(url.to_owned()))));
    let config = ConfigFeature::with_machine(Host::default(), Arc::new(network()));
    let server_ = server_publishing(config, &published);
    let config = server_.call("server.getConfig").await;
    assert_eq!(config["directEndpoints"], both);

    // The stream sends the whole list again when the address goes and comes.
    let mut deltas =
        server_.subscribe_with("subscribeServerConfig", json!({ "discoveryDeltas": true }));
    assert_eq!(deltas.next().await["config"]["directEndpoints"], both);
    let update = |endpoints: Value| {
        json!({ "version": 1, "type": "discoveryUpdated",
            "payload": { "directEndpoints": endpoints } })
    };
    published.0.send_replace(None);
    assert_eq!(deltas.next().await, update(lan()));
    published.0.send_replace(Some(url.to_owned()));
    assert_eq!(deltas.next().await, update(both));

    // At the server's own port it takes the place of the plain one.
    let url = "https://box.tail.ts.net:3773/";
    let tailnet = json!({ "kind": "tailnet", "httpBaseUrl": url });
    let plain = json!({ "kind": "tailnet", "httpBaseUrl": "http://100.64.1.2:3773/" });
    let mut machine = network();
    machine.interfaces.push(Interface {
        name: "tailscale0".to_owned(),
        addresses: vec![IpAddr::from([100, 64, 1, 2])],
        mac: [0; 6],
        internal: false,
    });
    let published = Published(Arc::new(watch::Sender::new(Some(url.to_owned()))));
    let config = ConfigFeature::with_machine(Host::default(), Arc::new(machine));
    let server_ = server_publishing(config, &published);
    let config = server_.call("server.getConfig").await;
    assert_eq!(config["directEndpoints"], json!([lan()[0], tailnet]));
    let mut deltas =
        server_.subscribe_with("subscribeServerConfig", json!({ "discoveryDeltas": true }));
    deltas.next().await;
    published.0.send_replace(None);
    assert_eq!(deltas.next().await, update(json!([lan()[0], plain])));
}

#[test]
fn serve_on_the_servers_own_port_leaves_no_plain_tailnet_address() {
    let lan = json!({ "kind": "lan", "httpBaseUrl": "http://192.168.1.10:3773/" });
    // A provider's network can use Tailscale's numbers.
    let shared = json!({ "kind": "lan", "httpBaseUrl": "http://100.100.1.2:3773/" });
    let tailnet = json!({ "kind": "tailnet", "httpBaseUrl": "http://100.64.1.2:3773/" });
    let all = [lan.clone(), tailnet, shared.clone()];
    let left = |mut endpoints: Vec<Value>, served: &str| {
        drop_shadowed(&mut endpoints, served, 3773);
        endpoints
    };
    let own_port = "https://box.tail.ts.net:3773/";
    assert_eq!(left(all.to_vec(), own_port), [lan.clone(), shared.clone()]);
    assert_eq!(left(all.to_vec(), "https://box.tail.ts.net/"), all);
    assert_eq!(left(all.to_vec(), "https://box.tail.ts.net:8443/"), all);
    // Tailscale's own, on an interface that does not say so.
    assert_eq!(left(vec![lan.clone(), shared], own_port), [lan]);
}

#[tokio::test]
async fn the_stream_does_not_wait_for_ssh_and_sends_it_after() {
    let server_ = server("0.0.0.0", network(), false);
    let mut deltas =
        server_.subscribe_with("subscribeServerConfig", json!({ "discoveryDeltas": true }));
    let first = deltas.next().await;
    assert_eq!(first["type"], "snapshot");
    assert_eq!(first["config"]["directEndpoints"], lan());
    assert_eq!(first["config"]["remoteOpenTargets"], json!([]));
    let next = deltas.next().await;
    assert_eq!(
        next,
        json!({ "version": 1, "type": "discoveryUpdated",
            "payload": { "remoteOpenTargets": mdns() } })
    );

    // A client without deltas gets the whole config again.
    let server_ = server("0.0.0.0", network(), false);
    let mut whole = server_.subscribe("subscribeServerConfig");
    assert_eq!(whole.next().await["config"]["remoteOpenTargets"], json!([]));
    let next = whole.next().await;
    assert_eq!(next["type"], "snapshot");
    assert_eq!(next["config"]["remoteOpenTargets"], mdns());

    // Once found they are in the first message, and nothing follows them.
    let mut again = server_.subscribe("subscribeServerConfig");
    assert_eq!(again.next().await["config"]["remoteOpenTargets"], mdns());
}

/// A client on a direct route is told the larger limit of a file, also in the
/// snapshot that a rename sends.
#[tokio::test]
async fn a_direct_connection_is_told_it_may_upload_more() {
    let server_ = server("0.0.0.0", network(), false);
    let asked = |method: &str, route: Route| {
        let mut request = RpcRequest::local(method, json!({}));
        let mut session = (*request.session).clone();
        session.set_route(route);
        request.session = Arc::new(session);
        request
    };
    let limit = |config: &Value| {
        config["environment"]["capabilities"]["fileAttachments"]["maxUploadBytes"].clone()
    };
    for (route, expected) in [
        (Route::Relayed, json!({ "maxUploadBytes": 52_428_800 })),
        (
            Route::Direct,
            json!({ "maxUploadBytes": 2_147_483_648_u64 }),
        ),
        (
            Route::TailscalePeer,
            json!({ "maxUploadBytes": 2_147_483_648_u64, "tailscalePeer": true }),
        ),
    ] {
        let request = asked("server.getConfig", route);
        let config = server_.app.rpc.call(request).await.expect("a config");
        assert_eq!(
            config["environment"]["capabilities"]["fileAttachments"],
            expected
        );
    }
    let request = asked("subscribeServerConfig", Route::Direct);
    let mut stream = server_.subscribe_request(request);
    assert_eq!(
        limit(&stream.next().await["config"]),
        json!(2_147_483_648_u64)
    );
    server_.settings.name("renamed");
    server_
        .events
        .send(json!({ "version": 1, "type": "settingsUpdated", "payload": { "settings": {} } }))
        .expect("listening");
    let renamed = stream.next().await;
    assert_eq!(renamed["config"]["environment"]["label"], "renamed");
    assert_eq!(limit(&renamed["config"]), json!(2_147_483_648_u64));
}

/// The port that is open at home for the devices of the Talia Connect account.
struct Door(Arc<watch::Sender<Vec<Value>>>);

impl HomeDoor for Door {
    fn possible(&self) -> bool {
        true
    }
    fn endpoints(&self) -> watch::Receiver<Vec<Value>> {
        self.0.subscribe()
    }
}

impl Feature for Door {
    fn name(&self) -> &'static str {
        "test door"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn HomeDoor>(Arc::new(Self(self.0.clone())));
    }
}

/// Nobody else gets in there, so nobody else is told.
#[tokio::test]
async fn the_port_for_the_account_is_told_to_its_devices_alone() {
    let mut at = lan()[0].clone();
    at["accountOnly"] = json!(true);
    let open = Arc::new(watch::Sender::new(vec![at.clone()]));
    let config = ConfigFeature::with_machine(Host::default(), Arc::new(network()));
    let door = Door(open.clone());
    let server_ = started(Map::new(), false, None, Some(config), Some(&door));
    let asked = |method: &str, of_account: bool| {
        let mut request = RpcRequest::local(method, json!({ "discoveryDeltas": true }));
        let mut session = (*request.session).clone();
        session.set_of_account(of_account);
        request.session = Arc::new(session);
        request
    };
    for (of_account, told) in [(false, json!([])), (true, json!([at]))] {
        let request = asked("server.getConfig", of_account);
        let config = server_.app.rpc.call(request).await.expect("a config");
        assert_eq!(config["directEndpoints"], told);
    }

    // It is told when the port is shut and opened, and the mark stays.
    let mut deltas = server_.subscribe_request(asked("subscribeServerConfig", true));
    assert_eq!(
        deltas.next().await["config"]["directEndpoints"],
        json!([at])
    );
    for now in [Vec::new(), vec![at]] {
        open.send_replace(now.clone());
        let next = loop {
            let next = deltas.next().await;
            if next["payload"].get("directEndpoints").is_some() {
                break next;
            }
        };
        assert_eq!(next["payload"]["directEndpoints"], json!(now));
    }
}

#[tokio::test]
async fn a_home_network_is_what_other_devices_there_share() {
    let clock = ManualClock::at(0);
    let home = HomeNetwork::new(Arc::new(network()));
    assert_eq!(json!(home.endpoints(&clock, 3773).await), lan());
    // The neighbours of a cloud machine are strangers.
    let cloud = Made {
        cloud: true,
        ..network()
    };
    let home = HomeNetwork::new(Arc::new(cloud));
    assert_eq!(json!(home.endpoints(&clock, 3773).await), json!([]));
}
