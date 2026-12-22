//! A title or another short text from one run of `claude -p`
//! (`ClaudeTextGeneration.ts`): no tools, no hooks, no session, in a folder of
//! its own.

use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use serde_json::{Map, Value, json};
use talia_app::ServerOptions;
use talia_claude::settings::{Instance, Places, parse_instance};
use talia_claude::{ClaudeModels, Spawners};
use talia_claude_cli::transport::ProcessControl;
use talia_claude_cli::{Command, Env, Error, StderrHandler};
use talia_kernel::{TextGenerator, TextQuestion};
use talia_prims::{UuidSource, js};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::TitleError;

const TIMEOUT: Duration = Duration::from_secs(180);
/// `INVESTIGATION_TIMEOUT_MS`: reading a checkout takes longer.
const INVESTIGATION_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// `CLAUDE_INVESTIGATION_TOOLS`, and what of them is let through. In `dontAsk`
/// every other call is refused.
const TOOLS: &str = "Read,Grep,Glob,Bash";
const ALLOWED: &str = "Read,Grep,Glob,Bash(git diff:*),Bash(git log:*),Bash(git show:*)";
/// Denying wins over allowing: `--output` would let an allowed command write.
const DENIED: &str = "Bash(git * --output*),Bash(git * -o *)";
const NO_SESSION_PERSISTENCE: &str = "--no-session-persistence";
/// Claude Code before 2.0.63 exits with this; the run is repeated without.
const NO_SESSION_REJECTED: &str = "error: unknown option '--no-session-persistence'";

pub struct ClaudeTitles {
    /// The environment of this server.
    pub process_env: Env,
    pub places: Places,
    pub attachments_dir: PathBuf,
    /// The working directory: one fixed folder, because Claude Code keeps an
    /// entry for every directory it runs in.
    pub title_dir: PathBuf,
    pub spawners: Spawners,
    pub uuids: Arc<dyn UuidSource>,
    /// The models on offer and the ids each instance's CLI names for them.
    models: Arc<ClaudeModels>,
    /// Models that failed with images and then answered without them.
    text_only: Mutex<HashSet<String>>,
}

/// What one start of the CLI left behind.
struct Ran {
    stdout: String,
    stderr: String,
    code: Option<i32>,
}

/// Ends the CLI and what it started when the caller stops waiting.
struct Kill(Arc<dyn ProcessControl>);

impl Drop for Kill {
    fn drop(&mut self) {
        self.0.kill();
    }
}

struct Job<'a> {
    folder: &'a Path,
    schema: &'a str,
    instance: &'a Instance,
    model: &'a str,
    effort: Option<&'a str>,
    /// `--settings`: the JSON itself, or the file it is in.
    settings: &'a str,
    /// The model reads the folder.
    investigates: bool,
}

impl ClaudeTitles {
    pub fn new(
        process_env: Env,
        places: Places,
        attachments_dir: PathBuf,
        title_dir: PathBuf,
        spawners: Spawners,
        uuids: Arc<dyn UuidSource>,
    ) -> Self {
        Self {
            process_env,
            places,
            attachments_dir,
            title_dir,
            spawners,
            uuids,
            models: Arc::new(ClaudeModels::bundled()),
            text_only: Mutex::default(),
        }
    }

    /// Asks with the server's models rather than only those this build ships.
    #[must_use]
    pub fn with_models(mut self, models: Arc<ClaudeModels>) -> Self {
        self.models = models;
        self
    }

    /// The object the model answered with. Whether it fits the schema is for the
    /// caller to check. With `project` the model may read the question's folder.
    async fn answer(
        &self,
        request: &TextQuestion,
        project: Option<&Path>,
    ) -> Result<Value, TitleError> {
        let (settings, variables) =
            parse_instance(&request.instance).map_err(|error| TitleError(error.to_string()))?;
        let custom = settings.custom_models.clone();
        let instance = Instance::new(settings, &variables, &self.process_env, self.places.clone());
        let folder = match request.for_title {
            true => {
                tokio::fs::create_dir_all(&self.title_dir)
                    .await
                    .map_err(|_| TitleError("Failed to create title directory".to_owned()))?;
                self.title_dir.clone()
            }
            false => PathBuf::from(&request.cwd),
        };
        // A cloud backend takes the ids its CLI lists, where the folder's
        // settings read them as those of the check did.
        let catalog = self.models.catalog().with_custom_models(&custom);
        let asked = request.selection.instance_id.as_str();
        self.models.first_probe(asked).await;
        let routes = self.models.routes(asked);
        let routed = routes.apply(&catalog, None, || {
            instance.model_settings_key(folder.to_str())
        });
        let selection = routed.unwrap_or(catalog).compile(&request.selection);
        let written = match project {
            None => Settings::Inline(talia_json::stringify(&Value::Object(cli_settings(
                launch_settings(&instance, &request.cwd)?,
                &selection.settings,
            )))),
            Some(project) => {
                // Settings files are not read, so what of them must still hold
                // is passed on. It can hold credentials: a file keeps them out
                // of the process list.
                let user = user_settings(&instance, &folder);
                let launch = launch_settings(&instance, &project.display().to_string())?;
                let merged = investigation_settings(user, launch);
                let settings = cli_settings(merged, &selection.settings);
                Settings::File(settings_file(&Value::Object(settings))?)
            }
        };
        let job = Job {
            folder: &folder,
            schema: request.schema,
            instance: &instance,
            model: &selection.api_model_id,
            effort: selection.effort.as_deref(),
            settings: written.argument(),
            investigates: project.is_some(),
        };

        let prompt = &request.prompt;
        // `claude -p` takes pictures only as blocks of a stream-json message.
        let text_only = self.text_only().contains(job.model);
        let images = if text_only {
            Vec::new()
        } else {
            self.image_blocks(&request.attachments).await
        };
        let stream = (!images.is_empty()).then(|| {
            let mut content = vec![json!({ "type": "text", "text": prompt })];
            content.extend(images);
            let message = json!({
                "type": "user",
                "message": { "role": "user", "content": content },
            });
            format!("{}\n", talia_json::stringify(&message))
        });

        let attempts = async {
            let mut ran = self
                .attempt(&job, stream.as_deref().unwrap_or(prompt), stream.is_some())
                .await?;
            // A model behind a compatible endpoint may take no pictures.
            if ran.code != Some(0) && stream.is_some() {
                let with_images = format!("{}\n{}", ran.stdout, ran.stderr);
                ran = self.attempt(&job, prompt, false).await?;
                if ran.code == Some(0) && refuses_images(&with_images) {
                    self.text_only().insert(job.model.to_owned());
                }
            }
            read(&ran)
        };
        let limit = match project {
            Some(_) => INVESTIGATION_TIMEOUT,
            None => TIMEOUT,
        };
        tokio::time::timeout(limit, attempts)
            .await
            .map_err(|_| TitleError("Claude CLI request timed out.".to_owned()))?
    }

    fn text_only(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.text_only
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    async fn image_blocks(&self, attachments: &[Value]) -> Vec<Value> {
        let mut blocks = Vec::new();
        for attachment in attachments {
            if attachment["type"] != "image" {
                continue;
            }
            let Some(path) = talia_web::claims::path_of(&self.attachments_dir, attachment) else {
                continue;
            };
            let Ok(bytes) = tokio::fs::read(path).await else {
                continue;
            };
            let kind = sniff(&bytes)
                .map(Value::from)
                .unwrap_or_else(|| attachment["mimeType"].clone());
            blocks.push(json!({
                "type": "image",
                "source": { "type": "base64", "media_type": kind, "data": STANDARD.encode(&bytes) },
            }));
        }
        blocks
    }

    /// One start, repeated for a CLI too old for `--no-session-persistence`.
    async fn attempt(&self, job: &Job<'_>, stdin: &str, stream: bool) -> Result<Ran, TitleError> {
        let ran = self.run(job, stdin, stream, true).await?;
        if ran.code == Some(0) || !ran.stderr.contains(NO_SESSION_REJECTED) {
            return Ok(ran);
        }
        self.run(job, stdin, stream, false).await
    }

    async fn run(
        &self,
        job: &Job<'_>,
        stdin: &str,
        stream: bool,
        no_session: bool,
    ) -> Result<Ran, TitleError> {
        let mut args = vec!["-p"];
        if stream {
            args.extend(["--input-format", "stream-json"]);
            args.extend(["--output-format", "stream-json", "--verbose"]);
        } else {
            args.extend(["--output-format", "json"]);
        }
        args.extend(["--json-schema", job.schema, "--model", job.model]);
        if let Some(effort) = job.effort {
            args.extend(["--effort", effort]);
        }
        args.extend(["--settings", job.settings]);
        if job.investigates {
            args.extend(["--tools", TOOLS, "--allowedTools", ALLOWED]);
            args.extend(["--disallowedTools", DENIED, "--setting-sources", ""]);
        } else {
            args.extend(["--tools", ""]);
        }
        args.push("--disable-slash-commands");
        if no_session {
            args.push(NO_SESSION_PERSISTENCE);
        }
        // With a managed list of MCP servers Claude refuses the flag.
        if !self.places.managed.join("managed-mcp.json").exists() {
            args.push("--strict-mcp-config");
        }
        args.extend(["--permission-mode", "dontAsk"]);
        let command = Command {
            program: job.instance.settings.binary_path.clone(),
            args: args.into_iter().map(str::to_owned).collect(),
            env: job.instance.env.clone(),
            cwd: Some(job.folder.to_owned()),
        };

        let errors = Arc::new(Mutex::new(String::new()));
        let heard = Arc::clone(&errors);
        let handler: Arc<dyn StderrHandler> = Arc::new(move |chunk: &str| {
            let mut all = heard.lock().unwrap_or_else(PoisonError::into_inner);
            all.push_str(chunk);
        });
        let connection = (self.spawners)(self.uuids.v4())
            .spawn(&command, Some(handler))
            .map_err(|error| spawn_error(&error))?;
        let _kill = Kill(Arc::clone(&connection.control));
        let (mut input, mut output) = (connection.stdin, connection.stdout);
        let write = async move {
            // A CLI that ends without reading says why on its way out.
            let _ = input.write_all(stdin.as_bytes()).await;
            let _ = input.shutdown().await;
        };
        let mut bytes = Vec::new();
        let ((), collected, status) = tokio::join!(
            write,
            output.read_to_end(&mut bytes),
            connection.control.wait()
        );
        collected.map_err(|_| TitleError("Failed to collect process output".to_owned()))?;
        // Waits for stderr to be read to its end.
        connection.control.stderr_tail().await;
        let mut stdout = String::from_utf8_lossy(&bytes).into_owned();
        if stream {
            // One message per line, the result last.
            let last = js::trim(&stdout).rsplit('\n').next().unwrap_or_default();
            stdout = last.to_owned();
        }
        let stderr = errors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Ok(Ran {
            stdout,
            stderr,
            code: status.code,
        })
    }
}

#[async_trait]
impl TextGenerator for ClaudeTitles {
    fn writes(&self, driver: &str) -> bool {
        driver == "claudeAgent"
    }

    async fn ask(&self, question: &TextQuestion) -> Result<Value, String> {
        let answer = self.answer(question, None).await;
        answer.map_err(|error| error.0)
    }

    async fn investigate(&self, question: &TextQuestion, project: &Path) -> Result<Value, String> {
        let answer = self.answer(question, Some(project)).await;
        answer.map_err(|error| error.0)
    }
}

/// What the launch argument `--settings` says, read from `cwd`.
fn launch_settings(instance: &Instance, cwd: &str) -> Result<Map<String, Value>, TitleError> {
    let launch = talia_claude::launch::settings(
        &instance.settings.launch_args,
        Some(cwd),
        &instance.places.home,
    )
    .map_err(|error| TitleError(error.to_string()))?;
    Ok(launch.unwrap_or_default())
}

/// `--settings`: `settings` with hooks off and the model's switches.
fn cli_settings(
    mut settings: Map<String, Value>,
    model: &Map<String, Value>,
) -> Map<String, Value> {
    settings.insert("disableAllHooks".into(), true.into());
    for (key, value) in model {
        // Fast mode is written only when it is on.
        if key != "fastMode" || *value == Value::Bool(true) {
            settings.insert(key.clone(), value.clone());
        }
    }
    settings
}

/// The user's `settings.json` as written, when it is a JSON object.
fn user_settings(instance: &Instance, cwd: &Path) -> Map<String, Value> {
    let folder = instance.config_dir_in(cwd.to_str());
    let text = std::fs::read_to_string(folder.join("settings.json")).unwrap_or_default();
    match talia_json::parse_lenient(&text) {
        Ok(Value::Object(object)) => object,
        _ => Map::new(),
    }
}

/// `deepMerge` of `@t3tools/shared/Struct`.
fn merge(mut current: Map<String, Value>, patch: Map<String, Value>) -> Map<String, Value> {
    for (key, value) in patch {
        let merged = match (current.get_mut(&key).map(Value::take), value) {
            (Some(Value::Object(held)), Value::Object(patch)) => Value::Object(merge(held, patch)),
            (_, value) => value,
        };
        current.insert(key, merged);
    }
    current
}

/// `investigationSettings`: the user's settings and the launch argument's as
/// Claude Code would merge them, keeping of `permissions` only what is denied.
/// What they allow would let calls through that the investigation does not.
fn investigation_settings(
    user: Map<String, Value>,
    launch: Map<String, Value>,
) -> Map<String, Value> {
    let mut deny: Vec<Value> = Vec::new();
    for source in [&user, &launch] {
        let listed = source.get("permissions").and_then(|it| it.get("deny"));
        for rule in listed.and_then(Value::as_array).into_iter().flatten() {
            if !deny.contains(rule) {
                deny.push(rule.clone());
            }
        }
    }
    let mut settings = merge(user, launch);
    settings.shift_remove("permissions");
    if !deny.is_empty() {
        settings.insert("permissions".into(), json!({ "deny": deny }));
    }
    settings
}

/// What `--settings` is given.
enum Settings {
    Inline(String),
    /// The file, removed when the run is over.
    File((tempfile::TempPath, String)),
}

impl Settings {
    fn argument(&self) -> &str {
        match self {
            Self::Inline(text) => text,
            Self::File((_, path)) => path,
        }
    }
}

/// Readable by us alone, as `tempfile` makes it. Written at once through the
/// open file: a write left behind by a dropped run would make it again, open
/// to all, after its removal.
fn settings_file(settings: &Value) -> Result<(tempfile::TempPath, String), TitleError> {
    let failed = |_| TitleError("Failed to write Claude CLI settings".to_owned());
    let mut file = tempfile::Builder::new()
        .prefix("talia-claude-settings-")
        .suffix(".json")
        .tempfile()
        .map_err(failed)?;
    file.write_all(talia_json::stringify(settings).as_bytes())
        .map_err(failed)?;
    let file = file.into_temp_path();
    let path = file.display().to_string();
    Ok((file, path))
}

fn spawn_error(error: &Error) -> TitleError {
    let missing = matches!(error, Error::Spawn(io) if io.kind() == std::io::ErrorKind::NotFound);
    TitleError(if missing {
        "Claude CLI (`claude`) is required but not available on PATH.".to_owned()
    } else {
        "Failed to spawn Claude CLI process".to_owned()
    })
}

fn refuses_images(output: &str) -> bool {
    static REFUSAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)image[^\n]*(?:not support|unsupported)|(?:not support|unsupported)[^\n]*image",
        )
        .expect("a pattern")
    });
    REFUSAL.is_match(output)
}

/// The object in the CLI's answer, or what went wrong.
fn read(ran: &Ran) -> Result<Value, TitleError> {
    if ran.code != Some(0) {
        let (stdout, stderr) = (js::trim(&ran.stdout), js::trim(&ran.stderr));
        let detail = reported_error(stdout)
            .unwrap_or_else(|| if stderr.is_empty() { stdout } else { stderr }.to_owned());
        return Err(TitleError(if detail.is_empty() {
            let code = ran.code.map_or_else(|| "?".to_owned(), |c| c.to_string());
            format!("Claude CLI command failed with code {code}.")
        } else {
            format!("Claude CLI command failed: {detail}")
        }));
    }
    let unexpected = || TitleError("Claude CLI returned unexpected output format.".to_owned());
    let output = talia_json::parse(&ran.stdout).map_err(|_| unexpected())?;
    let structured = match &output {
        Value::Object(envelope) => Some(envelope.get("structured_output").ok_or_else(unexpected)?),
        Value::Array(messages) => {
            if !messages.iter().all(|m| m["type"].is_string()) {
                return Err(unexpected());
            }
            let result = messages.iter().rfind(|m| m["type"] == "result");
            result.and_then(|m| m.get("structured_output"))
        }
        _ => return Err(unexpected()),
    };
    structured
        .cloned()
        .ok_or_else(|| TitleError("Claude returned invalid structured output.".to_owned()))
}

/// The error a failed run reports on stdout, when it does.
fn reported_error(stdout: &str) -> Option<String> {
    let output = talia_json::parse(stdout).ok()?;
    let messages = match output {
        Value::Array(messages) => messages,
        message => vec![message],
    };
    let text = |message: &Value| {
        if message.get("is_error") != Some(&Value::Bool(true)) {
            return None;
        }
        let result = match message.get("result") {
            None => None,
            Some(result) => Some(result.as_str()?.to_owned()),
        };
        let errors = match message.get("errors") {
            None => None,
            Some(errors) => {
                let mut kept = Vec::new();
                for error in errors.as_array()? {
                    let error = error.as_str()?;
                    // What the CLI's own telemetry mixes into the list.
                    if !error.starts_with("[ede_diagnostic]") {
                        kept.push(error);
                    }
                }
                Some(kept.join("\n"))
            }
        };
        Some(js::trim(&result.or(errors).unwrap_or_default()).to_owned())
    };
    messages
        .iter()
        .rev()
        .filter_map(text)
        .find(|text| !text.is_empty())
}

fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// Where the title's folder is, under the server's own.
#[must_use]
pub fn title_dir(base_dir: &Path) -> PathBuf {
    base_dir.join("caches/claude-title")
}

/// The CLI of this machine, for this server.
pub(crate) fn of_this_server(options: &ServerOptions, env: &talia_kernel::Env) -> ClaudeTitles {
    let places = Places {
        home: std::env::home_dir().unwrap_or_default(),
        managed: PathBuf::from("/etc/claude-code"),
    };
    ClaudeTitles::new(
        talia_claude_cli::process_env(),
        places,
        options.state_dir.join("attachments"),
        title_dir(&options.base_dir),
        Arc::new(|marker| {
            Arc::new(talia_claude_cli::ProcessSpawner {
                marker: Some(marker),
                ..talia_claude_cli::ProcessSpawner::default()
            })
        }),
        Arc::clone(&env.uuids),
    )
}
