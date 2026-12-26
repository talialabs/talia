use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Need, ServerOptions};
use talia_issues::TrackerError;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Cause, Env, PrivateNames, cause};
use talia_prims::{DateTimeUtc, ManualClock};
use talia_report_sender::{Sender, Shown, Tracker};
use talia_reports::{Circumstances, Draft, FiledBy, Folder, Issue};

const START: i64 = 1_767_323_045_006;

/// The issues it got, and what it answers next when that is no address.
#[derive(Clone, Default)]
pub struct GitHub {
    pub got: Arc<Mutex<Vec<Issue>>>,
    pub fails: Arc<Mutex<Option<TrackerError>>>,
}

#[async_trait]
impl Tracker for GitHub {
    async fn file(&self, issue: &Issue) -> Result<String, TrackerError> {
        if let Some(error) = self.fails.lock().unwrap().take() {
            return Err(error);
        }
        let mut got = self.got.lock().unwrap();
        got.push(issue.clone());
        Ok(format!("https://github.example/{}", got.len()))
    }

    async fn open(&self) -> Result<Vec<(u64, String)>, TrackerError> {
        match self.fails.lock().unwrap().take() {
            Some(error) => Err(error),
            None => Ok(vec![(12, "The list is empty".to_owned())]),
        }
    }
}

/// The names the server knows, or that it cannot say.
#[derive(Clone, Default)]
pub struct Names(pub Arc<Mutex<Option<Vec<String>>>>);

#[async_trait]
impl PrivateNames for Names {
    async fn names(&self) -> Result<Vec<String>, Cause> {
        let names = self.0.lock().unwrap().clone();
        names.ok_or_else(|| cause("nobody lists the projects"))
    }
}

pub struct Server {
    pub sender: Arc<Sender>,
    pub folder: Folder,
    pub clock: ManualClock,
    pub github: GitHub,
    pub names: Names,
    pub directory: tempfile::TempDir,
}

fn options(state_dir: &Path) -> ServerOptions {
    ServerOptions {
        host: None,
        port: 0,
        base_dir: state_dir.to_owned(),
        state_dir: state_dir.to_owned(),
        cwd: state_dir.to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    }
}

impl Server {
    pub fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let clock = ManualClock::at(START);
        let env = Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        };
        let (github, names) = (GitHub::default(), Names::default());
        *names.0.lock().unwrap() = Some(vec!["Rocket Launchpad".to_owned()]);
        let sender = Sender {
            options: Need::ready(Arc::new(options(directory.path()))),
            env: Need::ready(Arc::new(env)),
            names: Need::ready(Arc::new(names.clone())),
            tracker: Arc::new(github.clone()),
        };
        Self {
            sender: Arc::new(sender),
            folder: Folder::of(directory.path()),
            clock,
            github,
            names,
            directory,
        }
    }

    /// Keeps a report that is like no other, as the command does: it does not
    /// know the server's names.
    pub fn keep(&self, id: &str, actual: &str) {
        let tools = ["talia_report", "create_threads", "t3_thread_read"];
        let count = self.folder.list().unwrap().reports.len();
        let places = ["server", "settings", "browser"];
        let draft = Draft {
            kind: "bug".to_owned(),
            place: places[count % 3].to_owned(),
            subject: Some(tools[count / 3 % 3].to_owned()),
            expected: "It starts.".to_owned(),
            actual: actual.to_owned(),
            steps: String::new(),
        };
        let around = Circumstances {
            id: id.to_owned(),
            now: DateTimeUtc::from_millis(START + i64::try_from(count).unwrap()).unwrap(),
            filed_by: FiledBy::Person,
            version: "unknown".to_owned(),
            system: "linux x86_64".to_owned(),
            agent: None,
            private: Vec::new(),
        };
        let kept = self.folder.file(&draft, &around).unwrap();
        assert_eq!(kept["status"], "kept", "{kept}");
    }

    /// The report as the list has it.
    pub async fn listed(&self, id: &str) -> Value {
        let list = self.sender.list().await.unwrap();
        let reports = list["reports"].as_array().unwrap();
        reports.iter().find(|it| it["id"] == id).unwrap().clone()
    }

    /// What a person who looked at the list and pressed would send.
    pub async fn shown(&self, id: &str) -> Shown {
        let listed = self.listed(id).await;
        Shown {
            id: id.to_owned(),
            title: listed["title"].as_str().unwrap().to_owned(),
            body: listed["body"].as_str().unwrap().to_owned(),
        }
    }

    pub async fn press(&self, id: &str) -> Value {
        self.sender.send(self.shown(id).await).await
    }

    pub fn count(&self) -> usize {
        self.github.got.lock().unwrap().len()
    }
}
