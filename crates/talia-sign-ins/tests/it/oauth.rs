//! A scripted ChatGPT sign-in on this machine, as in `chatgpt.mjs`.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use talia_sign_ins::chatgpt::Place;
use tokio::net::TcpListener;
use tokio_util::sync::{CancellationToken, DropGuard};
use url::Url;
use url::form_urlencoded;

pub const ISSUER: &str = "https://auth.test";
pub const EVERYTHING: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

pub fn encoded(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(value.to_string())
}

/// `fields` without those that are `"absent"`.
fn without(fields: &Value) -> Map<String, Value> {
    let mut fields = fields.as_object().cloned().unwrap_or_default();
    fields.retain(|_, value| *value != "absent");
    fields
}

fn released() -> CancellationToken {
    let token = CancellationToken::new();
    token.cancel();
    token
}

#[derive(Default)]
struct Script {
    /// What it does: `scope`, `claims`, `answer`, an error or a status.
    does: Value,
    asked: Vec<Value>,
    /// The query of the page the browser was sent to.
    authorization: Map<String, Value>,
    refreshes: usize,
    /// Tokens are not given out until it ends.
    held: CancellationToken,
}

pub struct Server {
    pub origin: String,
    script: Mutex<Script>,
    key: EcdsaKeyPair,
    /// Another one that it says is its own.
    other: Value,
    _open: DropGuard,
}

impl Server {
    pub async fn new(other: Value) -> Arc<Self> {
        let socket = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        let random = SystemRandom::new();
        let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
        let key = EcdsaKeyPair::generate_pkcs8(algorithm, &random).unwrap();
        let open = CancellationToken::new();
        let server = Arc::new(Self {
            origin,
            script: Mutex::new(Script {
                does: json!({"scope": EVERYTHING, "claims": {}, "answer": {}}),
                held: released(),
                ..Script::default()
            }),
            key: EcdsaKeyPair::from_pkcs8(algorithm, key.as_ref(), &random).unwrap(),
            other,
            _open: open.clone().drop_guard(),
        });
        let serves = Arc::downgrade(&server);
        tokio::spawn(async move {
            loop {
                let (connection, _) = tokio::select! {
                    accepted = socket.accept() => accepted.unwrap(),
                    () = open.cancelled() => return,
                };
                let serves = serves.clone();
                let service = service_fn(move |request| {
                    let serves = serves.clone();
                    async move {
                        let server = serves.upgrade().unwrap();
                        Ok::<_, Infallible>(server.answer(request).await)
                    }
                });
                let http = hyper::server::conn::http1::Builder::new();
                tokio::spawn(http.serve_connection(TokioIo::new(connection), service));
            }
        });
        server
    }

    pub fn place(&self) -> Place {
        Place {
            discovery: format!("{}/discovery", self.origin),
            resource: "https://api.test/v1".to_owned(),
            strict: false,
            stand_in: false,
        }
    }

    pub fn change(&self, change: &Value) {
        let does = &mut self.script.lock().unwrap().does;
        for (name, value) in change.as_object().unwrap() {
            does[name] = value.clone();
        }
    }

    /// Keeps whoever asks for tokens waiting until the answer is cancelled.
    pub fn hold(&self) -> CancellationToken {
        let held = CancellationToken::new();
        self.script.lock().unwrap().held = held.clone();
        held
    }

    /// The page a client was told to open.
    pub fn opened(&self, page: &str) {
        let fields = Url::parse(page).unwrap();
        let fields = fields.query_pairs();
        let fields = fields.map(|(name, value)| (name.into_owned(), json!(value)));
        self.script.lock().unwrap().authorization = fields.collect();
    }

    pub fn authorization(&self, name: &str) -> String {
        let script = self.script.lock().unwrap();
        script.authorization[name].as_str().unwrap().to_owned()
    }

    pub fn asks(&self, what: Value) {
        self.script.lock().unwrap().asked.push(what);
    }

    /// How often it was asked for `path`.
    pub fn times(&self, path: &str) -> usize {
        let script = self.script.lock().unwrap();
        script.asked.iter().filter(|it| it[0] == path).count()
    }

    /// What it was asked since the last time.
    pub fn asked(&self) -> Vec<Value> {
        std::mem::take(&mut self.script.lock().unwrap().asked)
    }

    fn sign(&self, claims: &Value) -> String {
        let header = json!({"alg": "ES256", "kid": "own"});
        let text = format!("{}.{}", encoded(&header), encoded(claims));
        let signature = self.key.sign(&SystemRandom::new(), text.as_bytes());
        let signature = URL_SAFE_NO_PAD.encode(signature.unwrap());
        format!("{text}.{signature}")
    }

    async fn answer(&self, request: Request<Incoming>) -> Response<Full<Bytes>> {
        let path = request.uri().path().to_owned();
        let body = request.into_body().collect().await.unwrap().to_bytes();
        let form = form_urlencoded::parse(&body);
        let form: Map<String, Value> = form
            .map(|(name, value)| (name.into_owned(), json!(value)))
            .collect();
        let (status, answer) = self.say(&path, form);
        if path == "/token" {
            let held = self.script.lock().unwrap().held.clone();
            held.cancelled().await;
        }
        let answer = answer.map(|answer| answer.to_string()).unwrap_or_default();
        let mut response = Response::new(Full::from(answer));
        *response.status_mut() = u16::try_from(status).unwrap().try_into().unwrap();
        response
    }

    fn say(&self, path: &str, mut form: Map<String, Value>) -> (u64, Option<Value>) {
        let mut script = self.script.lock().unwrap();
        let script = &mut *script;
        let does = script.does.clone();
        let number = |name: &str| does[name].as_u64();
        let mut asked = |form: &Map<String, Value>| {
            let mut asked = VecDeque::from([json!(path)]);
            if !form.is_empty() {
                asked.push_back(json!(form));
            }
            script.asked.push(json!(asked));
        };
        let origin = &self.origin;
        match path {
            "/discovery" => {
                let status = number("discovery");
                if status.is_some() {
                    asked(&form);
                }
                let found = json!({
                    "issuer": ISSUER, "authorization_endpoint": "https://auth.test/authorize",
                    "token_endpoint": format!("{origin}/token"),
                    "jwks_uri": format!("{origin}/keys"),
                    "revocation_endpoint": format!("{origin}/revoke"),
                });
                return (status.unwrap_or(200), Some(found));
            }
            "/keys" => {
                asked(&form);
                let (_, point) = self.key.public_key().as_ref().split_at(1);
                let (x, y) = point.split_at(32);
                let [x, y] = [x, y].map(|half| URL_SAFE_NO_PAD.encode(half));
                let own = json!({"kty": "EC", "crv": "P-256", "kid": "own", "x": x, "y": y});
                let keys = json!({"keys": [self.other, own]});
                return (number("keys").unwrap_or(200), Some(keys));
            }
            "/revoke" => {
                asked(&form);
                return (number("revocation").unwrap_or(200), None);
            }
            _ => {}
        }
        let renews = form["grant_type"] == "refresh_token";
        let error = &does[if renews { "refreshError" } else { "codeError" }];
        if !error.is_null() || !does["status"].is_null() {
            asked(&form);
            let error = Some(error).filter(|error| !error.is_null());
            let answer = error.map_or(json!({}), |error| json!({"error": error}));
            return (number("status").unwrap_or(400), Some(answer));
        }
        let mut answer =
            json!({"token_type": "Bearer", "expires_in": 3600, "scope": does["scope"]});
        if renews {
            script.refreshes += 1;
        } else {
            let given = |name: &str| script.authorization[name].as_str().unwrap();
            let hash = Sha256::digest(form["code_verifier"].as_str().unwrap());
            let fits = URL_SAFE_NO_PAD.encode(hash) == given("code_challenge");
            let same = form["redirect_uri"] == given("redirect_uri");
            form["code_verifier"] = json!(if fits { "fits" } else { "does not fit" });
            form["redirect_uri"] = json!(if same { "same" } else { "another" });
            let mut claims = json!({
                "iss": ISSUER, "aud": form["client_id"], "sub": "user-1",
                "email": "1@example.test", "exp": 4_102_444_800_i64, "nonce": given("nonce"),
            });
            let claims = claims.as_object_mut().unwrap();
            claims.extend(does["claims"].as_object().unwrap().clone());
            answer["id_token"] = json!(self.sign(&json!(without(&json!(claims)))));
        }
        for kind in ["access", "refresh"] {
            answer[format!("{kind}_token")] = json!(format!("{kind}-{}", script.refreshes));
        }
        let answer = answer.as_object_mut().unwrap();
        answer.extend(does["answer"].as_object().unwrap().clone());
        let mut asked = vec![json!(path)];
        asked.push(json!(form));
        script.asked.push(json!(asked));
        (200, Some(json!(without(&json!(answer)))))
    }
}
