//! A project that is not there yet: a new one from a name, or the clone of a repository looked up
//! on a code host. The two forms hold no word of where they were opened from, so anything can
//! open them (`useNewProject.ts` and `CommandPalette.tsx` of the web app).

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::Call;
use talia_native_client::commits::refusal_words;
use talia_native_client::places::projects as folders;
use talia_native_client::starts::projects::{self, Host, Repository, Target};

use crate::app::Main;
use crate::app::notices::Notice;
use crate::app::places::Step;
use crate::app::publish::{PUBLISHES_WITHIN, publish_said};
use crate::app::settings::Page;

#[derive(Default)]
pub struct Making {
    pub form: Option<Form>,
    /// A new project is being made, whether or not its form still shows.
    pub busy: bool,
    /// What `server.discoverSourceControl` last answered.
    pub(crate) hosts: Option<Value>,
    /// How many lookup forms there were: an answer for a closed one is let go.
    opened: u64,
}

pub enum Form {
    New {
        name: TextEdit,
        publish: bool,
        /// The host that was picked, if one was.
        host: Option<&'static str>,
    },
    Lookup {
        host: &'static Host,
        field: TextEdit,
        number: u64,
        looking: bool,
    },
}

/// A way to get a project, as the dialog that adds one lists them.
pub struct Source {
    pub key: String,
    pub title: String,
    pub said: String,
    pub kind: Kind,
}

#[derive(Clone)]
pub enum Kind {
    New,
    /// A step of the dialog itself.
    Step(Step),
    /// A code host; false if it has to be set up first.
    Host(&'static Host, bool),
}

impl Main {
    /// The folder new projects are made in, if the server makes them.
    #[must_use]
    pub fn new_projects_root(&self) -> Option<&str> {
        let root = self.server_config().value()["newProjectsRoot"].as_str();
        root.filter(|root| !root.is_empty())
    }

    /// The places a project can come from, in the order they are offered.
    #[must_use]
    pub fn add_sources(&self) -> Vec<Source> {
        let source = |key: &str, title: &str, said: &str, kind| Source {
            key: key.to_owned(),
            title: title.to_owned(),
            said: said.to_owned(),
            kind,
        };
        let mut all = Vec::new();
        if self.new_projects_root().is_some() {
            let said = "Start a new Git repository from a name";
            all.push(source("source-new", "New project", said, Kind::New));
        }
        let folder = Kind::Step(Step::Folder);
        let said = "Browse a folder on disk";
        all.push(source("source-folder", "Local folder", said, folder));
        let address = Kind::Step(Step::Address);
        let said = "Clone from a remote URL";
        all.push(source("source-url", "Git URL", said, address));
        let Some(hosts) = &self.starts.making.hosts else {
            return all;
        };
        let settings = &self.server_config().value()["settings"];
        for (host, why) in projects::sources(hosts, settings) {
            let title = format!("{} repository", host.label);
            let said = match &why {
                None => format!("Clone {} {}", host.label, host.hint),
                Some(why) => format!("Setup required. {why}"),
            };
            let kind = Kind::Host(host, why.is_none());
            all.push(source(
                &format!("source-{}", host.kind),
                &title,
                &said,
                kind,
            ));
        }
        all
    }

    /// Asks which code hosts the server can work with.
    pub(crate) fn ask_hosts(&mut self) {
        self.call(projects::discovery(), |main, answer| {
            // With no answer no host is offered; a folder and an address still are.
            if let Ok(answer) = answer {
                main.starts.making.hosts = Some(answer);
            }
        });
    }

    /// Takes a row of the dialog that adds a project.
    pub fn choose_add_source(&mut self, row: usize) {
        let Some(kind) = self.add_sources().get(row).map(|one| one.kind.clone()) else {
            return;
        };
        match kind {
            Kind::Step(step) => self.choose_source(step),
            Kind::New => self.open_new_project(),
            Kind::Host(host, true) => self.open_lookup(host),
            Kind::Host(_, false) => {
                self.close_add_project();
                self.open_settings(Page::SourceControl);
            }
        }
    }

    /// Opens the form of a new project.
    pub fn open_new_project(&mut self) {
        self.close_add_project();
        self.ask_hosts();
        self.starts.making.form = Some(Form::New {
            name: TextEdit::new(""),
            publish: false,
            host: None,
        });
    }

    /// Opens the form that looks a repository up.
    pub fn open_lookup(&mut self, host: &'static Host) {
        self.close_add_project();
        self.starts.making.opened += 1;
        self.starts.making.form = Some(Form::Lookup {
            host,
            field: TextEdit::new(""),
            number: self.starts.making.opened,
            looking: false,
        });
    }

    pub fn close_making(&mut self) {
        self.starts.making.form = None;
    }

    /// Where the new project's repository can go, and where it would.
    #[must_use]
    pub fn publish_targets(&self) -> (Vec<Target>, Option<usize>) {
        let Some(hosts) = &self.starts.making.hosts else {
            return (Vec::new(), None);
        };
        let settings = &self.server_config().value()["settings"];
        let targets = projects::publish_targets(hosts, settings);
        let picked = match &self.starts.making.form {
            Some(Form::New { host, .. }) => *host,
            _ => None,
        };
        let found = targets.iter().position(|one| Some(one.host.kind) == picked);
        let chosen = found.or_else(|| (!targets.is_empty()).then_some(0));
        (targets, chosen)
    }

    /// Whether the new project gets a repository on the host, or not after all.
    pub fn toggle_publish(&mut self) {
        if let Some(Form::New { publish, .. }) = &mut self.starts.making.form {
            *publish = !*publish;
        }
    }

    /// Picks the host, which also asks for the repository.
    pub fn publish_to(&mut self, kind: &'static str) {
        if let Some(Form::New { publish, host, .. }) = &mut self.starts.making.form {
            *host = Some(kind);
            *publish = true;
        }
    }

    /// Makes the new project, once.
    pub fn make_project(&mut self) {
        if self.starts.making.busy {
            return;
        }
        let Some(Form::New { name, publish, .. }) = &self.starts.making.form else {
            return;
        };
        let (name, publish) = (name.text.trim().to_owned(), *publish);
        if name.is_empty() {
            return;
        }
        let (mut targets, chosen) = self.publish_targets();
        let target = chosen
            .filter(|_| publish)
            .map(|index| targets.swap_remove(index));
        self.starts.making.busy = true;
        self.call(projects::create(&name), move |main, answer| {
            main.starts.making.busy = false;
            let answer = match answer {
                Ok(answer) => answer,
                Err(refusal) => {
                    let notice = Notice::error("Could not create the project");
                    main.notify(notice.text(refusal_words(&refusal)));
                    return;
                }
            };
            let text = |key: &str| answer[key].as_str().map(str::to_owned);
            let (Some(project), Some(root)) = (text("projectId"), text("workspaceRoot")) else {
                let notice = Notice::error("Could not create the project");
                main.notify(notice.text("The server's answer names no project."));
                return;
            };
            if matches!(main.starts.making.form, Some(Form::New { .. })) {
                main.starts.making.form = None;
            }
            match text("commitError") {
                None => {
                    let notice = Notice::success(format!("Created {name}"));
                    main.notify(notice.text(root.clone()));
                }
                Some(why) => {
                    let title = format!("Created {name} without a first commit");
                    let words = format!("{why} The project is in {root}.");
                    main.notify(Notice::warning(title).text(words));
                }
            }
            if let Some(target) = target {
                main.publish_new(&root, &target);
            }
            main.project_added(project);
        });
    }

    fn publish_new(&mut self, root: &str, target: &Target) {
        let host = target.host;
        let repository = projects::repository_name(target.owner.as_deref(), root);
        // One request per folder, whether it is asked here or in "Publish repository".
        let Some(number) = self.publish_begin(root, &repository) else {
            return;
        };
        let call = projects::publish(root, host, &repository).within(PUBLISHES_WITHIN);
        let (root, target) = (root.to_owned(), target.clone());
        self.call(call, move |main, answer| {
            if !main.publish_end(&root, number) {
                return;
            }
            let said = publish_said(answer, &repository);
            main.publish_reread(&root);
            let shown = main.publish_show(&root, &said);
            match said {
                Ok(published) => {
                    main.publish_made(&root);
                    if !shown {
                        let name = published.repository.name_with_owner;
                        let notice = Notice::success(format!("Published to {}", host.label));
                        main.notify(notice.text(name));
                    }
                }
                Err(why) => {
                    let title = format!("Could not create the {} repository", host.label);
                    let again = root.clone();
                    // The dialog is not offered for a project without a thread, so the message
                    // offers it again.
                    let notice = Notice::error(title).text(why);
                    let id = main.notify(notice.action("Try again", move |main| {
                        main.publish_new_again(&again, &target);
                    }));
                    main.publish_retry_offered(&root, id);
                }
            }
        });
    }

    /// "Try again": the first try may have left the folder a remote, and then there is nothing
    /// to create.
    fn publish_new_again(&mut self, root: &str, target: &Target) {
        let call = Call::read("vcs.refreshStatus", json!({ "cwd": root }));
        let (root, target) = (root.to_owned(), target.clone());
        self.call(call, move |main, answer| {
            let remote = answer.map(|status| status["hasPrimaryRemote"].as_bool());
            let why = match remote {
                Ok(Some(false)) => return main.publish_new(&root, &target),
                Ok(Some(true)) => {
                    let words = "Push to it instead of publishing again.";
                    let notice = Notice::warning("This folder now has a remote");
                    main.notify(notice.text(words));
                    return;
                }
                Ok(None) => "The folder's state could not be read.".to_owned(),
                Err(refusal) => refusal_words(&refusal),
            };
            let again = root.clone();
            let notice = Notice::error("Could not check the folder").text(why);
            let id = main.notify(notice.action("Try again", move |main| {
                main.publish_new_again(&again, &target);
            }));
            main.publish_retry_offered(&root, id);
        });
    }

    /// Looks the typed repository up, and goes on to where its clone goes.
    pub fn look_up(&mut self) {
        let Some(Form::Lookup {
            host,
            field,
            number,
            looking,
        }) = &mut self.starts.making.form
        else {
            return;
        };
        let typed = field.text.trim().to_owned();
        if *looking || typed.is_empty() {
            return;
        }
        let (host, number) = (*host, *number);
        if projects::incomplete(host, &typed) {
            let notice = Notice::error("Repository name incomplete");
            self.notify(notice.text("Enter the full owner/repository name."));
            return;
        }
        *looking = true;
        self.call(projects::lookup(host, &typed), move |main, answer| {
            let open = matches!(
                &main.starts.making.form,
                Some(Form::Lookup { number: of, .. }) if *of == number
            );
            if !open {
                return;
            }
            let why = match answer.map(|answer| Repository::read(&answer)) {
                Ok(Some(found)) => {
                    main.starts.making.form = None;
                    main.clone_found(host, &found);
                    return;
                }
                Ok(None) => "The server's answer names no repository.".to_owned(),
                Err(refusal) => refusal_words(&refusal),
            };
            if let Some(Form::Lookup { looking, .. }) = &mut main.starts.making.form {
                *looking = false;
            }
            main.notify(Notice::error("Repository lookup failed").text(why));
        });
    }

    fn clone_found(&mut self, host: &'static Host, found: &Repository) {
        let settings = &self.server_config().value()["settings"];
        let base = settings["addProjectBaseDirectory"].as_str();
        let base = base.map(str::to_owned);
        let url = found.clone_url(host);
        let path = folders::destination(base.as_deref(), url, &found.name, self.host_folders());
        self.open_destination(url, base, &path);
    }
}
