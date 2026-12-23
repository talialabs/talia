//! A key that a secret provider holds.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;
use async_trait::async_trait;
use axum::http::{HeaderMap, header};
use serde_json::{Value, json};
use talia_contracts::SecretReference;
use talia_kernel::SecretReader;
use talia_provider::Secret;

use crate::Started;

const KEY: &str = "made-up-key-medlar";

/// A vault with one secret, or a locked one.
struct Vault(Option<&'static str>);

#[async_trait]
impl SecretReader for Vault {
    async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        let held = |_| self.0.map(Secret::new);
        references.iter().map(held).collect()
    }
    async fn invalidate(&self, _: Option<&[SecretReference]>) {}
    fn label(&self, provider: &str) -> String {
        provider.to_owned()
    }
}

/// The `Authorization` header of each request.
type Sent = Arc<Mutex<Vec<Option<String>>>>;

/// An address that answers with no accounts, whoever asks.
async fn quota(sent: Sent) -> Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/quota", listener.local_addr()?);
    let routes = axum::Router::new().fallback(move |headers: HeaderMap| {
        let authorization = headers.get(header::AUTHORIZATION);
        let authorization = authorization.and_then(|value| value.to_str().ok());
        let mut sent = sent.lock().unwrap_or_else(PoisonError::into_inner);
        sent.push(authorization.map(str::to_owned));
        async { r#"{"version":1,"accounts":[]}"# }
    });
    tokio::spawn(async move { axum::serve(listener, routes).await });
    Ok(url)
}

/// What one source of `kind` at `url` said, in a server with this vault.
async fn read(kind: &str, url: &str, vault: Vault) -> Result<Value> {
    let key = json!({"provider": "vault", "reference": "quota"});
    let source = json!({"kind": kind, "url": url, "managementKey": key});
    let mut started = Started::with(json!({ "mine": source }), Some(Arc::new(vault))).await?;
    Ok(started.read().await?[0].clone())
}

#[tokio::test]
async fn a_key_is_read_from_the_secret_provider_that_holds_it() -> Result<()> {
    let sent = Sent::default();
    let url = quota(sent.clone()).await?;
    let asked = || sent.lock().unwrap_or_else(PoisonError::into_inner).clone();

    let open = read("http", &url, Vault(Some(KEY))).await?;
    assert_eq!(open["error"], Value::Null, "{open}");
    assert_eq!(asked(), [Some(format!("Bearer {KEY}"))]);
    assert!(!open.to_string().contains(KEY), "{open}");

    // A vault that does not answer, or answers nothing, is said in talia's own
    // words, and nothing is asked without the key.
    for vault in [Vault(None), Vault(Some(" "))] {
        let shut = read("http", &url, vault).await?;
        assert_eq!(shut["error"], "Could not resolve the quota source token.");
    }
    let hub = read("cliproxy", &url, Vault(None)).await?;
    assert_eq!(
        hub["error"],
        "Could not read the management key from its secret provider."
    );
    assert_eq!(asked().len(), 1);
    Ok(())
}
