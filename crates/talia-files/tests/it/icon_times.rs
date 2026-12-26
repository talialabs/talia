//! When a project's icon last changed: talia's own addition to upstream's answer.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::json;
use talia_app::Want;
use talia_files::Files;
use talia_kernel::Env;
use talia_kernel::testing::CountingUuids;
use talia_prims::ManualClock;
use talia_store::Query;

use crate::sandbox::Sandbox;

/// Seconds since the epoch.
const NOW: u64 = 1_800_000_000;
const FIRST: u64 = 1_600_000_000;
const LATER: u64 = 1_700_000_000;

/// A server's folder with projects in it, and a clock that is moved by hand.
struct Place {
    sandbox: Sandbox,
    clock: Arc<ManualClock>,
    files: Arc<Files>,
}

impl Place {
    /// `projects` with the icon each names.
    async fn with(projects: &[(&'static str, Option<&'static str>)]) -> Self {
        let sandbox = Sandbox::new("[]");
        let store = sandbox.store().await;
        let rows: Vec<_> = { projects.iter() }
            .map(|(name, icon)| {
                let folder = sandbox.root.join(name);
                fs::create_dir_all(&folder).expect("a folder");
                (*name, folder.to_str().expect("UTF-8").to_owned(), *icon)
            })
            .collect();
        store
            .write(move |tx| {
                for (name, folder, icon) in rows {
                    tx.run(
                        "INSERT INTO projection_projects
                           (project_id, title, workspace_root, scripts_json, favicon_path,
                            created_at, updated_at)
                         VALUES (?1, ?1, ?2, '[]', ?3, 'x', 'x')",
                        (name, folder, icon),
                    )?;
                }
                Ok::<_, talia_store::Error>(())
            })
            .await
            .expect("the rows");
        let now = i64::try_from(NOW * 1000).expect("a time");
        let clock = Arc::new(ManualClock::at(now));
        let env = Env {
            clock: clock.clone(),
            uuids: Arc::new(CountingUuids::default()),
        };
        let files = sandbox.files_in(env, store, Want::absent());
        Self {
            sandbox,
            clock,
            files,
        }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.sandbox.root.join(path)
    }

    fn write(&self, path: &str, contents: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        fs::write(path, contents).expect("written");
    }

    /// The file's own time, in seconds since the epoch.
    fn touch(&self, path: &str, seconds: u64) {
        let file = File::options().write(true).open(self.path(path));
        let time = UNIX_EPOCH + Duration::from_secs(seconds);
        file.expect("the file").set_modified(time).expect("set");
    }

    fn git(&self, at: &str, seconds: u64, arguments: &[&str]) {
        git(&self.path(at), seconds, arguments);
    }

    fn commit(&self, at: &str, seconds: u64) {
        self.git(at, seconds, &["add", "-A"]);
        self.git(at, seconds, &["commit", "-qm", "work"]);
    }

    /// The icon's path and when it changed, in seconds.
    async fn icon(&self, project: &str) -> (Option<String>, Option<u64>) {
        let cwd = self.path(project);
        let resource = json!({"_tag": "project-favicon", "cwd": cwd.to_str().expect("UTF-8")});
        let found = self.files.favicons().locate(&resource).await;
        let found = found.expect("an answer");
        let seconds = |millis: i64| u64::try_from(millis).expect("after 1970") / 1000;
        (found.source_path, found.changed_at.map(seconds))
    }

    async fn changed(&self, project: &str) -> Option<u64> {
        self.icon(project).await.1
    }
}

fn git(at: &Path, seconds: u64, arguments: &[&str]) {
    let date = format!("{seconds} +0000");
    let done = Command::new("git")
        .arg("-C")
        .arg(at)
        .args(["-c", "protocol.file.allow=always"])
        .args(arguments)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "tester")
        .env("GIT_AUTHOR_EMAIL", "tester@example.com")
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_NAME", "tester")
        .env("GIT_COMMITTER_EMAIL", "tester@example.com")
        .env("GIT_COMMITTER_DATE", &date)
        .output()
        .expect("git");
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "git {arguments:?}: {said}");
}

#[tokio::test]
async fn a_committed_icon_has_the_time_of_the_last_commit_that_touched_it() {
    let place = Place::with(&[("app", None)]).await;
    place.git("app", FIRST, &["init", "-q"]);
    place.write("app/public/logo.svg", "<svg/>");
    // Found through the page: the time is of the icon and not of the page.
    place.write(
        "app/index.html",
        "<link rel=\"icon\" href=\"/logo.svg\"><p>one</p>",
    );
    place.commit("app", FIRST);
    place.write(
        "app/index.html",
        "<link rel=\"icon\" href=\"/logo.svg\"><p>two</p>",
    );
    place.commit("app", LATER);
    let found = (Some("public/logo.svg".to_owned()), Some(FIRST));
    assert_eq!(place.icon("app").await, found);
}

#[tokio::test]
async fn an_icon_that_is_not_committed_as_it_is_has_the_files_own_time() {
    let place = Place::with(&[("edited", None), ("new", None)]).await;
    for project in ["edited", "new"] {
        place.git(project, FIRST, &["init", "-q"]);
        place.write(&format!("{project}/readme"), "one");
        if project == "edited" {
            place.write("edited/favicon.svg", "<svg/>");
        }
        place.commit(project, FIRST);
        let icon = format!("{project}/favicon.svg");
        place.write(&icon, "<svg><!-- another --></svg>");
        place.touch(&icon, LATER);
        assert_eq!(place.changed(project).await, Some(LATER), "{project}");
    }
}

#[tokio::test]
async fn an_icon_of_a_time_that_cannot_be_known_has_none() {
    let place = Place::with(&[("plain", None), ("built", None), ("none", None)]).await;
    place.write("plain/favicon.svg", "<svg/>");
    assert_eq!(place.changed("plain").await, None, "no repository");

    place.git("built", FIRST, &["init", "-q"]);
    place.write("built/.gitignore", "public/\n");
    place.write("built/public/favicon.svg", "<svg/>");
    place.commit("built", FIRST);
    assert_eq!(place.changed("built").await, None, "git ignores it");

    assert_eq!(place.icon("none").await, (None, None), "no icon");
}

#[tokio::test]
async fn a_shallow_clone_has_the_icon_as_it_was_where_it_ends() {
    let place = Place::with(&[("whole", None), ("shallow", None)]).await;
    place.git("whole", FIRST, &["init", "-q"]);
    place.write("whole/favicon.svg", "<svg/>");
    place.commit("whole", FIRST);
    place.write("whole/readme", "two");
    place.commit("whole", LATER);
    let from = format!("file://{}", place.path("whole").display());
    place.git(".", LATER, &["clone", "-q", "--depth=1", &from, "shallow"]);
    assert_eq!(place.changed("whole").await, Some(FIRST));
    assert_eq!(place.changed("shallow").await, Some(LATER));
    place.write("shallow/favicon.svg", "<svg><!-- another --></svg>");
    place.commit("shallow", LATER + 5);
    assert_eq!(place.changed("shallow").await, Some(LATER + 5));
}

#[tokio::test]
async fn an_icon_in_a_submodule_has_the_time_of_its_own_commit() {
    let place = Place::with(&[("app", Some("brand/[mark].svg")), ("brand", None)]).await;
    place.git("brand", FIRST, &["init", "-q"]);
    // A name that git would take for a pattern.
    place.write("brand/[mark].svg", "<svg/>");
    place.commit("brand", FIRST);
    place.git("app", LATER, &["init", "-q"]);
    let from = place.path("brand").display().to_string();
    place.git(
        "app",
        LATER,
        &["submodule", "--quiet", "add", &from, "brand"],
    );
    place.commit("app", LATER);
    let found = (Some("brand/[mark].svg".to_owned()), Some(FIRST));
    assert_eq!(place.icon("app").await, found);
}

#[tokio::test]
async fn git_is_not_asked_again_while_the_icon_is_kept() {
    let place = Place::with(&[("app", None)]).await;
    place.git("app", FIRST, &["init", "-q"]);
    place.write("app/favicon.svg", "<svg/>");
    place.commit("app", FIRST);
    assert_eq!(place.changed("app").await, Some(FIRST));
    // The same file, committed anew.
    place.git("app", LATER, &["commit", "-q", "--amend", "--no-edit"]);
    assert_eq!(place.changed("app").await, Some(FIRST));
    place.clock.advance(Duration::from_secs(10 * 60)).await;
    assert_eq!(place.changed("app").await, Some(LATER));
    // Another file is another question at once; a time to come is none.
    place.write("app/favicon.svg", "<svg><!-- another --></svg>");
    place.touch("app/favicon.svg", NOW * 2);
    assert_eq!(place.changed("app").await, Some(NOW + 10 * 60));
}

/// `git status` writes what it saw of a touched file into the index, and locks it for that: a commit
/// at that moment would fail.
#[tokio::test]
async fn the_checkouts_index_is_left_alone() {
    let place = Place::with(&[("app", None)]).await;
    place.write("app/favicon.svg", "<svg/>");
    place.git("app", FIRST, &["init", "-q"]);
    place.commit("app", FIRST);
    place.touch("app/favicon.svg", LATER);
    let index = || fs::read(place.path("app/.git/index")).expect("the index");
    let before = index();
    assert_eq!(place.changed("app").await, Some(FIRST));
    assert!(before == index(), "the index was written");
}
