//! What a model is asked to write for source control, and what is kept of its
//! answer (`textGenerationPrompts.ts`, `textGenerationOperations.ts`, the
//! writing style of `GitManager.ts`).

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde_json::Value;
use talia_git::{GitDriver, Invoke, sanitize_feature_branch_name};
use talia_kernel::{ModelQuestion, SourceControlModel};
use talia_prims::js;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::words::Message;

const COMMIT: &str = r#"{"type":"object","properties":{"subject":{"type":"string"},"body":{"type":"string"}},"required":["subject","body"],"additionalProperties":false}"#;
const COMMIT_AND_BRANCH: &str = r#"{"type":"object","properties":{"subject":{"type":"string"},"body":{"type":"string"},"branch":{"type":"string"}},"required":["subject","body","branch"],"additionalProperties":false}"#;

const INVALID: &str = "Claude returned invalid structured output.";
const NO_SUBJECT: &str = "Update project files";
const SUBJECT_UNITS: usize = 72;
const INSTRUCTIONS_BYTES: u64 = 20_000;

const CONVENTIONAL_COMMITS: &str = "Use Conventional Commits when generating commit subjects. Prefer the narrowest accurate type and include a scope only when it is obvious from the diff. Start the description after the colon with a lowercase word, never a proper noun or acronym, because commitlint rejects a capitalized description.";
const REPOSITORY_COMMITS: &str =
    "Follow the repository's established commit message style when examples are available.";

/// `CONVENTIONAL_CAPITALIZED_DESCRIPTION`, without what must not follow.
#[allow(clippy::unwrap_used, reason = "the pattern is a constant")]
static CAPITALIZED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-z]+(?:\([^)\n]*\))?!?: )([A-Z][a-z]*)").unwrap());

/// How the project wants things written (`resolveStylePolicy`).
#[derive(Default)]
struct Style {
    commit: Option<String>,
    conventional: bool,
}

pub(crate) struct Written {
    pub message: Message,
    /// A name for a new branch, when one was asked for.
    pub branch: Option<String>,
}

pub(crate) struct Writing {
    pub model: Arc<dyn SourceControlModel>,
    pub git: GitDriver,
    /// The server's settings as `settings.json` has them.
    pub settings: Value,
    pub cwd: PathBuf,
    pub project_id: Option<String>,
}

impl Writing {
    /// `generateCommitMessage`, cleaned as both layers above the model do.
    pub async fn commit(
        &self,
        branch: Option<&str>,
        summary: &str,
        patch: &str,
        with_branch: bool,
    ) -> Result<Written, String> {
        let style = self.style().await;
        let prompt = commit_prompt(&style, branch, summary, patch, with_branch);
        let schema = if with_branch {
            COMMIT_AND_BRANCH
        } else {
            COMMIT
        };
        let answer = self.ask(prompt, schema).await?;
        let text = |key: &str| answer[key].as_str().ok_or_else(|| INVALID.to_owned());
        let subject = final_subject(&first_subject(text("subject")?), style.conventional);
        let body = js::trim(text("body")?).to_owned();
        let branch = match with_branch {
            true => Some(sanitize_feature_branch_name(text("branch")?)),
            false => None,
        };
        Ok(Written {
            message: Message { subject, body },
            branch,
        })
    }

    async fn ask(&self, prompt: String, schema: &'static str) -> Result<Value, String> {
        let question = ModelQuestion {
            cwd: self.cwd.to_string_lossy().into_owned(),
            project_id: self.project_id.clone(),
            prompt,
            schema,
        };
        self.model.ask(question).await
    }

    fn setting(&self, key: &str) -> &Value {
        let own = self
            .project_id
            .as_deref()
            .map(|id| &self.settings["projectSettingsOverrides"][id][key]);
        own.filter(|value| !value.is_null())
            .unwrap_or(&self.settings[key])
    }

    async fn style(&self) -> Style {
        let setting = self.setting("sourceControlWritingStyle");
        // An old settings file holds the custom instructions alone.
        let (mode, own) = match setting.as_str().map(js::trim) {
            Some("") => ("repo_conventions", ""),
            Some(own) => ("custom", own),
            None => (
                setting["mode"].as_str().unwrap_or("repo_conventions"),
                setting["customInstructions"].as_str().unwrap_or_default(),
            ),
        };
        match mode {
            "conventional_commits" => Style {
                commit: Some(CONVENTIONAL_COMMITS.to_owned()),
                conventional: true,
            },
            "custom" => {
                let own = (!own.is_empty()).then(|| own.to_owned());
                Style {
                    commit: own,
                    conventional: false,
                }
            }
            _ => self.repository_style().await,
        }
    }

    async fn repository_style(&self) -> Style {
        let subjects = self.recent_subjects().await;
        let agents = self.instructions("AGENTS.md").await;
        let claude = self.instructions("CLAUDE.md").await;
        let mut examples = Vec::new();
        if !subjects.is_empty() {
            let subjects = subjects.join("\n");
            examples.push(format!(
                "Recent commit subjects from this repository:\n{subjects}"
            ));
        }
        if !agents.is_empty() {
            examples.push(format!("Local AGENTS.md:\n{agents}"));
        }
        // Often a link to or a copy of `AGENTS.md`.
        if !claude.is_empty() && claude != agents {
            examples.push(format!("Local CLAUDE.md:\n{claude}"));
        }
        let examples = examples.join("\n\n");
        let with = |base: &str| {
            Some(if examples.is_empty() {
                base.to_owned()
            } else {
                format!("{base}\n\n{examples}")
            })
        };
        Style {
            commit: with(REPOSITORY_COMMITS),
            conventional: false,
        }
    }

    async fn recent_subjects(&self) -> Vec<String> {
        let args = [
            "log",
            "-n",
            "20",
            "--no-merges",
            "--no-show-signature",
            "--encoding=UTF-8",
            "--pretty=format:%s",
        ];
        let invoke = Invoke::new("GitManager.readRecentCommitSubjects", &self.cwd, args);
        let Ok(done) = self.git.run(invoke).await else {
            return Vec::new();
        };
        let lines = done.stdout.split('\n').map(js::trim);
        lines
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// A short instruction file at the top of the folder, links resolved and
    /// not leading out of it (`readRepositoryInstructions`).
    async fn instructions(&self, name: &str) -> String {
        let read = async {
            let root = tokio::fs::canonicalize(&self.cwd).await.ok()?;
            let path = tokio::fs::canonicalize(root.join(name)).await.ok()?;
            if path == root || !path.starts_with(&root) {
                return None;
            }
            let info = tokio::fs::metadata(&path).await.ok()?;
            if !info.is_file() || info.len() > INSTRUCTIONS_BYTES {
                return None;
            }
            let bytes = tokio::fs::read(&path).await.ok()?;
            Some(js::trim(&String::from_utf8_lossy(&bytes)).to_owned())
        };
        read.await.unwrap_or_default()
    }
}

/// The longest start of at most `units` UTF-16 units that cuts no character.
fn head(text: &str, units: usize) -> &str {
    let mut used = 0;
    let past = text.char_indices().find(|(_, c)| {
        used += c.len_utf16();
        used > units
    });
    past.map_or(text, |(end, _)| &text[..end])
}

/// `limitSection`, and the longer cut that `GitManager.ts` makes before it.
fn limit(text: &str, units: usize) -> String {
    let kept = head(text, units);
    if kept.len() == text.len() {
        kept.to_owned()
    } else {
        format!("{kept}\n\n[truncated]")
    }
}

/// `policyInstruction`
fn additional(instruction: Option<&str>) -> Vec<String> {
    let trimmed = js::trim(instruction.unwrap_or_default());
    if trimmed.is_empty() {
        return Vec::new();
    }
    let heading = "Additional instructions:".to_owned();
    vec![String::new(), heading, limit(trimmed, 20_000)]
}

/// `buildCommitMessagePrompt`
fn commit_prompt(
    style: &Style,
    branch: Option<&str>,
    summary: &str,
    patch: &str,
    with_branch: bool,
) -> String {
    let keys = if with_branch {
        "Return a JSON object with keys: subject, body, branch."
    } else {
        "Return a JSON object with keys: subject, body."
    };
    let mut lines: Vec<String> = [
        "You write concise git commit messages.",
        keys,
        "Rules:",
        "- subject must be imperative, <= 72 chars, and no trailing period",
        "- body can be empty string or short bullet points",
    ]
    .map(str::to_owned)
    .into();
    if with_branch {
        lines.push("- branch must be a short semantic git branch fragment for this change".into());
    }
    lines.push("- capture the primary user-visible or developer-visible change".into());
    lines.extend(additional(style.commit.as_deref()));
    lines.extend([
        String::new(),
        format!("Branch: {}", branch.unwrap_or("(detached)")),
        String::new(),
        "Staged files:".into(),
        limit(summary, 6_000),
        String::new(),
        "Staged patch:".into(),
        limit(patch, 40_000),
    ]);
    lines.join("\n")
}

/// The first line without its periods.
fn first_line(raw: &str) -> &str {
    let line = js::trim(raw).split('\n').next().unwrap_or_default();
    js::trim(js::trim(line).trim_end_matches('.'))
}

/// `sanitizeCommitSubject`: at most 72 units of whole characters.
fn first_subject(raw: &str) -> String {
    let line = first_line(raw);
    let mut used = 0;
    let kept: String = line
        .graphemes(true)
        .take_while(|cluster| {
            used += js::utf16_len(cluster);
            used <= SUBJECT_UNITS
        })
        .collect();
    let kept = js::trim_end(&kept);
    if kept.is_empty() {
        NO_SUBJECT.to_owned()
    } else {
        kept.to_owned()
    }
}

/// `sanitizeCommitMessage`: what the style adds to the subject.
fn final_subject(subject: &str, conventional: bool) -> String {
    let mut line = first_line(subject).to_owned();
    if conventional
        && let Some(found) = CAPITALIZED.captures(&line)
        && let Some(word) = found.get(2)
        // Part of a longer word, such as `iOS` or `HTTP2`, stays.
        && !line[word.end()..].starts_with(|c: char| c.is_ascii_alphanumeric())
    {
        let lower = word.as_str().to_ascii_lowercase();
        line.replace_range(word.range(), &lower);
    }
    let kept = js::trim_end(head(&line, SUBJECT_UNITS));
    if kept.is_empty() {
        NO_SUBJECT.to_owned()
    } else {
        kept.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{final_subject, first_subject, limit};

    #[test]
    fn subjects() {
        assert_eq!(first_subject("  Add it.. \r\nmore"), "Add it");
        assert_eq!(first_subject(" . "), "Update project files");
        let long = format!("{}👨‍👩‍👧 tail", "a".repeat(70));
        assert_eq!(first_subject(&long), "a".repeat(70));
        assert_eq!(
            final_subject("feat(ui)!: Add it", true),
            "feat(ui)!: add it"
        );
        assert_eq!(final_subject("fix: HTTP2 reset", true), "fix: HTTP2 reset");
        assert_eq!(final_subject("feat: Add it", false), "feat: Add it");
    }

    #[test]
    fn sections() {
        assert_eq!(limit("abc", 3), "abc");
        assert_eq!(limit("ab😀", 3), "ab\n\n[truncated]");
    }
}
