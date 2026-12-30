use super::*;

fn recorded() -> Value {
    let text = include_str!("../../tests/upstream/expected/row-layout.json");
    serde_json::from_str(text).expect("the expectations are JSON")
}

fn keys(layout: &Layout) -> Value {
    let lines: Map<String, Value> = Line::ALL
        .iter()
        .map(|line| {
            let tokens: Vec<Value> = { layout.line(*line).iter() }
                .map(|one| json!([one.key(), one.form.map(Form::wire)]))
                .collect();
            (line.wire().to_owned(), Value::Array(tokens))
        })
        .collect();
    Value::Object(lines)
}

/// Whether a layout is what the web app says, with what it would store.
fn same(layout: &Layout, said: &Value, what: &str) {
    assert_eq!(keys(layout), said["lines"], "{what}");
    assert_eq!(
        layout.keep,
        [said["keep"].as_bool().expect("keep"); 2],
        "{what}"
    );
    assert_eq!(layout.stored(), said["stored"], "{what}");
    // Compared without writing both down, but as if they were.
    let as_written = layout.lines_stored() == Layout::default().lines_stored();
    assert_eq!(layout.is_default(), as_written, "{what}");
}

/// Whether a draft's card holds what the web app says.
fn same_draft(layout: &Layout, case: &Value) {
    let absent = case["absent"].as_array().expect("absent");
    let (draft, in_corner) = layout.draft_lines(|token| {
        let named = matches!(
            token.item,
            Item::ProjectIcon | Item::ProjectName | Item::Environment
        );
        token.item == Item::Title || (named && !absent.iter().any(|one| *one == token.key()))
    });
    let draft =
        draft.map(|line| line.map(|tokens| tokens.iter().map(|one| one.key()).collect::<Vec<_>>()));
    let what = format!("a draft of {} without {absent:?}", case["given"]);
    assert_eq!(json!(draft), case["draft"], "{what}");
    assert_eq!(in_corner, case["markInCorner"] == true, "{what}");
}

#[test]
fn a_drafts_mark_is_placed_as_the_web_app_places_it() {
    for case in recorded()["drafts"].as_array().expect("drafts") {
        same_draft(&Layout::resolve(&case["given"]), case);
    }
}

fn line(name: &Value) -> Line {
    let found = Line::ALL.into_iter().find(|one| name == one.wire());
    found.expect("a line")
}

#[test]
fn rows_are_arranged_as_the_web_app_arranges_them() {
    for case in recorded()["layouts"].as_array().expect("layouts") {
        let layout = Layout::resolve(&case["given"]);
        let given = case["given"].to_string();
        same(&layout, case, &given);

        let absent = case["absent"].as_array().expect("absent");
        let shown = layout.card_lines(|token| !absent.iter().any(|one| *one == token.key()));
        let shown = shown
            .map(|line| line.map(|tokens| tokens.iter().map(|one| one.key()).collect::<Vec<_>>()));
        assert_eq!(json!(shown), case["shown"], "{given} without {absent:?}");

        same_draft(&layout, case);

        let step = &case["move"];
        let key = step["key"].as_str().expect("a key");
        let at = usize::try_from(step["at"].as_u64().expect("at")).expect("small");
        same(
            &layout.moved(key, line(&step["line"]), at),
            &case["moved"],
            &format!("{given} moved {step}"),
        );

        let step = &case["form"];
        let form = [Form::Wide, Form::Compact, Form::Truncate, Form::Wrap]
            .into_iter()
            .find(|one| step["form"] == one.wire())
            .expect("a form");
        let key = step["key"].as_str().expect("a key");
        same(
            &layout.with_form(key, form),
            &case["formed"],
            &format!("{given} formed {step}"),
        );

        let kept = case["keeping"]["kept"] == true;
        same(
            &layout.with_kept(kept),
            &case["kept"],
            &format!("{given} kept {kept}"),
        );

        let step = &case["spacer"];
        let at = usize::try_from(step["at"].as_u64().expect("at")).expect("small");
        same(
            &layout.with_spacer(line(&step["line"]), at),
            &case["spaced"],
            &format!("{given} spaced {step}"),
        );
    }
}

#[test]
fn the_newest_layout_of_an_agent_wins_over_older_edits_here() {
    let settings = [
        json!({"defaultSidebarRowLayout": {"top": ["time"]}, "defaultSidebarRowLayoutSetAt": "2026-12-02"}),
        json!({"defaultSidebarRowLayout": {}, "defaultSidebarRowLayoutSetAt": "2026-12-04"}),
        json!({}),
    ];
    let newest = newest_agent(&settings, "2026-12-03");
    assert_eq!(newest, Some((json!({}), "2026-12-04".to_owned())));
    assert_eq!(newest_agent(&settings, "2026-12-05"), None);
}
