//! What a repository offers for a new issue (`gitHubIssueTemplates.ts`):
//! its Markdown templates, and its forms flattened to one body each.

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_prims::js::trim;
use yaml_rust2::{Yaml, YamlLoader};

use super::replies::{LabelName, Login, Nodes, all};
use crate::tracker::TrackerError;

#[derive(Deserialize)]
pub(super) struct TemplatesData {
    pub repository: Option<Repository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Repository {
    pub template_directory: Option<Directory>,
    pub issue_templates: Option<Vec<Template>>,
}

#[derive(Deserialize)]
pub(super) struct Directory {
    #[serde(rename = "__typename")]
    pub kind: String,
    #[serde(default)]
    pub entries: Option<Vec<Entry>>,
}

#[derive(Deserialize)]
pub(super) struct Entry {
    pub name: String,
    pub object: Option<Object>,
}

#[derive(Deserialize)]
pub(super) struct Object {
    #[serde(rename = "__typename")]
    pub kind: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, rename = "isTruncated")]
    pub is_truncated: bool,
}

#[derive(Deserialize)]
pub(super) struct Template {
    pub filename: String,
    pub name: String,
    pub about: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub labels: Option<Nodes<LabelName>>,
    pub assignees: Nodes<Login>,
}

fn failed(detail: &str) -> TrackerError {
    TrackerError::failed(detail)
}

/// `{templates, blankIssuesEnabled}`.
pub(super) fn read(repository: Repository) -> Result<Value, TrackerError> {
    let mut templates: IndexMap<String, Value> = IndexMap::new();
    for template in repository.issue_templates.into_iter().flatten() {
        if trim(&template.filename).is_empty() {
            continue;
        }
        let labels: Vec<String> = all(template.labels).into_iter().map(|l| l.name).collect();
        let assignees: Vec<String> = template
            .assignees
            .into_vec()
            .into_iter()
            .map(|a| a.login)
            .collect();
        let key = template.filename.rsplit('/').next().unwrap_or_default();
        templates.insert(
            key.to_owned(),
            json!({
                "key": template.filename,
                "name": template.name,
                "about": template.about.unwrap_or_default(),
                "title": template.title.unwrap_or_default(),
                "body": template.body.unwrap_or_default(),
                "labels": labels,
                "assignees": assignees,
            }),
        );
    }
    let mut blank = true;
    let entries = repository
        .template_directory
        .filter(|directory| directory.kind == "Tree")
        .and_then(|directory| directory.entries)
        .unwrap_or_default();
    for entry in entries {
        let name = entry.name.to_ascii_lowercase();
        if !(name.ends_with(".yml") || name.ends_with(".yaml")) {
            continue;
        }
        let text = entry
            .object
            .filter(|blob| blob.kind == "Blob" && !blob.is_truncated)
            .and_then(|blob| blob.text)
            .ok_or_else(|| failed("GitHub returned incomplete issue template contents."))?;
        if name == "config.yml" || name == "config.yaml" {
            blank = document(&text)
                .and_then(|document| config(&document))
                .ok_or_else(|| {
                    failed("The repository has an unreadable issue template or configuration.")
                })?;
        } else if let Some(form) = document(&text).and_then(|d| form(&d, &entry.name)) {
            templates.insert(entry.name, form);
        }
    }
    let templates: Vec<Value> = templates.into_values().collect();
    Ok(json!({ "templates": templates, "blankIssuesEnabled": blank }))
}

/// The one document of a YAML file; `Null` for an empty one. One that nests or
/// repeats without end counts as unreadable: a form is left out then, and a
/// `config.yml` fails the whole list, as upstream does with a broken one.
fn document(text: &str) -> Option<Yaml> {
    if !talia_yaml::is_bounded(text) {
        return None;
    }
    let mut documents = YamlLoader::load_from_str(text).ok()?;
    match documents.len() {
        0 => Some(Yaml::Null),
        1 => documents.pop(),
        _ => None,
    }
}

/// A key of a mapping; one without a value counts as absent.
fn key<'a>(mapping: &'a Yaml, name: &str) -> Option<&'a Yaml> {
    let value = mapping.as_hash()?.get(&Yaml::String(name.to_owned()))?;
    (!value.is_null()).then_some(value)
}

/// An optional field: absent is fine, and one that `read` refuses is not.
fn optional<'a, T>(
    mapping: &'a Yaml,
    name: &str,
    read: impl Fn(&'a Yaml) -> Option<T>,
) -> Option<Option<T>> {
    match key(mapping, name) {
        None => Some(None),
        Some(value) => read(value).map(Some),
    }
}

fn string(value: &Yaml) -> Option<String> {
    value.as_str().map(str::to_owned)
}

/// Text, a number or a truth, as JavaScript writes it.
fn scalar(value: &Yaml) -> Option<String> {
    match value {
        Yaml::String(text) => Some(text.clone()),
        Yaml::Integer(number) => Some(number.to_string()),
        Yaml::Boolean(truth) => Some(truth.to_string()),
        Yaml::Real(written) => {
            let number: f64 = written.parse().ok()?;
            number
                .is_finite()
                .then(|| talia_json::number_to_string(number))
        }
        _ => None,
    }
}

fn config(document: &Yaml) -> Option<bool> {
    if document.is_null() {
        return Some(true);
    }
    document.as_hash()?;
    let enabled = optional(document, "blank_issues_enabled", Yaml::as_bool)?;
    Some(enabled.unwrap_or(true))
}

/// `labels` and `assignees`: one comma-separated scalar, or a list.
fn names(value: &Yaml) -> Option<Vec<String>> {
    let names: Vec<String> = match value.as_vec() {
        Some(list) => list.iter().map(scalar).collect::<Option<_>>()?,
        None => scalar(value)?.split(',').map(str::to_owned).collect(),
    };
    Some(
        names
            .iter()
            .map(|name| trim(name))
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

fn form(document: &Yaml, filename: &str) -> Option<Value> {
    document.as_hash()?;
    let name = key(document, "name").and_then(Yaml::as_str)?;
    let name = Some(trim(name)).filter(|name| !name.is_empty())?;
    let about = key(document, "description").and_then(Yaml::as_str)?;
    let title = optional(document, "title", string)?.unwrap_or_default();
    let labels = optional(document, "labels", names)?.unwrap_or_default();
    let assignees = optional(document, "assignees", names)?.unwrap_or_default();
    let fields = key(document, "body").and_then(Yaml::as_vec)?;
    let fields: Vec<String> = fields.iter().map(field).collect::<Option<_>>()?;
    let body = fields
        .into_iter()
        .filter(|markdown| !markdown.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(json!({
        "key": filename,
        "name": name,
        "about": about,
        "title": title,
        "body": body,
        "labels": labels,
        "assignees": assignees,
    }))
}

struct Choice {
    label: String,
    required: bool,
}

fn choice(value: &Yaml) -> Option<Choice> {
    if value.as_hash().is_some() {
        let label = key(value, "label").and_then(scalar)?;
        let required = optional(value, "required", Yaml::as_bool)?;
        return Some(Choice {
            label,
            required: required.unwrap_or_default(),
        });
    }
    scalar(value).map(|label| Choice {
        label,
        required: false,
    })
}

/// `default`: one index or a list of them.
fn indices(value: &Yaml) -> Option<Vec<i64>> {
    match value.as_vec() {
        Some(list) => list.iter().map(Yaml::as_i64).collect(),
        None => value.as_i64().map(|index| vec![index]),
    }
}

/// One field of a form as Markdown (`fieldMarkdown`).
fn field(field: &Yaml) -> Option<String> {
    field.as_hash()?;
    let kind = key(field, "type").and_then(Yaml::as_str)?;
    let id = optional(field, "id", string)?;
    let empty = Yaml::Hash(Default::default());
    let mapping = |value: &Yaml| value.as_hash().map(|_| ());
    optional(field, "attributes", mapping)?;
    optional(field, "validations", mapping)?;
    let attributes = key(field, "attributes").unwrap_or(&empty);
    let validations = key(field, "validations").unwrap_or(&empty);

    let label = optional(attributes, "label", string)?;
    let description = optional(attributes, "description", string)?;
    let value = optional(attributes, "value", scalar)?;
    let placeholder = optional(attributes, "placeholder", scalar)?;
    let render = optional(attributes, "render", string)?;
    let multiple = optional(attributes, "multiple", Yaml::as_bool)?;
    let defaults = optional(attributes, "default", indices)?.unwrap_or_default();
    let choices =
        |value: &Yaml| -> Option<Vec<Choice>> { value.as_vec()?.iter().map(choice).collect() };
    let choices = optional(attributes, "options", choices)?.unwrap_or_default();
    let required = optional(validations, "required", Yaml::as_bool)?;
    let accept = optional(validations, "accept", string)?;

    if kind == "markdown" {
        return Some(value.unwrap_or_default());
    }
    let filled = |text: Option<String>| text.filter(|text| !text.is_empty());
    let heading = label.or(id).unwrap_or_else(|| kind.to_owned());
    let mut sections = vec![format!("### {heading}")];
    sections.extend(filled(description));
    if required == Some(true) {
        sections.push("Required.".to_owned());
    }
    if let Some(placeholder) = filled(placeholder) {
        let quoted = trim(&placeholder).replace('\n', "\n> ");
        sections.push(format!("Example:\n> {quoted}"));
    }
    if let Some(render) = filled(render) {
        sections.push(format!("Format: {render}"));
    }
    if let Some(accept) = filled(accept) {
        sections.push(format!("Accepted files: {accept}"));
    }
    if kind == "checkboxes" {
        let lines = choices.iter().map(|choice| {
            let required = if choice.required { " (required)" } else { "" };
            format!("- [ ] {}{required}", choice.label)
        });
        sections.push(lines.collect::<Vec<_>>().join("\n"));
    } else if kind == "dropdown" {
        let ask = if multiple == Some(true) {
            "Choose one or more:"
        } else {
            "Choose one:"
        };
        sections.push(ask.to_owned());
        let lines = choices.iter().enumerate().map(|(index, choice)| {
            let chosen = defaults.iter().any(|d| usize::try_from(*d) == Ok(index));
            let default = if chosen { " (default)" } else { "" };
            format!("- {}{default}", choice.label)
        });
        sections.push(lines.collect::<Vec<_>>().join("\n"));
    }
    sections.extend(filled(value));
    sections.retain(|section| !section.is_empty());
    Some(sections.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It is left out as one that is not YAML; the others are still offered.
    #[test]
    fn a_template_with_lists_nested_without_end_is_left_out() {
        let form = |more: &str| {
            format!("name: Lamp\ndescription: It is dark\nbody: []\nlist:\n  {more}a\n")
        };
        let entry = |name: &str, text: String| {
            json!({
                "name": name,
                "object": { "__typename": "Blob", "isTruncated": false, "text": text },
            })
        };
        let repository = json!({
            "templateDirectory": {
                "__typename": "Tree",
                "entries": [
                    entry("deep.yml", form(&"- ".repeat(100_000))),
                    entry("flat.yml", form("- ")),
                ],
            },
        });
        let read = read(serde_json::from_value(repository).unwrap()).unwrap();
        let keys: Vec<_> = { read["templates"].as_array().unwrap().iter() }
            .map(|template| template["key"].clone())
            .collect();
        assert_eq!(keys, ["flat.yml"]);
    }
}
