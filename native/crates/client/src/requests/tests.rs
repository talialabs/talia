use serde_json::json;

use super::*;

fn question(value: Value) -> Question {
    serde_json::from_value(value).unwrap()
}

fn choice(multi: bool) -> Question {
    question(json!({
        "id": "q", "header": "Stations", "question": "Which?",
        "multiSelect": multi,
        "options": [{"label": "Fog", "value": "fog-1"}, {"label": " Tides "}],
    }))
}

#[test]
fn one_choice_replaces_the_other_and_typing_replaces_it() {
    let one = choice(false);
    let mut answer = Answer::default();
    assert_eq!(answer_of(&one, &answer), None);
    toggle(&one, &mut answer, "fog-1");
    toggle(&one, &mut answer, "Tides");
    assert_eq!(answer_of(&one, &answer), Some(json!("Tides")));
    assert!(is_selected(&one, &answer, "Tides") && !is_selected(&one, &answer, "fog-1"));
    // A choice that has a value is answered with it, not with its label.
    toggle(&one, &mut answer, "Fog");
    assert_eq!(answer_of(&one, &answer), Some(json!("Tides")));

    type_custom(&one, &mut answer, "  the buoys ");
    assert_eq!(answer_of(&one, &answer), Some(json!("the buoys")));
    assert!(answer.selected.is_empty());
}

#[test]
fn several_choices_can_be_none_unless_some_are_asked_for() {
    let many = choice(true);
    let mut answer = Answer::default();
    assert_eq!(answer_of(&many, &answer), Some(json!([])));
    toggle(&many, &mut answer, "fog-1");
    toggle(&many, &mut answer, "Tides");
    assert_eq!(answer_of(&many, &answer), Some(json!(["fog-1", "Tides"])));
    toggle(&many, &mut answer, "fog-1");
    assert_eq!(answer_of(&many, &answer), Some(json!(["Tides"])));

    let mut two = many.clone();
    two.required = Some(true);
    two.min_selections = Some(2);
    assert_eq!(answer_of(&two, &answer), None);
    type_custom(&two, &mut answer, "all of them");
    assert_eq!(answer_of(&two, &answer), None);
}

#[test]
fn a_set_of_questions_is_answered_when_each_required_one_is() {
    let first = choice(false);
    let mut free = question(json!({"id": "f", "header": "Why", "question": "Why?", "options": []}));
    let mut drafts = HashMap::new();
    let mut picked = Answer::default();
    toggle(&first, &mut picked, "fog-1");
    drafts.insert("q".to_owned(), picked);
    assert_eq!(answers(&[first.clone(), free.clone()], &drafts), None);
    free.required = Some(false);
    let built = answers(&[first.clone(), free.clone()], &drafts).unwrap();
    assert_eq!(Value::Object(built), json!({"q": "fog-1", "f": ""}));

    let payload = json!({"answers": {"q": "fog-1", "f": ["a", "b"]}, "questionTextById": {}});
    assert_eq!(
        given(&[first, free], &payload),
        [
            ("Which?".to_owned(), "Fog".to_owned()),
            ("Why?".to_owned(), "a, b".to_owned()),
        ]
    );
}

#[test]
fn the_buttons_of_a_card() {
    let mut approval = Approval {
        request: "r".into(),
        what: "command".into(),
        prompt: "rm -r data".into(),
        reason: String::new(),
        app: String::new(),
        options: None,
        still_asks: None,
        files: Vec::new(),
        waiting: Waiting::default(),
    };
    let labels = |buttons: &Buttons| {
        let of = |one: &Option<Choose>| one.as_ref().map(|one| one.label.clone());
        (
            buttons
                .more
                .iter()
                .map(|one| one.label.clone())
                .collect::<Vec<_>>(),
            of(&buttons.decline),
            of(&buttons.primary),
        )
    };
    let all = labels(&approval.buttons());
    assert_eq!(
        all,
        (
            vec!["Cancel".to_owned(), "Always allow this session".to_owned(),],
            Some("Decline".to_owned()),
            Some("Approve".to_owned()),
        )
    );

    let option = |decision: &str, label: &str, scope: Option<&str>| ApprovalOption {
        decision: decision.into(),
        label: label.into(),
        warning: None,
        scope: scope.map(Into::into),
    };
    // No accept: the broader one is the main button.
    approval.options = Some(vec![
        option("decline", "No", None),
        option("acceptForSession", "Yes, for now", None),
        option("acceptAlways", "Always", Some("project")),
    ]);
    assert_eq!(
        labels(&approval.buttons()),
        (
            vec!["Always allow in this project".to_owned()],
            Some("No".to_owned()),
            Some("Yes, for now".to_owned()),
        )
    );
    assert_eq!(verdict(None, true), ("Approved", true));
    assert_eq!(verdict(Some(Decision::Cancel), true), ("Cancelled", false));
}

#[test]
fn a_file_alone_is_an_answer_where_words_would_be_one() {
    let nothing = Answer::default();
    let one = choice(false);
    assert_eq!(answer_with(&one, &nothing, true), Some(json!("")));
    assert_eq!(answer_with(&choice(true), &nothing, true), Some(json!("")));
    let mut chosen = Answer::default();
    toggle(&one, &mut chosen, "fog-1");
    assert_eq!(answer_with(&one, &chosen, true), Some(json!("fog-1")));

    let mut only_choices = one.clone();
    only_choices.allow_custom_answer = Some(false);
    assert_eq!(answer_with(&only_choices, &nothing, true), None);
    let mut two = choice(true);
    two.required = Some(true);
    two.min_selections = Some(2);
    assert_eq!(answer_with(&two, &nothing, true), None);

    let drafts = HashMap::new();
    assert_eq!(answers(std::slice::from_ref(&one), &drafts), None);
    let given = answers_with(&[one], &drafts, |id| id == "q").expect("an answer");
    assert_eq!(given["q"], "");
}

#[test]
fn a_choice_with_files_is_said_by_its_label() {
    let questions = [choice(true)];
    let image = json!({"type": "image", "name": "lamp.png"});
    let path = "Attached image \"lamp.png\": \"/files/1.png\"";
    for (answer, said) in [
        (json!(format!("fog-1\n\n{path}")), "Fog"),
        (json!(["fog-1", "Tides", path]), "Fog,  Tides "),
        (json!(path), ""),
        (json!([path]), ""),
        (json!([]), "None selected"),
    ] {
        let payload = json!({"answers": {"q": answer},
            "attachmentsByQuestionId": {"q": [image]}});
        let all = given(&questions, &payload);
        assert_eq!(all, [("Which?".to_owned(), said.to_owned())], "{answer}");
    }
}
