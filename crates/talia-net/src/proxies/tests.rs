use std::collections::HashMap;

use serde_json::Value;

use super::*;

fn clock() -> Arc<dyn Clock> {
    Arc::new(SystemClock::new())
}

/// The addresses that stood in the variables when Node was asked.
const PLACES: &[(&str, &str)] = &[
    ("PROXY", "127.0.0.1:3001"),
    ("OTHER", "127.0.0.1:3002"),
    ("TLSPROXY", "localhost:3003"),
];

fn placed(value: &str) -> String {
    let at = |name: &str| PLACES.iter().find(|(known, _)| *known == name);
    // `TLSPROXY` holds `PROXY`, so it is looked for first.
    for name in ["TLSPROXY", "OTHER", "PROXY"] {
        // `NODE_USE_ENV_PROXY` is never a value.
        if let Some((_, address)) = at(name).filter(|_| value.contains(name)) {
            return value.replacen(name, address, 1);
        }
    }
    value.to_owned()
}

/// What `way` says, as `record.mjs` says what Node did.
fn ours(proxies: &Proxies, url: &str) -> Value {
    let uri: Uri = url.parse().unwrap();
    let proxy = match proxies.way(&uri) {
        Way::Direct => return serde_json::json!({ "direct": true }),
        Way::Barred => return serde_json::json!({ "unusable": true }),
        Way::Through(proxy) => proxy,
    };
    let at = format!(
        "{}:{}",
        proxy.address.host().unwrap(),
        proxy.address.port_u16().unwrap()
    );
    let name = PLACES.iter().find(|(_, address)| *address == at).unwrap().0;
    let secure = uri.scheme_str() == Some("https") || uri.scheme_str() == Some("wss");
    let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let target = format!("{}:{port}", uri.host().unwrap().to_lowercase());
    let mut found = serde_json::Map::new();
    found.insert("proxy".into(), name.into());
    if proxy.kind == Kind::Socks {
        found.insert("how".into(), "socks".into());
        found.insert("to".into(), target.into());
        if let Some((user, password)) = &proxy.login {
            found.insert("login".into(), format!("{user}:{password}").into());
        }
        return found.into();
    }
    // Node forwards what is not under TLS (`Route::open`).
    let forwarded = !secure;
    let how = if forwarded { "forward" } else { "connect" };
    found.insert("how".into(), how.into());
    let to = if forwarded {
        // As Node's `URL` writes it.
        let written = Url::parse(url).unwrap().to_string();
        written.replacen("ws://", "http://", 1)
    } else {
        target
    };
    found.insert("to".into(), to.into());
    if proxy.address.scheme() == Some(&Scheme::HTTPS) {
        found.insert("secure".into(), true.into());
    }
    if let Some(login) = &proxy.authorization {
        found.insert("login".into(), login.to_str().unwrap().into());
    }
    found.into()
}

#[test]
fn each_request_takes_the_way_that_node_gives_it() {
    let recorded = include_str!("../../tests/upstream/expected.json");
    let recorded: Value = serde_json::from_str(recorded).unwrap();
    let decisions = recorded["decisions"].as_array().unwrap();
    assert!(decisions.len() > 400, "{}", decisions.len());
    let mut wrong = Vec::new();
    for decision in decisions {
        let url = decision["url"].as_str().unwrap();
        let env: HashMap<&str, String> = decision["env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, value)| (name.as_str(), placed(value.as_str().unwrap())))
            .collect();
        let proxies = Proxies::from_variables(|name| env.get(name).cloned(), clock());
        let mut expected = decision.clone();
        let fields = expected.as_object_mut().unwrap();
        for said_apart in ["env", "url", "upgrade", "by", "said"] {
            fields.remove(said_apart);
        }
        // Node refused the proxy's certificate, or cannot name a proxy by
        // address over TLS; talia takes the proxy and checks it.
        if expected.get("refused").is_some() {
            assert_eq!(env["HTTP_PROXY"].split(':').next(), Some("https"));
            continue;
        }
        let found = ours(&proxies, url);
        // Node sends this machine to the proxy too; talia does not.
        let local = ["127.0.0.1", "localhost", "[::1]"];
        if local.iter().any(|host| url.contains(&format!("//{host}:"))) {
            assert_eq!(found, serde_json::json!({ "direct": true }), "{url}");
            continue;
        }
        if found != expected {
            wrong.push(format!("{env:?} {url}: {found}, Node {expected}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
}

#[test]
fn a_password_stays_out_of_what_is_said_of_a_proxy() {
    let variables = |name: &str| match name {
        "NODE_USE_ENV_PROXY" => Some("1".to_owned()),
        "HTTP_PROXY" => Some("http://someone:hidden@proxy.test:3128".to_owned()),
        _ => None,
    };
    let proxies = Proxies::from_variables(variables, clock());
    let uri = Uri::from_static("http://peer.test/");
    let Way::Through(proxy) = proxies.way(&uri) else {
        panic!("no proxy");
    };
    assert_eq!(proxy.address.to_string(), "http://proxy.test:3128/");
    assert_eq!(format!("{:?}", proxy.authorization), "Some(Sensitive)");
}
