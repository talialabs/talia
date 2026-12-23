//! The usage of several machines side by side (`UsagePage.tsx`, `usageSelection.ts`): which are
//! chosen in the header, what each is asked, and their answers added up.
//!
//! Every machine's screen reads for itself, over its own connection. The page on the shown screen
//! says which period, and a screen is asked for it once it is connected. A screen that has not
//! answered for that period is left out of the sums and named, never counted as zero.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_client::usage::{self, Answer, Ask, Usage, Window};

use super::pages::Page;
use super::usage::Metric;
use super::{App, Main};

/// The pinned machines, as the web app keeps them among its connections (`pinnedEnvironmentIds`).
pub(super) const PINNED: &str = "pinnedEnvironmentIds";

/// `ids` as they are kept, with `id` among them or not.
pub(super) fn pinned_with(kept: &Value, id: &str, pinned: bool) -> Value {
    let mut ids: Vec<&str> = (kept.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .filter(|one| *one != id)
        .collect();
    if pinned {
        ids.push(id);
    }
    if ids.is_empty() {
        Value::Null
    } else {
        json!(ids)
    }
}

/// What the page keeps about the machines.
#[derive(Debug, Default)]
pub struct State {
    /// The machines taken out of the choice. None: all of them, also ones linked later.
    left_out: BTreeSet<String>,
    /// The list of machines is open.
    open: bool,
    /// The order of its rows, held while it is open so that a pin does not move a row
    /// (`useOrderWhileOpen`).
    order: Vec<String>,
    /// Of a screen that is not shown: the read it followed, as the shown screen and its number.
    followed: Option<(String, u64)>,
    /// And the read of the limits.
    limits_followed: Option<(String, u64)>,
    /// The sums of the last look, so that a redraw does not add them up again.
    sums: Cache,
}

#[derive(Debug, Default)]
struct Cache(Mutex<Option<(Key, Arc<Usage>)>>);

/// What the sums were made of.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    answers: Vec<(String, u64)>,
    hidden: Vec<usage::Provider>,
}

/// Where a machine stands (`UsageEnvironmentFilter`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready,
    Scanning,
    Refreshing,
    Unavailable,
    UpdateRequired,
    Connecting,
}

impl Status {
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Scanning => "Scanning…",
            Self::Refreshing => "Refreshing…",
            Self::Unavailable => "Unavailable",
            Self::UpdateRequired => "Update required",
            Self::Connecting => "Connecting…",
        }
    }
}

/// One machine of the list.
pub struct Machine<'a> {
    pub id: String,
    pub label: String,
    /// Its screen. None until it could be opened.
    pub main: Option<&'a Main>,
    pub shown: bool,
    pub chosen: bool,
}

impl Machine<'_> {
    /// The screen answered, or is answering, for what the page asks now.
    fn follows(&self, round: &(String, u64)) -> bool {
        self.shown
            || self
                .main
                .is_some_and(|main| main.usage.many.followed.as_ref() == Some(round))
    }

    fn connected(&self) -> bool {
        self.main
            .is_some_and(|main| matches!(main.view.connection, Connection::Connected { .. }))
    }
}

/// What is added up of the chosen machines.
pub struct Totals {
    pub window: Window,
    pub usage: Arc<Usage>,
    /// Older figures, while new ones are read.
    pub stale: bool,
    /// Some chosen machine is still reading.
    pub partial: bool,
}

/// The chosen machines, and what the page can say of them.
pub struct Together {
    /// Each with its id, its name, whether it is counted, where it stands and whether it is
    /// pinned. In the list's order: pinned ones first.
    pub machines: Vec<(String, String, bool, Status, bool)>,
    pub totals: Option<Totals>,
    /// Why some chosen machine is not in the sums, one line each.
    pub missing: Vec<String>,
    /// And what else is to know of the sums.
    pub notes: Vec<String>,
}

impl State {
    /// A new visit of the page chooses all machines.
    pub(super) fn opened(&mut self) {
        self.left_out.clear();
        self.open = false;
    }

    #[must_use]
    pub fn open(&self) -> bool {
        self.open
    }

    #[must_use]
    pub fn chosen(&self, id: &str) -> bool {
        !self.left_out.contains(id)
    }

    #[must_use]
    pub fn all_chosen(&self) -> bool {
        self.left_out.is_empty()
    }
}

impl App {
    /// Every machine the app knows, the shown one among them, in the sidebar's order.
    #[must_use]
    pub fn usage_machines(&self) -> Vec<Machine<'_>> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let shown = self.machines.current.clone().unwrap_or_default();
        let chosen = |id: &str| main.usage.many.chosen(id);
        let mut all: Vec<Machine<'_>> = (self.machines.known.iter())
            .map(|one| {
                let id = one.environment_id.clone();
                let is_shown = id == shown;
                Machine {
                    main: if is_shown {
                        Some(main)
                    } else {
                        self.machines.parked(&id)
                    },
                    label: one.label.clone(),
                    shown: is_shown,
                    chosen: chosen(&id),
                    id,
                }
            })
            .collect();
        if !all.iter().any(|one| one.shown) {
            all.insert(
                0,
                Machine {
                    label: main.environment.clone(),
                    main: Some(main),
                    shown: true,
                    chosen: chosen(&shown),
                    id: shown,
                },
            );
        }
        all
    }

    /// The screen of a machine, shown or not.
    fn usage_screen(&mut self, id: &str) -> Option<&mut Main> {
        if self.machines.current.as_deref().unwrap_or_default() == id {
            self.main_mut()
        } else {
            self.machines.parked_main(id)
        }
    }

    fn usage_round(&self) -> (String, u64) {
        let shown = self.machines.current.clone().unwrap_or_default();
        let asked = self.main().map_or(0, |main| main.usage.asked());
        (shown, asked)
    }

    /// Asks the machines that are not shown for what the page shows. True when something was asked.
    pub(crate) fn usage_tick(&mut self, now: Millis) -> bool {
        let round = self.usage_round();
        let Some(main) = self.main() else {
            return false;
        };
        if main.page() != Some(Page::Usage) || round.1 == 0 || main.usage.rates_pending() {
            return false;
        }
        let (days, at) = (main.usage.days(), main.usage.asked_at());
        let limits = main.usage.metric == Metric::Limits;
        let fresh = main.usage.rates_round() == round.1;
        let left_out = main.usage.many.left_out.clone();
        let mut asked = false;
        for (id, other) in self.machines.parked_mut() {
            if left_out.contains(id)
                || !matches!(other.view.connection, Connection::Connected { .. })
            {
                continue;
            }
            if other.usage.many.followed.as_ref() != Some(&round) {
                other.usage.many.followed = Some(round.clone());
                other.usage.set_days(days);
                if fresh {
                    other.usage.stop_waiting();
                    other.refresh_usage(at);
                } else {
                    other.load_usage(at);
                }
                asked = true;
            }
            if !limits {
                other.usage.many.limits_followed = None;
            } else if other.usage.many.limits_followed.as_ref() != Some(&round) {
                other.usage.many.limits_followed = Some(round.clone());
                other.look_at_limits(now);
                asked = true;
            }
        }
        asked
    }

    /// Has every chosen machine read its limits again, because the user asked.
    pub fn refresh_all_limits(&mut self, now: Millis) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let left_out = main.usage.many.left_out.clone();
        let shown = self.machines.current.clone().unwrap_or_default();
        if !left_out.contains(&shown)
            && let Some(main) = self.main_mut()
        {
            main.refresh_limits(now, false);
        }
        for (id, other) in self.machines.parked_mut() {
            if !left_out.contains(id)
                && matches!(other.view.connection, Connection::Connected { .. })
            {
                other.refresh_limits(now, false);
            }
        }
    }

    pub fn open_usage_machines(&mut self, open: bool) {
        let order = if open {
            (self.usage_together().machines.into_iter())
                .map(|row| row.0)
                .collect()
        } else {
            Vec::new()
        };
        if let Some(main) = self.main_mut() {
            main.usage.many.order = order;
            main.usage.many.open = open;
        }
    }

    pub fn choose_all_usage_machines(&mut self, all: bool) {
        let ids: BTreeSet<String> = if all {
            BTreeSet::new()
        } else {
            self.usage_machines()
                .into_iter()
                .map(|one| one.id)
                .collect()
        };
        if let Some(main) = self.main_mut() {
            main.usage.many.left_out = ids;
            main.usage.hovered = None;
        }
    }

    pub fn toggle_usage_machine(&mut self, id: &str) {
        if let Some(main) = self.main_mut() {
            let left_out = &mut main.usage.many.left_out;
            if !left_out.remove(id) {
                left_out.insert(id.to_owned());
            }
            main.usage.hovered = None;
        }
    }

    /// Pins a machine, or unpins it.
    pub fn pin_usage_machine(&mut self, id: &str, pinned: bool) {
        if let Some(main) = self.main_mut() {
            main.change_preference(PINNED, |kept| pinned_with(&kept, id, pinned));
        }
    }

    /// The chosen machines and their sums.
    #[must_use]
    pub fn usage_together(&self) -> Together {
        let machines = self.usage_machines();
        let round = self.usage_round();
        let empty = Together {
            machines: Vec::new(),
            totals: None,
            missing: Vec::new(),
            notes: Vec::new(),
        };
        let Some(main) = self.main() else {
            return empty;
        };
        let wanted = Window::local(main.usage.days(), main.usage.asked_at());
        let mut listed = Vec::new();
        let mut missing = Vec::new();
        let mut counted = Vec::new();
        let mut kept = Vec::new();
        let mut partial = false;
        for one in &machines {
            let follows = one.follows(&round);
            let screen = one.main.filter(|_| follows);
            let problem = screen.and_then(|main| main.usage.problem());
            let loading = screen.is_some_and(|main| main.usage.loading());
            let shown = screen.and_then(|main| main.usage.shown());
            let old = shown.is_some_and(|shown| shown.usage.mismatch.is_some());
            let status = if problem.is_some() {
                Status::Unavailable
            } else if old {
                Status::UpdateRequired
            } else if !one.connected() && !one.shown {
                Status::Connecting
            } else if loading && shown.is_none() {
                Status::Scanning
            } else if loading {
                Status::Refreshing
            } else if shown.is_some() {
                Status::Ready
            } else {
                Status::Connecting
            };
            let pinned = main.usage_machine_pinned(&one.id);
            listed.push((
                one.id.clone(),
                one.label.clone(),
                one.chosen,
                status,
                pinned,
            ));
            if !one.chosen {
                continue;
            }
            match shown {
                Some(shown) if shown.window == wanted => counted.push((one, shown)),
                Some(shown) => kept.push((one, shown)),
                None => {}
            }
            if problem.is_some() {
                missing.push(format!(
                    "{}: This environment could not report usage.",
                    one.label
                ));
            } else if shown.is_none_or(|shown| shown.window != wanted) {
                if loading {
                    partial = true;
                    missing.push(format!("{}: Still scanning; not counted yet.", one.label));
                } else {
                    missing.push(format!("{}: Not connected; not counted.", one.label));
                }
            }
        }
        // Nothing for the new period yet: what was last answered stays, faded.
        let stale = counted.is_empty() && partial && !kept.is_empty();
        if stale {
            let window = kept[0].1.window.clone();
            kept.retain(|(_, shown)| shown.window == window);
            counted = kept;
        }
        let answers: Vec<Answer<'_>> = (counted.iter())
            .map(|(one, shown)| Answer {
                id: &one.id,
                label: &one.label,
                summary: shown.summary(),
            })
            .collect();
        let hidden = main.usage.hidden().to_vec();
        let key = Key {
            answers: (counted.iter())
                .map(|(one, shown)| (one.id.clone(), shown.number))
                .collect(),
            hidden,
        };
        let mut notes = Vec::new();
        let totals = counted.first().map(|(_, shown)| {
            let mut cache =
                (main.usage.many.sums.0.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
            let usage = match &*cache {
                Some((of, usage)) if *of == key => usage.clone(),
                _ => {
                    let usage = Arc::new(usage::merge(&answers, &key.hidden));
                    *cache = Some((key.clone(), usage.clone()));
                    usage
                }
            };
            for &(at, direction) in &usage.mismatches {
                let Some(answer) = answers.get(at) else {
                    continue;
                };
                notes.push(mismatch(answer.label, direction));
            }
            if !usage.duplicates.is_empty() {
                notes.push(format!(
                    "Counted once across environments sharing a transcript directory: {}",
                    usage.duplicates.join(", ")
                ));
            }
            Totals {
                window: shown.window.clone(),
                usage,
                stale,
                partial,
            }
        });
        // Pinned first (`orderPinnedEnvironmentsFirst`), or as the open list has them.
        listed.sort_by_key(|row| !row.4);
        if main.usage.many.open {
            let order = &main.usage.many.order;
            listed.sort_by_key(|row| {
                order
                    .iter()
                    .position(|id| *id == row.0)
                    .unwrap_or(order.len())
            });
        }
        Together {
            machines: listed,
            totals,
            missing,
            notes,
        }
    }

    /// The sums of one model over the machines that are counted, for its dialog.
    #[must_use]
    pub fn usage_of_model(&self, provider: usage::Provider, model: &str) -> Usage {
        let Some(main) = self.main() else {
            return Usage::default();
        };
        let cache =
            (main.usage.many.sums.0.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
        let counted = cache.as_ref().map(|(key, _)| key.answers.clone());
        drop(cache);
        let machines = self.usage_machines();
        let answers: Vec<Answer<'_>> = (counted.iter().flatten())
            .filter_map(|(id, number)| {
                let one = machines.iter().find(|one| &one.id == id)?;
                let shown = one.main?.usage.shown()?;
                (shown.number == *number).then(|| Answer {
                    id: &one.id,
                    label: &one.label,
                    summary: shown.summary(),
                })
            })
            .collect();
        usage::merge_model(&answers, provider, model)
    }

    /// Every model name the chosen machines' answers hold, and their own prices and mappings.
    #[must_use]
    pub fn usage_model_names(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for one in self.usage_machines().iter().filter(|one| one.chosen) {
            let Some(main) = one.main else {
                continue;
            };
            if let Some(shown) = main.usage.shown() {
                let buckets = shown.summary()["buckets"].as_array();
                names.extend(
                    (buckets.into_iter().flatten())
                        .filter_map(|bucket| bucket["model"].as_str().map(str::to_owned)),
                );
            }
        }
        if let Some(main) = self.main() {
            for target in main.price_targets() {
                names.extend(target.models().into_iter().map(str::to_owned));
            }
        }
        names.into_iter().collect()
    }

    /// What the chosen machines' agents wait to be allowed, each with its machine.
    #[must_use]
    pub fn usage_asks_together(&self) -> Vec<(Machine<'_>, Ask)> {
        let round = self.usage_round();
        let mut all = Vec::new();
        for one in self.usage_machines() {
            if !one.chosen || !one.follows(&round) {
                continue;
            }
            let Some(main) = one.main else {
                continue;
            };
            for ask in main.usage_asks() {
                all.push((
                    Machine {
                        id: one.id.clone(),
                        label: one.label.clone(),
                        ..one
                    },
                    ask,
                ));
            }
        }
        all
    }

    pub fn toggle_usage_ask_of(&mut self, id: &str, instance: &str) {
        if let Some(main) = self.usage_screen(id) {
            main.toggle_usage_ask(instance);
        }
    }

    /// Answers the question for each machine with the agents that stood under the button.
    pub fn answer_usage_asks_of(&mut self, allow: bool, drawn: &[(String, String)], now: Millis) {
        let shown = self.machines.current.clone().unwrap_or_default();
        let at = self.main().map_or(now, |main| main.usage.asked_at());
        let mut machines: Vec<&String> = drawn.iter().map(|one| &one.0).collect();
        machines.dedup();
        for id in machines {
            let instances: Vec<String> = (drawn.iter())
                .filter(|one| &one.0 == id)
                .map(|one| one.1.clone())
                .collect();
            // Another machine reads the same period again; the shown one begins a new one.
            let when = if *id == shown { now } else { at };
            if let Some(main) = self.usage_screen(id) {
                main.answer_usage_asks(allow, &instances, when);
            }
        }
    }
}

impl Main {
    #[must_use]
    pub fn usage_machine_pinned(&self, id: &str) -> bool {
        let kept = self.device().value(PINNED);
        kept.as_array()
            .is_some_and(|ids| ids.iter().any(|one| one == id))
    }
}

/// `formatUsageContractMismatch`.
fn mismatch(label: &str, direction: &str) -> String {
    if direction == "serverBehind" {
        format!("{label} runs an older server version and is excluded from totals.")
    } else {
        format!(
            "This client is older than the server on {label}; its usage is excluded from totals."
        )
    }
}
