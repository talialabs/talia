//! Skills: which ones Claude has in a folder (`ClaudeSkills.ts`), and what a
//! message that names one with `$name` becomes (`ClaudeSkillDispatch.ts`).

mod discover;
pub(crate) mod frontmatter;
mod mention;
mod plugins;

use std::collections::HashMap;

use serde::Serialize;

pub use frontmatter::quote_colons;
pub use mention::{Dispatch, has_mention, mentioned, plan, with_dollar_signs, with_slashes};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    User,
    Project,
}

/// `ServerProviderSkill`, as far as Claude fills it in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub name: String,
    pub path: String,
    pub enabled: bool,
    pub scope: Scope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Only a person may start it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub user_invocation_only: bool,
    /// Whether a person may start it; written only when not.
    #[serde(skip_serializing_if = "Clone::clone")]
    pub user_invocable: bool,
}

/// The skills a message can name.
pub type Skills = HashMap<String, Skill>;

/// `userInvocableSkills`.
pub fn invocable(skills: Vec<Skill>) -> Skills {
    skills
        .into_iter()
        .filter(|skill| skill.enabled && skill.user_invocable)
        .map(|skill| (skill.name.clone(), skill))
        .collect()
}
