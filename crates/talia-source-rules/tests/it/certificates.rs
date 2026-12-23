//! Upstream's server trusts the certificates of `NODE_EXTRA_CA_CERTS` on every
//! connection it makes. talia has no one socket layer, so every client has to
//! take its trust from `talia-tls`: this finds one that does not.

use std::path::Path;

/// What would give a client roots of its own.
const OWN_TRUST: &[&str] = &[
    "RootCertStore",
    "load_native_certs",
    "with_native_roots",
    "with_provider_and_native_roots",
    "with_provider_and_webpki_roots",
    "with_root_certificates",
    "with_platform_verifier",
    "with_webpki_roots",
];

/// What makes a client, which then has to name `talia_tls` in the same file.
const MAKES_A_CLIENT: &[&str] = &["ClientConfig::builder", "HttpsConnectorBuilder::new"];

#[test]
fn every_client_takes_its_trust_from_talia_tls() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    crate::defaults::sources(&crates, &mut found);
    let mut wrong = Vec::new();
    let mut clients = 0;
    for path in found {
        let shown = path.strip_prefix(&crates).unwrap_or(&path);
        let shown = shown.to_string_lossy();
        if shown.starts_with("talia-tls/") || !shown.contains("/src/") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        // A crate's own tests come last in a file and may trust what they like.
        let code = text.split("#[cfg(test)]").next().unwrap_or_default();
        for word in OWN_TRUST {
            if code.contains(word) {
                wrong.push(format!("{shown}: {word}"));
            }
        }
        if MAKES_A_CLIENT.iter().any(|word| code.contains(word)) {
            clients += 1;
            if !code.contains("talia_tls::") {
                wrong.push(format!("{shown}: a client without talia_tls"));
            }
        }
    }
    assert!(clients > 10, "the clients were not found: {clients}");
    assert!(
        wrong.is_empty(),
        "take the certificates from talia_tls::client_config(): {wrong:#?}"
    );
}
