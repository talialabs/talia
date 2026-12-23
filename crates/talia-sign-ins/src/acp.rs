//! Signing in to an agent that a person added over ACP, and out of it
//! (upstream's `provider-acp-registry/src/server/auth.ts`).
//!
//! The agent says which ways it has. One it runs itself is asked of it, and may
//! first send the person to a web page; one by a terminal is its own login
//! command ([`crate::terminal`]); one by environment variables is only checked.
//! A session is then opened, which is the proof, after a login command by a new
//! process of the agent, which reads what the command saved.

use std::ffi::OsStr;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::error::{AcpError, METHOD_NOT_FOUND};
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime};
use talia_acp::wire::Later;
use talia_acp_registry::accounts::Accounts;
use talia_acp_registry::configuration::{auth_methods, web_url};
use talia_acp_registry::settings::Instance;
use talia_acp_registry::spawner::RUN_TEMP;
use talia_claude_cli::{Command, Spawner};
use talia_kernel::{Env, SecretReader, resolve_instance, unreadable_instance};
use talia_prims::clock;
use talia_prims::js::{trim, trim_end, utf16_len};
use tokio::sync::mpsc;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::OnChanged;
use crate::flow::{Attempt, Given, Interaction, Method, Refused, SignIn, refused};
use crate::terminal;

const METHODS_WITHIN: Duration = Duration::from_secs(30);
const LOGOUT_WITHIN: Duration = Duration::from_secs(60);
const NO_AGENT: &str = "Could not prepare the selected ACP agent.";
const NOT_AFTER_TERMINAL: &str = "The provider could not create a session after terminal sign-in.";

fn given_up() -> Refused {
    refused("start", "Sign-in was given up.")
}
/// Of what the agent says went wrong, in UTF-16 units.
const MOST_MESSAGE: usize = 500;

/// What signing in needs of the ACP Registry. A test stands in for it.
#[async_trait]
pub trait Agents: Send + Sync {
    /// The instance as its entry in the settings has it.
    fn instance(&self, entry: &Value) -> Option<Arc<Instance>>;
    /// Whether the agent is there to be started.
    async fn ready(&self, instance: &Arc<Instance>) -> bool;
    /// How the agent is started.
    async fn command(&self, instance: &Arc<Instance>) -> Option<Command>;
    fn cwd(&self) -> PathBuf;
    fn spawner(&self) -> Arc<dyn Spawner>;
    /// Keeps what a sign-in or a sign-out came to.
    fn signed_in(&self, id: &str, instance: &Instance, signed_in: bool);
}

#[async_trait]
impl Agents for Accounts {
    fn instance(&self, entry: &Value) -> Option<Arc<Instance>> {
        Accounts::instance(self, entry).ok()
    }
    async fn ready(&self, instance: &Arc<Instance>) -> bool {
        Accounts::ready(self, instance).await
    }
    async fn command(&self, instance: &Arc<Instance>) -> Option<Command> {
        Accounts::command(self, instance).await.ok()
    }
    fn cwd(&self) -> PathBuf {
        Accounts::cwd(self)
    }
    fn spawner(&self) -> Arc<dyn Spawner> {
        Accounts::spawner(self)
    }
    fn signed_in(&self, id: &str, instance: &Instance, signed_in: bool) {
        Accounts::signed_in(self, id, instance, signed_in);
    }
}

/// How one instance's agent is signed in to.
pub struct AcpSignIn {
    pub accounts: Arc<dyn Agents>,
    pub id: String,
    /// The instance as the settings keep it, without the secrets it names.
    pub instance: Arc<Instance>,
    pub entry: Value,
    pub secrets: Option<Arc<dyn SecretReader>>,
    pub env: Env,
    pub on_changed: OnChanged,
}

/// Hears where the agent wants the person sent. Nothing else is granted.
struct Ear(mpsc::UnboundedSender<(Value, Object)>);

impl Ear {
    /// For an agent that is only asked something: it gets no for an answer.
    fn deaf() -> Self {
        Self(mpsc::unbounded_channel().0)
    }
}

fn declined() -> Value {
    json!({"action": "decline"})
}

impl Listener for Ear {
    fn update(&self, _runtime: &Arc<Runtime>, _params: Object) -> Option<Later> {
        None
    }

    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, params: Object) {
        if method != "elicitation/create" {
            let unknown = format!("Method not found: {method}");
            runtime.respond(id, Err(AcpError::request(METHOD_NOT_FOUND, unknown)));
        } else if let Err(unheard) = self.0.send((id, params)) {
            runtime.respond(unheard.0.0, Ok(declined()));
        }
    }

    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

/// An agent started for one of these, which ends with it.
struct Agent(Arc<Runtime>);

impl Drop for Agent {
    fn drop(&mut self) {
        self.0.kill();
    }
}

/// The command for one more launch. A temporary folder of a launch is removed
/// with its process, so this one gets its own beside it, named for `turn`.
async fn again(mut command: Command, turn: &str) -> Result<(Command, Option<PathBuf>), Refused> {
    let Some(first) = command.env.get(OsStr::new(RUN_TEMP)) else {
        return Ok((command, None));
    };
    let mut name = first.clone();
    name.push("-");
    name.push(turn);
    let folder = PathBuf::from(&name);
    for variable in [RUN_TEMP, "TMPDIR"] {
        command.env.insert(variable.into(), name.clone());
    }
    let made = folder.clone();
    let made =
        tokio::task::spawn_blocking(move || std::fs::DirBuilder::new().mode(0o700).create(made));
    if !matches!(made.await, Ok(Ok(()))) {
        return Err(refused("start", NO_AGENT));
    }
    Ok((command, Some(folder)))
}

/// `appendDetail`
pub(crate) fn append(detail: &str, reason: &str) -> String {
    let mut message = trim(reason).to_owned();
    if utf16_len(&message) > MOST_MESSAGE {
        let (mut units, mut end) = (0, 0);
        for segment in message.graphemes(true) {
            units += utf16_len(segment);
            if units > MOST_MESSAGE {
                break;
            }
            end += segment.len();
        }
        message = format!("{}…", trim_end(&message[..end]));
    }
    if message.is_empty() {
        return detail.to_owned();
    }
    let detail = trim_end(detail);
    let stop = if detail.ends_with('.') { "" } else { "." };
    format!("{detail}{stop} {message}")
}

/// `detail` with what the agent said of it (`formatFailureDetail`,
/// `describeFailure`).
fn failure(operation: &'static str, detail: &str, error: &AcpError) -> Refused {
    let AcpError::Request { message, data, .. } = error else {
        return refused(operation, detail);
    };
    let detail = append(detail, message);
    // Agents' libraries put the reason behind a general message there.
    let reason = match data {
        Some(Value::String(reason)) => reason.as_str(),
        Some(data) => data["details"].as_str().unwrap_or_default(),
        None => "",
    };
    if detail.contains(trim(reason)) {
        return refused(operation, detail);
    }
    refused(operation, append(&detail, reason))
}

fn listed(initialized: &Value) -> &[Value] {
    initialized["authMethods"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
}

/// The ways the agent has that can be taken here.
fn offered(initialized: &Value) -> Vec<Method> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let methods = auth_methods(listed(initialized), None).into_iter();
    let usable = methods.filter(|method| utf16_len(&text(&method["id"])) <= 128);
    let usable = usable.map(|method| Method {
        id: text(&method["id"]),
        account_email: None,
        can_remove: None,
        name: text(&method["name"]),
        description: method["description"].as_str().map(str::to_owned),
        kind: match method["type"].as_str() {
            Some("env_var") => "credentials",
            Some("terminal") => "terminal",
            _ => "agent",
        },
    });
    usable.take(32).collect()
}

/// The entry with the secrets it names put in.
async fn hydrated(
    operation: &'static str,
    secrets: Option<&dyn SecretReader>,
    mut entry: Value,
) -> Result<Value, Refused> {
    let unreadable = resolve_instance(secrets, &mut entry).await;
    if !unreadable.is_empty() {
        return Err(refused(operation, unreadable_instance(&unreadable)));
    }
    Ok(entry)
}

impl AcpSignIn {
    /// The instance as its sessions have it: the agent gets the secrets, and
    /// the confirmation of a sign-in is kept for what it gets.
    async fn resolved(&self, operation: &'static str) -> Result<Arc<Instance>, Refused> {
        // One that is off asks no vault.
        if !self.instance.enabled {
            return Ok(Arc::clone(&self.instance));
        }
        let entry = hydrated(operation, self.secrets.as_deref(), self.entry.clone()).await?;
        let instance = self.accounts.instance(&entry);
        instance.ok_or_else(|| refused(operation, NO_AGENT))
    }

    /// How the agent is started. A registry agent may have to be fetched first.
    async fn command(
        &self,
        instance: &Arc<Instance>,
        operation: &'static str,
    ) -> Result<Command, Refused> {
        let command = self.accounts.command(instance).await;
        command.ok_or_else(|| refused(operation, NO_AGENT))
    }

    async fn start(
        &self,
        command: Command,
        operation: &'static str,
        ear: Ear,
    ) -> Result<Agent, Refused> {
        let launch = Launch {
            command,
            client_info: json!({"name": "t3-code-provider-auth", "version": "0.0.0"}),
            client_capabilities: json!({
                "auth": {"terminal": true},
                "elicitation": {"url": {}},
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false,
            }),
            auth_method: None,
            authenticate_eagerly: false,
            prefer_resume: false,
            cwd: self.accounts.cwd().display().to_string(),
            mcp_servers: Vec::new(),
            additional_directories: Vec::new(),
        };
        let spawner = self.accounts.spawner();
        let clock = Arc::clone(&self.env.clock);
        let started = Runtime::start(&*spawner, launch, clock, Arc::new(ear)).await;
        started.map(Agent).map_err(|error| match error {
            AcpError::Spawn { .. } => refused(operation, "Could not start the selected ACP agent."),
            error if operation == "verify" => failure(operation, NOT_AFTER_TERMINAL, &error),
            error if operation == "methods" => failure(
                operation,
                "Could not discover this agent's sign-in methods.",
                &error,
            ),
            error => failure(
                operation,
                "Could not initialize the selected ACP agent.",
                &error,
            ),
        })
    }

    /// Asks the person whether the web page the agent names may be opened.
    /// Anything else it asks for is declined.
    async fn consent(&self, agent: &Agent, id: Value, params: &Object, attempt: &Attempt) {
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        let url = text("url")
            .filter(|_| text("mode") == Some("url"))
            .and_then(web_url);
        let elicitation = text("elicitationId")
            .map(trim)
            .filter(|id| !id.is_empty() && utf16_len(id) <= 128);
        let answer = match (url, elicitation) {
            (Some(url), Some(elicitation)) => {
                let mut replies = attempt.ask(Interaction::Browser {
                    id: elicitation.to_owned(),
                    url,
                    requires_consent: true,
                    accepts_callback: None,
                    callback_kind: None,
                });
                let reply = replies.next().await;
                let accepted = matches!(reply.given, Given::Consent(true));
                reply.answer(Ok(()));
                if accepted {
                    json!({"action": "accept"})
                } else {
                    declined()
                }
            }
            _ => declined(),
        };
        agent.0.respond(id, Ok(answer));
    }

    async fn sign_in(
        &self,
        instance: &Arc<Instance>,
        method: &str,
        attempt: &Attempt,
    ) -> Result<(), Refused> {
        let (ear, asked) = mpsc::unbounded_channel();
        let greeted = async {
            let command = self.command(instance, "start").await?;
            let agent = self.start(command.clone(), "start", Ear(ear)).await?;
            let initialized = agent.0.initialized();
            let way = listed(&initialized).iter().find(|way| way["id"] == method);
            let detail = "The agent no longer advertises this sign-in method.";
            let way = way.cloned().ok_or_else(|| refused("start", detail))?;
            Ok::<_, Refused>((command, agent, way))
        };
        let (command, agent, way) = tokio::select! {
            greeted = greeted => greeted?,
            () = attempt.stopped() => return Err(given_up()),
        };
        if way["type"] != "terminal" {
            return tokio::select! {
                signed = self.ask(&agent, asked, &way, attempt) => signed,
                () = attempt.stopped() => Err(given_up()),
            };
        }
        // The login command runs by itself, and it is waited for to the end.
        // It and the agent that proves it are what was started before: a
        // second look could find another version.
        drop(agent);
        self.run_login(command.clone(), &way, attempt).await?;
        attempt.verifying();
        let proven = async {
            let (command, _) = again(command, "verify").await?;
            let agent = self.start(command, "verify", Ear::deaf()).await?;
            let opened = agent.0.open_unsigned().await;
            opened.map_err(|error| failure("verify", NOT_AFTER_TERMINAL, &error))?;
            Ok(())
        };
        tokio::select! {
            proven = proven => proven,
            () = attempt.stopped() => Err(given_up()),
        }
    }

    /// Runs the agent's command with what the way adds to it, in a terminal.
    async fn run_login(
        &self,
        command: Command,
        way: &Value,
        attempt: &Attempt,
    ) -> Result<(), Refused> {
        let (mut command, folder) = again(command, "login").await?;
        // Nothing removes it with a process here.
        command.env.remove(OsStr::new(RUN_TEMP));
        let more = way["args"].as_array().into_iter().flatten();
        command
            .args
            .extend(more.filter_map(Value::as_str).map(str::to_owned));
        for (name, value) in way["env"].as_object().into_iter().flatten() {
            let value = value.as_str().unwrap_or_default();
            command.env.insert(name.into(), value.into());
        }
        let cwd = self.accounts.cwd();
        let run = terminal::Command {
            program: Path::new(&command.program),
            args: &command.args,
            cwd: command.cwd.as_deref().unwrap_or(&cwd),
            env: &command.env,
        };
        let ran = terminal::log_in(run, attempt, &self.env.clock).await;
        if let Some(folder) = folder {
            let remove = move || std::fs::remove_dir_all(folder);
            let _ = tokio::task::spawn_blocking(remove).await;
        }
        ran
    }

    /// Has the agent sign in by `way`, and opens a session.
    async fn ask(
        &self,
        agent: &Agent,
        mut asked: mpsc::UnboundedReceiver<(Value, Object)>,
        way: &Value,
        attempt: &Attempt,
    ) -> Result<(), Refused> {
        // A way by variables takes what the settings set: its id is never sent.
        if matches!(way["type"].as_str(), None | Some("agent")) {
            let failed = |error: AcpError| {
                let detail = "The ACP agent could not complete sign-in.";
                failure("start", detail, &error)
            };
            let params = json!({"methodId": way["id"]});
            let answered = agent.0.request("authenticate", params);
            tokio::pin!(answered);
            loop {
                tokio::select! {
                    answer = &mut answered => {
                        answer.map_err(failed)?;
                        break;
                    }
                    Some((id, params)) = asked.recv() => tokio::select! {
                        () = self.consent(agent, id, &params, attempt) => {}
                        answer = &mut answered => {
                            answer.map_err(failed)?;
                            break;
                        }
                    },
                }
            }
        }
        attempt.verifying();
        let opened = agent.0.open_unsigned().await;
        opened.map_err(|error| {
            let detail = "The provider could not create a session after sign-in.";
            failure("verify", detail, &error)
        })?;
        Ok(())
    }
}

#[async_trait]
impl SignIn for AcpSignIn {
    async fn methods(&self) -> Result<Vec<Method>, Refused> {
        let instance = self.resolved("methods").await?;
        if !self.accounts.ready(&instance).await {
            let detail = "Prepare this ACP agent before signing in.";
            return Err(refused("methods", detail));
        }
        let asked = async {
            let command = self.command(&instance, "methods").await?;
            let agent = self.start(command, "methods", Ear::deaf()).await?;
            Ok(offered(&agent.0.initialized()))
        };
        let asked = clock::timeout(&*self.env.clock, METHODS_WITHIN, asked).await;
        asked.unwrap_or_else(|| {
            let detail = "The ACP agent did not advertise sign-in methods in time.";
            Err(refused("methods", detail))
        })
    }

    fn default_method(&self) -> Option<&str> {
        let method = self.instance.auth_method_id.as_str();
        (!method.is_empty()).then_some(method)
    }

    async fn authenticate(&self, method: &str, attempt: &Attempt) -> Result<(), Refused> {
        if !self.instance.enabled {
            let detail = "Enable this provider before signing in.";
            return Err(refused("start", detail));
        }
        let instance = tokio::select! {
            instance = self.resolved("start") => instance?,
            () = attempt.stopped() => return Err(given_up()),
        };
        // It stops by itself when the attempt is given up.
        self.sign_in(&instance, method, attempt).await?;
        self.accounts.signed_in(&self.id, &instance, true);
        (self.on_changed)().await;
        Ok(())
    }

    async fn logout(&self) -> Result<Option<String>, Refused> {
        let instance = self.resolved("logout").await?;
        let out = async {
            let command = self.command(&instance, "logout").await?;
            let agent = self.start(command, "logout", Ear::deaf()).await?;
            let answer = agent.0.request("logout", json!({})).await;
            answer.map_err(|error| {
                let detail =
                    "This ACP agent could not sign out. It may not advertise logout support.";
                failure("logout", detail, &error)
            })?;
            Ok::<(), Refused>(())
        };
        let out = clock::timeout(&*self.env.clock, LOGOUT_WITHIN, out).await;
        out.unwrap_or_else(|| {
            let detail = "The ACP agent did not finish signing out in time.";
            Err(refused("logout", detail))
        })?;
        self.accounts.signed_in(&self.id, &instance, false);
        (self.on_changed)().await;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use talia_contracts::SecretReference;
    use talia_provider::Secret;

    use super::*;

    struct Vault(Option<&'static str>);

    #[async_trait]
    impl SecretReader for Vault {
        async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
            references.iter().map(|_| self.0.map(Secret::new)).collect()
        }
        async fn invalidate(&self, _: Option<&[SecretReference]>) {}
        fn label(&self, provider: &str) -> String {
            provider.to_owned()
        }
    }

    #[tokio::test]
    async fn an_agent_is_signed_in_to_with_the_secrets_its_instance_names() {
        let entry = json!({"driver": "acpRegistry", "environment": [
            {"name": "KEY", "value": "", "sensitive": true,
             "secret": {"provider": "vault", "reference": "key"}},
        ]});
        let read = hydrated("start", Some(&Vault(Some("made-up"))), entry.clone()).await;
        assert_eq!(read.unwrap()["environment"][0]["value"], "made-up");
        let locked = hydrated("start", Some(&Vault(None)), entry).await;
        assert_eq!(
            locked.unwrap_err().detail,
            "Could not read KEY from its secret provider. Unlock it, then refresh."
        );
    }

    /// As upstream's own scenario `acp-sign-in-error-keeps-whole-characters`
    /// expects it.
    #[test]
    fn a_long_reason_is_cut_between_characters() {
        let said = "Could not reach the demo sign-in server.";
        let mut long = format!("{said} {}", "Connection refused. ".repeat(26));
        long.truncate(499);
        let diagnostic = format!("{long}🔑 Try again.");
        let error = AcpError::request(-32603, diagnostic);
        let told = failure("start", "The ACP agent could not complete sign-in.", &error);
        assert_eq!(
            told.detail,
            format!("The ACP agent could not complete sign-in. {long}…")
        );
    }

    #[test]
    fn a_reason_behind_a_general_message_is_told_once() {
        let error = |data: Value| AcpError::Request {
            code: -32603,
            message: "Internal error".to_owned(),
            data: Some(data),
        };
        let told = |data| failure("start", "It failed", &error(data)).detail;
        assert_eq!(
            told(json!({"details": "No such account."})),
            "It failed. Internal error. No such account."
        );
        assert_eq!(told(json!("Internal error")), "It failed. Internal error");
        assert_eq!(told(json!({"other": 1})), "It failed. Internal error");
    }

    #[test]
    fn every_kind_of_way_is_offered() {
        let ways = offered(&json!({"authMethods": [
            {"id": "web", "name": "Sign in"},
            {"id": "shell", "name": "Log in", "type": "terminal"},
            {"id": "key", "name": "Key", "type": "env_var", "vars": [{"name": "KEY"}]},
        ]}));
        let ways: Vec<(&str, &str)> = ways.iter().map(|way| (way.id.as_str(), way.kind)).collect();
        assert_eq!(
            ways,
            [
                ("web", "agent"),
                ("shell", "terminal"),
                ("key", "credentials")
            ]
        );
    }
}
