//! Upstream's server trusts the certificates of `NODE_EXTRA_CA_CERTS` on every
//! connection it makes, and sends them through the proxy of
//! `NODE_USE_ENV_PROXY`. talia has no one socket layer, so every client has to
//! take its trust from `talia-tls` and its connections from `talia-net`: this
//! finds one that does not.

use std::path::Path;

/// What would give a client roots or a check of its own.
const OWN_TRUST: &[&str] = &[
    "ClientConfig::builder",
    "RootCertStore",
    "dangerous()",
    "load_native_certs",
    "with_custom_certificate_verifier",
    "with_native_roots",
    "with_provider_and_native_roots",
    "with_provider_and_webpki_roots",
    "with_root_certificates",
    "with_platform_verifier",
    "with_webpki_roots",
];

/// The file without its test modules, which may trust what they like.
pub fn without_tests(text: &str) -> String {
    let mut code = String::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let module = |line: &&str| line.starts_with("mod ") && line.ends_with('{');
        if line == "#[cfg(test)]" && lines.peek().is_some_and(module) {
            // `rustfmt` closes a module of the file's top with a bare brace.
            for inner in lines.by_ref() {
                if inner == "}" {
                    break;
                }
            }
            continue;
        }
        code.push_str(line);
        code.push('\n');
    }
    code
}

/// Each client is built with a configuration that was handed to it: what
/// makes one itself is in [`OWN_TRUST`].
fn clients(code: &str) -> impl Iterator<Item = bool> {
    code.split("HttpsConnectorBuilder::new")
        .skip(1)
        .map(|after| {
            let chain = after.split(".enable_http1()").next().unwrap_or_default();
            chain.contains(".with_tls_config(")
        })
}

/// What opens a connection without asking about the environment's proxy.
const AROUND_THE_PROXY: &[&str] = &[
    "HttpsConnectorBuilder::new",
    "HttpConnector::new",
    "build_http",
];

/// Those that may: the way out itself, the tailnet probe, which stays on the
/// tailnet, and an agent's bridge, which talks to this machine only.
const DIRECT: &[&str] = &[
    "talia-net/",
    "talia-tailscale/src/probe.rs",
    "talia-acp-bridge/",
];

/// Opens a connection by hand, which asks about no proxy either.
const BY_HAND: &[&str] = &["TcpStream::connect", "connect_async", "hyper::client::conn"];

/// The files that do, each for what a proxy has no part in.
const BY_HAND_HERE: &[&str] = &[
    // This machine, this server's own included.
    "talia-antigravity/src/profile_mcp.rs",
    "talia-cli/src/http.rs",
    "talia-cli/src/rpc.rs",
    "talia-codex/src/session/sign_in.rs",
    "talia-preview/src/tunnel.rs",
    "talia-service/src/server.rs",
    "talia-sign-ins/src/antigravity/link.rs",
    // A local socket.
    "talia-pull-requests/src/github/transport.rs",
    // The tailnet.
    "talia-tailscale/src/lib.rs",
    // Direct in upstream too: the renderer's own public proxy, and the ports
    // and cloud that discovery asks about.
    "talia-preview/src/render/proxy.rs",
    "talia-config/src/discovery/machine.rs",
    // Whether cloudflared gets out to Cloudflare's port 7844, which it dials without a proxy.
    "talia-connect/src/internet.rs",
];

/// What makes a client's connections, which takes a configuration.
const WAYS_OUT: &[&str] = &[
    "talia_net::connector",
    "talia_net::dial",
    "proxies.connector(",
];

#[test]
fn every_client_takes_its_trust_from_talia_tls_and_its_way_from_talia_net() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    crate::defaults::sources(&crates, &mut found);
    let mut wrong = Vec::new();
    let mut built = 0;
    for path in found {
        let shown = path.strip_prefix(&crates).unwrap_or(&path);
        let shown = shown.to_string_lossy();
        if shown.starts_with("talia-tls/") || !shown.contains("/src/") {
            continue;
        }
        let code = without_tests(&std::fs::read_to_string(&path).unwrap_or_default());
        for word in OWN_TRUST {
            if code.contains(word) {
                wrong.push(format!("{shown}: {word}"));
            }
        }
        if clients(&code).any(|given| !given) {
            wrong.push(format!("{shown}: a client with certificates of its own"));
        }
        if shown.starts_with("talia-net/") {
            continue;
        }
        if !DIRECT.iter().any(|direct| shown.starts_with(direct)) {
            for word in AROUND_THE_PROXY {
                if code.contains(word) {
                    wrong.push(format!("{shown}: {word} goes around the proxy"));
                }
            }
        }
        if !BY_HAND_HERE.contains(&shown.as_ref()) {
            for word in BY_HAND {
                if code.contains(word) {
                    wrong.push(format!("{shown}: {word} goes around the proxy"));
                }
            }
        }
        let ways = WAYS_OUT.iter().chain(&["HttpsConnectorBuilder::new"]);
        let made: usize = ways.map(|way| code.matches(way).count()).sum();
        built += made;
        if made > 0 && !code.contains("talia_tls::") {
            wrong.push(format!("{shown}: a client without talia_tls"));
        }
    }
    assert!(built > 10, "the clients were not found: {built}");
    assert!(
        wrong.is_empty(),
        "take the certificates from talia_tls and the connections from talia_net: {wrong:#?}"
    );
}

/// Clients that bring a trust of their own, whatever the source says.
const OTHER_CLIENTS: &[&str] = &[
    "attohttpc",
    "curl",
    "isahc",
    "native-tls",
    "openssl",
    "reqwest",
    "ureq",
];

#[test]
fn no_client_with_a_trust_of_its_own_is_built_in() {
    let lock = include_str!("../../../../Cargo.lock");
    assert!(lock.contains("name = \"rustls\"\n"));
    for name in OTHER_CLIENTS {
        let named = lock.contains(&format!("name = \"{name}\"\n"));
        assert!(!named, "{name} does not ask talia-tls whom to trust");
    }
}

#[test]
fn only_a_test_module_is_left_out() {
    let text = "a\n#[cfg(test)]\nmod tests {\n    RootCertStore\n}\nb\n#[cfg(test)]\nuse x;\nc\n";
    assert_eq!(without_tests(text), "a\nb\n#[cfg(test)]\nuse x;\nc\n");
    let chains = "HttpsConnectorBuilder::new().with_tls_config(a).enable_http1() HttpsConnectorBuilder::new().x().enable_http1()";
    assert_eq!(clients(chains).collect::<Vec<_>>(), [true, false]);
}
