//! The definitions of every tool upstream has, as agents are shown them:
//! `data/tools.json`, which `tests/upstream/record.sh` writes.

use std::collections::HashMap;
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

/// What a caller is shown of a tool.
pub(crate) struct View {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    /// The MCP `Tool` as 2026-07-28 lists it.
    pub json: String,
    /// The same without an output schema that is not an object, which
    /// 2025-06-18 does not allow.
    pub json_2025: String,
}

impl View {
    fn new(tool: Map<String, Value>) -> Self {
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
            json_2025: talia_json::stringify(&Value::Object(older)),
            json: talia_json::stringify(&Value::Object(tool)),
        }
    }
}

/// One tool's definition.
pub struct Definition {
    /// Upstream's name, which the server knows the tool by.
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
    /// The arguments that are talia's own: upstream's schema does not know them.
    pub(crate) added: Vec<String>,
    /// As linked environments, command lines and clients from outside a thread
    /// know it: in upstream's words.
    pub(crate) upstreams: View,
    /// As the agent of a thread here is shown it.
    pub(crate) talias: View,
}

impl Definition {
    pub(crate) fn view(&self, talias: bool) -> &View {
        match talias {
            true => &self.talias,
            false => &self.upstreams,
        }
    }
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
    /// The arguments of talia's own among those the tool shows.
    #[serde(skip)]
    added: Vec<String>,
    /// Written for talia: its words are right already, and `T3 Code` in them is
    /// the other app.
    #[serde(skip)]
    talias: bool,
}

impl From<Entry> for Definition {
    fn from(entry: Entry) -> Self {
        let Entry {
            listed_to,
            non_blank,
            not_null,
            tool,
            added,
            talias,
        } = entry;
        let mut shown = tool.clone();
        if talias {
            if let Some(Value::String(name)) = shown.get_mut("name") {
                *name = talia_agent_names::shown(name).to_owned();
            }
        } else {
            shown.values_mut().for_each(talia_agent_names::texts);
        }
        let output_schema = tool.get("outputSchema").cloned();
        let upstreams = View::new(tool);
        Self {
            name: upstreams.name.clone(),
            description: upstreams.description.clone(),
            input_schema: upstreams.input_schema.clone(),
            output_schema,
            listed_to,
            non_blank,
            not_null,
            added,
            upstreams,
            talias: View::new(shown),
        }
    }
}

fn read(file: &str) -> Vec<Definition> {
    let entries: Vec<Entry> = serde_json::from_str(file).expect("the file is generated");
    entries.into_iter().map(Definition::from).collect()
}

/// What talia adds to a tool of upstream's: a sentence behind its description,
/// and optional arguments, which upstream's own schema is not asked about.
#[derive(Deserialize)]
struct Addition {
    description: String,
    properties: Map<String, Value>,
}

/// Upstream's tools with talia's additions. The generated file stays upstream's.
fn read_with_additions(file: &str, additions: &str) -> Vec<Definition> {
    let mut entries: Vec<Entry> = serde_json::from_str(file).expect("the file is generated");
    let additions: HashMap<String, Addition> =
        serde_json::from_str(additions).expect("the file is tested");
    for (name, addition) in additions {
        let entry = { entries.iter_mut() }
            .find(|entry| entry.tool.get("name").and_then(Value::as_str) == Some(&name))
            .expect("a tool of upstream's");
        entry.added = addition.properties.keys().cloned().collect();
        let tool = &mut entry.tool;
        if let Some(Value::String(description)) = tool.get_mut("description") {
            description.push(' ');
            description.push_str(&addition.description);
        }
        let properties = { tool.get_mut("inputSchema") }
            .and_then(|schema| schema.get_mut("properties"))
            .and_then(Value::as_object_mut);
        if let Some(properties) = properties {
            properties.extend(addition.properties);
        }
    }
    entries.into_iter().map(Definition::from).collect()
}

/// talia's own tools, listed after upstream's. `talia_report` is there until a
/// person switches it off, `talia_import` where the other app is on this
/// computer; without both the lists are upstream's.
pub static OWN: LazyLock<Vec<Definition>> = LazyLock::new(|| {
    let mut entries: Vec<Entry> =
        serde_json::from_str(include_str!("../data/talia-tools.json")).expect("the file is tested");
    entries.iter_mut().for_each(|entry| entry.talias = true);
    entries.into_iter().map(Definition::from).collect()
});

/// Upstream's, in the order they are listed, with what `data/tool-additions.json`
/// adds to them.
pub static DEFINITIONS: LazyLock<Vec<Definition>> = LazyLock::new(|| {
    let mut all = read_with_additions(
        include_str!("../data/tools.json"),
        include_str!("../data/tool-additions.json"),
    );
    // Recorded apart, with the flag that brings them: upstream lists them here.
    let after = all.iter().position(|it| it.name == "t3_theme_set");
    let at = after.map_or(all.len(), |at| at + 1);
    all.splice(at..at, read(include_str!("../data/widget-tools.json")));
    all
});

#[cfg(test)]
mod tests {
    use super::*;

    /// talia's own tools may name the other app: they read from it.
    #[test]
    fn an_agent_is_shown_no_old_name() {
        for tool in DEFINITIONS.iter() {
            let shown = &tool.talias.json;
            assert_eq!(talia_agent_names::old_name(shown), None, "{shown}");
        }
        for tool in OWN.iter() {
            assert!(!tool.talias.json.contains("t3-code"), "{}", tool.name);
        }
    }
}
