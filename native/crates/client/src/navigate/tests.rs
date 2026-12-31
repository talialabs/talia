use super::*;

fn expected() -> Value {
    serde_json::from_str(include_str!("../../tests/upstream/expected/navigate.json"))
        .expect("the expected answers")
}

fn cases(of: &str) -> Vec<Value> {
    expected()[of].as_array().expect("cases").clone()
}

fn number(value: &Value) -> u64 {
    value.as_u64().expect("a number")
}

fn count(value: &Value) -> usize {
    usize::try_from(number(value)).expect("small")
}

#[test]
fn find_asks_as_the_web_app_does() {
    for case in cases("calls") {
        let given = &case["given"];
        let start = given["start"].as_object().map(|start| Start {
            entry: start["entryId"].as_str().expect("an entry").to_owned(),
            occurrence: number(&start["occurrence"]),
        });
        let call = find_call(
            "t1",
            "the lamp",
            given["theme"] == "dark",
            given["provider"].as_str(),
            start.as_ref(),
            given["offset"].as_i64().expect("an offset"),
        );
        assert_eq!(call.method, FIND);
        assert_eq!(call.payload, case["input"], "{given}");
    }
}

#[test]
fn find_steps_and_counts_as_the_web_app_does() {
    for case in cases("steps") {
        let (index, total) = (number(&case[0]), number(&case[1]));
        let delta = case[2].as_i64().expect("a step");
        assert_eq!(step_index(index, total, delta), number(&case[3]), "{case}");
        assert_eq!(count_label(index, total), case[4].as_str().expect("words"));
    }
}

#[test]
fn the_overview_stands_as_the_web_apps_does() {
    for case in cases("marks") {
        let (items, height) = (count(&case[0]), case[1].as_f64().expect("a height") as f32);
        let marks = mark_count(items, height);
        assert_eq!(marks, count(&case[2]), "{case}");
        assert_eq!(
            mark_index(count(&case[3]), items, marks),
            count(&case[4]),
            "{case}"
        );
    }
    for case in cases("pointers") {
        let at = index_at(
            count(&case[0]),
            count(&case[1]) as f32,
            case[2].as_i64().expect("a place") as f32,
        );
        assert_eq!(at.map(|at| at as u64), case[3].as_u64(), "{case}");
    }
    for case in cases("turns") {
        let rows: Vec<usize> = case[0]
            .as_array()
            .expect("rows")
            .iter()
            .map(count)
            .collect();
        let seen = count(&case[1])..count(&case[2]);
        let current = current_index(&seen, &rows);
        assert_eq!(current.map(|at| at as u64), case[3].as_u64(), "{case}");
        let in_sight = turns_in_sight(&rows, &seen);
        for (number, &row) in rows.iter().enumerate() {
            let next = rows.get(number + 1).copied();
            assert_eq!(turn_in_sight(row, next, &seen), case[4][number], "{case}");
            assert_eq!(in_sight.contains(&number), case[4][number], "{case}");
        }
    }
}

#[test]
fn the_turns_in_sight_are_those_that_a_look_at_each_finds() {
    let rows = [0, 3, 4, 9, 15];
    for start in 0..20 {
        for end in 0..20 {
            let (seen, all) = (start..end, 0..rows.len());
            let each = all.filter(|&at| turn_in_sight(rows[at], rows.get(at + 1).copied(), &seen));
            let each: Vec<_> = each.collect();
            let found: Vec<_> = turns_in_sight(&rows, &seen).collect();
            assert_eq!(found, each, "{seen:?}");
            let late: Vec<_> = turns_in_sight(&rows[1..], &seen).collect();
            let each = (1..rows.len())
                .filter(|&at| turn_in_sight(rows[at], rows.get(at + 1).copied(), &seen));
            assert_eq!(late, each.map(|at| at - 1).collect::<Vec<_>>(), "{seen:?}");
        }
    }
}

#[test]
fn a_hit_is_found_in_the_words_without_case_and_across_spaces() {
    let text = "The Lamp is on. the  lamp, THE\nLAMP!";
    let found: Vec<&str> = occurrences(text, "the lamp")
        .into_iter()
        .map(|range| &text[range])
        .collect();
    assert_eq!(found, ["The Lamp", "the  lamp", "THE\nLAMP"]);
    assert_eq!(occurrences("it’s “here”", "it's \"here").len(), 1);
    assert!(occurrences("lamp", "  ").is_empty());
}

#[test]
fn only_an_answer_of_find_is_read() {
    let answer = json!({"snapshotSequence": 4, "totalMatches": 5, "activeIndex": 1,
        "match": {"entryId": "m2", "runId": null, "occurrence": 1},
        "navigation": [{"entryId": "m2", "runId": null, "startIndex": 0, "count": 2},
            {"entryId": "m3", "runId": null, "startIndex": 2, "count": 3}]});
    let read = found(&answer).expect("an answer");
    assert_eq!(
        read.hit,
        Some(Hit {
            entry: "m2".to_owned(),
            occurrence: 1
        })
    );
    let listed = read.listed(4).expect("listed");
    assert_eq!((listed.entry.as_str(), listed.occurrence), ("m3", 2));
    assert_eq!(read.listed(5), None);
    assert_eq!(found(&json!({"totalMatches": 1})), None);
}

/// Cases of the web app's `timelineMinimapItems.test.ts`, as far as they are plain Markdown.
#[test]
fn a_message_is_previewed_as_the_web_app_previews_it() {
    let shown = |text: &str| preview(text).unwrap_or_default();
    assert_eq!(
        shown("> [!NOTE]  \n> Run the tests first."),
        "Run the tests first."
    );
    assert_eq!(
        shown("Done.\n\n> [!warning]\n> The cache is cold.\n\n> [!TIP] Keep this."),
        "Done. The cache is cold. [!TIP] Keep this."
    );
    assert_eq!(shown("> \\[!NOTE\\]\n> Literal."), "[!NOTE] Literal.");
    assert_eq!(
        shown("- [x] Ship it\n- [ ] Tell people"),
        "[x] Ship it [ ] Tell people"
    );
    assert_eq!(shown("**Note**: run `vp test`."), "Note: run vp test.");
    assert_eq!(
        user_preview("Deploy takes 2~3 days, review 4~5 days").as_deref(),
        Some("Deploy takes 2~3 days, review 4~5 days")
    );
    assert_eq!(
        user_preview("see [math.ts](src/math.ts) and [a  diff](t3-context://v1/diff/1) **now**")
            .as_deref(),
        Some("see math.ts and a diff now")
    );
    // What a person writes shows its tags, an answer does not (`escapeHtml`).
    assert_eq!(
        user_preview("Use <div> or **Vec<T>**").as_deref(),
        Some("Use <div> or Vec<T>")
    );
    assert_eq!(shown("Use <b>this</b>"), "Use this");
    assert_eq!(preview(""), None);
}
