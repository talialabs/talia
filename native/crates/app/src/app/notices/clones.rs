//! A message for each clone that runs or has ended (`ProjectCloneToastCoordinator.tsx`), unless
//! the new thread of its project is on the screen, where the banner over the field says it.

use std::collections::{HashMap, HashSet};

use talia_native_client::places::clones::{self, Phase, ProjectClone};
use talia_native_client::time::Millis;

use super::{Main, Notice};

const DONE_FOR: Millis = 8_000;

#[derive(Default)]
pub(super) struct Told {
    /// By project.
    shown: HashMap<String, Shown>,
    /// Clones whose progress and end are no longer said: their new thread has been on the screen.
    silenced: HashSet<String>,
}

struct Shown {
    notice: u64,
    /// As it was when the message was made.
    clone: ProjectClone,
}

impl Main {
    /// Brings the messages about clones to what the server says of them and what is on the screen.
    /// True when one changed.
    pub(super) fn tell_clones(&mut self) -> bool {
        if self.places.clones.is_empty() && self.notices.clones.shown.is_empty() {
            return false;
        }
        let drafted = self.drafted_projects();
        let clones = self.places.clones.clone();
        let mut changed = false;
        for clone in &clones {
            changed |= self.tell_clone(clone, drafted.contains(&clone.project_id));
        }
        let listed = |project: &str| clones.iter().any(|one| one.project_id == project);
        let gone: Vec<(String, u64, Phase)> = { self.notices.clones.shown.iter() }
            .filter(|(project, _)| !listed(project))
            .map(|(project, shown)| (project.clone(), shown.notice, shown.clone.phase))
            .collect();
        for (project, notice, phase) in gone {
            // One that said it is done stays for its time, with its button.
            if phase == Phase::Done && self.has_notice(notice) {
                continue;
            }
            changed |= self.close_clone(&project);
        }
        changed
    }

    /// The projects whose new thread is on the screen.
    fn drafted_projects(&self) -> Vec<String> {
        if self.settings_page().is_some() || self.pages.open.is_some() {
            return Vec::new();
        }
        let drafts =
            self.of_panes(|main| main.new_draft().map(|draft| draft.row.project_id.clone()));
        drafts.into_iter().flatten().collect()
    }

    fn tell_clone(&mut self, clone: &ProjectClone, drafted: bool) -> bool {
        let project = &clone.project_id;
        if drafted {
            self.notices.clones.silenced.insert(project.clone());
            return self.close_clone(project);
        }
        let quiet = matches!(clone.phase, Phase::Running | Phase::Done);
        if quiet && self.notices.clones.silenced.contains(project) {
            return self.close_clone(project);
        }
        let tracked = self.notices.clones.shown.get(project).map(|shown| {
            let same = shown.clone.started_at == clone.started_at;
            (shown.notice, same, shown.clone == *clone, shown.clone.phase)
        });
        let closed = tracked.is_some_and(|(notice, ..)| !self.has_notice(notice));
        if let Some((_, true, unchanged, phase)) = tracked {
            // One that the user closed comes back only to say that the clone failed.
            let failed = phase == Phase::Running && clone.phase == Phase::Failed;
            if unchanged || (closed && !failed) {
                return false;
            }
        }
        let said = clone_notice(clone);
        let notice = match tracked.filter(|_| !closed) {
            Some((notice, ..)) => {
                self.replace_notice(notice, said);
                notice
            }
            None => self.notify(said),
        };
        let shown = Shown {
            notice,
            clone: clone.clone(),
        };
        self.notices.clones.shown.insert(project.clone(), shown);
        true
    }

    fn close_clone(&mut self, project: &str) -> bool {
        let Some(shown) = self.notices.clones.shown.remove(project) else {
            return false;
        };
        self.dismiss_notice(shown.notice);
        true
    }

    /// A button of a clone's message was pressed, which is not the user closing it: it is shown
    /// again as long as there is something to say.
    fn pressed_clone(&mut self, project: &str) {
        self.notices.clones.shown.remove(project);
    }
}

fn clone_notice(clone: &ProjectClone) -> Notice {
    let name = clone.name();
    let project = clone.project_id.clone();
    match clone.phase {
        Phase::Running => Notice::loading(format!("Cloning {name}"))
            .text(clone.progress())
            .action("Cancel", move |main| {
                main.pressed_clone(&project);
                main.act_on_clone(&project, clones::cancel, "Failed to cancel clone");
            }),
        Phase::Done => Notice::success(format!("Cloned {name}"))
            .text(clone.destination())
            .lasting(DONE_FOR)
            .action("Open project", move |main| {
                main.pressed_clone(&project);
                main.notices.clones.silenced.insert(project.clone());
                main.close_settings();
                main.new_thread_in(&project);
            }),
        Phase::Cancelled | Phase::Failed => {
            let notice = if clone.phase == Phase::Cancelled {
                Notice::info(format!("Cancelled cloning {name}")).text(clone.destination())
            } else {
                let why = clone.error.as_deref().unwrap_or("The clone failed.");
                Notice::error(format!("Failed to clone {name}")).text(why)
            };
            let removed = project.clone();
            notice
                .stays()
                .other("Remove project", move |main| {
                    main.pressed_clone(&removed);
                    main.close_settings();
                    main.edit_project(&removed);
                    // The question is not where the button was: a second press cannot answer it.
                    main.ask_removal(0);
                })
                .action("Retry", move |main| {
                    main.pressed_clone(&project);
                    main.notices.clones.silenced.remove(&project);
                    main.act_on_clone(&project, clones::retry, "Failed to retry clone");
                })
        }
    }
}
