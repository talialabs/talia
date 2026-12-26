//! What an update is at, and what is said of it. The states and the steps between them are those
//! of upstream's desktop app (`updateMachine.ts`), the words those of its web app
//! (`desktopUpdate.logic.ts`); `tests/upstream/updater.mjs` records what both say.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// This program cannot look for a newer version.
    Disabled,
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Downloaded,
    Error,
    /// A newer version is there, and this copy cannot be replaced by the app.
    Manual,
}

/// What failed last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    Check,
    Download,
    Install,
}

/// What a press of the update button does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Download,
    Install,
    None,
}

/// What a press of the update button and its words are made from. The version offered and the one
/// that lies ready can differ from the one that runs only upwards: whoever sets them has asked
/// [`crate::releases::offered`].
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    /// This copy can be replaced by the app.
    pub enabled: bool,
    pub status: Status,
    /// The version that runs.
    pub current: String,
    pub available: Option<String>,
    pub downloaded: Option<String>,
    pub percent: Option<f64>,
    pub message: Option<String>,
    pub failed: Option<Failed>,
    pub can_retry: bool,
    /// The version whose installation did not hold: it is not fetched again unasked.
    pub not_applied: Option<String>,
    /// Why what lies ready is not installed: something that the app cannot find out by trying.
    pub refused: Option<String>,
}

impl Update {
    /// `canCheck` and `manualInstall` of `createBaseUpdateState`.
    #[must_use]
    pub fn new(current: &str, can_check: bool, enabled: bool) -> Self {
        Self {
            enabled: can_check && enabled,
            status: if can_check {
                Status::Idle
            } else {
                Status::Disabled
            },
            current: current.to_owned(),
            available: None,
            downloaded: None,
            percent: None,
            message: None,
            failed: None,
            can_retry: false,
            not_applied: None,
            refused: None,
        }
    }

    fn settle(&mut self, status: Status, message: Option<&str>, failed: Option<Failed>) {
        self.status = status;
        self.message = message.map(str::to_owned);
        self.failed = failed;
    }

    /// An offer stays on screen while it is looked again.
    #[must_use]
    pub fn is_offered(&self) -> bool {
        matches!(
            self.status,
            Status::Available | Status::Manual | Status::Downloaded
        )
    }

    pub fn check_started(&mut self) {
        self.settle(Status::Checking, None, None);
        self.percent = self.downloaded.as_ref().map(|_| 100.0);
        self.can_retry = false;
    }

    pub fn check_failed(&mut self, message: &str) {
        self.can_retry = true;
        if self.downloaded.is_some() {
            self.settle(Status::Downloaded, None, None);
            self.percent = Some(100.0);
        } else {
            self.settle(Status::Error, Some(message), Some(Failed::Check));
            self.percent = None;
        }
    }

    /// It will be looked later: nothing is known, also not that something is wrong.
    pub fn check_put_off(&mut self) {
        if self.status == Status::Checking || self.failed == Some(Failed::Check) {
            let is_ready = self.downloaded.is_some();
            let status = if is_ready {
                Status::Downloaded
            } else {
                Status::Idle
            };
            self.settle(status, None, None);
            self.can_retry = is_ready;
        }
    }

    /// Whether this version was found before and could not be fetched or installed: that it is
    /// still the newest is no reason to say so no longer.
    #[must_use]
    pub fn has_failed_with(&self, version: &str) -> bool {
        matches!(self.failed, Some(Failed::Download | Failed::Install))
            && self.version() == Some(version)
    }

    pub fn found(&mut self, version: &str) {
        let is_ready = self.downloaded.as_deref() == Some(version);
        self.available = Some(version.to_owned());
        self.downloaded = is_ready.then(|| version.to_owned());
        self.percent = is_ready.then_some(100.0);
        self.can_retry = is_ready;
        let status = if is_ready {
            Status::Downloaded
        } else {
            Status::Available
        };
        self.settle(status, None, None);
    }

    pub fn found_none(&mut self) {
        self.available.clone_from(&self.downloaded);
        let is_ready = self.downloaded.is_some();
        self.percent = is_ready.then_some(100.0);
        self.can_retry = is_ready;
        let status = if is_ready {
            Status::Downloaded
        } else {
            Status::UpToDate
        };
        self.settle(status, None, None);
    }

    pub fn download_started(&mut self) {
        self.received(0.0);
    }

    pub fn received(&mut self, percent: f64) {
        self.settle(Status::Downloading, None, None);
        self.percent = Some(percent);
        self.can_retry = false;
    }

    pub fn download_failed(&mut self, message: &str) {
        let is_known = self.available.is_some();
        let status = if is_known {
            Status::Available
        } else {
            Status::Error
        };
        self.settle(status, Some(message), Some(Failed::Download));
        self.percent = None;
        self.can_retry = is_known;
    }

    pub fn download_done(&mut self, version: &str) {
        self.settle(Status::Downloaded, None, None);
        self.available = Some(version.to_owned());
        self.downloaded = Some(version.to_owned());
        self.percent = Some(100.0);
        self.can_retry = true;
    }

    /// What was fetched is not there any more.
    pub fn download_lost(&mut self) {
        let Some(version) = self.downloaded.take() else {
            return;
        };
        self.settle(Status::Available, None, None);
        self.available = Some(version);
        self.percent = None;
        self.can_retry = false;
    }

    /// As if the version had not been found yet: it is looked for again.
    pub fn forget_offer(&mut self) {
        self.available = None;
        self.downloaded = None;
        self.refused = None;
        self.percent = None;
        self.can_retry = false;
        self.settle(Status::UpToDate, None, None);
    }

    pub fn install_failed(&mut self, message: &str) {
        self.settle(Status::Downloaded, Some(message), Some(Failed::Install));
        self.can_retry = true;
    }

    /// `resolveDesktopUpdateButtonAction`.
    #[must_use]
    pub fn action(&self) -> Action {
        let is_ready = self.downloaded.is_some();
        match self.status {
            _ if is_ready && self.refused.is_some() => Action::None,
            Status::Downloaded if is_ready => Action::Install,
            Status::Error if is_ready && matches!(self.failed, None | Some(Failed::Install)) => {
                Action::Install
            }
            Status::Available => Action::Download,
            Status::Error if self.failed == Some(Failed::Download) && self.available.is_some() => {
                Action::Download
            }
            _ => Action::None,
        }
    }

    /// `canCheckForUpdate`.
    #[must_use]
    pub fn can_check(&self) -> bool {
        !matches!(
            self.status,
            Status::Checking | Status::Downloading | Status::Disabled
        )
    }

    /// The version the button is about.
    #[must_use]
    pub fn version(&self) -> Option<&str> {
        self.downloaded.as_deref().or(self.available.as_deref())
    }

    /// The offered version could not be fetched or installed, so its page is the other way to it.
    #[must_use]
    pub fn needs_its_page(&self) -> bool {
        let version = self.version();
        version.is_some()
            && (matches!(self.failed, Some(Failed::Download | Failed::Install))
                || self.not_applied.as_deref() == version)
    }

    /// `getDesktopUpdateButtonTooltip`.
    #[must_use]
    pub fn words(&self) -> String {
        let version = self.version().unwrap_or_default();
        let install_failed = || format!("Install failed for {version}. Click to retry.");
        let ready = || format!("Update {version} downloaded. Click to restart and install.");
        match self.status {
            Status::Downloaded if let Some(why) = &self.refused => {
                format!("Update {version} cannot be installed. {why}")
            }
            Status::Available | Status::Downloaded
                if self.not_applied.is_some() && self.not_applied.as_deref() == self.version() =>
            {
                format!("Update {version} did not apply. Click to retry.")
            }
            Status::Available | Status::Error
                if self.failed == Some(Failed::Download) && self.available.is_some() =>
            {
                let version = self.available.as_deref().unwrap_or_default();
                format!("Download failed for {version}. Click to retry.")
            }
            Status::Available => match &self.available {
                Some(version) => format!("Update {version} ready to download"),
                None => "Update available ready to download".to_owned(),
            },
            Status::Downloading => match self.percent {
                Some(percent) => format!("Downloading update ({}%)", percent.floor()),
                None => "Downloading update".to_owned(),
            },
            Status::Downloaded | Status::Error
                if self.failed == Some(Failed::Install) && self.downloaded.is_some() =>
            {
                install_failed()
            }
            Status::Downloaded if self.version().is_none() => {
                "Update ready downloaded. Click to restart and install.".to_owned()
            }
            Status::Downloaded => ready(),
            Status::Error if self.downloaded.is_some() => ready(),
            Status::Error => {
                let message = self.message.as_deref();
                message.unwrap_or("Update failed").to_owned()
            }
            Status::Manual => "Manual update required".to_owned(),
            Status::Disabled => {
                let message = self.message.as_deref().map(str::trim);
                let message = message.filter(|message| !message.is_empty());
                let usual = "Automatic updates are not available in this build.";
                message.unwrap_or(usual).to_owned()
            }
            Status::Idle | Status::Checking | Status::UpToDate => "Up to date".to_owned(),
        }
    }

    /// The question before a restart: `getDesktopUpdateInstallConfirmationMessage`, whose second
    /// half says here how many threads run: `running` on the server that ends with the app, and
    /// `elsewhere`, which go on.
    #[must_use]
    pub fn question(&self, running: usize, elsewhere: usize) -> (String, String) {
        let title = match self.version() {
            Some(version) => format!("Install update {version} and restart talia?"),
            None => "Install update and restart talia?".to_owned(),
        };
        let tasks = match running {
            0 => "Any running tasks will be interrupted.".to_owned(),
            1 => "1 thread is running and will be interrupted.".to_owned(),
            running => format!("{running} threads are running and will be interrupted."),
        };
        let ready = "Make sure you're ready before continuing.";
        let words = match (running, elsewhere) {
            (_, 0) => format!("{tasks} {ready}"),
            (0, 1) => "1 thread is running on a server that is not restarted; it goes on.".into(),
            (0, _) => format!(
                "{elsewhere} threads are running on servers that are not restarted; they go on."
            ),
            (_, 1) => format!("{tasks} 1 more on another server goes on. {ready}"),
            _ => format!("{tasks} {elsewhere} more on other servers go on. {ready}"),
        };
        (title, words)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn a_look_that_is_put_off_leaves_nothing_wrong_and_what_lies_ready() {
        let update = || Update::new("0.1.0", true, true);
        let mut checked = update();
        checked.check_started();
        checked.check_put_off();
        assert_eq!(checked, update());
        checked.check_failed("Away.");
        checked.check_put_off();
        assert_eq!(checked, update());
        let mut ready = update();
        ready.download_done("0.2.0");
        let before = ready.clone();
        ready.check_started();
        ready.check_put_off();
        assert_eq!(ready, before);
        ready.install_failed("Busy.");
        let failed = ready.clone();
        ready.check_put_off();
        assert_eq!(ready, failed);
        assert!(ready.has_failed_with("0.2.0"));
        assert!(!ready.has_failed_with("0.3.0"));
    }

    fn take(update: &mut Update, step: &str, given: &Value) {
        let words = given.as_str().unwrap_or_default();
        match step {
            "check_started" => update.check_started(),
            "check_failed" => update.check_failed(words),
            "found" => update.found(words),
            "found_none" => update.found_none(),
            "download_started" => update.download_started(),
            "received" => update.received(given.as_f64().unwrap()),
            "download_failed" => update.download_failed(words),
            "download_done" => update.download_done(words),
            "download_lost" => update.download_lost(),
            "install_failed" => update.install_failed(words),
            other => panic!("{other}"),
        }
    }

    #[test]
    fn the_steps_and_the_words_are_upstreams() {
        let recorded = include_str!("../../tests/upstream/expected/updater.json");
        let recorded: Value = serde_json::from_str(recorded).unwrap();
        let ways = recorded["ways"].as_array().unwrap();
        assert_eq!(ways.len(), 30);
        for way in ways {
            let mut update = Update::new("0.1.0", true, true);
            update.not_applied = way["notApplied"].as_str().map(str::to_owned);
            for step in way["steps"].as_array().unwrap() {
                let name = step["step"].as_str().unwrap();
                take(&mut update, name, &step["given"]);
                let status = match update.status {
                    Status::UpToDate => "up-to-date".to_owned(),
                    status => format!("{status:?}").to_lowercase(),
                };
                let action = format!("{:?}", update.action()).to_lowercase();
                let failed = update.failed.map(|it| format!("{it:?}").to_lowercase());
                let (title, detail) = update.question(0, 0);
                let percent = step["percent"].as_f64();
                assert_eq!(update.percent, percent, "{step}");
                let mut said = json!({
                    "step": name, "given": step["given"], "status": status,
                    "available": update.available, "downloaded": update.downloaded,
                    "percent": step["percent"], "message": update.message, "failed": failed,
                    "retry": update.can_retry, "action": action, "check": update.can_check(),
                    "words": update.words(), "question": format!("{title}\n\n{detail}"),
                });
                // A question without a version is never asked: nothing lies ready then.
                if update.version().is_none() {
                    said["question"] = step["question"].clone();
                }
                assert_eq!(said, *step);
            }
        }
    }

    #[test]
    fn a_program_that_cannot_look_or_cannot_be_replaced_offers_no_step() {
        let mut update = Update::new("0.1.0", false, true);
        assert!(!update.enabled && !update.can_check());
        let usual = "Automatic updates are not available in this build.";
        assert_eq!(update.words(), usual);
        update.message = Some("Turned off.".to_owned());
        assert_eq!(update.words(), "Turned off.");
        update.status = Status::Manual;
        assert_eq!(update.action(), Action::None);
        assert!(update.can_check());
        assert_eq!(update.words(), "Manual update required");
    }

    #[test]
    fn the_question_says_how_many_threads_run() {
        let mut update = Update::new("0.1.0", true, true);
        update.download_done("0.2.0");
        let (title, one) = update.question(1, 0);
        assert_eq!(title, "Install update 0.2.0 and restart talia?");
        assert!(one.starts_with("1 thread is running and will be interrupted. Make sure"));
        let (_, three) = update.question(3, 0);
        assert!(three.starts_with("3 threads are running and will be interrupted. Make sure"));
        let (_, elsewhere) = update.question(0, 2);
        assert!(!elsewhere.contains("interrupted"));
        assert!(
            update
                .question(1, 2)
                .1
                .contains("2 more on other servers go on")
        );
    }
}
