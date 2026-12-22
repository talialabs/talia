//! A thread that was imported and goes on in the server it came from as well.

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_claude_cli::fake::Script;
use talia_kernel::ImportedWork;
use talia_model::ThreadId;

use crate::session::{Scripts, Session, Setup};

/// All threads, and the sessions that are named.
#[derive(Default)]
struct Imported(Mutex<Vec<String>>);

impl ImportedWork for Imported {
    fn has_thread(&self, _: &ThreadId) -> bool {
        true
    }

    fn has_native_session(&self, native_id: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|known| known == native_id)
    }

    fn has_folder(&self, _: &Path) -> bool {
        false
    }
}

fn turn() -> Script {
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let script = Script::new().initialize().expect_user();
    script.send(init).send(result)
}

/// The arguments that say which session, of the `at`th CLI.
fn session_args(session: &Session, at: usize) -> Vec<String> {
    let commands = session.scripts.played.commands();
    let args = commands[at].args.iter();
    let about = |arg: &&String| {
        ["--resume=", "--session-id=", "--fork-session"]
            .iter()
            .any(|flag| arg.starts_with(flag))
    };
    args.filter(about).cloned().collect()
}

#[tokio::test]
async fn its_first_message_goes_to_a_copy_of_the_session() {
    let temp = tempfile::tempdir().unwrap();
    let imported = Arc::new(Imported::default());
    let scripts = Scripts::default();
    for _ in 0..3 {
        scripts.push(turn());
    }
    let setup = Setup {
        imported: Some(imported.clone()),
        ..Setup::default()
    };
    // What the other server did before the import.
    let mut session = Session::open(temp.path(), setup, scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let theirs = session.native_thread();
    imported.0.lock().unwrap().push(theirs.clone());
    let tasks = temp.path().join("home/.claude/tasks");
    let list = tasks.join(session.thread.app_thread_id.as_ref().unwrap().as_str());
    std::fs::create_dir_all(&list).unwrap();
    std::fs::write(list.join("1.json"), "{}").unwrap();

    let said = [
        json!({"type": "user", "uuid": "1", "parentUuid": null,
            "message": {"role": "user", "content": "Hello"}}),
        json!({"type": "assistant", "uuid": "2", "parentUuid": "1",
            "message": {"role": "assistant", "content": [{"type": "text", "text": "Hi"}]}}),
    ];
    let said: &[Value] = &said;
    let mut session = session.restart(Some(said)).await.unwrap();
    session.start(&json!({"text": "Go on"})).await;
    session.terminal().await;
    let ours = session.native_thread();
    assert_ne!(ours, theirs);
    let resumed = [format!("--resume={theirs}"), "--fork-session".into()];
    let mut expected = resumed.to_vec();
    expected.push(format!("--session-id={ours}"));
    assert_eq!(session_args(&session, 1), expected);
    // The list of tasks is a copy too.
    let copy = tasks.join(format!("talia-{}", list.file_name().unwrap().display()));
    assert!(copy.join("1.json").exists());

    // From then on the copy is the thread's own session.
    let mut session = session.restart(Some(said)).await.unwrap();
    session.start(&json!({"text": "And on"})).await;
    session.terminal().await;
    assert_eq!(session.native_thread(), ours);
    assert_eq!(session_args(&session, 2), [format!("--resume={ours}")]);
}

/// Goes back to the start of a conversation in which Claude wrote a note, and
/// tells whether the note is still there.
async fn keeps_the_note(imported: Option<Arc<dyn ImportedWork>>) -> bool {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    scripts.push(turn());
    let setup = Setup {
        imported,
        ..Setup::default()
    };
    let mut session = Session::open(temp.path(), setup, scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let memory = temp.path().join("home/.claude/projects/other/memory");
    std::fs::create_dir_all(&memory).unwrap();
    let note = memory.join("note.md");
    std::fs::write(&note, "a note").unwrap();
    let said = json!([
        {"type": "user", "uuid": "1", "parentUuid": null,
            "message": {"role": "user", "content": "Hello"}},
        {"type": "user", "uuid": "2", "parentUuid": "1",
            "message": {"role": "user", "content": []},
            "toolUseResult": {"type": "create", "filePath": note, "content": "a note",
                "originalFile": null}},
    ]);
    let back = json!({"to": 0, "transcript": said});
    session.roll_back(&back).await.unwrap();
    note.exists()
}

/// The session is the thread's own by now, but has the other server's turns.
#[tokio::test]
async fn going_back_leaves_what_claude_noted_in_the_other_server() {
    assert!(!keeps_the_note(None).await);
    assert!(keeps_the_note(Some(Arc::new(Imported::default()))).await);
}
