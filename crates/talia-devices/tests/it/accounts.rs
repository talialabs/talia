//! `device.easAccount` and `device.simlockIdentity` against what upstream asks
//! of Expo and a Simlock gateway and what it makes of their answers
//! (`tests/upstream/record-accounts.sh`). Both are servers on loopback here.

use std::ffi::OsString;
use std::fs;
use std::sync::{Arc, Mutex};

use anyhow::Context as _;
use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use serde_json::{Value, json};
use talia_app::{App, RpcError, RpcRequest, assemble};
use talia_devices::{DeviceFeature, Os};

use crate::fakes::{Around, Settings, lock};

const EXPECTED: &str = include_str!("../expected/accounts.json");

#[derive(Clone)]
struct Asked {
    method: Method,
    path: String,
    headers: HeaderMap,
    body: Bytes,
}

impl Asked {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }
}

/// A server that notes what it is asked and answers as it was last told to.
struct Server {
    url: String,
    answer: Arc<Mutex<(u16, String)>>,
    asked: Arc<Mutex<Vec<Asked>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    async fn start() -> anyhow::Result<Self> {
        let answer = Arc::new(Mutex::new((200, String::new())));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (said, heard) = (answer.clone(), asked.clone());
        let app = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                lock(&heard).push(Asked {
                    method,
                    path: uri.path().to_owned(),
                    headers,
                    body,
                });
                let (status, body) = lock(&said).clone();
                async move {
                    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::IM_A_TEAPOT);
                    (status, [(header::CONTENT_TYPE, "application/json")], body)
                }
            },
        );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let url = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            url,
            answer,
            asked,
            task,
        })
    }

    fn answer(&self, case: &Value) {
        let status = case["status"].as_u64().unwrap_or(200);
        let body = case["body"].as_str().unwrap_or_default().to_owned();
        *lock(&self.answer) = (u16::try_from(status).unwrap_or(500), body);
    }

    fn take(&self) -> Vec<Asked> {
        std::mem::take(&mut *lock(&self.asked))
    }
}

/// An address nothing listens on.
async fn nobody() -> anyhow::Result<String> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    Ok(format!(
        "http://127.0.0.1:{}",
        listener.local_addr()?.port()
    ))
}

struct World {
    app: App,
    _home: tempfile::TempDir,
}

impl World {
    fn new(
        settings: &Value,
        expo_url: &str,
        state: Option<&str>,
        variables: &[(&str, &str)],
    ) -> anyhow::Result<Self> {
        let home = tempfile::tempdir()?;
        let base = home.path().to_owned();
        if let Some(state) = state {
            fs::create_dir_all(base.join(".expo"))?;
            fs::write(base.join(".expo/state.json"), state)?;
        }
        let mut environment: Vec<(OsString, OsString)> = vec![
            ("HOME".into(), base.clone().into()),
            ("PATH".into(), base.join("bin").into()),
        ];
        environment.extend(
            variables
                .iter()
                .map(|(name, value)| (name.into(), value.into())),
        );
        let around = Around {
            options: talia_app::ServerOptions {
                host: None,
                port: 0,
                state_dir: base.join("userdata"),
                cwd: base.clone(),
                base_dir: base.clone(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            settings: Settings::new(settings),
        };
        let devices = DeviceFeature {
            environment,
            os: Os::Linux,
            ports: Arc::new(|| Ok(1)),
            working_directory: base,
            expo_url: expo_url.to_owned(),
        };
        let app =
            assemble(&[&around, &devices]).map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
        Ok(Self { app, _home: home })
    }

    /// The result, or the reason of the error called `tag`.
    async fn check(&self, method: &str, input: Value) -> anyhow::Result<Result<Value, String>> {
        let tag = match method {
            "device.easAccount" => "DeviceEasAccountError",
            _ => "DeviceSimlockIdentityError",
        };
        match self.app.rpc.call(RpcRequest::local(method, input)).await {
            Ok(answer) => Ok(Ok(answer)),
            Err(RpcError::Fail(wire)) => {
                assert_eq!(wire["_tag"], tag);
                let reason = wire["reason"].as_str().context("no reason")?;
                Ok(Err(reason.to_owned()))
            }
            Err(other) => anyhow::bail!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn the_credential_upstream_would_use_signs_the_request() -> anyhow::Result<()> {
    let expected: Value = serde_json::from_str(EXPECTED)?;
    let server = Server::start().await?;
    server.answer(&expected["viewer"][0]["answer"]);
    for case in expected["credentials"].as_array().context("no cases")? {
        let name = case["name"].as_str().context("no name")?;
        let variables: Vec<(&str, &str)> = case["env"]
            .as_str()
            .map(|token| ("EXPO_TOKEN", token))
            .into_iter()
            .collect();
        let world = World::new(&json!({}), &server.url, case["state"].as_str(), &variables)?;
        let input = json!({ "accessToken": case["saved"] });
        let answer = world.check("device.easAccount", input).await?;
        let asked = server.take();
        let result = &case["result"];
        if let Some(error) = result["error"].as_str() {
            assert_eq!(answer, Err(error.to_owned()), "{name}");
            assert!(asked.is_empty(), "{name}");
        } else {
            let answer = answer.map_err(anyhow::Error::msg)?;
            assert_eq!(answer["credentialSource"], result["source"], "{name}");
            let header = result["header"].as_str().context("no header")?;
            assert_eq!(result["value"], asked[0].header(header), "{name}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_account_is_asked_for_and_told_as_upstream_does() -> anyhow::Result<()> {
    let expected: Value = serde_json::from_str(EXPECTED)?;
    let server = Server::start().await?;
    // The token of a saved host.
    let settings = json!({ "easDeviceHosts": [
        { "kind": "eas", "id": "cloud", "label": "Cloud", "accessToken": "saved-token" }
    ] });
    let world = World::new(&settings, &server.url, None, &[])?;
    let gone = World::new(&settings, &nobody().await?, None, &[])?;
    for case in expected["viewer"].as_array().context("no cases")? {
        let name = case["name"].as_str().context("no name")?;
        let unreachable = case["answer"]["unreachable"] == true;
        server.answer(&case["answer"]);
        let asking = if unreachable { &gone } else { &world };
        let answer = asking
            .check("device.easAccount", json!({ "hostId": "cloud" }))
            .await?;
        match case["result"]["reason"].as_str() {
            Some(reason) => assert_eq!(answer, Err(reason.to_owned()), "{name}"),
            None => {
                let answer = answer.map_err(anyhow::Error::msg)?;
                assert_eq!(
                    answer.to_string(),
                    case["result"]["account"].to_string(),
                    "{name}"
                );
            }
        }
        let asked = server.take();
        if unreachable {
            continue;
        }
        let upstream = &case["sent"][0];
        assert_eq!(asked.len(), 1, "{name}");
        assert_eq!(upstream["method"], asked[0].method.as_str(), "{name}");
        let body: Value = serde_json::from_slice(&asked[0].body)?;
        assert_eq!(body, upstream["body"], "{name}");
        for header in ["authorization", "accept", "content-type"] {
            assert_eq!(upstream["headers"][header], asked[0].header(header));
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_gateway_is_asked_and_told_as_upstream_does() -> anyhow::Result<()> {
    let expected: Value = serde_json::from_str(EXPECTED)?;
    let server = Server::start().await?;
    for case in expected["identity"].as_array().context("no cases")? {
        let name = case["name"].as_str().context("no name")?;
        let url = if case["answer"]["unreachable"] == true {
            nobody().await?
        } else {
            server.url.clone()
        };
        server.answer(&case["answer"]);
        let base = format!("{url}/v1/agent-device");
        let variables = [
            ("AGENT_DEVICE_DAEMON_BASE_URL", base.as_str()),
            ("AGENT_DEVICE_DAEMON_AUTH_TOKEN", "agent-token"),
        ];
        let world = World::new(&json!({}), "", None, &variables)?;
        let input = json!({ "gatewayUrl": format!("{url}/") });
        let answer = world.check("device.simlockIdentity", input).await?;
        let result = &case["result"];
        if let Some(reason) = result["reason"].as_str() {
            let reason = reason.replace("http://gateway.example:4700", &url);
            assert_eq!(answer, Err(reason), "{name}");
        } else if result["identity"]["role"] == "agent" {
            let told = json!({
                "gatewayUrl": url,
                "signedInAs": result["identity"]["name"],
                "tokenSource": "env",
            });
            assert_eq!(answer, Ok(told), "{name}");
        } else {
            let refusal = "That is a admin token. Create one with --role agent.";
            assert_eq!(answer, Err(refusal.to_owned()), "{name}");
        }
        for asked in server.take() {
            let upstream = &case["sent"][0];
            assert_eq!(upstream["method"], asked.method.as_str(), "{name}");
            assert_eq!(asked.path, "/v1/identity", "{name}");
            assert_eq!(
                upstream["headers"]["authorization"],
                asked.header("authorization"),
                "{name}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_token_goes_only_to_the_gateway_it_belongs_to() -> anyhow::Result<()> {
    let theirs = Server::start().await?;
    let other = Server::start().await?;
    for server in [&theirs, &other] {
        server.answer(&json!({ "body": "{\"name\":\"n\",\"role\":\"agent\"}" }));
    }
    let settings = json!({
        "secretProviders": { "vault": { "kind": "onepassword", "label": "Team vault" } },
        "simlockDeviceHosts": [
            { "kind": "simlock", "id": "lab", "label": "Lab", "gatewayUrl": theirs.url,
              "agentToken": "saved-token" },
            { "kind": "simlock", "id": "locked", "label": "Locked", "gatewayUrl": theirs.url,
              "agentToken": { "provider": "vault", "reference": "item/field" } },
            { "kind": "simlock", "id": "vaulted", "label": "Vaulted", "gatewayUrl": theirs.url,
              "agentToken": { "provider": "vault", "reference": "item/readable" } },
        ],
    });
    let base = format!("{}/v1/agent-device", theirs.url);
    let variables = [
        ("AGENT_DEVICE_DAEMON_BASE_URL", base.as_str()),
        ("AGENT_DEVICE_DAEMON_AUTH_TOKEN", "machine-token"),
    ];
    let world = World::new(&settings, "", None, &variables)?;
    let ask = async |input: Value| world.check("device.simlockIdentity", input).await;

    // Without an address, the one this machine's agent-device uses.
    let found = ask(json!({})).await?.map_err(anyhow::Error::msg)?;
    assert_eq!(found["tokenSource"], "env");
    assert_eq!(found["gatewayUrl"], theirs.url.as_str());
    let found = ask(json!({ "hostId": "lab" })).await?;
    assert_eq!(
        found.map_err(anyhow::Error::msg)?["tokenSource"],
        "settings"
    );
    assert_eq!(theirs.take().len(), 2);

    let elsewhere = json!({ "gatewayUrl": other.url, "hostId": "lab" });
    assert_eq!(
        ask(elsewhere).await?,
        Err("The saved token is for another gateway. Enter one for this gateway.".to_owned())
    );
    assert_eq!(
        ask(json!({ "gatewayUrl": other.url })).await?,
        Err("No agent token for this gateway on this machine.".to_owned())
    );
    // A secret that cannot be read is not replaced by this machine's token.
    assert_eq!(
        ask(json!({ "hostId": "locked" })).await?,
        Err(
            "Could not read the credential from the secret provider \"Team vault\". Unlock or fix \
             it in Settings, then try again."
                .to_owned()
        )
    );
    assert!(other.take().is_empty());
    assert!(theirs.take().is_empty());
    let found = ask(json!({ "hostId": "vaulted" })).await?;
    assert_eq!(
        found.map_err(anyhow::Error::msg)?["tokenSource"],
        "settings"
    );
    assert_eq!(
        theirs.take()[0].header("authorization"),
        "Bearer vault-token"
    );

    let entered = json!({ "gatewayUrl": other.url, "agentToken": "typed" });
    let found = ask(entered).await?.map_err(anyhow::Error::msg)?;
    assert_eq!(found["tokenSource"], "entered");
    assert_eq!(other.take()[0].header("authorization"), "Bearer typed");

    let alone = World::new(&json!({}), "", None, &[])?;
    assert_eq!(
        alone.check("device.simlockIdentity", json!({})).await?,
        Err("This machine's agent-device does not point at a Simlock gateway.".to_owned())
    );
    Ok(())
}
