use serde_json::{Value, json};
use talia_tailscale::parse::{self, Holder, Target};

use crate::rows;

#[test]
fn status_is_read_as_upstream_reads_it() {
    for row in rows("status") {
        let input = row["input"].as_str().expect("text");
        let parsed = parse::status(input);
        let parsed = serde_json::to_value(parsed).expect("json");
        assert_eq!(parsed, row["parsed"], "{input}");
    }
}

#[test]
fn https_addresses_are_built_as_upstream_builds_them() {
    for row in rows("bases") {
        let name = row["magicDnsName"].as_str().expect("text");
        let port = u16::try_from(row["servePort"].as_u64().expect("a port")).expect("a port");
        let url = parse::https_base_url(name, port);
        assert_eq!(json!(url), row["url"], "{name} {port}");
    }
}

fn holder(holder: &Holder) -> Value {
    match holder {
        Holder::Ours => json!({ "ours": true }),
        Holder::Other => json!({ "ours": false }),
        Holder::Loopback { host, port } => {
            json!({ "ours": false, "loopback": { "host": host, "port": port } })
        }
    }
}

#[test]
fn serve_routes_and_holders_are_upstreams() {
    for row in rows("serves") {
        let input = row["input"].as_str().expect("text");
        let target = Target {
            host: row["target"]["host"].as_str().expect("text").to_owned(),
            port: u16::try_from(row["target"]["port"].as_u64().expect("a port")).expect("a port"),
        };
        let serve_port = u16::try_from(row["servePort"].as_u64().expect("a port")).expect("a port");
        let routes = serde_json::to_value(parse::routes_to(input, &target)).expect("json");
        assert_eq!(routes, row["routes"], "routes of {input} to {target:?}");
        let holders = parse::root_holders(input, serve_port, &target)
            .map(|holders| holders.iter().map(holder).collect::<Vec<_>>());
        assert_eq!(
            json!(holders),
            row["holders"],
            "holders of {serve_port} in {input} to {target:?}"
        );
    }
}
