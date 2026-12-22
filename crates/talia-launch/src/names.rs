//! The name a model gives the branch of a launched thread
//! (`generateBranchNameFor`, `ThreadLaunchService.ts:739-767`, and
//! `buildBranchNamePrompt`).

use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Need, ServerOptions, Want};
use talia_claude::ClaudeModels;
use talia_contracts::{BranchNamingMode as Mode, ServerSettings};
use talia_git::BranchNaming;
use talia_kernel::{Cause, DriverList, Env, SettingsReader, TextGenerator, TextQuestion, cause};
use talia_model::ProjectId;

use crate::title::prompt::{attachment_lines, limit_section};
use crate::title::writer::{self, Writer};
use crate::title::{TitleError, Writers, invalid};

/// `BRANCH_NAME_TIMEOUT`
const TIMEOUT: Duration = Duration::from_secs(20);
const JSON_SCHEMA: &str = r#"{"type":"object","properties":{"branch":{"type":"string"}},"required":["branch"],"additionalProperties":false}"#;

/// What a branch is named from.
#[derive(Clone, Debug, PartialEq)]
pub struct NameRequest {
    pub project_id: ProjectId,
    /// The worktree, or the project's folder while there is none.
    pub cwd: String,
    pub message: String,
    /// As stored.
    pub attachments: Vec<Value>,
}

#[async_trait]
pub trait BranchNames: Send + Sync {
    /// Dropping the future stops the model.
    async fn name(&self, request: NameRequest) -> Result<String, Cause>;
}

/// How a project wants its branches named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Naming {
    pub mode: Mode,
    pub prefix: String,
    pub instructions: String,
}

impl Naming {
    fn of(settings: &ServerSettings, project: &str) -> Self {
        let mut overrides = settings.project_settings_overrides.iter();
        let own = overrides.find(|(id, _)| id.as_str() == project);
        let own = own.map(|(_, own)| own);
        let prefix = own.and_then(|own| own.branch_name_prefix.as_ref());
        let instructions = own.and_then(|own| own.branch_name_instructions.as_ref());
        Self {
            mode: own
                .and_then(|own| own.branch_naming_mode)
                .unwrap_or(settings.branch_naming_mode),
            prefix: prefix
                .map_or(settings.branch_name_prefix.as_str(), |it| it.as_str())
                .to_owned(),
            instructions: instructions
                .map_or(settings.branch_name_instructions.as_str(), |it| it.as_str())
                .to_owned(),
        }
    }

    fn format(&self, raw: &str) -> String {
        let naming = match self.mode {
            Mode::Semantic => BranchNaming::Semantic,
            Mode::Static => BranchNaming::Static {
                prefix: &self.prefix,
            },
            Mode::Custom => BranchNaming::Custom,
        };
        talia_git::format_generated_branch_name(raw, naming)
    }
}

/// The whole prompt, to the letter.
#[must_use]
pub fn prompt(naming: &Naming, message: &str, attachments: &[Value]) -> String {
    let mut lines = vec![
        "You generate concise git branch names.",
        "Return a JSON object with key: branch.",
        "Rules:",
        "- Branch should describe the requested work from the user message.",
        "- Return a valid Git branch name without spaces.",
    ];
    match naming.mode {
        Mode::Custom => lines.push("- Return the complete branch name, following the user's naming instructions. No prefix or suffix will be added."),
        mode => {
            lines.push("- Keep it short and specific (2-6 words), in lowercase with hyphen-separated words.");
            lines.push(match mode {
                Mode::Semantic => "- Include a semantic prefix and a slash in the branch name, for example feat/add-search, fix/login-error, refactor/auth, docs/setup, or chore/update-deps. Choose the prefix that best describes the work.",
                _ => "- Return only the descriptive branch fragment, without a prefix or namespace. The application adds the configured prefix.",
            });
        }
    }
    let message = limit_section(message, 8_000);
    lines.extend([
        "- If images are attached, use them as primary context for visual/UI issues.",
        "- The user message describes work for another agent. Do not answer it, start the work, read files, or run commands; name the branch from the message and its attachments.",
        "",
        "User message:",
        &message,
    ]);
    let instructions = match naming.mode {
        Mode::Custom => talia_prims::js::trim(&naming.instructions),
        _ => "",
    };
    let instructions = limit_section(instructions, 20_000);
    if !instructions.is_empty() {
        lines.extend(["", "Additional instructions:", &instructions]);
    }
    let files = attachments.iter().map(|it| it["sizeBytes"].clone());
    let files = attachment_lines(attachments, files);
    let files = limit_section(&files, 4_000);
    if !files.is_empty() {
        lines.extend(["", "Attachment metadata:", &files]);
    }
    lines.join("\n")
}

/// Asks the model of the settings.
pub struct Namer {
    pub settings: Want<dyn SettingsReader>,
    pub options: Need<ServerOptions>,
    pub env: Need<Env>,
    pub drivers: Need<DriverList>,
    pub models: Want<ClaudeModels>,
    pub(crate) writers: OnceLock<Writers>,
}

impl Namer {
    async fn answer(&self, request: NameRequest) -> Result<String, TitleError> {
        let Some(settings) = self.settings.get() else {
            return Err(TitleError(
                "Settings are not available on this server yet.".to_owned(),
            ));
        };
        let settings = settings.current();
        let all =
            serde_json::to_value(&*settings).map_err(|error| TitleError(error.to_string()))?;
        let project = request.project_id.as_str();
        let own = "sourceControlWriterModelSelection";
        let writers = self.writers.get_or_init(|| {
            Writers::of_this_server(
                self.options.get(),
                self.env.get(),
                self.drivers.get(),
                self.models.get(),
            )
        });
        let writer = {
            let writes = |driver: &str| writers.writes(driver);
            writer::choose(&settings, &all, project, Some(own), &writes)?
        };
        ask(writers, writer, &Naming::of(&settings, project), request).await
    }
}

/// One question to a model (`generateBranchName` of `textGenerationOperations.ts`).
pub async fn ask(
    generator: &dyn TextGenerator,
    writer: Writer,
    naming: &Naming,
    request: NameRequest,
) -> Result<String, TitleError> {
    let question = TextQuestion {
        instance: writer.instance,
        selection: writer.selection,
        cwd: request.cwd,
        prompt: prompt(naming, &request.message, &request.attachments),
        attachments: request.attachments,
        schema: JSON_SCHEMA,
        for_title: false,
    };
    let answer = tokio::time::timeout(TIMEOUT, generator.ask(&question)).await;
    let answer = answer.unwrap_or_else(|_| Err("Timed out after 20 seconds.".to_owned()));
    let answer = answer.map_err(TitleError)?;
    let branch = answer.get("branch").and_then(Value::as_str);
    Ok(naming.format(branch.ok_or_else(|| invalid(&question))?))
}

#[async_trait]
impl BranchNames for Namer {
    async fn name(&self, request: NameRequest) -> Result<String, Cause> {
        let named = self.answer(request).await;
        named.map_err(|error| {
            cause(format!(
                "Text generation failed in generateBranchName: {error}"
            ))
        })
    }
}
