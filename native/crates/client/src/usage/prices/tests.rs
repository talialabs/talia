use super::*;

fn said() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/upstream/expected/usage-prices.json"
    ))
    .expect("expectations")
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn target(value: &Value) -> Target {
    let config = json!({
        "settings": {"usagePriceOverrides": value["prices"], "usageModelAliases": value["aliases"]},
        "environment": {"capabilities": {"usageModelAliases": !value["aliases"].is_null()}},
    });
    let mut target = Target::read(value["label"].as_str().unwrap_or_default(), &config);
    if value["prices"].is_null() {
        target.prices = None;
    }
    target.unavailable = text(&value["unavailable"]);
    target
}

fn draft(value: &Value) -> Draft {
    Draft {
        id: text(&value["id"]).unwrap_or_default(),
        model: text(&value["model"]).unwrap_or_default(),
        is_new: value["isNew"] == true,
        values: FIELDS.map(|(key, ..)| text(&value["values"][key])),
        alias: text(&value["alias"]),
        removed: value["removed"] == true,
    }
}

#[test]
fn fields_take_and_read_what_the_web_apps_do() {
    let said = said();
    for case in list(&said["rates"]) {
        let text = case[0].as_str().expect("a text");
        let ours = match parse_rate(text) {
            Rate::Blank => json!("blank"),
            Rate::Bad => Value::Null,
            Rate::Value(value) => json!(written(value)),
        };
        assert_eq!(ours, case[1], "{text:?}");
    }
    for case in list(&said["edits"]) {
        let (from, to) = (
            case[0].as_str().unwrap_or(""),
            case[1].as_str().unwrap_or(""),
        );
        assert_eq!(json!(is_edit(from, to)), case[2], "{from:?} to {to:?}");
    }
}

#[test]
fn the_table_says_and_saves_what_the_web_apps_does() {
    let said = said();
    let cases = list(&said["tables"]);
    assert!(cases.len() > 300);
    for (at, case) in cases.iter().enumerate() {
        let targets: Vec<Target> = list(&case["targets"]).iter().map(target).collect();
        let drafts: Vec<Draft> = list(&case["drafts"]).iter().map(draft).collect();
        for (cells, of) in list(&case["cells"]).iter().zip(list(&case["models"])) {
            let model = of.as_str().expect("a model");
            let ours: Vec<Value> = std::iter::once(alias_cell(&targets, model))
                .chain((0..4).map(|field| cell(&targets, model, field)))
                .map(|cell| json!([cell.value, cell.placeholder]))
                .collect();
            assert_eq!(&Value::Array(ours), cells, "case {at}, {model:?}");
        }
        for (target, theirs) in targets.iter().zip(list(&case["changes"])) {
            let (ours, wrong) = changes(target, &drafts);
            let mut wrong: Vec<String> = wrong.keys().cloned().collect();
            wrong.sort_unstable();
            assert_eq!(json!(wrong), theirs["wrong"], "case {at}");
            let sent = patch(&ours).map_or(Value::Null, |one| one["patch"].clone());
            assert_eq!(sent, theirs["patch"], "case {at}");
        }
        let ours: Map<String, Value> = errors(&targets, &drafts)
            .into_iter()
            .map(|(id, error)| (id, json!([error.message, error.incomplete])))
            .collect();
        assert_eq!(Value::Object(ours), case["errors"], "case {at}");
    }
}
