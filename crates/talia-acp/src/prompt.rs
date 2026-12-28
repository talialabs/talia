//! The user's message as an agent gets it. The protocol has no place for
//! instructions, so they go into the prompts (`resolvePromptParts`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_agent_names as names;
use talia_claude::instructions::workspace_instructions;
use talia_claude::mcp::offered;
use talia_claude::prompt::{attachment_path, sniff_image};
use talia_contracts::ChatAttachment;
use talia_provider::{AppContext, McpCapability, McpSession, RuntimePolicy};

use crate::js::regex;

#[derive(serde::Deserialize)]
struct Texts {
    default: String,
    plan: String,
    browser: String,
    device: String,
    orchestration: String,
    proxy: String,
    fallback: String,
    linking: String,
    feedback: std::collections::BTreeMap<String, String>,
}

static TEXTS: LazyLock<Texts> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/instructions.json"))
        .expect("the embedded texts are generated and tested")
});

/// What the instructions of a session depend on (`T3AcpInstructionState`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Instructions {
    pub plan: bool,
    pub mcp: bool,
    pub device: bool,
    pub browser: bool,
    /// The server lists only some of its tools and finds the others on demand.
    pub proxy: bool,
    pub missing: BTreeSet<&'static str>,
}

impl Instructions {
    #[must_use]
    pub fn of(plan: bool, session: Option<&McpSession>, proxy: bool) -> Self {
        let has =
            |capability| session.is_some_and(|session| session.capabilities.contains(&capability));
        Self {
            plan,
            mcp: session.is_some(),
            device: has(McpCapability::Device),
            browser: has(McpCapability::Preview),
            proxy,
            missing: session
                .map(|it| it.missing_tools.clone())
                .unwrap_or_default(),
        }
    }

    /// `t3AcpPromptWithInstructions`
    #[must_use]
    pub fn wrap(&self, prompt: &str) -> String {
        let texts = &*TEXTS;
        let mut parts = vec![
            if self.plan {
                &texts.plan
            } else {
                &texts.default
            }
            .clone(),
        ];
        if self.mcp {
            parts.push(names::WHOSE_TOOLS.to_owned());
            parts.push(names::ASK_ANY.to_owned());
            let mut add = |text: &str| {
                let text = offered(text, &self.missing);
                if !text.is_empty() {
                    parts.push(text.into_owned());
                }
            };
            if self.browser {
                add(&texts.browser);
            }
            if self.device {
                add(&texts.device);
            }
            add(&texts.orchestration);
            if self.proxy {
                parts.push(texts.proxy.clone());
            }
            parts.push(texts.fallback.clone());
        }
        let parts = parts.join("\n\n");
        let parts = names::text(&parts);
        format!(
            "<talia_instructions>\n{parts}\n</talia_instructions>\n\n<user_request>\n{prompt}\n</user_request>"
        )
    }
}

/// What `buildRuntimeInstructions` takes.
#[derive(Debug, Clone, Copy)]
pub struct Harness<'a> {
    pub name: &'a str,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    /// `off`, `on-request` or `auto`.
    pub feedback: &'a str,
    pub linking: bool,
    pub policy: Option<&'a RuntimePolicy>,
}

#[must_use]
pub fn runtime_instructions(harness: Harness<'_>) -> String {
    let one_line = |text: &str| {
        let words = text.split(talia_prims::js::is_js_whitespace);
        words
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let named = |text: &str| {
        !text.is_empty() && !["auto", "default"].contains(&text.to_ascii_lowercase().as_str())
    };
    let model = one_line(harness.model);
    let effort = one_line(harness.effort.unwrap_or(""));
    let model = if named(&model) {
        format!(", as {model}")
    } else {
        String::new()
    };
    let effort = if named(&effort) {
        format!(" with {effort} reasoning effort")
    } else {
        String::new()
    };
    let mut text = format!(
        "<runtime_info>In case you're asked: you are running in talia through the {} harness{model}{effort}. No need to mention this otherwise. You can embed images, video, and audio using Markdown image syntax with absolute file paths. Link every other file you cite or produce by its absolute path, as in [http.ts:42](/abs/path/http.ts:42), so the user can open it in talia's files viewer.</runtime_info>",
        one_line(harness.name)
    );
    if harness.linking {
        text.push_str("\n\n");
        text.push_str(linking_instructions());
    }
    if let Some(line) = TEXTS
        .feedback
        .get(harness.feedback)
        .filter(|line| !line.is_empty())
    {
        text.push('\n');
        text.push_str(&names::text(line));
    }
    if let Some(policy) = harness.policy
        && let Some(workspace) = &policy.workspace
        && !workspace.folders.is_empty()
    {
        text.push_str("\n\n");
        text.push_str(&workspace_instructions(policy.cwd.as_deref(), workspace));
    }
    text
}

/// The linking instructions alone, for an agent that takes them as part of its
/// system prompt.
#[must_use]
pub fn linking_instructions() -> &'static str {
    static LINKING: LazyLock<String> = LazyLock::new(|| names::text(&TEXTS.linking).into_owned());
    &LINKING
}

/// `formatAcpAppContextEntry`
#[must_use]
pub fn note(entry: &AppContext) -> String {
    let updated = entry.updated_at.as_ref();
    let updated = updated
        .map(|at| format!(" updated_at=\"{at}\""))
        .unwrap_or_default();
    let AppContext { key, text, .. } = entry;
    format!("<external_{key}{updated}>{text}</external_{key}>")
}

regex!(
    ENVELOPE,
    r"^<(?:t3_code(?:_orchestration)?|talia)_instructions>(?s:.*?)</(?:t3_code(?:_orchestration)?|talia)_instructions>\s*<user_request>(?:\r?\n((?s:.*))\r?\n|((?s:.*)))</user_request>\s*(?:$|<runtime_info>)"
);

/// How the last block of a prompt begins, now and in older threads.
const RUNTIME_INFO: [&str; 2] = [
    "<runtime_info>In case you're asked: you are running in talia",
    "<runtime_info>In case you're asked: you are running in T3 Code",
];

/// The user's own words in a prompt the agent repeats
/// (`stripT3PromptInstructions`).
#[must_use]
pub fn strip_instructions(text: &str) -> &str {
    if let Some(found) = ENVELOPE.captures(text) {
        return found
            .get(1)
            .or(found.get(2))
            .map_or(text, |own| own.as_str());
    }
    let start = RUNTIME_INFO.iter().filter_map(|info| text.rfind(info));
    match start.max() {
        Some(start) => {
            let own = &text[..start];
            own.strip_suffix('\n')
                .map_or(own, |own| own.strip_suffix('\r').unwrap_or(own))
        }
        None => text,
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum FileError {
    #[error("Invalid attachment id '{0}'")]
    Id(String),
    #[error("Failed to read attachment '{id}'")]
    Unreadable { id: String, reason: String },
}

/// The images among the attachments (`imageAttachmentBlocks`). Reads files, so
/// it belongs on a blocking thread.
pub fn images(items: &[ChatAttachment], dir: &Path) -> Result<Vec<Value>, FileError> {
    let mut blocks = Vec::new();
    for item in items {
        let ChatAttachment::ChatImageAttachment(image) = item else {
            continue;
        };
        let mime = image.mime_type.as_str();
        if !matches!(
            mime,
            "image/gif" | "image/jpeg" | "image/png" | "image/webp"
        ) {
            continue;
        }
        let id = image.id.as_str().to_owned();
        let Some(path) = attachment_path(item, dir) else {
            return Err(FileError::Id(id));
        };
        let bytes = std::fs::read(path).map_err(|error| FileError::Unreadable {
            id,
            reason: error.to_string(),
        })?;
        let mime = sniff_image(&bytes).unwrap_or(mime);
        blocks.push(json!({"type": "image", "data": STANDARD.encode(bytes), "mimeType": mime}));
    }
    Ok(blocks)
}

/// The attachments with the files they name.
#[must_use]
pub fn files(items: &[ChatAttachment], dir: &Path) -> Vec<(ChatAttachment, PathBuf)> {
    let files = items
        .iter()
        .filter_map(|item| Some((item.clone(), attachment_path(item, dir)?)));
    files.collect()
}
