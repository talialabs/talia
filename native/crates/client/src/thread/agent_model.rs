//! The model, the effort and the hover text of a subagent's row (the web app's
//! `SubagentModelLabel` and `SubagentTooltipContent`, with what they call).

use serde_json::Value;

use crate::catalog::{Choice, Model, Provider, Trait};
use crate::thread::agent::{State, plain};
use crate::wire::ModelSelection;

/// The options that set how hard a model thinks, in the order they are looked for.
const EFFORT_IDS: [&str; 8] = [
    "reasoningEffort",
    "effort",
    "reasoning",
    "variant",
    "reasoning_effort",
    "thinking_level",
    "thought_level",
    "thinking",
];

/// The variant choice that sends no variant.
const DEFAULT_VARIANT: &str = "t3:default";

/// Other names a provider's program has for some models.
fn alias(driver: &str, name: &str) -> Option<&'static str> {
    let slug = match (driver, name) {
        ("codex", "gpt-5-codex" | "5.4") => "gpt-5.4",
        ("codex", "5.3" | "gpt-5.3") => "gpt-5.3-codex",
        ("codex", "5.3-spark" | "gpt-5.3-spark") => "gpt-5.3-codex-spark",
        ("cursor", "composer") => "composer-2.5",
        ("cursor", "composer-1.5" | "composer-1") => "composer-1.5",
        ("cursor", "opus-4.6-thinking" | "opus-4.6") => "claude-opus-4-6",
        ("cursor", "sonnet-4.6-thinking" | "sonnet-4.6") => "claude-sonnet-4-6",
        ("cursor", "opus-4.5-thinking" | "opus-4.5") => "claude-opus-4-5",
        _ => return None,
    };
    Some(slug)
}

/// `resolveSelectableModel`: the listed model a name or slug means.
#[must_use]
pub fn resolve<'a>(provider: &'a Provider, value: &str) -> Option<&'a Model> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let lower = value.to_lowercase();
    let same = |one: &str| one.to_lowercase() == lower;
    provider
        .known(value)
        .or_else(|| provider.every().find(|model| same(&model.name)))
        .or_else(|| { provider.every() }.find(|model| model.aliases.iter().any(|one| same(one))))
        .or_else(|| provider.known(alias(&provider.driver, value)?))
}

/// `formatModelSlugName`: a slug nobody lists, as a name where it is of a known make.
#[must_use]
pub fn slug_name(slug: &str) -> String {
    let at = slug.rfind('/').map_or(0, |at| at + 1);
    let (prefix, name) = slug.split_at(at);
    let lower = name.to_ascii_lowercase();
    let digit_after = |start: &str| {
        let rest = lower.strip_prefix(start)?;
        rest.chars().next().filter(char::is_ascii_digit)
    };
    if digit_after("gpt-").is_some() {
        let mut out = format!("{prefix}GPT");
        let mut signs = name[3..].chars().peekable();
        while let Some(sign) = signs.next() {
            out.push(sign);
            if sign == '-' && signs.peek().is_some_and(char::is_ascii_lowercase) {
                out.extend(signs.next().map(|next| next.to_ascii_uppercase()));
            }
        }
        return out;
    }
    let makes = [
        "claude-opus-",
        "claude-sonnet-",
        "claude-haiku-",
        "claude-fable-",
        "gemini-",
        "grok-",
        "composer-",
    ];
    if !makes.iter().any(|make| digit_after(make).is_some()) {
        return slug.to_owned();
    }
    let name = dotted(name);
    let capital = |part: &str| {
        let mut signs = part.chars();
        let first = signs.next().into_iter().flat_map(char::to_uppercase);
        first.chain(signs).collect::<String>()
    };
    let named: Vec<String> = name.split('-').map(capital).collect();
    format!("{prefix}{}", named.join(" "))
}

/// `claude-opus-4-6` with its two version numbers as `4.6`; another name as it is.
fn dotted(name: &str) -> String {
    let parts: Vec<&str> = name.split('-').collect();
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|one| one.is_ascii_digit());
    let version = parts.len() >= 4
        && parts[0].eq_ignore_ascii_case("claude")
        && !parts[1].is_empty()
        && parts[1].bytes().all(|one| one.is_ascii_alphabetic())
        && digits(parts[2])
        // The second number is one or two digits, and a `[` may follow it.
        && { parts[3].split('[').next() }.is_some_and(|minor| digits(minor) && minor.len() <= 2);
    let mut name = name.to_owned();
    if version {
        let hyphen = parts[0].len() + parts[1].len() + parts[2].len() + 2;
        name.replace_range(hyphen..=hyphen, ".");
    }
    name
}

/// What a selection says for one option, `ultracode` as the effort it stands for.
fn stated<'a>(selection: &'a ModelSelection, id: &str, model: Option<&Model>) -> Option<&'a Value> {
    let value = &selection.options.iter().find(|one| one.id == id)?.value;
    let switch =
        |model: &Model| { model.traits.iter() }.any(|one| one.id == "ultracode" && !one.select);
    if id == "effort" && value == "ultracode" && model.is_some_and(switch) {
        static XHIGH: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| "xhigh".into());
        return Some(&XHIGH);
    }
    Some(value)
}

/// `formatModelSelectionEffort`: the effort of a listed model, as its option words it.
fn listed_effort(model: &Model, selection: &ModelSelection) -> Option<String> {
    let selects = || model.traits.iter().filter(|one| one.select);
    let by_role = selects().filter(|one| one.reasoning);
    let by_id = { EFFORT_IDS.iter() }
        .filter_map(|id| selects().find(|one| one.id == *id && !one.reasoning));
    let label = |one: &Trait| -> Option<String> {
        let value = stated(selection, &one.id, Some(model));
        let chosen = match value {
            Some(Value::Bool(_)) => return None,
            Some(Value::String(value)) if !value.is_empty() => Some(value.as_str()),
            None if one.id != "variant" => return None,
            None => { one.choices.iter() }
                .any(|choice| choice.value == DEFAULT_VARIANT)
                .then_some(DEFAULT_VARIANT),
            _ => { one.choices.iter() }
                .find(|choice| choice.is_default)
                .and_then(|choice| choice.value.as_str()),
        };
        let found =
            chosen.and_then(|chosen| { one.choices.iter() }.find(|choice| choice.value == chosen));
        match found {
            Some(choice) => Some(choice.label.clone()),
            None => (one.id == "variant").then(|| "Unknown".to_owned()),
        }
    };
    by_role
        .chain(by_id)
        .filter_map(label)
        .find(|label| !label.is_empty())
}

/// `formatSelectedEffort`: an effort the selection states, under the option's word for it if the
/// model has one.
#[must_use]
pub fn stated_effort(selection: &ModelSelection, model: Option<&Model>) -> Option<String> {
    let traits = model.map_or(&[][..], |model| &model.traits);
    let by_role = { traits.iter() }
        .filter(|one| one.select && one.reasoning)
        .map(|one| one.id.as_str());
    let value = by_role.chain(EFFORT_IDS).find_map(|id| {
        let value = selection.options.iter().find(|one| one.id == id)?;
        let value = value.value.as_str()?;
        (!value.is_empty() && value != DEFAULT_VARIANT).then_some((id, value))
    });
    let (id, value) = value?;
    let choice = { traits.iter() }
        .find(|one| one.id == id && one.select)
        .and_then(|one| one.choices.iter().find(|choice| choice.value == value));
    Some(choice.map_or_else(|| value.to_owned(), |choice| choice.label.clone()))
}

/// `formatSubagentEffort`: the effort beside the model on a row, if the selection is that model's.
#[must_use]
pub fn effort(provider: &Provider, selection: &ModelSelection, slug: &str) -> Option<String> {
    if slug.is_empty() {
        return None;
    }
    let meant = resolve(provider, &selection.model)
        .map_or_else(|| selection.model.trim(), |model| model.slug.as_str());
    if meant != slug {
        return None;
    }
    match provider.known(slug) {
        Some(model) => listed_effort(model, selection),
        None => stated_effort(selection, None),
    }
}

/// The model as a row names it: the lists' short name, or one made of the slug.
#[must_use]
pub fn name(provider: Option<&Provider>, slug: &str) -> String {
    let listed = provider.and_then(|provider| provider.known(slug));
    listed.map_or_else(|| slug_name(slug), |model| model.short.clone())
}

/// The sign of a faster answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Speed {
    Fast,
    Ultrafast,
}

/// `serviceTierSpeed`: providers give a faster tier an id of their own.
pub(crate) fn tier_speed(choice: &Choice) -> Option<Speed> {
    match choice.value.as_str()? {
        "default" => None,
        "ultrafast" => Some(Speed::Ultrafast),
        "fast" | "priority" => Some(Speed::Fast),
        _ if choice.label == "Fast" => Some(Speed::Fast),
        _ if choice.label == "Ultrafast" => Some(Speed::Ultrafast),
        _ => None,
    }
}

/// The speed sign a selection has on a model (the hover card of `SubagentTooltipContent`): the
/// first of its options that says one, in the model's order. Only what the selection states.
#[must_use]
pub fn speed(model: &Model, selection: &ModelSelection) -> Option<Speed> {
    for one in &model.traits {
        let saved = { selection.options.iter() }.find(|option| option.id == one.id);
        let Some(saved) = saved.map(|option| &option.value) else {
            continue;
        };
        if one.id == "fastMode"
            && !one.select
            && let Some(on) = saved.as_bool()
        {
            return on.then_some(Speed::Fast);
        }
        if one.id == "serviceTier"
            && one.select
            && saved.is_string()
            && let Some(choice) = one.choices.iter().find(|choice| choice.value == *saved)
        {
            if let Some(speed) = tier_speed(choice) {
                return Some(speed);
            }
            // The normal tier beside a faster one is a speed too, so nothing after it is asked.
            if saved == "default" && one.choices.iter().any(|one| tier_speed(one).is_some()) {
                return None;
            }
        }
    }
    None
}

/// What the hover card says of the model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hover {
    /// Its name, and the account's where that is needed.
    pub model: String,
    pub speed: Option<Speed>,
    pub effort: Option<String>,
}

/// `resolveSubagentMetadata`, and the speed sign and effort beside it.
#[must_use]
pub fn hover(
    provider: Option<&Provider>,
    instance: &str,
    model: &str,
    selection: Option<&ModelSelection>,
) -> Hover {
    let meant = selection.map(|selection| selection.model.trim());
    let model = Some(model.trim())
        .filter(|model| !model.is_empty())
        .or(meant);
    let listed = provider.and_then(|provider| {
        model
            .and_then(|model| resolve(provider, model))
            .or_else(|| resolve(provider, meant?))
    });
    let slug = listed.map_or(model, |listed| Some(listed.slug.as_str()));
    let mut words = listed.map_or_else(
        || model.map_or_else(|| "Not reported".to_owned(), slug_name),
        |listed| listed.short.clone(),
    );
    if let Some(label) = provider.and_then(|provider| provider.badge.as_deref()) {
        words = format!("{words} · {label}");
    }
    // The sign and the effort only of a selection that is about this model and this account.
    let same = selection.filter(|selection| {
        let meant = provider.and_then(|provider| resolve(provider, &selection.model));
        let meant = meant.map_or(selection.model.trim(), |model| model.slug.as_str());
        Some(meant) == slug && selection.instance_id == instance
    });
    let known = provider.and_then(|provider| provider.known(slug?));
    Hover {
        model: words,
        speed: same.and_then(|selection| speed(known?, selection)),
        effort: same.and_then(|selection| stated_effort(selection, known)),
    }
}

/// What the hover text says of the model, on one line.
#[must_use]
pub fn hover_model(
    provider: Option<&Provider>,
    instance: &str,
    model: &str,
    selection: Option<&ModelSelection>,
) -> String {
    let said = hover(provider, instance, model, selection);
    match said.effort {
        Some(effort) => format!("{} · {effort}", said.model),
        None => said.model,
    }
}

/// The model a subagent's row names (`resolveSubagentMetadata`), none where neither its record
/// nor a selection says one.
#[must_use]
pub fn row_model(
    provider: Option<&Provider>,
    model: &str,
    selection: Option<&ModelSelection>,
) -> Option<String> {
    let meant = selection.map(|selection| selection.model.trim());
    let said = Some(model.trim()).filter(|model| !model.is_empty());
    let model = said.or(meant).filter(|model| !model.is_empty())?;
    let listed = provider
        .and_then(|provider| resolve(provider, model).or_else(|| resolve(provider, meant?)));
    Some(listed.map_or_else(|| slug_name(model), |listed| listed.short.clone()))
}

/// Where a thread is at work.
#[derive(Clone, Copy, Debug, Default)]
pub struct Place<'a> {
    pub project: &'a str,
    pub project_title: &'a str,
    /// Its worktree, else its project's folder; empty if unknown.
    pub folder: &'a str,
    pub branch: Option<&'a str>,
    pub worktree: bool,
}

/// Where the subagent works, if that is not where the thread above it does.
#[must_use]
pub fn elsewhere(parent: Place, child: Place) -> Vec<String> {
    let mut rows = Vec::new();
    if !child.project_title.is_empty() && child.project != parent.project {
        rows.push(format!("Project: {}", child.project_title));
    }
    if !parent.folder.is_empty() && !child.folder.is_empty() && parent.folder != child.folder {
        let folder = child.folder.trim_end_matches(['/', '\\']);
        let folder = folder.rsplit(['/', '\\']).next().unwrap_or(folder);
        rows.push(match child.branch {
            Some(branch) => format!("Branch: {branch}"),
            None if child.worktree => format!("Worktree: {folder}"),
            None => format!("Workspace: {folder}"),
        });
    }
    rows
}

/// The state in the hover text's words.
#[must_use]
pub fn hover_state(state: State, interrupted: bool) -> &'static str {
    match state {
        State::Stopped if interrupted => "Interrupted",
        State::Queued => "Pending",
        State::Running => "Running",
        State::Waiting => "Waiting",
        State::Idle => "Idle",
        State::Completed => "Completed",
        State::Failed => "Failed",
        State::Stopped => "Cancelled",
    }
}

const PREVIEW: usize = 280;

/// Signs that belong to the one before them, so that no cut parts them.
fn joins(sign: char) -> bool {
    matches!(sign,
        '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}')
}

/// The first 280 units of a text in one line, with "…" if there was more (`subagentDetailPreview`).
fn short(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim();
    if text.encode_utf16().count() <= PREVIEW {
        return (!line.is_empty()).then_some(line);
    }
    let mut units = 0;
    let mut end = 0;
    for (at, sign) in line.char_indices() {
        units += sign.len_utf16();
        if units > PREVIEW {
            break;
        }
        end = at + sign.len_utf8();
    }
    if end == line.len() {
        return Some(line);
    }
    while end > 0 && line[end..].starts_with(joins) {
        end = line.floor_char_boundary(end - 1);
    }
    if line[..end].ends_with('\u{200d}') {
        end = line.floor_char_boundary(end - 1);
        end = line.floor_char_boundary(end.saturating_sub(1));
    }
    Some(format!("{}…", line[..end].trim_end()))
}

/// The one line the hover text gives of what came of it, or of what it is doing
/// (`subagentCardPreview`).
#[must_use]
pub fn preview(over: bool, result: &str, progress: &str) -> Option<String> {
    let (result, progress) = (plain(result), plain(progress));
    let (first, then) = if over {
        (result, progress)
    } else {
        (progress, result)
    };
    let first = first.trim_start();
    let text = if first.is_empty() {
        then.trim_start()
    } else {
        first
    };
    short(text).filter(|line| !crate::thread::agent::ended_note(line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::wire::OptionValue;
    use serde_json::json;

    /// What the web app's own code gives (`tests/upstream/agent-model.mjs`).
    fn web() -> Value {
        let text = include_str!("../../tests/upstream/expected/agent-model.json");
        serde_json::from_str(text).unwrap()
    }

    fn catalog(web: &Value) -> Catalog {
        let providers: Vec<Value> = { web["models"].as_object().unwrap().iter() }
            .map(|(driver, models)| {
                json!({"instanceId": driver, "driver": driver, "models": models})
            })
            .collect();
        Catalog::read(&json!({ "providers": providers }))
    }

    fn cases<'a>(web: &'a Value, of: &str) -> &'a [Value] {
        web[of].as_array().unwrap()
    }

    fn selection(value: &Value) -> ModelSelection {
        serde_json::from_value(value.clone()).unwrap()
    }

    #[test]
    fn a_slug_nobody_lists_is_named_as_the_web_app_names_it() {
        for case in cases(&web(), "slugs") {
            let slug = case["slug"].as_str().unwrap();
            assert_eq!(slug_name(slug), case["name"], "{slug}");
        }
    }

    #[test]
    fn a_rows_effort_is_the_web_apps() {
        let web = web();
        let catalog = catalog(&web);
        for case in cases(&web, "efforts") {
            let provider = catalog.provider(case["driver"].as_str().unwrap()).unwrap();
            let slug = case["slug"].as_str().unwrap();
            let found = effort(provider, &selection(&case["selection"]), slug);
            assert_eq!(found.as_deref(), case["effort"].as_str(), "{case}");
        }
        for case in cases(&web, "stated") {
            let slug = case["slug"].as_str();
            let model = slug.and_then(|slug| {
                { catalog.providers.iter() }.find_map(|provider| provider.known(slug))
            });
            let found = stated_effort(&selection(&case["selection"]), model);
            assert_eq!(found.as_deref(), case["effort"].as_str(), "{case}");
        }
    }

    #[test]
    fn the_hover_text_names_the_model_and_the_other_place_as_the_web_app_does() {
        let web = web();
        let catalog = catalog(&web);
        for case in cases(&web, "metadata") {
            let driver = case["driver"].as_str();
            let provider = driver.and_then(|driver| catalog.provider(driver));
            let chosen = case["selected"].as_str().map(|model| ModelSelection {
                instance_id: "another".to_owned(),
                model: model.to_owned(),
                options: Vec::new(),
            });
            let model = case["model"].as_str().unwrap_or_default();
            let words = hover_model(provider, "one", model, chosen.as_ref());
            assert_eq!(words, case["label"], "{case}");

            let project = &case["childProject"];
            let parent = at(&case["parent"], "Lighthouse", "/work/lighthouse");
            let child = at(
                &case["child"],
                project["title"].as_str().unwrap(),
                project["workspaceRoot"].as_str().unwrap(),
            );
            let rows = elsewhere(parent, child);
            assert_eq!(json!(rows), case["rows"], "{case}");
        }
    }

    /// A thread's place, in a project of this name and folder.
    fn at<'a>(thread: &'a Value, project_title: &'a str, root: &'a str) -> Place<'a> {
        let worktree = thread["worktreePath"].as_str();
        Place {
            project: thread["projectId"].as_str().unwrap(),
            project_title,
            folder: worktree.unwrap_or(root),
            branch: thread["branch"].as_str(),
            worktree: worktree.is_some(),
        }
    }

    #[test]
    fn the_hover_cards_speed_sign_is_the_web_apps() {
        for case in cases(&web(), "speeds") {
            let catalog = Catalog::read(&json!({"providers": [{"instanceId": "one",
                "driver": "codex", "enabled": true, "models": [{"slug": "any", "name": "Any",
                "capabilities": {"optionDescriptors": case["descriptors"]}}]}]}));
            let options = case["options"].as_object().unwrap();
            let selection = ModelSelection {
                instance_id: "one".into(),
                model: "any".into(),
                options: (options.iter())
                    .map(|(id, value)| OptionValue {
                        id: id.clone(),
                        value: value.clone(),
                    })
                    .collect(),
            };
            let said = hover(catalog.provider("one"), "one", "any", Some(&selection)).speed;
            let said = said.map(|speed| match speed {
                Speed::Fast => "fast",
                Speed::Ultrafast => "ultrafast",
            });
            assert_eq!(said, case["speed"].as_str(), "{case}");
        }
    }

    #[test]
    fn the_hover_texts_line_is_the_web_apps() {
        for case in cases(&web(), "texts") {
            let status = case["status"].as_str().unwrap();
            let over = matches!(status, "completed" | "failed" | "cancelled" | "interrupted");
            let text = |of: &str| case[of].as_str().unwrap_or_default();
            let found = preview(over, text("result"), text("progress"));
            assert_eq!(found.as_deref(), case["preview"].as_str(), "{case}");
        }
    }
}
