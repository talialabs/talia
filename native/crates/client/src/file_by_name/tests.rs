use super::*;
use crate::shell::ThreadState;
use crate::thread::{Status, Tool};

fn recorded() -> Value {
    let said = include_str!("../../tests/upstream/expected/file_by_name.json");
    serde_json::from_str(said).expect("the recorded answers")
}

fn list(value: &Value) -> Vec<String> {
    serde_json::from_value(value.clone()).expect("a list of words")
}

fn cases<'a>(all: &'a Value, name: &str) -> &'a Vec<Value> {
    all[name].as_array().expect("a list")
}

#[test]
fn a_link_means_the_file_it_means_in_the_web_app() {
    let all = recorded();
    let files = list(&all["files"]);
    for case in cases(&all, "own") {
        let (path, cwd) = (
            case["path"].as_str().unwrap(),
            case["cwd"].as_str().unwrap(),
        );
        assert_eq!(
            query(path, cwd).as_deref(),
            case["query"].as_str(),
            "{case}"
        );
        let found = own_match(path, cwd, &files).map(String::as_str);
        assert_eq!(found, case["match"].as_str(), "{case}");
    }
    for case in cases(&all, "projects") {
        let path = case["path"].as_str().unwrap();
        let searches: Vec<Search> = { cases(case, "searches").iter() }
            .map(|one| Search {
                root: one[0].as_str().unwrap().to_owned(),
                files: list(&one[1]),
            })
            .collect();
        let borrowed: Vec<&Search> = searches.iter().collect();
        let found = project_match(path, &borrowed);
        assert_eq!(found.as_deref(), case["match"].as_str(), "{case}");
        let found = folded_match(path, &searches[0], &searches[1..]);
        assert_eq!(found.as_deref(), case["folded"].as_str(), "{case}");
    }
}

fn item(id: &str, kind: Kind) -> Arc<Item> {
    Arc::new(Item {
        id: id.to_owned(),
        run: None,
        status: Status::Done,
        ending: None,
        started: None,
        completed: Some(5),
        kind,
        message: None,
    })
}

fn command(id: &str, words: &str) -> Arc<Item> {
    let tool = Tool {
        kind: ToolKind::Command,
        title: String::new(),
        subject: words.to_owned(),
        output: String::new(),
        lines: None,
        exit_code: None,
        args: Vec::new(),
        omitted: false,
        description: String::new(),
        declined: false,
        pictures: 0,
        viewed: None,
        changes: Vec::new(),
        found: Vec::new(),
        own: None,
        other: None,
    };
    item(id, Kind::Tool(tool))
}

fn answer(id: &str) -> Arc<Item> {
    let text = String::new();
    item(
        id,
        Kind::Assistant {
            text,
            streaming: false,
        },
    )
}

#[test]
fn the_agents_folders_are_those_of_the_web_app() {
    let all = recorded();
    for case in cases(&all, "visited") {
        let commands = list(&case["commands"]);
        let mut items: Vec<_> = { commands.iter().enumerate() }
            .map(|(at, words)| command(&at.to_string(), words))
            .collect();
        items.push(answer("answer"));
        items.push(command("later", "cd /work/later"));
        let found = visited(&items, "answer", case["cwd"].as_str().unwrap());
        assert_eq!(found, list(&case["folders"]), "{case}");
    }
}

/// The case of the web app's test "lists the source thread's delegates from before the reply".
#[test]
fn the_worktrees_of_subagents_are_the_latest_first() {
    let child = |folder: &str, at: i64, parent: &str| {
        let mut row = ThreadRow::sample(folder, "", "", ThreadState::Completed, at);
        row.cwd = folder.to_owned();
        row.worktree = true;
        row.kin.agent = true;
        row.kin.parent = Some(parent.to_owned());
        Arc::new(row)
    };
    let threads = [
        child("C:\\wt\\older", 1, "source"),
        child("C:/wt/visited", 2, "source"),
        child("C:\\wt\\latest", 3, "source"),
        child("C:/project/", 4, "source"),
        child("C:\\wt\\fork-own", 4, "fork"),
        child("C:\\wt\\after-reply", 9, "source"),
    ];
    let except = ["C:\\project".to_owned(), "C:\\wt\\visited\\".to_owned()];
    let items = [answer("answer")];
    let found = delegated(&items, "answer", "source", &except, &threads);
    assert_eq!(found, ["C:\\wt\\latest", "C:\\wt\\older"]);
    assert!(delegated(&items, "other", "source", &except, &threads).is_empty());
}

/// Goes through a search on a disk of these files, and says what was asked and what was found.
fn sought(path: &str, others: &[&str], groups: &[&[&str]], disk: &[&str]) -> (Vec<String>, String) {
    let words = |list: &[&str]| -> Vec<String> { list.iter().map(|&one| one.to_owned()).collect() };
    let groups = groups.iter().map(|group| words(group)).collect();
    let (mut seek, mut step) = Seek::new(path, "/work/app", words(others), groups);
    let mut asked = Vec::new();
    loop {
        let calls = match step {
            Step::Ask(calls) => calls,
            Step::Done(found) => return (asked, found.unwrap_or_default()),
        };
        let mut next = None;
        for (place, call) in calls.iter().enumerate() {
            let entries: Vec<Value> = if call.method == "filesystem.getMetadata" {
                let paths = list(&call.payload["paths"]);
                asked.push(format!("is {}", paths.join(" ")));
                let there = |path: &String| disk.contains(&path.as_str());
                { paths.iter() }
                    .map(|path| there(path).then(|| json!({"kind": "file"})).into())
                    .collect()
            } else {
                let root = call.payload["cwd"].as_str().unwrap();
                asked.push(format!("in {root}"));
                assert_eq!(call.payload["kind"], "file");
                { disk.iter() }
                    .filter_map(|file| file.strip_prefix(root)?.strip_prefix('/'))
                    .map(|file| json!({"path": file, "kind": "file"}))
                    .collect()
            };
            assert!(next.is_none(), "it went on before every answer was here");
            next = seek.heard(place, Some(json!({ "entries": entries })));
        }
        step = next.expect("a next step");
    }
}

#[test]
fn a_file_is_looked_for_where_the_web_app_looks_and_in_its_order() {
    let is = |(asked, found): (Vec<String>, String), all: &[&str], what: &str| {
        let all: Vec<String> = all.iter().map(|&one| one.to_owned()).collect();
        assert_eq!(asked, all, "{what}");
        assert_eq!(found, what);
    };
    let disk = [
        "/work/app/src/lamp.rs",
        "/work/pier/src/buoy.rs",
        "/tree/a/horn.rs",
        "/wt/horn.rs",
    ];
    // A name: in the thread's folder first.
    is(
        sought("lamp.rs", &["/work/pier"], &[], &disk),
        &["in /work/app"],
        "src/lamp.rs",
    );
    // In another project, once nothing is at the path itself.
    is(
        sought("buoy.rs", &["/work/pier"], &[&["/tree"]], &disk),
        &["in /work/app", "is /work/app/buoy.rs", "in /work/pier"],
        "/work/pier/src/buoy.rs",
    );
    // Where the agent worked, before its subagents' worktrees.
    is(
        sought("horn.rs", &[], &[&["/tree"], &["/wt"]], &disk),
        &[
            "in /work/app",
            "is /work/app/horn.rs",
            "is /tree/horn.rs",
            "in /tree",
        ],
        "/tree/a/horn.rs",
    );
    is(
        sought("horn.rs", &[], &[&["/none"], &["/wt"]], &disk),
        &[
            "in /work/app",
            "is /work/app/horn.rs",
            "is /none/horn.rs",
            "in /none",
            "is /wt/horn.rs",
        ],
        "/wt/horn.rs",
    );
    // A path with a folder opens as it is written where it is there, and is looked for else.
    is(
        sought("src/lamp.rs", &[], &[], &disk),
        &["is /work/app/src/lamp.rs"],
        "",
    );
    is(
        sought("app/src/lamp.rs", &[], &[], &disk),
        &["is /work/app/app/src/lamp.rs", "in /work/app"],
        "src/lamp.rs",
    );
    // One that begins at the folder is not searched for, but the agent's folder may have it.
    is(
        sought("./horn.rs", &["/work/pier"], &[&["/wt"]], &disk),
        &["is /work/app/horn.rs", "is /wt/horn.rs"],
        "/wt/horn.rs",
    );
    for exact in ["/etc/hosts", "~/notes.md", "../lamp.rs"] {
        is(sought(exact, &["/work/pier"], &[&["/wt"]], &disk), &[], "");
    }
}

#[test]
fn a_failed_question_leaves_the_link_as_it_is_written() {
    let (mut seek, _) = Seek::new("src/lamp.rs", "/work/app", Vec::new(), Vec::new());
    assert_eq!(seek.heard(0, None), Some(Step::Done(None)));
}
