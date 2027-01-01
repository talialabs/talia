//! What is answered before everything is read, against upstream's answers in
//! `fixtures/first-look.json` (`oracle/first-look.mjs`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result, anyhow, ensure};
use serde_json::{Value, json};
use talia_app::{App, RpcRequest};
use talia_prims::ManualClock;

use crate::{List, NOW, Settings, same, settle, start, write};

struct Home {
    _folder: tempfile::TempDir,
    root: PathBuf,
    recorded: Value,
    clock: ManualClock,
    list: Arc<List>,
}

impl Home {
    fn new() -> Result<Self> {
        let folder = tempfile::tempdir()?;
        let root = folder.path().canonicalize()?;
        let text =
            include_str!("../fixtures/first-look.json").replace("{root}", &root.to_string_lossy());
        let recorded: Value = serde_json::from_str(&text)?;
        for (name, text) in recorded["files"].as_object().context("no files")? {
            write(&root.join(name), text.as_str().context("no text")?)?;
        }
        for (name, text) in recorded["programs"].as_object().context("no programs")? {
            program(&root.join(name), text.as_str().context("no text")?)?;
        }
        std::fs::create_dir_all(root.join("home/.local/share/opencode"))?;
        write(
            &root.join("base/userdata/usage-model-rates.json"),
            json!({ "fetchedAtMs": NOW, "document": recorded["prices"] }).to_string(),
        )?;
        let home = Self {
            _folder: folder,
            root,
            recorded,
            clock: ManualClock::at(NOW),
            list: Arc::new(List::default()),
        };
        home.run("database")?;
        Ok(home)
    }

    /// The recorded statements `of` on OpenCode's database.
    fn run(&self, of: &str) -> Result<()> {
        let file = self.root.join("home/.local/share/opencode/opencode.db");
        let database = rusqlite::Connection::open(file)?;
        for statement in self.recorded[of].as_array().context("no statements")? {
            database.execute(statement.as_str().context("no statement")?, [])?;
        }
        Ok(())
    }

    /// A server with those instances, on what an earlier one left.
    fn server(&self, instances: &Value) -> Result<App> {
        let mut settings = self.recorded["settings"].clone();
        settings["providerInstances"] = instances.clone();
        let settings = Arc::new(Settings(Mutex::new(Arc::new(serde_json::from_value(
            settings,
        )?))));
        start(&self.root, &self.clock, &settings, &self.list, None)
    }

    fn state(&self, name: &str) -> PathBuf {
        self.root.join("base/userdata").join(name)
    }
}

fn program(file: &Path, text: &str) -> Result<()> {
    write(file, text)?;
    let run = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    Ok(std::fs::set_permissions(file, run)?)
}

async fn ask(app: &App, input: &Value) -> Result<Value> {
    let request = RpcRequest::local("server.getUsageSummary", input.clone());
    let answer = app.rpc.call(request).await;
    answer.map_err(|error| anyhow!("{error:?}"))
}

/// Asks and compares with what upstream answered.
async fn is(app: &App, input: &Value, theirs: &Value, at: &str) -> Result<()> {
    let mut answer = ask(app, input).await?;
    settle(&mut answer)?;
    same(&answer, theirs, at)
}

async fn stop(app: App) -> Result<()> {
    for (_, hook) in &app.stop {
        hook().await.map_err(|error| anyhow!("{error:?}"))?;
    }
    Ok(())
}

/// The scan file with nothing left in it that can be read, but of the same
/// size and time: only the saved answers can answer then.
fn spoil(file: &Path) -> Result<()> {
    let before = std::fs::metadata(file)?;
    std::fs::write(file, "#".repeat(usize::try_from(before.len())?))?;
    let file = std::fs::File::options().write(true).open(file)?;
    Ok(file.set_modified(before.modified()?)?)
}

#[tokio::test]
async fn a_restarted_server_first_gives_its_saved_answers() -> Result<()> {
    let home = Home::new()?;
    let accounts = home.recorded["accounts"].clone();
    let restarted = home.recorded["restarted"].clone();
    let answers = restarted["answers"].as_array().context("no answers")?;
    let app = home.server(&accounts)?;
    let mut exact = Vec::new();
    for case in answers {
        let mut input = case["input"].clone();
        input["provisional"] = false.into();
        input["awaitRefresh"] = true.into();
        exact.push((input.clone(), ask(&app, &input).await?));
    }
    stop(app).await?;

    let text = std::fs::read(home.state("usage-summary-cache-v1.json"))?;
    let saved: Value = serde_json::from_slice(&text)?;
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["contractVersion"], restarted["contractVersion"]);
    let entries = saved["entries"].as_array().context("no entries")?;
    let keys: Vec<&Value> = entries.iter().map(|entry| &entry["key"]).collect();
    assert_eq!(json!(keys), restarted["keys"]);

    let scan = home.state("usage-scan-cache-v21.json");
    let whole = std::fs::read(&scan)?;
    let at = std::fs::metadata(&scan)?.modified()?;
    // A server that could not read the saved scan sets it aside.
    let restore = || -> Result<()> {
        std::fs::write(&scan, &whole)?;
        let file = std::fs::File::options().write(true).open(&scan)?;
        Ok(file.set_modified(at)?)
    };
    for case in answers {
        restore()?;
        spoil(&scan)?;
        let app = home.server(&accounts)?;
        is(&app, &case["input"], &case["answer"], "after a restart").await?;
        // It reads the scan meanwhile and sets it aside, also after it was stopped: not the one
        // that is put there for the next server.
        while scan.exists() {
            tokio::task::yield_now().await;
        }
        stop(app).await?;
    }
    // The saved answer of other settings, or beside another saved scan, is
    // not given: everything is read.
    let mut others = accounts.clone();
    others["second"]["config"]["homePath"] = "~/third".into();
    for (instances, touched) in [(&others, false), (&accounts, true)] {
        restore()?;
        if touched {
            let file = std::fs::File::options().write(true).open(&scan)?;
            file.set_modified(at + std::time::Duration::from_secs(1))?;
        }
        let app = home.server(instances)?;
        let answer = ask(&app, &answers[0]["input"]).await?;
        let sources = answer["sources"].as_array().context("no sources")?;
        let mut claude = sources.iter().filter(|source| {
            source["fingerprint"]["resolvedHomePath"]
                .as_str()
                .is_some_and(|path| path.ends_with("third/projects"))
        });
        ensure!(touched || claude.next().is_some(), "{answer}");
        stop(app).await?;
    }

    // With the saved scan read, the answer for the moment is what was asked
    // before, added up again.
    restore()?;
    let app = home.server(&accounts)?;
    let (input, before) = &exact[0];
    let after = ask(&app, input).await?;
    same(&after["buckets"], &before["buckets"], "read again")?;
    stop(app).await
}

#[tokio::test]
async fn a_database_that_changed_is_read_where_it_changed() -> Result<()> {
    let home = Home::new()?;
    let recorded = home.recorded["databases"].clone();
    let instances = json!({ "opencode": home.recorded["accounts"]["opencode"] });
    let app = home.server(&instances)?;
    is(&app, &recorded["input"], &recorded["before"], "before").await?;
    home.run("changes")?;
    is(&app, &recorded["input"], &recorded["after"], "after").await?;
    stop(app).await
}

#[tokio::test]
async fn a_muse_that_has_not_answered_is_not_waited_for_until_asked() -> Result<()> {
    let home = Home::new()?;
    // The recorded one takes its time; this one says nothing until told to.
    let slow = home.root.join("home/bin/slow-muse");
    let gate = home.root.join("go");
    let text = std::fs::read_to_string(&slow)?;
    let held = text.replace("sleep 3\n", &format!("read -r go < '{}'\n", gate.display()));
    ensure!(held != text, "no sleep to replace");
    program(&slow, &held)?;
    let made = std::process::Command::new("mkfifo").arg(&gate).status()?;
    ensure!(made.success(), "no fifo");

    let muses = home.recorded["muses"].clone();
    let mut instances = home.recorded["muse"].clone();
    instances["claudeAgent"] = home.recorded["accounts"]["claudeAgent"].clone();
    let app = home.server(&instances)?;
    let meanwhile = &muses["meanwhile"];
    is(&app, &meanwhile["input"], &meanwhile["answer"], "meanwhile").await?;
    // Asked again, it is still not waited for, and not asked twice.
    is(&app, &meanwhile["input"], &meanwhile["answer"], "again").await?;

    let waited = &muses["waited"];
    let go = tokio::task::spawn_blocking(move || std::fs::write(gate, "go\n"));
    is(&app, &waited["input"], &waited["answer"], "waited").await?;
    go.await??;
    stop(app).await
}
