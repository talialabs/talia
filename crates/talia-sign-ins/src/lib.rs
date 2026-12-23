//! Signing in to the agents' accounts from the web app: `provider.auth.*`.
//!
//! - [`flow`]: one instance's sign-in as a state machine, for every driver.
//! - [`claude`], [`codex`]: how each agent does it.
//! - [`acp`]: the same for an agent that a person added over ACP.
//! - [`antigravity`]: the same for Google's agent, which has a state machine of
//!   its own.
//! - [`chatgpt`]: a ChatGPT account whose login the server keeps for `codex`.
//! - `credits`, `feedback`: `provider.consumeResetCredit` and
//!   `provider.uploadFeedback`.
//! - [`service`]: which instance a call is about, and the sessions and other
//!   instances a change concerns.

pub mod acp;
pub mod antigravity;
pub mod chatgpt;
pub mod claude;
pub mod codex;
mod credits;
mod feedback;
pub mod flow;
mod process;
pub mod service;
mod states;
mod terminal;

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use serde_json::Value;
use talia_acp_registry::accounts::Accounts;
use talia_antigravity::catalog::Catalogs;
use talia_antigravity::managed::Runtimes;
use talia_app::{DevWeb, Feature, LimitSources, Phase, Registry, RpcRequest, ServerOptions};
use talia_codex::managed::{Account, Login, Logins, Programs};
use talia_kernel::{
    Cause, Credentials, Env, ProviderSnapshots, Reads, SecretReader, Sessions, SettingsReader,
    SignInGate, SignInPass,
};
use talia_model::ProviderInstanceId;

use feedback::Feedback;
use service::{CALLS, HandOff, Needs, SignIns, Source, Subscribe, answer};

/// As upstream's `Hex.encode`.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;

    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// Something to do after the account may have changed.
pub type OnChanged = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;

/// Answers `provider.auth.*` and provides [`SignInGate`].
pub struct SignInsFeature;

struct Gate(Source);

impl SignInGate for Gate {
    fn admit(&self, instance: &ProviderInstanceId) -> Result<SignInPass, Cause> {
        (self.0.0)().admit(instance)
    }

    fn prompt_command<'a>(
        &'a self,
        instance: &'a ProviderInstanceId,
        text: &'a str,
        sent_by_person: bool,
    ) -> BoxFuture<'a, Result<bool, String>> {
        let service = (self.0.0)();
        Box::pin(async move { service.prompt_command(instance, text, sent_by_person).await })
    }

    fn credentials(&self, instance: &ProviderInstanceId) -> Option<Credentials> {
        (self.0.0)().credentials(instance)
    }
}

/// As [`Gate`]: what it asks is there when the server has started.
struct Kept(Source);

#[async_trait]
impl Logins for Kept {
    async fn account(&self, instance: &ProviderInstanceId) -> Option<Account> {
        (self.0.0)().account(instance).await
    }

    async fn login(&self, instance: &ProviderInstanceId) -> Result<(Login, SignInPass), String> {
        (self.0.0)().login(instance).await
    }

    async fn catalog(&self, instance: &ProviderInstanceId, key: &str) -> Option<Value> {
        (self.0.0)().catalog(instance, key).await
    }
}

impl Feature for SignInsFeature {
    fn name(&self) -> &'static str {
        "sign-ins"
    }

    fn register(&self, app: &mut Registry) {
        let settings = app.wants::<dyn SettingsReader>();
        let needs = Needs {
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            reads: app.needs::<dyn Reads>(),
            sessions: app.needs::<dyn Sessions>(),
            settings: settings.clone(),
            snapshots: app.wants::<dyn ProviderSnapshots>(),
            catalogs: app.wants::<Catalogs>(),
            acp: app.wants::<Accounts>(),
            secrets: app.wants::<dyn SecretReader>(),
            runtimes: app.wants::<Runtimes>(),
            programs: app.wants::<dyn Programs>(),
            dev: app.wants::<DevWeb>(),
            // Now: an update can put another file in its place.
            program: std::env::current_exe().unwrap_or_default(),
        };
        let feedback = Feedback {
            reads: needs.reads.clone(),
            sessions: needs.sessions.clone(),
        };
        app.unary("provider.uploadFeedback", move |request: RpcRequest| {
            feedback.clone().upload(request)
        });
        let built = OnceLock::new();
        let source = Source(Arc::new(move || {
            Arc::clone(built.get_or_init(|| SignIns::new(needs.deps())))
        }));
        app.provides::<dyn SignInGate>(Arc::new(Gate(source.clone())));
        app.provides::<dyn Logins>(Arc::new(Kept(source.clone())));
        for (method, name) in CALLS {
            let source = source.clone();
            app.unary(method, move |request: RpcRequest| {
                answer(source.clone(), name, request)
            });
        }
        let out = source.clone();
        app.unary("server.logoutAcpRegistry", move |request: RpcRequest| {
            service::log_out_acp(out.clone(), request)
        });
        let credits = source.clone();
        let hubs = app.wants::<dyn LimitSources>();
        app.unary("provider.consumeResetCredit", move |request: RpcRequest| {
            let (credits, hubs) = (credits.clone(), hubs.clone());
            async move {
                // A hub's account is for who reads the hubs to redeem.
                match hubs.get() {
                    Some(hubs) if request.payload.get("sourceId").is_some() => {
                        hubs.consume_reset_credit(request.payload).await
                    }
                    _ => service::consume_reset_credit(credits, request).await,
                }
            }
        });
        app.stream(
            "provider.chatgpt.handoff.subscribe",
            HandOff(source.clone()),
        );
        app.stream(
            "provider.auth.subscribe",
            Subscribe {
                source: source.clone(),
                settings: settings.clone(),
            },
        );
        let follows = source.clone();
        app.on_start(Phase::Background, move |stop| {
            let changes = settings.get().map(|settings| settings.changes());
            let source = follows.clone();
            async move {
                let Some(mut changes) = changes else {
                    return Ok(());
                };
                tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            Some(()) = changes.next() => (source.0)().follow_settings(),
                            () = stop.cancelled() => return,
                            else => return,
                        }
                    }
                });
                Ok(())
            }
        });
        app.on_stop(move || {
            let sign_ins = (source.0)();
            async move {
                sign_ins.close().await;
                Ok(())
            }
        });
    }
}
