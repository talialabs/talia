//! Titles, branch names, commit messages and pull request texts from one run
//! of `codex exec` (`CodexTextGeneration.ts`): it can only read, keeps no
//! session, and none of the user's plugins, hooks or MCP servers take part.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use talia_claude::launch;
use talia_codex_client::Error;
use talia_kernel::{TextGenerator, TextQuestion};
use talia_prims::clock::timeout;
use talia_prims::js;

use crate::adapter::{CodexFactory, DRIVER};
use crate::catalog::at_least;
use crate::exec;
use crate::host::Host;
use crate::params;
use crate::settings::Instance;
use crate::status::{Catalog, family};

mod bare;

const LIMIT: Duration = Duration::from_secs(180);
/// `INVESTIGATION_TIMEOUT_MS`: reading a checkout takes longer.
const INVESTIGATION_LIMIT: Duration = Duration::from_secs(15 * 60);
const LIST_LIMIT: Duration = Duration::from_secs(10);
/// `CODEX_NO_PLUGIN_ARGS`: plugins and apps bring MCP servers of their own.
const NO_PLUGINS: [&str; 6] = [
    "--config",
    "features.connectors=false",
    "--config",
    "features.plugins=false",
    "--config",
    "features.apps=false",
];

/// Which of the user's launch arguments a command takes.
struct Filter {
    switches: &'static [&'static str],
    values: &'static [&'static str],
    disabled: &'static [&'static str],
}

const LIST: Filter = Filter {
    switches: &[],
    values: &["--config", "-c", "--enable", "--disable", "--profile", "-p"],
    disabled: &["apps", "connectors", "plugins"],
};
const EXEC: Filter = Filter {
    switches: &["--strict-config", "--oss"],
    values: &[
        "--config",
        "-c",
        "--enable",
        "--disable",
        "--local-provider",
        "--profile",
        "-p",
    ],
    disabled: &["apps", "connectors", "plugins", "hooks", "codex_hooks"],
};

impl Filter {
    /// `filterLaunchArgs` and `omitFeatureEnables`.
    fn of(&self, launch_args: &str) -> Vec<String> {
        let mut kept: Vec<String> = Vec::new();
        let mut args = launch::tokenize(launch_args).into_iter().peekable();
        while let Some(raw) = args.next() {
            let mut arg = raw;
            // `-cx=1` is `-c=x=1`.
            let short = arg.starts_with("-c") || arg.starts_with("-p");
            if short && arg.len() > 2 && !arg[2..].starts_with('=') {
                arg.insert(2, '=');
            }
            if self.switches.contains(&arg.as_str()) {
                kept.push(arg);
            } else if self.values.contains(&arg.as_str()) {
                if let Some(value) = args.next_if(|value| !value.starts_with('-')) {
                    kept.extend([arg, value]);
                }
            } else if let Some((flag, _)) = arg.split_once('=')
                && self.values.contains(&flag)
            {
                kept.push(arg);
            }
        }
        // Codex can apply an explicit --enable after what follows it.
        let is_off = |feature: Option<&String>| {
            feature.is_some_and(|it| self.disabled.contains(&it.as_str()))
        };
        let mut out = Vec::new();
        for (at, arg) in kept.iter().enumerate() {
            let omitted = match arg.strip_prefix("--enable=") {
                Some(feature) => self.disabled.contains(&feature),
                None if arg == "--enable" => is_off(kept.get(at + 1)),
                None => at > 0 && kept[at - 1] == "--enable" && is_off(Some(arg)),
            };
            if !omitted {
                out.push(arg.clone());
            }
        }
        out
    }
}

/// `codexMcpServersOff`: an empty table would be merged, so each is named.
fn servers_off(names: &[String]) -> Option<String> {
    let off = names.iter().map(|name| {
        let name = talia_json::stringify(&Value::from(name.as_str()));
        format!("{name}={{enabled=false}}")
    });
    let off = off.collect::<Vec<_>>().join(",");
    (!names.is_empty()).then(|| format!("mcp_servers={{{off}}}"))
}

/// The model that is asked, and whether it is another than the one wanted: a
/// slug that is not listed is one this account cannot run.
fn model(catalog: &Catalog, custom: &[Value], wanted: &str) -> (String, bool) {
    let slug = |model: &Value| model["slug"].as_str().map(str::to_owned);
    let models = &catalog.models;
    let listed = || models.iter().filter(|model| model["isCustom"] != true);
    let is_custom = custom.iter().any(|entry| {
        let slug = entry.as_str().or_else(|| entry["slug"].as_str());
        slug.map(js::trim) == Some(wanted)
    });
    if is_custom || models.iter().any(|model| model["slug"] == wanted) {
        return (wanted.to_owned(), false);
    }
    let of_family = |model: &&Value| {
        let slug = model["slug"].as_str().unwrap_or_default();
        family(slug) == family(wanted)
    };
    if let Some(found) = listed().find(of_family).and_then(slug) {
        return (found, false);
    }
    let found = listed()
        .find(|model| model["isDefault"] == true)
        .or_else(|| listed().find(|model| model["isLegacy"] != true))
        .or_else(|| listed().next())
        .and_then(slug);
    match found {
        Some(found) if found != wanted => (found, true),
        _ => (wanted.to_owned(), false),
    }
}

/// Codex's own names for what is written. The question does not say, but its
/// schema does.
fn thread_source(schema: &str) -> &'static str {
    let has = |key: &str| schema.contains(&format!("\"{key}\":"));
    if has("needsRefinement") {
        "thread_title"
    } else if has("subject") {
        "commit_message"
    } else if has("stops") {
        "review_guide"
    } else if has("branch") {
        "branch_name"
    } else {
        "pr_content"
    }
}

struct Job<'a> {
    host: &'a Host,
    instance: &'a Instance,
    cwd: &'a Path,
}

impl Job<'_> {
    async fn run(&self, args: Vec<String>, input: &str) -> Result<exec::Ran, Error> {
        let marker = self.host.env.uuids.v4();
        let command = self.instance.command(args, self.cwd.to_owned(), marker);
        exec::run(self.host, &command, input).await
    }

    /// `listEnabledMcpServers`. No switch turns all of them off, so when they
    /// cannot be listed nothing is asked: one could act on the prompt.
    async fn servers(&self) -> Result<Vec<String>, String> {
        let failed = |reason: &str| {
            tracing::warn!(reason, "codex mcp list failed; text generation stops");
            "Codex could not list its MCP servers to turn them off for this request.".to_owned()
        };
        let mut args = LIST.of(&self.instance.settings.launch_args);
        args.extend(NO_PLUGINS.map(str::to_owned));
        args.extend(["mcp", "list", "--json"].map(str::to_owned));
        let ran = timeout(&*self.host.env.clock, LIST_LIMIT, self.run(args, "")).await;
        let ran = ran.ok_or_else(|| failed("timeout"))?;
        let ran = ran.map_err(|_| failed("spawn"))?;
        if ran.code != Some(0) {
            return Err(failed("exit"));
        }
        let listed: Vec<Value> = serde_json::from_str(&ran.stdout).map_err(|_| failed("decode"))?;
        let mut names = Vec::new();
        for server in &listed {
            match (server["name"].as_str(), server["enabled"].as_bool()) {
                (Some(name), Some(true)) => names.push(name.to_owned()),
                (Some(_), Some(false)) => {}
                _ => return Err(failed("decode")),
            }
        }
        Ok(names)
    }

    /// The version of the program as it is now: strict configuration refuses
    /// a key that an older one does not know.
    async fn version(&self) -> Option<String> {
        let ran = self.run(vec!["--version".to_owned()], "").await.ok()?;
        let version = js::trim(&ran.stdout).trim_start_matches("codex-cli ");
        Some(version.to_owned())
    }
}

#[async_trait]
impl TextGenerator for CodexFactory {
    fn writes(&self, driver: &str) -> bool {
        driver == DRIVER
    }

    async fn ask(&self, question: &TextQuestion) -> Result<Value, String> {
        self.answer(question, LIMIT, false).await
    }

    /// Slower, as Codex is started twice more ([`bare`]).
    async fn ask_without_tools(&self, question: &TextQuestion) -> Result<Value, String> {
        self.answer(question, LIMIT, true).await
    }

    /// Codex reads and runs what it likes in `read-only`, so only the time
    /// differs.
    async fn investigate(&self, question: &TextQuestion, _: &Path) -> Result<Value, String> {
        self.answer(question, INVESTIGATION_LIMIT, false).await
    }
}

impl CodexFactory {
    async fn answer(
        &self,
        question: &TextQuestion,
        limit: Duration,
        no_tools: bool,
    ) -> Result<Value, String> {
        let id = &question.selection.instance_id;
        let instance = self.instance(id, &question.instance);
        let instance = instance.map_err(|error| error.to_string())?;
        // Holds the program until the answer is there.
        let ready = self.host().ready(id, &instance).await?;
        let instance = ready.instance;
        { instance.prepare().await }.map_err(|error| error.to_string())?;
        let catalog = self.catalog(id);
        let written = write(self.host(), &instance, &catalog, question, no_tools);
        let written = timeout(&*self.host().env.clock, limit, written);
        let written = async {
            let written = written.await;
            written.unwrap_or_else(|| Err("Codex CLI request timed out.".to_owned()))
        };
        // It ends with the login that it was started with.
        tokio::select! {
            written = written => written,
            () = ready.pass.withdrawn() => {
                Err("Provider sign-in is changing. Try again after it finishes.".to_owned())
            }
        }
    }
}

async fn write(
    host: &Host,
    instance: &Instance,
    catalog: &Catalog,
    question: &TextQuestion,
    no_tools: bool,
) -> Result<Value, String> {
    let no_file = |_| "Failed to write temp file".to_owned();
    let folder = tempfile::Builder::new()
        .prefix("t3code-codex-")
        .tempdir()
        .map_err(no_file)?;
    // Codex cannot open a path that leads through a link.
    let place = tokio::fs::canonicalize(folder.path()).await;
    let place = place.unwrap_or_else(|_| folder.path().to_owned());
    let (schema, output) = (place.join("schema.json"), place.join("output.txt"));
    for (path, text) in [(&schema, question.schema), (&output, "")] {
        tokio::fs::write(path, text).await.map_err(no_file)?;
    }

    let cwd = PathBuf::from(&question.cwd);
    let job = Job {
        host,
        instance,
        cwd: &cwd,
    };
    let measured = match no_tools {
        true => Some(job.measured().await?),
        false => None,
    };
    let servers = job.servers().await?;
    let mut own = EXEC.of(&instance.settings.launch_args);
    if no_tools {
        // A strict one refuses the switch of a tool that it does not have.
        own.retain(|arg| arg != "--strict-config");
    }
    let selection = &question.selection;
    let custom = &instance.settings.custom_models;
    let (model, fell_back) = model(catalog, custom, selection.model.as_str());
    if no_tools && model != selection.model.as_str() {
        // A person chose it, and nothing takes its place by itself.
        return Err(format!(
            "This Codex account does not have the model {} now. Choose another one.",
            selection.model
        ));
    }
    // The options were chosen for another model.
    let chosen = (!fell_back).then_some(selection);
    let effort = chosen.and_then(|it| params::text_option(it, "reasoningEffort"));
    let is_strict = own.iter().any(|arg| arg == "--strict-config");
    let knows_daybreak =
        !is_strict || { job.version().await }.is_some_and(|it| at_least(&it, "0.161.0"));

    let config = |value: String| ["--config".to_owned(), value];
    let off = servers_off(&servers);
    regex!(TABLE, r"\bmcp_servers\s*=");
    let sets_table = own.iter().any(|arg| TABLE.is_match(arg));
    let mut args = vec!["exec".to_owned()];
    // Before the user's, which can define servers.
    args.extend(off.clone().into_iter().flat_map(config));
    args.extend(own);
    args.extend(NO_PLUGINS.map(str::to_owned));
    args.extend(off.filter(|_| sets_table).into_iter().flat_map(config));
    // Codex splits these keys at dots and at the first `=`.
    let plain = servers.iter().filter(|name| !name.contains(['.', '=']));
    args.extend(plain.flat_map(|name| config(format!("mcp_servers.{name}.enabled=false"))));
    args.push("--ephemeral".to_owned());
    let version = catalog.version.as_deref();
    if version.is_some_and(|it| at_least(it, "0.150.0")) {
        let source = thread_source(question.schema);
        args.extend(["--thread-source", source].map(str::to_owned));
    }
    args.extend(["--skip-git-repo-check", "-s", "read-only", "--model"].map(str::to_owned));
    args.push(model);
    let effort = effort.unwrap_or("low");
    args.extend(config(format!("model_reasoning_effort=\"{effort}\"")));
    args.extend(config("features.codex_hooks=false".to_owned()));
    args.extend(config("features.hooks=false".to_owned()));
    if knows_daybreak {
        args.extend(config("daybreak=false".to_owned()));
    }
    let is_own = !instance.settings.managed;
    if let Some(tier) = chosen.filter(|_| is_own).and_then(params::service_tier) {
        args.extend(config(format!("service_tier=\"{tier}\"")));
    }
    if no_tools {
        let models = place.join("models.json");
        job.models_without_tools(&models).await?;
        // After the user's own, over which they win.
        args.extend(bare::FLAGS.into_iter().flat_map(|it| config(it.to_owned())));
        let models = talia_json::stringify(&Value::from(models.display().to_string()));
        args.extend(config(format!("model_catalog_json={models}")));
    }
    for (flag, path) in [
        ("--output-schema", &schema),
        ("--output-last-message", &output),
    ] {
        args.extend([flag.to_owned(), path.display().to_string()]);
    }
    for attachment in &question.attachments {
        let path = (attachment["type"] == "image")
            .then(|| talia_web::claims::path_of(&host.attachments_dir, attachment))
            .flatten();
        if let Some(path) = path.filter(|path| path.is_file()) {
            args.extend(["--image".to_owned(), path.display().to_string()]);
        }
    }
    if no_tools {
        job.look(&args).await?;
    }
    args.push("-".to_owned());

    let prompt = match no_tools {
        true => bare::without_skills(&question.prompt),
        false => question.prompt.clone(),
    };
    let ran = job.run(args, &prompt).await;
    let ran = ran.map_err(|error| match &error {
        Error::Spawn { cause, .. } if cause.kind() == std::io::ErrorKind::NotFound => {
            "Codex CLI (`codex`) is required but not available on PATH.".to_owned()
        }
        _ => "Failed to spawn Codex CLI process".to_owned(),
    })?;
    if ran.code != Some(0) {
        let (stderr, stdout) = (js::trim(&ran.stderr), js::trim(&ran.stdout));
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(if detail.is_empty() {
            let code = ran
                .code
                .map_or_else(|| "null".to_owned(), |code| code.to_string());
            format!("Codex CLI command failed with code {code}.")
        } else {
            format!("Codex CLI command failed: {detail}")
        });
    }
    // Another one was put in its place meanwhile: nobody knows which was asked.
    if measured.is_some() && job.version().await != measured {
        return Err("Codex was updated meanwhile. Try again.".to_owned());
    }
    let answer = tokio::fs::read_to_string(&output).await;
    let answer = answer.map_err(|_| "Failed to read Codex output file.".to_owned())?;
    serde_json::from_str(&answer)
        .map_err(|_| "Codex returned invalid structured output.".to_owned())
}
