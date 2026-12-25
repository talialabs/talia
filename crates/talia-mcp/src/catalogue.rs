//! The definitions of every tool upstream has, as agents are shown them:
//! `data/tools.json`, which `tests/upstream/record.sh` writes.

use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value};

/// When a tool is listed: the predicate of `McpInvocationContext.ts` it is
/// registered with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ListedTo {
    Everyone,
    HiddenFromSubagents,
    HiddenFromOutsideClients,
    HiddenWithoutBackgroundWait,
    HiddenFromThreads,
    LinkedCallersOnly,
    HiddenWhileLinksOff,
    HiddenWhileThreadGroupsOff,
    HiddenWhileFeedbackOff,
    HiddenWithoutForge,
}

/// One tool's definition.
pub struct Definition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub(crate) output_schema: Option<Value>,
    pub listed_to: ListedTo,
    /// Text arguments that may not be blank, as in `["fields"][]["name"]`. The
    /// schema does not say so.
    pub(crate) non_blank: Vec<String>,
    /// Optional arguments that may not be `null`.
    pub(crate) not_null: Vec<String>,
    /// The MCP `Tool` as 2026-07-28 lists it.
    pub(crate) json: String,
    /// The same without an output schema that is not an object, which
    /// 2025-06-18 does not allow.
    pub(crate) json_2025: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    listed_to: ListedTo,
    #[serde(default)]
    non_blank: Vec<String>,
    #[serde(default)]
    not_null: Vec<String>,
    tool: Map<String, Value>,
}

impl From<Entry> for Definition {
    fn from(entry: Entry) -> Self {
        let Entry {
            listed_to,
            non_blank,
            not_null,
            tool,
        } = entry;
        let text = |key: &str| {
            let value = tool.get(key).and_then(Value::as_str);
            value.unwrap_or_default().to_owned()
        };
        let mut older = tool.clone();
        if older
            .get("outputSchema")
            .is_some_and(|schema| schema["type"] != "object")
        {
            older.shift_remove("outputSchema");
        }
        Self {
            name: text("name"),
            description: text("description"),
            input_schema: tool.get("inputSchema").cloned().unwrap_or_default(),
            output_schema: tool.get("outputSchema").cloned(),
            listed_to,
            non_blank,
            not_null,
            json_2025: talia_json::stringify(&Value::Object(older)),
            json: talia_json::stringify(&Value::Object(tool)),
        }
    }
}

fn read(file: &str) -> Vec<Definition> {
    let entries: Vec<Entry> = serde_json::from_str(file).expect("the file is generated");
    entries.into_iter().map(Definition::from).collect()
}

/// The tools upstream does not have. Each stays unavailable, and so unlisted,
/// until a person switches it on or, for the import, the other app is on this
/// computer: until then the lists are upstream's.
pub static OWN: LazyLock<Vec<Definition>> =
    LazyLock::new(|| read(include_str!("../data/talia-tools.json")));

/// Upstream's, in the order they are listed.
pub static DEFINITIONS: LazyLock<Vec<Definition>> = LazyLock::new(|| {
    let mut all = read(include_str!("../data/tools.json"));
    // Recorded apart, with the flag that brings them: upstream lists them here.
    let after = all.iter().position(|it| it.name == "t3_theme_set");
    let at = after.map_or(all.len(), |at| at + 1);
    all.splice(at..at, read(include_str!("../data/widget-tools.json")));
    all
});
